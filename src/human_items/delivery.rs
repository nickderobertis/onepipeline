//! Delivery of human-item events to the manager session that owns each item.
//!
//! Every event the journal records is carried, as the same envelope line, onto
//! one `onemessagebus` queue per owning session — the bus's own local transport,
//! its own record framing and its own consumer cursors — so a session's watch
//! reads its own items' events and nobody else's. Nothing new is declared on the
//! bus: the envelope is the existing one and its kind one of
//! [`super::EVENT_KINDS`].
//!
//! The journal stays the authority. How far delivery has reached is a document
//! of the bus, the journal byte it has carried through; anything past it is
//! carried by the next writer or watch, so a process that recorded an event and
//! died before delivering it loses nothing. A crash between a queue append and
//! the document can carry one event twice; the watch drops what it has already
//! printed by its sequence number.
//!
//! The same carry reaches a manager watching a run. An event a person took is owed,
//! as a non-blocking planner surface, to every run the item is tied to; what is owed
//! is written into the delivery document with the cursor that passes its record, so
//! it survives a run whose channel refuses it and holds nobody else's events back. A
//! surface names the event as its `source`, and that run's own queue is what says it
//! was carried: a crash after a push, a retried carry and an adopted driver all find
//! it there and push nothing.
//!
//! An item outlives the run that asked, because it belongs to the project that run is
//! listed under: its event is owed to every run of that project, and where none is live it
//! is kept in `awaiting.json` until a driver takes the next one. That document is written
//! before the delivery document passes the event and cleared after it owes it, so a crash
//! between the two leaves the event in both and never in neither.
//!
//! A batch's answers arrive together. They are one write of the journal, carried as one
//! step — every record onto its owner's queue in one exclusive section, under the journal
//! lock every carrier holds — and owed to each tied run as one surface whose `source` is
//! the batch's id, so a watch that finds one finds all and a run is told once.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use onemessagebus::{
    ConsumerName, DocumentName, LocalTransport, QueueName, Transport, TransportError,
};
use serde::{Deserialize, Serialize};

use crate::event::Envelope;
use crate::labels::RunGroup;

/// The consumer every watch of a session reads its queue as.
const WATCH: &str = "watch";
/// The queue delivery's own documents are kept beside.
const DELIVERY: &str = "delivery";
/// How far delivery has reached, and what it owes.
const DELIVERED: &str = "delivered.json";
/// What is kept for a project with no live run.
const AWAITING: &str = "awaiting.json";

fn bus_dir(root: &Path) -> PathBuf {
    root.join(super::JOURNAL_PATH).with_file_name("bus")
}

/// The queue one owning session's events are carried on.
pub(crate) fn queue_of(session: &str) -> QueueName {
    let digest = super::live::item_id_for(session);
    QueueName::try_from(format!("owner-{}", &digest[3..]).as_str())
        .unwrap_or_else(|_| unreachable!("a hex digest is a queue name"))
}

fn name<T: for<'a> TryFrom<&'a str>>(text: &str) -> T {
    T::try_from(text).unwrap_or_else(|_| unreachable!("{text} is a bus name"))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivered {
    /// The journal byte delivery has carried every record before.
    through: u64,
    /// The SHA-256 of the record that ends there, so a journal cut or replaced
    /// under delivery is recognised rather than read from the middle of a record.
    #[serde(default)]
    last: String,
    /// The surfaces carried past and not yet on their runs' channels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    owed: Vec<OwedSurface>,
}

// llmlint: ignore-block[invalid_states_unrepresentable] a private record of this module's own document, written only by `owed_for` from a validated journal record and a listed run's id; it is rebuilt by nothing else, and `Surface`, which it becomes, spells all of these as strings.
/// One event's surface, owed to one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwedSurface {
    run: String,
    /// The event it carries, which is what says it was already carried.
    event: String,
    message: String,
    /// The message to carry instead where the run's publication boundary refuses it.
    neutral: String,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The events kept for a project none of whose runs was live to take them.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Awaiting {
    kept: Vec<KeptEvent>,
}

// llmlint: ignore-block[invalid_states_unrepresentable] the event and its two messages are strings for the reason `OwedSurface`, which this becomes, gives: it is written only by this module from a validated journal record.
/// One event kept for one project, its messages meaning what an [`OwedSurface`]'s do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptEvent {
    project: RunGroup,
    event: String,
    message: String,
    neutral: String,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

const SURFACE_KIND: &str = "human-item";

/// The two messages an event's surface may say, if a person took it: an item's title,
/// its text and its reason are theirs and may be private, so the neutral one names only
/// the id, the action and the actor.
fn surface_messages(payload: &super::HumanItemEventPayload) -> Option<(String, String)> {
    let by = acted_by(payload)?;
    let action = action_word(payload.action)?;
    let said = said_by(payload).map_or_else(String::new, |text| format!(": {text}"));
    Some((
        format!(
            "{action}: {} \"{}\" by {by}{said}",
            payload.item_id, payload.item.title
        ),
        format!(
            "{action}: {} by {by}; its title and text are withheld by this run's publication \
             boundary, and `onepipeline human-items show` prints them",
            payload.item_id
        ),
    ))
}

/// Who took the event, or `None` when no person did and so no run is told.
fn acted_by(payload: &super::HumanItemEventPayload) -> Option<String> {
    use super::HumanItemEventAction as Action;
    let (actor, on_behalf_of) = match payload.action {
        // The engine retires an expired item where a person would have dismissed it, so
        // a run tied to it is told as it is of a dismissal.
        Action::Expired => return payload.resolution.as_ref().map(|r| r.actor.clone()),
        Action::Answered | Action::Completed | Action::Dismissed => payload
            .resolution
            .as_ref()
            .map(|r| (r.actor.as_str(), r.on_behalf_of.as_deref()))?,
        Action::Reopened | Action::Noted => payload
            .by
            .as_ref()
            .map(|by| (by.actor.as_str(), by.on_behalf_of.as_deref()))?,
        Action::Raised | Action::AutoResolved => return None,
    };
    if actor == "engine" {
        return None;
    }
    Some(on_behalf_of.map_or_else(
        || actor.to_owned(),
        |user| format!("{actor} on behalf of {user}"),
    ))
}

fn action_word(action: super::HumanItemEventAction) -> Option<String> {
    Some(serde_json::to_value(action).ok()?.as_str()?.to_owned())
}

/// What the event says: an answer's choice and text, or a resolution's text or reason.
fn said_by(payload: &super::HumanItemEventPayload) -> Option<String> {
    super::present::answer(&payload.item).or_else(|| {
        payload
            .resolution
            .as_ref()
            .and_then(|r| r.text.clone().or_else(|| r.reason.clone()))
    })
}

/// The two messages of one batch's surface on one run, which lists `answers`, every
/// answer of that batch whose item is tied to it.
fn batch_messages(id: &str, answers: &[&super::HumanItemEventPayload]) -> Option<(String, String)> {
    let first = answers.first()?;
    let by = acted_by(first)?;
    let action = action_word(first.action)?;
    let lines: Vec<String> = answers
        .iter()
        .map(|payload| {
            let said = said_by(payload).unwrap_or_default();
            format!("- {} \"{}\": {said}", payload.item_id, payload.item.title)
        })
        .collect();
    let ids: Vec<&str> = answers.iter().map(|p| p.item_id.as_str()).collect();
    Some((
        format!("{action}: batch {id} by {by}\n{}", lines.join("\n")),
        format!(
            "{action}: batch {id} by {by}: {}; their titles and text are withheld by this run's \
             publication boundary, and `onepipeline human-items show` prints them",
            ids.join(", ")
        ),
    ))
}

/// One listed run: the project it was launched from, when, and the one it is listed under.
struct ListedRun {
    paths: crate::ledger::RunPaths,
    launched_from: Option<RunGroup>,
    launched_at: String,
    project: Option<RunGroup>,
}

/// The runs root as `onepipeline runs` groups it, which is what says whose an item is.
struct Listing(Vec<ListedRun>);

impl Listing {
    fn read(root: &Path) -> Self {
        Self(
            crate::ledger::all_runs(root)
                .runs
                .into_iter()
                .map(|paths| {
                    // A record nobody can read is of no project, and is still the run an
                    // item names.
                    let launch =
                        crate::ledger::read_json::<crate::ledger::LaunchRecord>(&paths.launch())
                            .ok();
                    ListedRun {
                        project: launch
                            .as_ref()
                            .and_then(|launch| crate::labels::effective(&paths, launch).ok()?.1)
                            .and_then(|group| RunGroup::try_from(group).ok()),
                        launched_at: launch
                            .as_ref()
                            .map(|launch| launch.started_at.clone())
                            .unwrap_or_default(),
                        launched_from: launch
                            .and_then(|launch| RunGroup::try_from(launch.project).ok()),
                        paths,
                    }
                })
                .collect(),
        )
    }

    fn project_of_run(&self, run: &str) -> Option<&RunGroup> {
        self.0
            .iter()
            .find(|listed| listed.paths.run == run)?
            .project
            .as_ref()
    }

    /// The project of a project id: a copy's is the one the last run launched from it is
    /// listed under, and an id nothing was launched from is its own.
    fn project_of(&self, id: RunGroup) -> RunGroup {
        self.0
            .iter()
            .filter(|listed| listed.launched_from.as_ref() == Some(&id))
            .max_by_key(|listed| &listed.launched_at)
            .and_then(|listed| listed.project.clone())
            .unwrap_or(id)
    }

    /// The project an item belongs to. Its plan and run are a raiser's words, so a plan
    /// that is no qualified id names none.
    fn project_of_item(&self, item: &super::HumanItem) -> Option<RunGroup> {
        let plan = item.owner.plan.clone();
        match plan.and_then(|plan| RunGroup::try_from(plan).ok()) {
            Some(plan) => Some(self.project_of(plan)),
            None => self.project_of_run(item.owner.run.as_deref()?).cloned(),
        }
    }

    /// Every run `item` is tied to: those of its project, its owner, the run its work hold
    /// names, the runs of the plan its plan hold names, and for a host hold every run.
    /// Whether each has ended is asked when its surface is pushed.
    fn tied<'a>(&'a self, item: &'a super::HumanItem, project: Option<&RunGroup>) -> Vec<&'a str> {
        use super::HumanItemBlock as Block;
        self.0
            .iter()
            .filter(|listed| {
                (project.is_some() && listed.project.as_ref() == project)
                    || item.owner.run.as_deref() == Some(listed.paths.run.as_str())
                    || match &item.block {
                        Block::Host => true,
                        Block::Work { run, .. } => run == &listed.paths.run,
                        Block::Plan { plan } => listed
                            .launched_from
                            .as_ref()
                            .is_some_and(|from| from.as_str() == plan),
                        Block::Nothing => false,
                    }
            })
            .map(|listed| listed.paths.run.as_str())
            .collect()
    }

    fn runs_of<'a>(&'a self, project: &'a RunGroup) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .filter(move |listed| listed.project.as_ref() == Some(project))
            .map(|listed| listed.paths.run.as_str())
    }
}

/// What one event, or one batch, is owed to: a surface for each run tied to any of its
/// items, and an entry for each project of theirs with no live run to take it. Each names
/// only the answers that are its own.
fn owed_and_kept(root: &Path, group: &[Record<'_>]) -> (Vec<OwedSurface>, Vec<KeptEvent>) {
    use std::collections::BTreeMap;
    type Answers<'a> = Vec<&'a super::HumanItemEventPayload>;
    let acted: Answers<'_> = group
        .iter()
        .map(|record| &record.payload)
        .filter(|payload| acted_by(payload).is_some())
        .collect();
    if acted.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let batch = group[0].payload.batch.as_ref().map(|batch| &batch.id);
    let event = batch.map_or_else(|| super::live::event_id(group[0].seq), Clone::clone);
    let messages = |answers: &Answers<'_>| match batch {
        Some(id) => batch_messages(id, answers),
        None => surface_messages(answers.first()?),
    };
    let listing = Listing::read(root);
    let mut by_run: BTreeMap<&str, Answers<'_>> = BTreeMap::new();
    let mut by_project: Vec<(RunGroup, Answers<'_>)> = Vec::new();
    for payload in acted {
        let project = listing.project_of_item(&payload.item);
        for run in listing.tied(&payload.item, project.as_ref()) {
            by_run.entry(run).or_default().push(payload);
        }
        if let Some(project) = project {
            match by_project.iter_mut().find(|(held, _)| *held == project) {
                Some((_, answers)) => answers.push(payload),
                None => by_project.push((project, vec![payload])),
            }
        }
    }
    // A carry that starts over meets events a run took before it ended: one on a channel
    // of the project was taken, and is not kept a second time.
    by_project.retain(|(project, _)| {
        !listing
            .runs_of(project)
            .any(|run| is_live(root, run) || holds(root, run, &event))
    });
    let owed = by_run
        .into_iter()
        .filter_map(|(run, answers)| {
            let (message, neutral) = messages(&answers)?;
            Some(OwedSurface {
                run: run.to_owned(),
                event: event.clone(),
                message,
                neutral,
            })
        })
        .collect();
    let kept = by_project
        .into_iter()
        .filter_map(|(project, answers)| {
            let (message, neutral) = messages(&answers)?;
            Some(KeptEvent {
                project,
                event: event.clone(),
                message,
                neutral,
            })
        })
        .collect();
    (owed, kept)
}

/// Whether a run has ended, by the test that retires its holds: stopped, or converged on
/// anything but waiting. A run waiting on a person has not ended, and neither has one
/// whose failed branch leaves others still moving.
pub(crate) fn run_has_ended(
    state: &crate::projection::RunState,
    statuses: &std::collections::BTreeMap<String, crate::graph::NodeStatus>,
) -> bool {
    state.stop_recorded()
        || (!statuses.is_empty()
            && crate::graph::is_terminal(statuses)
            && crate::graph::state_of(statuses) != crate::graph::GraphState::Waiting)
}

/// Whether `run` can be handed a surface now. One that has written nothing yet, or cannot
/// be read, is not live: what it would have taken is kept, so it is not lost with it.
fn is_live(root: &Path, run: &str) -> bool {
    let paths = crate::ledger::RunPaths::under(root, run);
    paths.journal().is_file()
        && crate::views::RunView::open(&paths)
            .is_ok_and(|view| !run_has_ended(&view.state, &view.state.statuses()))
}

/// Whether `run`'s channel already holds the surface of `event`.
fn holds(root: &Path, run: &str, event: &str) -> bool {
    crate::channel::ChannelState::new(&crate::ledger::RunPaths::under(root, run))
        .every_surface()
        .iter()
        .any(|surface| surface.source == event)
}

/// Put one owed surface on its run's channel. Answers `Ok` when nothing more is owed:
/// pushed now, found already there, or its run gone or ended.
fn push_owed(root: &Path, owed: &OwedSurface) -> crate::error::Result<()> {
    let paths = crate::ledger::RunPaths::under(root, &owed.run);
    if !paths.journal().is_file() {
        return Ok(());
    }
    let view = crate::views::RunView::open(&paths)?;
    if run_has_ended(&view.state, &view.state.statuses()) || holds(root, &owed.run, &owed.event) {
        return Ok(());
    }
    let allowed =
        crate::boundary::guard(&view.state, &serde_json::json!({"message": owed.message}));
    let surface = crate::channel::Surface {
        domain: None,
        id: 0,
        kind: SURFACE_KIND.to_owned(),
        message: if allowed.is_ok() {
            owed.message.clone()
        } else {
            owed.neutral.clone()
        },
        source: owed.event.clone(),
        blocking: false,
        queued_at: crate::sys::now_millis(),
        workstream: None,
        abandoned: false,
        asker: None,
        correlation: None,
        declined_ruling: None,
    };
    let mut journal = crate::journal::Journal::open(&paths);
    crate::engine::raise(&paths, &mut journal, surface)
}

/// Push every surface still owed, keeping and saying each one its run refused. Answers
/// whether the list changed.
fn push_every_owed(root: &Path, delivered: &mut Delivered) -> bool {
    let before = delivered.owed.len();
    delivered.owed.retain(|owed| match push_owed(root, owed) {
        Ok(()) => false,
        Err(why) => {
            eprintln!(
                "onepipeline: the human-item event {} is recorded and not yet surfaced on run \
                 '{}' ({why}); the next human-items command or watch carries it",
                owed.event, owed.run
            );
            true
        }
    });
    delivered.owed.len() != before
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether the record ending at `delivered.through` is still the one delivery
/// carried last.
fn still_there(file: &mut std::fs::File, length: u64, delivered: &Delivered) -> bool {
    if delivered.through == 0 {
        return true;
    }
    if delivered.through > length {
        return false;
    }
    // The record that ends at the cursor: back from it to the newline before it.
    let start = delivered.through.saturating_sub(64 * 1024);
    let mut window = vec![0u8; usize::try_from(delivered.through - start).unwrap_or(0)];
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut window).is_err() {
        return false;
    }
    let Some((body, b"\n")) = window.split_last_chunk::<1>() else {
        return false;
    };
    let line = match body.iter().rposition(|b| *b == b'\n') {
        Some(at) => &body[at + 1..],
        None if start == 0 => body,
        None => return false,
    };
    digest(line) == delivered.last
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Watched {
    /// The greatest event sequence this session's watch has printed.
    seq: Option<u64>,
}

/// Carry every journal record past what delivery has reached onto its owner's
/// queue. Called with the journal's append lock held, after an append; a
/// failure is said on standard error and left for the next carrier.
pub(crate) fn deliver(root: &Path, _just: &Envelope) {
    if let Err(error) = catch_up(root) {
        eprintln!(
            "onepipeline: a human-item event is recorded and not yet delivered to its owner's \
             watch ({error}); the next human-items command or watch carries it"
        );
    }
}

/// Carry everything recorded and not yet delivered, taking the journal's lock as a
/// writer holds it; a failure is said and left for the next carrier.
pub(crate) fn carry(root: &Path) {
    let journal = root.join(super::JOURNAL_PATH);
    let held = crate::ledger::open_healed_for_append(&journal).map_err(|e| e.to_string());
    if let Err(error) = held.and_then(|_lock| catch_up(root).map_err(|e| e.to_string())) {
        eprintln!(
            "onepipeline: a human-item event is recorded and not yet delivered ({error}); the \
             next human-items command or watch carries it"
        );
    }
}

/// One record of the journal or of an owner's queue, read as the item event it
/// carries.
fn item_event(line: &[u8]) -> Result<super::HumanItemEventPayload, String> {
    super::live::parse_record(line).map(|(_, payload)| payload)
}

fn journal_error(journal: &Path, error: impl std::fmt::Display) -> TransportError {
    TransportError::Backend {
        transport: "human-items".to_owned(),
        detail: format!("{}: {error}", journal.display()),
    }
}

fn delivered_record(transport: &LocalTransport) -> Result<Delivered, TransportError> {
    Ok(
        match transport.document(&name(DELIVERY), &name(DELIVERED))? {
            None => Delivered::default(),
            // llmlint: ignore[changed_behavior_has_e2e] the bus replaces this document atomically, so a garbled one is a hand edit; carrying from the start is the path `delivery_survives_a_failed_carry_a_truncated_journal_and_a_failed_print` drives through a journal cut back under delivery, with the watch skipping what it printed.
            Some(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|why| {
                // Carried again from the start rather than guessed at: every watch drops
                // what it already printed by sequence, so nothing is printed twice.
                eprintln!(
                    "onepipeline: the human-item delivery record is not one ({why}); every \
                     event is carried again and each watch skips what it has printed"
                );
                Delivered::default()
            }),
        },
    )
}

fn write_delivered(
    transport: &LocalTransport,
    delivered: &Delivered,
) -> Result<(), TransportError> {
    transport.replace_document(
        &name(DELIVERY),
        &name(DELIVERED),
        &serde_json::to_vec(delivered).unwrap_or_default(),
    )
}

fn awaiting_record(transport: &LocalTransport) -> Result<Awaiting, TransportError> {
    match transport.document(&name(DELIVERY), &name(AWAITING))? {
        None => Ok(Awaiting::default()),
        // llmlint: ignore[changed_behavior_has_e2e] the bus replaces this document atomically, so a garbled one is a hand edit, and a journey for it would be one more launched world; refusing it loses nothing, since the failure reaches the handler `an_event_its_writer_could_not_carry_is_carried_by_the_next_driver` drives, with the event still uncarried.
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|why| TransportError::Backend {
                transport: "human-items".to_owned(),
                // Never started over from empty, as the delivery record is: nothing else
                // says what these events were kept for.
                detail: format!("{AWAITING} is not a record of kept events: {why}"),
            })
        }
    }
}

fn write_awaiting(transport: &LocalTransport, awaiting: &Awaiting) -> Result<(), TransportError> {
    transport.replace_document(
        &name(DELIVERY),
        &name(AWAITING),
        &serde_json::to_vec(awaiting).unwrap_or_default(),
    )
}

/// Keep `events` for their projects, each project and event once.
fn keep(transport: &LocalTransport, events: Vec<KeptEvent>) -> Result<(), TransportError> {
    if events.is_empty() {
        return Ok(());
    }
    let mut awaiting = awaiting_record(transport)?;
    for event in events {
        if !awaiting
            .kept
            .iter()
            .any(|held| held.project == event.project && held.event == event.event)
        {
            awaiting.kept.push(event);
        }
    }
    write_awaiting(transport, &awaiting)
}

/// Offer `run` what is kept for its project, as its driver does before it dispatches
/// anything. A failure is said, and what it did not take stays kept for the next offer.
pub(crate) fn offer_kept(root: &Path, run: &str) {
    let journal = root.join(super::JOURNAL_PATH);
    if !journal.is_file() {
        return;
    }
    // Under the lock an event is kept under, so an answer given as the run starts either
    // found it live or is found here.
    let held = crate::ledger::open_healed_for_append(&journal).map_err(|e| e.to_string());
    if let Err(error) = held.and_then(|_lock| take_kept(root, run).map_err(|e| e.to_string())) {
        // llmlint: ignore[changed_behavior_has_e2e] only a store refusing this process's read or write reaches it, between a driver's first two writes of its own, and arranging that is a launched world racing a permission change; what a refused write costs is driven where a channel refuses a kept answer.
        eprintln!(
            "onepipeline: run '{run}' could not be offered the human-item events kept for its \
             project ({error}); they stay kept for its next driver or the project's next run"
        );
    }
}

fn take_kept(root: &Path, run: &str) -> Result<(), TransportError> {
    let transport = LocalTransport::open(bus_dir(root))?;
    let awaiting = awaiting_record(&transport)?;
    if awaiting.kept.is_empty() || !is_live(root, run) {
        return Ok(());
    }
    let listing = Listing::read(root);
    let Some(own) = listing.project_of_run(run).cloned() else {
        return Ok(());
    };
    let (taken, kept): (Vec<_>, Vec<_>) = awaiting
        .kept
        .into_iter()
        .partition(|entry| listing.project_of(entry.project.clone()) == own);
    if taken.is_empty() {
        return Ok(());
    }
    let mut owed: Vec<OwedSurface> = Vec::new();
    for entry in taken {
        // A batch answered for a project and for its copy, before anything linked the two,
        // is two entries of one event: one surface, since a run takes an event once.
        if let Some(same) = owed.iter_mut().find(|owed| owed.event == entry.event) {
            same.message = format!("{}\n{}", same.message, entry.message);
            same.neutral = format!("{}\n{}", same.neutral, entry.neutral);
        } else {
            owed.push(OwedSurface {
                run: run.to_owned(),
                event: entry.event,
                message: entry.message,
                neutral: entry.neutral,
            });
        }
    }
    let mut delivered = delivered_record(&transport)?;
    delivered.owed.extend(owed);
    write_delivered(&transport, &delivered)?;
    write_awaiting(&transport, &Awaiting { kept })?;
    if push_every_owed(root, &mut delivered) {
        write_delivered(&transport, &delivered)?;
    }
    Ok(())
}

/// Carry everything recorded and not yet delivered. Answers how many records
/// were carried.
pub(crate) fn catch_up(root: &Path) -> Result<u64, TransportError> {
    let dir = bus_dir(root);
    let transport = LocalTransport::open(&dir)?;
    let mut delivered = delivered_record(&transport)?;
    let journal = root.join(super::JOURNAL_PATH);
    let mut file = match std::fs::File::open(&journal) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(journal_error(&journal, e)),
    };
    let length = file
        .metadata()
        .map_err(|e| journal_error(&journal, e))?
        .len();
    if !still_there(&mut file, length, &delivered) {
        // The journal was cut or replaced under delivery: carry it again from the
        // start; each watch drops what it already printed by sequence.
        delivered = Delivered::default();
    }
    file.seek(SeekFrom::Start(delivered.through))
        .map_err(|e| journal_error(&journal, e))?;
    let mut rest = Vec::new();
    file.read_to_end(&mut rest)
        .map_err(|e| journal_error(&journal, e))?;
    let start = delivered.through;
    let mut carried = 0;
    let mut offset = 0usize;
    let mut group: Vec<Record<'_>> = Vec::new();
    let mut broken = None;
    while let Some(end) = rest[offset..].iter().position(|b| *b == b'\n') {
        let line = &rest[offset..offset + end];
        // The journal's own records, held to the item event they must carry: one
        // that is not is refused here rather than carried or passed over, and
        // delivery stops at it until it is repaired.
        let (seq, payload) = match super::live::parse_record(line) {
            Ok(record) => record,
            Err(why) => {
                broken = Some(journal_error(
                    &journal,
                    format!(
                        "the record at byte {} is not an item event: {why}",
                        start + offset as u64
                    ),
                ));
                break;
            }
        };
        let batch = payload.batch.as_ref().map(|b| b.id.clone());
        if !group.is_empty()
            && (batch.is_none() || group[0].payload.batch.as_ref().map(|b| &b.id) != batch.as_ref())
        {
            carried += carry_group(root, &transport, &mut delivered, &group)?;
            group.clear();
        }
        group.push(Record { line, seq, payload });
        offset += end + 1;
    }
    if !group.is_empty() {
        carried += carry_group(root, &transport, &mut delivered, &group)?;
    }
    if let Some(broken) = broken {
        return Err(broken);
    }
    if push_every_owed(root, &mut delivered) {
        write_delivered(&transport, &delivered)?;
    }
    Ok(carried)
}

/// One journal record on its way to being carried.
struct Record<'a> {
    line: &'a [u8],
    seq: u64,
    payload: super::HumanItemEventPayload,
}

/// Carry one event, or every record of one batch, and move delivery's cursor past it.
fn carry_group(
    root: &Path,
    transport: &LocalTransport,
    delivered: &mut Delivered,
    group: &[Record<'_>],
) -> Result<u64, TransportError> {
    let mut owners: std::collections::BTreeMap<&str, Vec<&[u8]>> =
        std::collections::BTreeMap::new();
    for record in group {
        owners
            .entry(record.payload.owner.session.as_str())
            .or_default()
            .push(record.line);
    }
    for (session, lines) in owners {
        let queue = queue_of(session);
        if let [line] = lines[..] {
            transport.append(&queue, line)?;
        } else {
            transport.exclusive(&queue, &mut |held| {
                lines
                    .iter()
                    .try_for_each(|line| held.append(&queue, line).map(|_| ()))
            })?;
        }
    }
    // Only a writer that died during its one write leaves a batch short: its receipt was
    // never given, so what it did write is carried and the rest is the retried batch's.
    if let Some(batch) = group[0].payload.batch.as_ref() {
        let whole = group
            .iter()
            .all(|r| r.payload.batch.as_ref() == Some(batch))
            && batch.size == group.len() as u64;
        if !whole {
            eprintln!(
                "onepipeline: batch {} declares {} answers and the journal holds {}; those \
                 are carried as they are",
                batch.id,
                batch.size,
                group.len()
            );
        }
    }
    for record in group {
        delivered.through += record.line.len() as u64 + 1;
        delivered.last = digest(record.line);
    }
    let (owed, kept) = owed_and_kept(root, group);
    delivered.owed.extend(owed);
    // Kept before the cursor passes its records: a crash here carries them again, and each
    // is kept once.
    keep(transport, kept)?;
    write_delivered(transport, delivered)?;
    Ok(group.len() as u64)
}

/// Every event delivered to `session` that its watch has not printed, waiting
/// up to `within` for one when there is none. The cursor is committed only
/// once `print` has taken every event, so a watch that dies printing them
/// hands them to the next watch rather than losing them.
pub(crate) fn watch(
    root: &Path,
    session: &str,
    within: Duration,
    print: &mut dyn FnMut(&Envelope) -> std::io::Result<()>,
) -> Result<usize, String> {
    let journal = root.join(super::JOURNAL_PATH);
    if let Some(parent) = journal.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Carried under the journal's lock, as a writer carries it, so nothing the
    // journal holds is missing from the queue this watch reads.
    {
        let _lock = crate::ledger::open_healed_for_append(&journal).map_err(|e| e.to_string())?;
        catch_up(root).map_err(|e| e.to_string())?;
    }
    let transport = LocalTransport::open(bus_dir(root)).map_err(|e| e.to_string())?;
    let queue = queue_of(session);
    let consumer: ConsumerName = name(WATCH);
    let document: DocumentName = name(&format!("watched-{}.json", queue.as_str()));
    if !within.is_zero() && read_pending(&transport, &queue, &consumer, session)?.is_empty() {
        let since = transport.fingerprint(&queue).map_err(|e| e.to_string())?;
        transport
            .wait_for_change(&queue, &since, within)
            .map_err(|e| e.to_string())?;
        // Woken by a record, while its writer may hold the rest: the journal lock is
        // held for a batch's whole carry, so this waits for all of it.
        let _lock = crate::ledger::open_healed_for_append(&journal).map_err(|e| e.to_string())?;
        catch_up(root).map_err(|e| e.to_string())?;
    }
    // Read, printed and committed as one section over the session's queue, so two
    // watches of one session never print the same events: the second finds them
    // committed.
    let mut answered: Result<usize, String> = Ok(0);
    transport
        .exclusive(&queue, &mut |held| {
            answered = print_pending(held, &queue, &consumer, &document, session, print);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    answered
}

fn print_pending(
    transport: &dyn Transport,
    queue: &QueueName,
    consumer: &ConsumerName,
    document: &DocumentName,
    session: &str,
    print: &mut dyn FnMut(&Envelope) -> std::io::Result<()>,
) -> Result<usize, String> {
    let batch = read_pending(transport, queue, consumer, session)?;
    let watched_record = transport
        .document(queue, document)
        .map_err(|e| e.to_string())?;
    let mut watched: Watched = match watched_record {
        None => Watched::default(),
        // llmlint: ignore[changed_behavior_has_e2e] the bus replaces this document atomically, so a garbled one is a hand edit; refusing it before printing or committing anything keeps every pending event for the next watch, as a failed print does in `delivery_survives_a_failed_carry_a_truncated_journal_and_a_failed_print`.
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|why| {
            format!(
                "{session}'s watch record is not one ({why}); nothing was printed or \
                 committed, and the next watch reads the same events once it is repaired"
            )
        })?,
    };
    let mut printed = 0;
    let mut last = None;
    let record = |watched: &Watched| {
        transport
            .replace_document(
                queue,
                document,
                &serde_json::to_vec(watched).unwrap_or_default(),
            )
            .map_err(|e| e.to_string())
    };
    for (envelope, after) in &batch {
        if watched.seq.is_none_or(|seq| envelope.seq > seq) {
            if let Err(why) = print(envelope) {
                // What was printed before the failure is recorded as watched, so
                // the next watch prints only what this one did not.
                if printed > 0 {
                    record(&watched)?;
                }
                return Err(why.to_string());
            }
            watched.seq = Some(envelope.seq);
            printed += 1;
        }
        last = Some(*after);
    }
    if let Some(after) = last {
        record(&watched)?;
        transport
            .commit(queue, consumer, &after)
            .map_err(|e| e.to_string())?;
    }
    Ok(printed)
}

fn read_pending(
    transport: &dyn Transport,
    queue: &QueueName,
    consumer: &ConsumerName,
    session: &str,
) -> Result<Vec<(Envelope, onemessagebus::Position)>, String> {
    let from = transport
        .cursor(queue, consumer)
        .map_err(|e| e.to_string())?;
    let batch = transport
        .read(queue, from.as_ref(), usize::MAX)
        .map_err(|e| e.to_string())?;
    batch
        .records
        .into_iter()
        .map(|stored| {
            let event = item_event(&stored.bytes).map_err(|e| {
                format!("the owner's queue holds a record that is not an item event: {e}")
            })?;
            if event.owner.session != session {
                return Err(format!(
                    "the queue of {session} holds an event owned by {}",
                    event.owner.session
                ));
            }
            serde_json::from_slice::<Envelope>(&stored.bytes)
                .map(|envelope| (envelope, stored.after))
                .map_err(|e| e.to_string())
        })
        .collect()
}
