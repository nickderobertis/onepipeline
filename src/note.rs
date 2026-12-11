//! The manager-note delivery seam: one note that reaches whichever party of a
//! node's live dispatch is speaking, and reaches the other with its response —
//! or, where it reached no turn, is carried to the node's next dispatch.
//!
//! A manager correcting a node in flight used to have two levers and neither did
//! both halves of the job. `context` was delivered by interrupting the live agent
//! turn, so it reached the worker and never the judge, and it bound nothing; the
//! note reached both parties and could bind, but had no way to survive finding no
//! turn at all. They overlapped on the entire hard part and differed only in
//! fields, so they are **one op** now: [`Note`](crate::channel::Command::Note),
//! taking `id`, `addressee`, `text`, an optional `criterion`, `deliver`, and
//! `persist`. `context` is gone rather than aliased — the envelope refuses
//! unknown fields, so a caller still sending it is refused by that name.
//!
//! None of the note's routing is this crate's: the two-party conversation belongs
//! to `onejudge`, the member running it to `oneagentgraph`, and the shapes below
//! are that seam's own re-exported rather than restated. What this crate owns is
//! which node a note is for, getting it to that node's live member, carrying it to
//! that node's next dispatch where no turn took it, and putting what came back
//! into the run's record.
//!
//! * It is delivered to **whoever is live** — the worker's turn, the judge's turn,
//!   or, between turns, the next turn of that conversation to open — and the other
//!   party receives it with that party's response.
//! * The party that receives it is told **which role it is for** ([`Addressee`]),
//!   so a judge handed an update to the *worker's* task does not take the worker's
//!   job on.
//! * A note may carry a [`Criterion`], and a delivered one enters the acceptance
//!   criteria the judge of the conversation it reached evaluates against rather
//!   than appearing only as narration.
//! * **Reaching nobody is an error.** One rule, stated once and applied wherever
//!   it can be decided: a note that would reach nobody is refused, naming what
//!   left it nowhere to go — so the caller chooses relaunch, tweak, or follow-up
//!   rather than settling quietly into a record nobody reads.
//!
//! The field set, each field's default, the combinations of `deliver` and
//! `persist`, a note's deadline, and the six dispositions are declared **once**,
//! on [`Command::Note`]. Nothing here restates them.
//!
//! # What a note does *not* do
//!
//! It does not move the node's stored bar, and it gives no way to both reach the
//! live turn and bind a later dispatch — `persist` carries forward only what no
//! running turn took, so the two are mutually exclusive. A criterion it binds is
//! in force for the conversation it was delivered into, which is the conversation
//! whose verdict the manager is correcting;
//! [`Amend`](crate::channel::Command::Amend) is still the lever for a ruling that
//! has to survive a re-dispatch, and the two are deliberately not the same op.

use std::path::PathBuf;

use oneagentgraph::note::Accepted;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use oneagentgraph::note::{
    Addressee, Criterion, Delivery, Note, NoteRefused, NoteText, Party, Undelivered,
};

use crate::channel::{Author, Command, Deliver, Reply, REPLY_ENVELOPE_VERSION};
use crate::error::{Error, Result};
use crate::event::Envelope;
use crate::views::RunPaths;

/// What became of one note, as the run records it.
///
/// Four of the five are this crate's own spelling of
/// [`oneagentgraph::note::Accepted`], and they exist for one reason: the answer is
/// written into the run's journal, and that library's enum is deliberately not
/// serializable — what crosses a boundary is the transport's decision rather than
/// the conversation's. That mapping is exhaustive in both directions, so a
/// disposition added upstream fails this build instead of being dropped on the way
/// into the record.
///
/// [`Carried`](Self::Carried) is the fifth and is this crate's own: the
/// conversation cannot report it, because it is what happened when no turn of that
/// conversation took the note at all. It and the four above it are exhaustive and
/// mutually exclusive, which is exactly the biconditional
/// [`persist`](crate::channel::Command::Note::persist) is defined by — the shape
/// here and that field's semantics were chosen together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reached", rename_all = "kebab-case")]
pub enum Reached {
    // llmlint: ignore-block[changed_behavior_has_e2e] no journey here drives this
    // disposition because none can: the conversation answers it only for a note
    // offered with **no turn live**, and the gap between two turns has no seam
    // this suite can hold open — the one process it may stand in for is the
    // harness, and a harness runs *inside* a turn. `oneagentgraph` holds that gap
    // itself, behind its non-default `test-doubles` feature, and drives this
    // disposition there; what is left here is the mapping below, which is
    // exhaustive in both directions and fails this build if the sibling adds one.
    /// Nobody was taking a turn, so the next turn to open takes it.
    Queued,
    // llmlint: ignore-end[changed_behavior_has_e2e]
    /// The worker's turn took it — interrupted and replaced by one opening on
    /// it, or reached as it ended — before the judge was consulted, so the judge
    /// reads it with the worker's response.
    Worker {
        /// How that turn took it. Absent from a record written before the field
        /// existed, which reads back as one that does not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<NoteTurn>,
    },
    /// The judge's turn took it, so its decision was re-taken with the note in
    /// hand and the note rides that response to the worker.
    Supervisor {
        /// How that turn took it, as [`Worker::turn`](Self::Worker::turn).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<NoteTurn>,
    },
    /// The judge's re-taken decision was completion: the work was passed with the
    /// note in hand, and there was no next worker turn to deliver it into.
    JudgedWith {
        /// The judge's completion reason, decided with the note in hand.
        completion_reason: String,
    },
    /// No turn of the node's dispatch took it, so it was carried to that node's
    /// **next** dispatch, where it is consumed when that dispatch takes it.
    ///
    /// The disposition [`persist`](crate::channel::Command::Note::persist)
    /// answers, and materially different to whoever sent the note: the four
    /// above say a live conversation read it, and this one says the next one
    /// will. A caller that cannot tell them apart is back in the incident this
    /// op was written from, so it is named rather than left to inference.
    Carried {
        /// Why no running turn took it, where the run knows more than that none
        /// did: a note whose `delivery_timeout_seconds` passed untaken names that
        /// deadline here. Omitted otherwise, and absent from every record
        /// written before the field existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// Where a note was when a `withdraw-note` took it back: the `from` its
/// `note-withdrawn` record carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WithdrawnFrom {
    /// Live and untaken: waiting in its conversation's inbox, queued behind an
    /// earlier note to the same node, or in an envelope held unjudged behind one.
    Live,
    /// Carried to the node's next dispatch, and not yet composed into one.
    Carried,
}

/// How a live turn took a note: the `turn` a `worker` or `supervisor`
/// disposition carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum NoteTurn {
    /// The party's running turn was interrupted, and its replacement opened on
    /// the note.
    Interrupted,
    /// The party's running turn was left to end, and the note reached it then.
    TurnEnd,
}

impl NoteTurn {
    /// The word the run's record carries it under.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interrupted => "interrupted",
            Self::TurnEnd => "turn-end",
        }
    }
}

impl Reached {
    /// Whether a conversation actually read the note.
    ///
    /// The four dispositions a conversation answers with all mean a party of it
    /// took the note — [`Queued`](Self::Queued) included, because the turn that
    /// opens next is that same conversation's and the acceptance is already
    /// made. [`Carried`](Self::Carried) is the one that means nobody read it:
    /// the note is owed to a dispatch that has not started.
    ///
    /// The question an envelope's atomicity turns on, which is why it is named
    /// here rather than pattern-matched at the one place that asks it: a
    /// conversation has no undo, so a note this answers `true` for is the one
    /// effect of an envelope that a later refusal cannot take back.
    #[must_use]
    pub fn a_conversation_read_it(&self) -> bool {
        !matches!(self, Self::Carried { .. })
    }

    /// The disposition of a note no running turn took, for no reason the run
    /// knows beyond that.
    #[must_use]
    pub(crate) fn carried() -> Self {
        Self::Carried { reason: None }
    }

    /// How the turn that took it took it, where a live turn did and the record
    /// says.
    #[must_use]
    pub(crate) fn turn(&self) -> Option<NoteTurn> {
        match self {
            Self::Worker { turn } | Self::Supervisor { turn } => *turn,
            Self::Queued | Self::JudgedWith { .. } | Self::Carried { .. } => None,
        }
    }

    /// The word the run's own record carries this disposition under.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Worker { .. } => "worker",
            Self::Supervisor { .. } => "supervisor",
            Self::JudgedWith { .. } => "judged-with",
            Self::Carried { .. } => "carried",
        }
    }

    /// The parties the conversation had **already shown** the note to when it
    /// acknowledged it.
    ///
    /// Only what is confirmed at that instant, never what the conversation
    /// intends to do next. The judge's re-taken decision and its completion
    /// with the note in hand are both settled *after* the decision was taken,
    /// so the supervisor has been presented the note by the time either is
    /// answered. A worker turn reopened to carry it is acknowledged *before*
    /// that turn opens, so nothing is confirmed: the receipt would otherwise be
    /// written at submission and read afterwards as a receipt for arrival, and a
    /// dispatch cancelled between the two would leave a record asserting a
    /// presentation that never happened. What the conversation routes onward is
    /// [`routed_to`](Self::routed_to), and each presentation that then happens
    /// is recorded as its own `note-shown` when the stream shows it.
    #[must_use]
    pub fn shown_at_delivery(&self) -> &'static [Party] {
        match self {
            Self::Supervisor { .. } | Self::JudgedWith { .. } => &[Party::Supervisor],
            Self::Queued | Self::Worker { .. } | Self::Carried { .. } => &[],
        }
    }

    /// The parties the conversation said it **will** present the note to,
    /// which the acknowledgement does not confirm.
    ///
    /// A worker's reopened turn presents it to the worker and, with the worker's
    /// response, to the judge; a judge's re-taken decision rides to the worker
    /// with that decision; a queued note reaches whichever turn opens next and
    /// the other party after. A completion leaves no turn to route to, and a
    /// carried note is routed by the dispatch that composes it rather than by a
    /// conversation.
    #[must_use]
    pub fn routed_to(&self) -> &'static [Party] {
        match self {
            Self::Worker { .. } | Self::Queued => &[Party::Worker, Party::Supervisor],
            Self::Supervisor { .. } => &[Party::Worker],
            Self::JudgedWith { .. } | Self::Carried { .. } => &[],
        }
    }
}

impl From<&Accepted> for Reached {
    fn from(accepted: &Accepted) -> Self {
        let party = |party: &Party, turn: NoteTurn| match party {
            Party::Worker => Self::Worker { turn: Some(turn) },
            Party::Supervisor => Self::Supervisor { turn: Some(turn) },
        };
        match accepted {
            Accepted::Queued => Self::Queued,
            Accepted::Interrupted { party: whose } => party(whose, NoteTurn::Interrupted),
            Accepted::AtTurnEnd { party: whose } => party(whose, NoteTurn::TurnEnd),
            Accepted::JudgedWith { completion_reason } => Self::JudgedWith {
                completion_reason: completion_reason.clone(),
            },
        }
    }
}

/// What one [`deliver`] answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivered {
    /// The run recorded a disposition for it, and this is which — a party of the
    /// conversation that took it, or [`Reached::Carried { reason: None }`] for the note no turn
    /// took and the node's next dispatch will.
    To(Reached),
    /// Accepted and durable, and within
    /// [`REPLY_TIMEOUT_ENV`](crate::channel::REPLY_TIMEOUT_ENV) either the run's
    /// reconciler had not answered it, or it answered it `queued` in its
    /// receiver's inbox and that receiver's turn had not taken it. It is still
    /// queued: this is **not** an instruction to send it again.
    Queued,
}

/// Deliver one note to a node of `run` at the op's own defaults, and answer what
/// became of it.
///
/// The seam on this crate's own surface, so a caller composing this engine reaches
/// it without composing a reply envelope by hand — and so the two spellings cannot
/// mean different things, since this one *is* the envelope's `note` op, submitted
/// through the same channel and judged by the same reconciler.
///
/// The defaults are the op's: [`Deliver::Live`] with `persist` on, which attempts
/// the running turn and carries the note to the node's next dispatch where there
/// was none. [`deliver_with`] is the same call for a caller that wants one of the
/// other three combinations.
///
/// # Errors
///
/// [`Error::Refused`] when the note reached **nobody**, naming what left it
/// nowhere to go; or when the ask itself was not one this run can act on — no such
/// node, a run this process cannot read.
pub fn deliver(run: &RunPaths, node: &str, note: &Note) -> Result<Delivered> {
    deliver_with(run, node, note, Deliver::Live, true)
}

/// The same delivery, naming both axes explicitly.
///
/// `deliver` decides whether the running turn is attempted, and how, and `persist`
/// whether the note is composed into the node's next dispatch; what each of their
/// combinations means is declared once, on [`Command::Note`].
///
/// # Errors
///
/// [`deliver`]'s, plus the combination that reaches nobody by construction —
/// [`Deliver::Next`] with `persist` off is refused before the run is reached.
// llmlint: ignore[invalid_states_unrepresentable] the two axes stay two bare wire
// values here on purpose: this call *is* the envelope's `note` op on this crate's
// own surface, so a Rust caller and a JSON caller must be able to say the same
// combinations and get the same answer to each. Narrowing the pair to
// [`Reach`] at this boundary would make the combination that reaches nobody
// inexpressible in Rust and expressible in JSON, which is the two spellings
// meaning different things — the one thing publishing this call exists to
// prevent. The narrowing happens one step in, where [`Reach::of`] refuses that
// combination for both spellings alike.
pub fn deliver_with(
    run: &RunPaths,
    node: &str,
    note: &Note,
    deliver: Deliver,
    persist: bool,
) -> Result<Delivered> {
    let envelope = Reply {
        version: Some(REPLY_ENVELOPE_VERSION),
        author: Author::planner(),
        commands: vec![Command::Note {
            id: node.to_string(),
            addressee: note.addressee,
            text: note.text.clone(),
            criterion: note.criterion.clone(),
            deliver,
            persist,
            delivery_timeout_seconds: None,
        }],
        ..Reply::default()
    };
    crate::driver::deliver_note_envelope(run, &envelope)
}

/// What the run's record says before the conversation's own reason, where a note
/// offered to a receiver's turn was answered **undelivered** rather than taken:
/// a carried note's `reason` starts with it, and a refused one's reason carries
/// it before what left the note nowhere to go.
pub(crate) const UNDELIVERED: &str = "undelivered: ";

/// The conversation's reason a note offered to it was answered undelivered,
/// read back out of what the run recorded for it — a carried note's `reason`, or
/// its refusal — or `None` where that record says nothing of an undelivered
/// answer.
pub(crate) fn undelivered_reason(recorded: &str) -> Option<String> {
    let (_, reason) = recorded.split_once(UNDELIVERED)?;
    // A refusal goes on to name what left the note nowhere to go.
    let reason = reason.rfind("; and ").map_or(reason, |at| &reason[..at]);
    Some(reason.trim().to_string())
}

/// Where one note may land: its two axes as a pair, minus the combination that
/// lands nowhere.
///
/// `deliver` and `persist` are two independent fields on the wire and stay two —
/// [`Command::Note`] is where what each of them decides is declared, and neither
/// decides the other's question. Past the envelope they are only ever read
/// together, and one of their combinations reaches nobody by construction: this
/// is that pair with that one removed — and `live` and `turn-end` read as one
/// here, since they differ only in how the running turn is reached, which the
/// composed note carries — so nothing downstream of the boundary that refuses it
/// can be handed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// `deliver: live` or `turn-end` with `persist: false`: the running turn and
    /// nothing else, so a note no turn took is refused.
    LiveOnly(Live),
    /// `deliver: live` or `turn-end` with `persist: true`: the running turn, and
    /// the node's next dispatch where there was no running turn. The op's
    /// default, with `live`.
    LiveThenNext(Live),
    /// `deliver: next` with `persist: true`: no live attempt, so the note never
    /// reaches a running turn and is always composed forward — and has no
    /// delivery mode or deadline to carry, since it waits on no turn.
    NextOnly,
}

/// How a live attempt reaches the running turn: the delivery mode the composed
/// note is offered with, and how long it may wait for a turn to take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Live {
    /// Interrupt the running turn, or wait for it to end.
    pub(crate) delivery: Delivery,
    /// How long the note may wait for a turn to take it, measured from the
    /// offer; `None` for as long as the dispatch runs.
    pub(crate) deadline: Option<std::time::Duration>,
}

impl Reach {
    // llmlint: ignore[invalid_states_unrepresentable] this constructor is what
    // makes the invalid state unrepresentable: it takes the envelope's bare
    // fields exactly as the wire carries them and returns the three-variant enum
    // the rule asks for, refusing the fourth and every deadline no live attempt
    // carries. A parser of external input has to accept the shape that input can
    // have, or there is nothing left to refuse.
    /// The note's `deliver`, `persist` and `delivery_timeout_seconds` as the
    /// envelope carries them, or the refusal they earn between them.
    ///
    /// This is the envelope-time half of the reach-nobody rule, and it is composed
    /// here — beside [`reaches_nobody`] and the delivery-time half — so the two
    /// halves cannot come to word one rule differently.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] for `deliver: next` with `persist: false`, which
    /// attempts no live delivery and composes the note into no dispatch, and for
    /// a deadline [`deadline_of`] refuses.
    pub(crate) fn of(
        node: &str,
        deliver: Deliver,
        persist: bool,
        delivery_timeout_seconds: Option<u64>,
    ) -> Result<Self> {
        let deadline = deadline_of(node, deliver, delivery_timeout_seconds)?;
        let live = |delivery| Live { delivery, deadline };
        match (deliver, persist) {
            (Deliver::Live, false) => Ok(Self::LiveOnly(live(Delivery::Interrupt))),
            (Deliver::Live, true) => Ok(Self::LiveThenNext(live(Delivery::Interrupt))),
            (Deliver::TurnEnd, false) => Ok(Self::LiveOnly(live(Delivery::TurnEnd))),
            (Deliver::TurnEnd, true) => Ok(Self::LiveThenNext(live(Delivery::TurnEnd))),
            (Deliver::Next, true) => Ok(Self::NextOnly),
            (Deliver::Next, false) => Err(reaches_nobody(
                node,
                "`deliver: next` attempts no live delivery and `persist: false` composes it \
                 into no dispatch, so this note reaches nobody whatever the run does",
            )),
        }
    }

    /// How the running turn is attempted, where it is.
    pub(crate) fn live(self) -> Option<Live> {
        match self {
            Self::LiveOnly(live) | Self::LiveThenNext(live) => Some(live),
            Self::NextOnly => None,
        }
    }

    /// Whether the node's running turn is attempted at all.
    pub(crate) fn attempts_a_live_turn(self) -> bool {
        self.live().is_some()
    }

    /// Whether a note no running turn took is composed into the node's next
    /// dispatch.
    pub(crate) fn composes_forward(self) -> bool {
        !matches!(self, Self::LiveOnly(_))
    }
}

/// How long a note may wait for a turn to take it, as its envelope's
/// `delivery_timeout_seconds` states it, or the refusal that field earns.
///
/// Decided at the envelope, by [`Reach::of`]: a deadline of `0` is one no note
/// can meet, and one beside `deliver: next` bounds a wait that note never makes,
/// so neither reaches a run at all. Every other value is accepted, however large
/// — see [`deadline_instant`] for one past what the clock can name.
///
/// # Errors
///
/// [`Error::Refused`] for either, naming the field and what about it.
fn deadline_of(
    node: &str,
    deliver: Deliver,
    seconds: Option<u64>,
) -> Result<Option<std::time::Duration>> {
    match (seconds, deliver) {
        (None, _) => Ok(None),
        (Some(0), _) => Err(Error::Refused(format!(
            "note: node '{node}': `delivery_timeout_seconds` is 0, which no turn can meet; \
             omit it to wait for as long as the dispatch runs, or give at least one second"
        ))),
        (Some(_), Deliver::Next) => Err(Error::Refused(format!(
            "note: node '{node}': `delivery_timeout_seconds` bounds how long a note waits for a \
             running turn, and `deliver: next` waits on none; omit it, or deliver `live` or \
             `turn-end`"
        ))),
        (Some(seconds), Deliver::Live | Deliver::TurnEnd) => {
            Ok(Some(std::time::Duration::from_secs(seconds)))
        }
    }
}

/// The latest instant this run can name, in epoch milliseconds:
/// `9999-12-31T23:59:59.999Z`, past which RFC 3339 — what `status` and the
/// live-delivery reading write a deadline as — has no year to write.
pub(crate) const LATEST_NAMEABLE_MILLIS: u64 = 253_402_300_799_999;

/// How long a note offered at `offered_at`, in epoch milliseconds, waits under a
/// `delivery_timeout_seconds` of `deadline`: that long, or — for one that would
/// run past the latest instant this run can name — until that instant.
///
/// Every positive value is accepted, so this is what keeps the wait the run
/// performs and the deadline it reports one instant: bounded either way, never
/// an unbounded wait, and never a deadline the run's own reading cannot read
/// back.
pub(crate) fn bounded_deadline(
    deadline: std::time::Duration,
    offered_at: u64,
) -> std::time::Duration {
    deadline.min(std::time::Duration::from_millis(
        LATEST_NAMEABLE_MILLIS.saturating_sub(offered_at),
    ))
}

/// The instant a deadline of `deadline` from `from` falls at, or — where this
/// host's monotonic clock cannot name one that far ahead — the furthest instant it
/// can name.
///
/// Every positive `delivery_timeout_seconds` is a deadline the envelope accepts,
/// and the largest are further ahead than a clock represents. Such a wait stays
/// bounded, at the latest instant there is, rather than becoming one with no
/// deadline at all or panicking on the overflow.
pub(crate) fn deadline_instant(
    from: std::time::Instant,
    deadline: std::time::Duration,
) -> std::time::Instant {
    if let Some(at) = from.checked_add(deadline) {
        return at;
    }
    let (mut reachable, mut beyond) = (std::time::Duration::ZERO, deadline);
    while beyond - reachable > std::time::Duration::from_secs(1) {
        let middle = reachable + (beyond - reachable) / 2;
        if from.checked_add(middle).is_some() {
            reachable = middle;
        } else {
            beyond = middle;
        }
    }
    from.checked_add(reachable).unwrap_or(from)
}

/// The reason a note whose deadline passed untaken is recorded with, carried or
/// refused alike.
pub(crate) fn expired(deadline: std::time::Duration) -> String {
    format!(
        "no turn took it within its `delivery_timeout_seconds: {}`, so it was withdrawn untaken",
        deadline.as_secs()
    )
}

/// The planner context a node holds once a note no turn took is carried onto
/// it: every note carried there before it, then it.
///
/// Carried notes accumulate rather than replace one another, so each one the
/// node is owed reaches its next dispatch's `## Planner context`. Each is one
/// entry, set off from the one before it by a blank line — see [`entry_of`] for
/// how a note's own blank lines are kept from reading as that separator.
pub(crate) fn with_carried(context: Option<&str>, text: &str) -> String {
    let entry = entry_of(text);
    match context.filter(|context| !context.trim().is_empty()) {
        Some(context) => format!("{context}{CARRIED_SEPARATOR}{entry}"),
        None => entry,
    }
}

/// The planner context left once the carried note reading `text` is withdrawn
/// from it: that note's entry taken out, and every other entry left where it was,
/// in order.
///
/// The context is split into its entries on the separator, which no carried
/// entry holds ([`entry_of`]), so a note is matched whole — never one of its
/// paragraphs, and never a run of other notes that happen to read as it. Where
/// the same text was carried more than once, `alike_after` says which: how many
/// entries reading the same come after the withdrawn one, so counting back from
/// the latest finds exactly it. `None` where nothing is left; a context holding
/// no such entry is returned unchanged.
pub(crate) fn without_carried(context: &str, text: &str, alike_after: u32) -> Option<String> {
    let entry = entry_of(text);
    let mut entries: Vec<&str> = context.split(CARRIED_SEPARATOR).collect();
    let alike: Vec<usize> = entries
        .iter()
        .enumerate()
        // An entry is carried under its attribution line, which says whose ruling
        // it is and is no part of what the withdrawal names.
        .filter(|(_, candidate)| crate::ruling::split_attribution(candidate).1 == entry)
        .map(|(at, _)| at)
        .collect();
    let Some(at) = alike
        .iter()
        .rev()
        .nth(usize::try_from(alike_after).unwrap_or(usize::MAX))
    else {
        return Some(context.to_string());
    };
    entries.remove(*at);
    let left = entries.join(CARRIED_SEPARATOR);
    (!left.trim().is_empty()).then_some(left)
}

/// A planner context with each carried entry's attribution taken off, leaving
/// the notes as they were written, in order.
pub(crate) fn without_attributions(context: &str) -> String {
    context
        .split(CARRIED_SEPARATOR)
        .map(|entry| crate::ruling::split_attribution(entry).1)
        .collect::<Vec<_>>()
        .join(CARRIED_SEPARATOR)
}

/// Whether two carried notes are written as the same entry of a planner
/// context, which is what [`without_carried`] matches and what a withdrawal's
/// `alike_after` counts: notes whose texts differ only where [`entry_of`] writes
/// a blank line read alike there.
pub(crate) fn reads_alike(one: &str, other: &str) -> bool {
    entry_of(one) == entry_of(other)
}

/// A carried note as its node's planner context holds it: its text, with every
/// blank line inside it written as a line holding one space.
///
/// The blank line is what sets one carried note off from the next, so a note's
/// own would otherwise read as two notes, and a note reading as two others joined
/// would read as them. A line holding a space renders as the same paragraph break
/// in the task a worker reads, and never as the separator.
fn entry_of(text: &str) -> String {
    let mut entry = text.trim().to_string();
    while entry.contains(CARRIED_SEPARATOR) {
        entry = entry.replace(CARRIED_SEPARATOR, "\n \n");
    }
    entry
}

/// Why a note was withdrawn, as a `withdraw-note` said it: never blank, in the
/// record that commits the withdrawal or anywhere it is read back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct WithdrawalReason(String);

impl WithdrawalReason {
    /// The reason's text.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WithdrawalReason {
    type Error = String;

    fn try_from(text: String) -> std::result::Result<Self, Self::Error> {
        if text.trim().is_empty() {
            return Err("a withdrawal's `reason` is blank".to_string());
        }
        Ok(Self(text))
    }
}

impl From<WithdrawalReason> for String {
    fn from(reason: WithdrawalReason) -> Self {
        reason.0
    }
}

/// What [`with_carried`] puts between two carried notes.
const CARRIED_SEPARATOR: &str = "\n\n";

/// The one refusal a note about delivery gets: it would reach nobody, and this
/// names what left it nowhere to go.
///
/// **One rule rather than a table of special cases**, and one sentence for every
/// transport — the envelope's op and [`deliver`] — because they are one delivery.
/// It is composed here so that the two places it can be decided cannot come to
/// word it differently: the envelope, where `deliver` and `persist` decide it
/// between them, and the delivery, where only the run can.
pub(crate) fn reaches_nobody(node: &str, why: &str) -> Error {
    Error::Refused(format!("note: node '{node}': {why}"))
}

/// The note one `note` op carries, built through the seam's own constructors.
///
/// The op spells its fields rather than nesting the sibling's struct, because the
/// wire shape a planner types is this crate's to declare — but the *value* it
/// becomes is built here, through constructors that re-check text and criterion, so
/// no path assembles a note the conversation would have refused.
pub(crate) fn of(
    addressee: Addressee,
    text: &str,
    criterion: Option<&Criterion>,
    delivery: Delivery,
) -> std::result::Result<Note, NoteRefused> {
    let note = Note::new(addressee, text)?.with_delivery(delivery);
    match criterion {
        None => Ok(note),
        Some(criterion) => note.binding(criterion.as_str()),
    }
}

/// One note as the run's record carries it: what was delivered, whether a party
/// read it or it was carried, as a later record — a dispatch composed with it, a
/// dispatch composed without it, a presentation of it — names it.
///
/// The **note's own** fields of a
/// [`NoteDelivered`](crate::edits::Operation::NoteDelivered) — whose task it
/// updated, what it said, what it bound, and what became of it — carried whole
/// rather than referenced, because a note has no id of its own: the record that
/// says a dispatch was given a note has to be able to say *which*. What that
/// operation says about presentations (`shown_to`, `routed_to`) is deliberately
/// not here: a presentation belongs to the conversation that made it, and each
/// one a later dispatch makes is its own `note-shown`. Built from the operation
/// by [`of_delivery`](Self::of_delivery) and nowhere else, and this module's
/// tests hold the two shapes field for field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecordedNote {
    /// Whose task it said it was updating.
    pub addressee: Addressee,
    /// What the note says.
    pub text: NoteText,
    /// The criterion it bound, when it bound one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion: Option<Criterion>,
    /// What became of it when it was delivered: which party took it, or that
    /// none did and it was carried.
    #[serde(flatten)]
    pub reached: Reached,
    /// Whose words it is. Absent from a record written before the field
    /// existed, which reads as the manager's.
    #[serde(
        default,
        skip_serializing_if = "crate::provenance::Provenance::is_manager"
    )]
    pub provenance: crate::provenance::Provenance,
    /// The ruling reference a dispatch declines it by, where the delivery named
    /// the envelope it came in. Omitted otherwise, and absent from every record
    /// written before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling: Option<crate::ruling::Reference>,
}

impl RecordedNote {
    /// Where it came from, as its attribution names it.
    pub(crate) fn origin(&self) -> crate::ruling::Origin {
        crate::ruling::Origin {
            provenance: self.provenance,
            reference: self.ruling,
        }
    }
}

impl RecordedNote {
    /// The note a committed delivery carried, or `None` for any other operation.
    pub(crate) fn of_delivery(operation: &crate::edits::Operation) -> Option<Self> {
        let crate::edits::Operation::NoteDelivered {
            addressee,
            text,
            criterion,
            reached,
            envelope,
            index,
            provenance,
            ..
        } = operation
        else {
            return None;
        };
        Some(Self {
            addressee: *addressee,
            text: text.clone(),
            criterion: criterion.clone(),
            reached: reached.clone(),
            provenance: *provenance,
            ruling: crate::ruling::Origin::of_record(*provenance, *envelope, *index).reference,
        })
    }
}

/// The payload key under which a `node-dispatched` names the notes the dispatch
/// it announces was **composed with**: each was read by an earlier dispatch of
/// the node, or carried to this one, and this dispatch's task carries it.
pub(crate) const CARRIED_KEY: &str = "notes_carried";

/// The payload key under which a `node-dispatched` names the notes an earlier
/// dispatch of the node read that this dispatch was **not** composed with.
///
/// The other half of [`CARRIED_KEY`], and the one a manager reads: a note that
/// reached a conversation is consumed by it, and a dispatch composed without it
/// has spent it. The receipt for the delivery named the party that read it, which
/// looks like success; this is the record that says the ruling did not survive
/// the dispatch it was issued during, so the manager knows to re-issue it rather
/// than believe the receipt.
pub(crate) const SPENT_KEY: &str = "notes_spent";

/// The value a `node-dispatched` carries a list of notes as.
pub(crate) fn payload_of(notes: &[RecordedNote]) -> Value {
    serde_json::to_value(notes).unwrap_or_else(|_| Value::Array(Vec::new()))
}

/// Where one standing note sits relative to the node's current dispatch, which
/// decides whether that dispatch's conversation has read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Composed into the current dispatch's task, so read by both of its parties
    /// whatever the disposition it was first delivered under.
    ComposedIntoIt,
    /// Delivered since the current dispatch was composed; whether a party read
    /// it is its own disposition's to say.
    DeliveredSince,
}

/// One standing note and where it sits — exactly one place, so a note cannot be
/// both composed into the dispatch and delivered after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    pub note: RecordedNote,
    pub placement: Placement,
    /// The envelope and command position it was sent at, where the record names
    /// them: what a `withdraw-note` names it by.
    pub sent: Option<(u64, u32)>,
}

impl Held {
    /// Whether a conversation of the node's current dispatch has read this note.
    fn read(&self) -> bool {
        match self.placement {
            Placement::ComposedIntoIt => true,
            Placement::DeliveredSince => self.note.reached.a_conversation_read_it(),
        }
    }
}

/// The notes a node's **current** dispatch holds, as the run's record has them:
/// what that dispatch was composed with, and every note the run delivered to
/// the node since — each in exactly one of those two places.
///
/// Folded off the journal rather than kept in memory, because the two readers of
/// it are on different threads and neither owns the answer: the dispatch thread
/// composing the node's next attempt, and the reconcile loop about to announce a
/// dispatch that was composed without them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Every note, in the order the run recorded them.
    pub held: Vec<Held>,
}

impl Standing {
    /// Every note, as the node's next dispatch is composed with all of them.
    pub(crate) fn notes(&self) -> Vec<RecordedNote> {
        self.held.iter().map(|held| held.note.clone()).collect()
    }

    /// The notes delivered since the current dispatch was composed that **no**
    /// turn took, and which are therefore owed to the node's next dispatch.
    pub(crate) fn carried(&self) -> Vec<RecordedNote> {
        self.held
            .iter()
            .filter(|held| !held.read())
            .map(|held| held.note.clone())
            .collect()
    }

    /// The notes a conversation of the node's current dispatch has read.
    pub(crate) fn read(&self) -> Vec<RecordedNote> {
        self.held
            .iter()
            .filter(|held| held.read())
            .map(|held| held.note.clone())
            .collect()
    }
}

/// Fold what stands for `node` out of the run's journal.
///
/// A `node-dispatched` resets the fold to what that dispatch was composed with —
/// [`CARRIED_KEY`], or nothing for a dispatch composed with none — and a
/// committed `note` adds its note. Both are this crate's own records, and both
/// are **refused** rather than read past where they cannot be read: a
/// `notes_carried` that is not a list of notes, or an operation list this build
/// cannot parse, would otherwise decide by its absence which rulings a dispatch
/// is composed with, which is the silent loss this fold exists to end. The
/// refusal names the record, so a reader is sent at the line rather than at the
/// run.
///
/// # Errors
///
/// [`Error::Invalid`] naming the record that could not be read as what its kind
/// says it is.
pub(crate) fn standing(journal: &[Envelope], node: &str) -> Result<Standing> {
    let mut standing = Standing::default();
    for envelope in journal {
        // A dispatch is stamped with its node; a committed edit is not — it may
        // touch several — so the note inside it is matched on its own `node`.
        if envelope.kind.0 == crate::event::PipelineKind::NodeDispatched.as_str() {
            if envelope.labels.node.as_deref() != Some(node) {
                continue;
            }
            let composed: Vec<RecordedNote> = match envelope.payload.get(CARRIED_KEY) {
                None => Vec::new(),
                Some(carried) => serde_json::from_value(carried.clone())
                    .map_err(|error| unreadable_record(envelope, CARRIED_KEY, &error))?,
            };
            standing.held = composed
                .into_iter()
                .map(|note| Held {
                    note,
                    placement: Placement::ComposedIntoIt,
                    sent: None,
                })
                .collect();
            continue;
        }
        let is_a_commit = [
            crate::event::PipelineKind::EditCommitted,
            crate::event::PipelineKind::CommandAccepted,
        ]
        .iter()
        .any(|kind| envelope.kind.0 == kind.as_str());
        if !is_a_commit || envelope.source != crate::event::Source::Pipeline {
            continue;
        }
        // Every commit this crate writes carries its operations; one without
        // them is as unreadable as one whose operations cannot be parsed.
        let operations: Vec<crate::edits::Operation> = serde_json::from_value(
            envelope
                .payload
                .get("operations")
                .cloned()
                .unwrap_or(Value::Null),
        )
        .map_err(|error| unreadable_record(envelope, "operations", &error))?;
        for operation in operations {
            match &operation {
                crate::edits::Operation::NoteDelivered {
                    node: whose,
                    envelope,
                    index,
                    ..
                } if whose == node => {
                    if let Some(note) = RecordedNote::of_delivery(&operation) {
                        standing.held.push(Held {
                            note,
                            placement: Placement::DeliveredSince,
                            sent: envelope.zip(*index),
                        });
                    }
                }
                // A carried note taken back before a dispatch was composed with
                // it is owed to none.
                crate::edits::Operation::NoteWithdrawn {
                    node: whose,
                    envelope,
                    index,
                    ..
                } if whose == node => standing.held.retain(|held| {
                    held.placement != Placement::DeliveredSince
                        || held.sent != Some((*envelope, *index))
                }),
                _ => {}
            }
        }
    }
    Ok(standing)
}

/// The refusal for a record of this crate's own that cannot be read as what its
/// kind says it carries.
fn unreadable_record(envelope: &Envelope, field: &str, error: &serde_json::Error) -> Error {
    Error::Invalid(format!(
        "the run's record of the notes delivered to its nodes cannot be read: `{}` record \
         {}/{} carries a `{field}` this build cannot read ({error}), so which notes a \
         dispatch is composed with cannot be decided from it",
        envelope.kind.0, envelope.stream, envelope.seq
    ))
}

/// The same, read off the run's own journal: over the records the projection keeps
/// whole for exactly this fold — every commit carrying a note, and each dispatch of
/// a node one was ever written for ([`RunState::recalled`]) — off the run's
/// checkpoint and what was appended past it, rather than its whole history.
///
/// [`RunState::recalled`]: crate::projection::RunState::recalled
///
/// # Errors
///
/// [`standing`]'s.
pub(crate) fn standing_for(paths: &RunPaths, node: &str) -> Result<Standing> {
    // llmlint: ignore-block[boundary_inputs_validated] the records are the ones the
    // projection that decides the run's whole state folded, through the crate's one
    // reader of its own journal, and a line it drops — blank, truncated, unparseable —
    // is a line that state was decided without too; a stricter reader here would
    // decide a node's notes from a record the engine itself never saw. What this fold
    // validates is the layer above that: a record of this crate's own kind, parsed
    // whole, whose payload cannot be read as what its kind says, which `standing`
    // refuses by name.
    // llmlint: ignore-block[changed_behavior_has_e2e] this is the reader the engine's
    // continuation calls (`lifecycle::execute`), and `tests/note/main.rs`'s
    // `a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node` drives
    // it through that path over a real run's journal; the refusal is held by
    // `note::tests` over the fold, for the reason the caller's arm records.
    standing(&crate::checkpoint::current(paths).recalled, node)
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // llmlint: ignore-end[boundary_inputs_validated]
}

/// The directory under a run that holds one carry store per node a note was
/// carried to.
pub(crate) const CARRY_DIR: &str = "notes";

/// Where the notes carried to `node` wait for its next dispatch: an
/// `onemessagebus` carry store of its own.
///
/// A node id is plan input and may hold anything, so every byte outside
/// `[A-Za-z0-9_-]` is written as `%XX`: the name stays one segment under
/// [`CARRY_DIR`], and two ids never share a store.
pub(crate) fn carry_store(paths: &RunPaths, node: &str) -> PathBuf {
    let name: String = node
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => char::from(byte).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect();
    paths
        .dir
        .join(CARRY_DIR)
        .join(format!("{name}.carried.jsonl"))
}

/// Carry a note no turn took to `node`'s next dispatch, through the bus's carry
/// backend.
///
/// Called after the commit naming it `carried` is journalled, so the store never
/// holds a note the run's record does not owe.
///
/// # Errors
///
/// [`Error::Ledger`] when the store's directory cannot be made, and
/// [`Error::Invalid`] naming the store when the note cannot be built or the bus
/// cannot carry it there.
pub(crate) fn carry(
    paths: &RunPaths,
    node: &str,
    addressee: Addressee,
    text: &NoteText,
    criterion: Option<&Criterion>,
) -> Result<()> {
    let store = carry_store(paths, node);
    let dir = paths.dir.join(CARRY_DIR);
    std::fs::create_dir_all(&dir).map_err(|source| Error::Ledger { path: dir, source })?;
    of(addressee, text.as_str(), criterion, Delivery::default())
        .map_err(|why| why.to_string())
        .and_then(|note| {
            onemessagebus::Carry::sender::<Note, Accepted>(&store)
                .send(note)
                .map(drop)
                .map_err(|why| why.to_string())
        })
        .map_err(|why| {
            Error::Invalid(format!(
                "the note for node '{node}' could not be carried to its next dispatch in {}: {why}",
                store.display()
            ))
        })
}

/// `standing`, with the notes carried to `node` taken out of its carry store as
/// the dispatch that will carry them is composed.
///
/// The store is drained here, through [`Inbox::adopt_carried`], so each carried
/// note is handed over once. What the dispatch is composed with is still the
/// fold's, in the fold's order, because the journal is the record a crash leaves
/// whole: a note the fold owes that the store no longer holds — carried by a build
/// that kept no store, or drained by a dispatch that ended before it was
/// announced — is still composed, and a stored note the fold does not owe was
/// already composed into a dispatch and is not composed twice.
///
/// [`Inbox::adopt_carried`]: onemessagebus::Inbox::adopt_carried
///
/// # Errors
///
/// [`Error::Invalid`] naming the store when it is not one this build can read,
/// which ends the dispatch as an unreadable journal record does.
pub(crate) fn drain_carried(paths: &RunPaths, node: &str, standing: Standing) -> Result<Standing> {
    let store = carry_store(paths, node);
    let inbox = onemessagebus::Inbox::<Note, Accepted>::new();
    inbox.adopt_carried(&store).map_err(|why| {
        Error::Invalid(format!(
            "the notes carried to node '{node}' cannot be read from {}: {why}",
            store.display()
        ))
    })?;
    // Nobody waits on a carried note — its sender was answered when it was
    // carried — so taking each is the whole of the hand-over.
    while inbox.take().is_some() {}
    Ok(standing)
}

/// Where a note stands on the way from the worker to the judge, for a route on
/// which the judge is shown it only after the worker: the judge receives a note
/// the worker's turn carried *with* that turn's response, so a supervisor turn
/// opening before the worker's was not shown it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerThenJudge {
    /// The worker's turn has not opened on it.
    AwaitingWorker,
    /// The worker's turn numbered here opened on it; the judge's answer to that
    /// turn, or a later one, is the judge's presentation. The supervisor answers
    /// the worker's reply under that reply's own turn number, so it is numbered
    /// as that turn, not after it.
    AwaitingJudge { worker_turn: u64 },
}

/// How a conversation presents a note it has been told to, and how far it has
/// got — each route carrying exactly the state it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Routing {
    /// The worker's turn is reopened carrying it, and the judge receives it with
    /// the worker's response: the worker's presentation is the turn the producer
    /// stamps `delivered`.
    ReopenedWorkerTurn(WorkerThenJudge),
    /// Composed into the dispatch's own task: the opening worker turn carries it
    /// as the task itself, whatever origin it is stamped with.
    ComposedIntoTheTask(WorkerThenJudge),
    /// The judge re-took its decision with it in hand, which the delivery
    /// already confirmed, and the note rides that decision to the worker: the
    /// one presentation owed is the worker's `delivered` turn.
    RidesTheDecision,
    /// Nobody was taking a turn, so whichever turn opens next takes it and the
    /// other party receives it after: a `delivered` worker turn and any
    /// supervisor turn, in either order, until both have.
    NextTurnToOpen {
        worker_shown: bool,
        judge_shown: bool,
    },
    /// The conversation took nothing — the note was recorded `carried` — and
    /// yet its text may still reach a worker turn of this same dispatch by a
    /// lever outside the note seam: an `interrupt` an operator issues by hand,
    /// or the supervising side reading it aloud. The seam cannot predict that,
    /// so the only evidence is the turn's own opening **instruction carrying the
    /// note's text whole**; the judge is then shown it as every judge is shown
    /// the transcript. Measured: a correction recorded `carried` at 02:58:53Z
    /// opened the worker's turn 2 at 03:17:55Z, and the record said nobody had
    /// taken it.
    PresentedOutsideTheSeam(WorkerThenJudge),
}

/// What a `note-shown` was decided from, written on the record so a reader
/// knows whether the producer said so or this crate read it off the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Evidence {
    /// The producer stamped the worker's turn `origin: delivered`.
    DeliveredOrigin,
    /// The worker's opening turn carried the task the note was composed into.
    OpeningTask,
    /// The worker's turn opened on an instruction carrying the note's whole text.
    InstructionText,
    /// The supervisor's turn answered a worker turn that had been shown it.
    AnsweringTurn,
}

impl Evidence {
    /// Who this evidence is a presentation to: the first three are things only
    /// a worker's turn can be, and the last is the supervisor's alone, so the
    /// party a `note-shown` names is read off its evidence rather than kept
    /// beside it.
    fn party(self) -> Party {
        match self {
            Self::DeliveredOrigin | Self::OpeningTask | Self::InstructionText => Party::Worker,
            Self::AnsweringTurn => Party::Supervisor,
        }
    }
}

impl Routing {
    /// The route a conversation's own acknowledgement implies, or `None` for a
    /// disposition that routes nothing onward.
    fn of(reached: &Reached) -> Option<Self> {
        match reached {
            Reached::Worker { .. } => {
                Some(Self::ReopenedWorkerTurn(WorkerThenJudge::AwaitingWorker))
            }
            Reached::Supervisor { .. } => Some(Self::RidesTheDecision),
            // llmlint: ignore[changed_behavior_has_e2e] no journey drives this
            // arm, for the reason `Reached::Queued` states over that variant:
            // the conversation answers it only for a note offered with no turn
            // live, and this suite has no seam that holds the gap between two
            // turns open. What the arm decides is held by this module's own
            // tests over the same relayed shapes the journeys read.
            Reached::Queued => Some(Self::NextTurnToOpen {
                worker_shown: false,
                judge_shown: false,
            }),
            Reached::Carried { .. } => Some(Self::PresentedOutsideTheSeam(
                WorkerThenJudge::AwaitingWorker,
            )),
            Reached::JudgedWith { .. } => None,
        }
    }

    /// Advance on a relayed turn of `party`, answering what that turn is
    /// evidence of where it is a presentation this route was owed.
    ///
    /// A worker turn is **this note's** presentation only where its opening
    /// instruction carries this note's text: the producer's `delivered` stamp
    /// says the turn opened on *a* note, and several notes routed at once — two
    /// in one envelope are acknowledged one turn apart and recorded at one
    /// instant — open separate turns, so the stamp alone would put every
    /// pending note on the first of them. `instruction` is the prompt the turn
    /// was opened with, resolved through [`crate::views::transcript`] — the
    /// whole of it where the record references its history, so a note past the
    /// bound a copy is cut to is still found. A copy cut short of the text is no
    /// evidence either way, and neither is a reference that resolved to nothing:
    /// both confirm nothing.
    fn presented_by(
        &mut self,
        party: Party,
        opened: &oneagentgraph::event::TurnStarted,
        instruction: Option<&str>,
        text: &str,
    ) -> Option<Evidence> {
        let turn = opened.turn;
        let carries_this_note = instruction.is_some_and(|instruction| instruction.contains(text));
        let delivered =
            opened.origin == Some(oneagentgraph::event::Origin::Delivered) && carries_this_note;
        let shown_to_both = Self::NextTurnToOpen {
            worker_shown: true,
            judge_shown: true,
        };
        match (party, *self) {
            (Party::Worker, Self::ReopenedWorkerTurn(WorkerThenJudge::AwaitingWorker))
                if delivered =>
            {
                *self =
                    Self::ReopenedWorkerTurn(WorkerThenJudge::AwaitingJudge { worker_turn: turn });
                Some(Evidence::DeliveredOrigin)
            }
            (Party::Worker, Self::ComposedIntoTheTask(WorkerThenJudge::AwaitingWorker)) => {
                *self =
                    Self::ComposedIntoTheTask(WorkerThenJudge::AwaitingJudge { worker_turn: turn });
                Some(Evidence::OpeningTask)
            }
            (Party::Worker, Self::PresentedOutsideTheSeam(WorkerThenJudge::AwaitingWorker))
                if carries_this_note =>
            {
                *self = Self::PresentedOutsideTheSeam(WorkerThenJudge::AwaitingJudge {
                    worker_turn: turn,
                });
                Some(Evidence::InstructionText)
            }
            (
                Party::Supervisor,
                Self::ReopenedWorkerTurn(WorkerThenJudge::AwaitingJudge { worker_turn })
                | Self::ComposedIntoTheTask(WorkerThenJudge::AwaitingJudge { worker_turn })
                | Self::PresentedOutsideTheSeam(WorkerThenJudge::AwaitingJudge { worker_turn }),
            ) if turn >= worker_turn => {
                *self = shown_to_both;
                Some(Evidence::AnsweringTurn)
            }
            (Party::Worker, Self::RidesTheDecision) if delivered => {
                *self = shown_to_both;
                Some(Evidence::DeliveredOrigin)
            }
            (
                Party::Worker,
                Self::NextTurnToOpen {
                    worker_shown: false,
                    judge_shown,
                },
            ) if delivered => {
                *self = Self::NextTurnToOpen {
                    worker_shown: true,
                    judge_shown,
                };
                Some(Evidence::DeliveredOrigin)
            }
            (
                Party::Supervisor,
                Self::NextTurnToOpen {
                    worker_shown,
                    judge_shown: false,
                },
            ) => {
                *self = Self::NextTurnToOpen {
                    worker_shown,
                    judge_shown: true,
                };
                Some(Evidence::AnsweringTurn)
            }
            _ => None,
        }
    }

    /// Whether every presentation this route owed has been seen.
    fn settled(self) -> bool {
        matches!(
            self,
            Self::NextTurnToOpen {
                worker_shown: true,
                judge_shown: true,
            }
        )
    }
}

/// One note a conversation has been told to present, and where that stands.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Routed {
    // llmlint: ignore-block[invalid_states_unrepresentable] `routing` is not a second
    // spelling of `note.reached`, so the two cannot contradict each other. `reached` is
    // what the conversation the note was *first* delivered into did with it, and stays on
    // the note because every `note-shown` carries the note as the record delivered it;
    // `routing` is where *this* dispatch's presentation of it stands, and moves as the
    // stream shows each party the note. It opens from `reached` for a note the
    // conversation routed (`Routing::of`) and as `ComposedIntoTheTask` whatever `reached`
    // says for a note a later dispatch's task carries — so `reached: worker` beside
    // `ComposedIntoTheTask` is the meaningful state "the last conversation's worker read
    // it, and this one is handed it as its task", not an impossible one. Folding the two
    // into one enum would have to drop `reached` from the record or freeze `routing` at
    // its opening value, and the record needs both. The struct is private and
    // `Presentations`' two constructors are the only way to build one.
    note: RecordedNote,
    routing: Routing, // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The instant this routing was recorded, against which a relayed turn is
    /// read: a turn that opened before it cannot be the presentation of it.
    routed_at: u64,
    /// The command envelope the note was delivered in, where the delivery
    /// recorded one — see [`Shown::envelope`].
    envelope: Option<u64>,
}

/// One presentation the stream showed happening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The turn that opened carrying it.
    pub turn: u64,
    /// What the presentation was decided from, which says who was shown it:
    /// [`Evidence::party`].
    pub evidence: Evidence,
    /// The note.
    pub note: RecordedNote,
    /// The command envelope that delivered the note while the dispatch was
    /// live, so a driver taking the run over can tell a note already shown from
    /// one it still owes. `None` for a note a dispatch's task was composed with,
    /// which reached it through the node's record rather than an envelope.
    pub envelope: Option<u64>,
}

impl Shown {
    /// The payload a `note-shown` carries.
    pub(crate) fn payload(&self) -> serde_json::Map<String, Value> {
        let mut payload = match serde_json::to_value(&self.note) {
            Ok(Value::Object(note)) => note,
            _ => serde_json::Map::new(),
        };
        // `turn` on this record is the number of the turn the presentation
        // opened, so the delivery's own word for how a turn took the note — the
        // `note-delivered` record's — is not restated under the same key; nor is
        // why a carried note reached no turn, which is that record's too.
        payload.remove("turn");
        payload.remove("reason");
        payload.insert(
            "party".into(),
            serde_json::to_value(self.evidence.party()).unwrap_or(Value::Null),
        );
        payload.insert("turn".into(), Value::from(self.turn));
        payload.insert(
            "evidence".into(),
            serde_json::to_value(self.evidence).unwrap_or(Value::Null),
        );
        if let Some(envelope) = self.envelope {
            payload.insert("envelope".into(), Value::from(envelope));
        }
        payload
    }
}

/// What one dispatch's conversation has been told to present and has not yet
/// been seen presenting.
///
/// Kept by the writer that relays the conversation's stream, per in-flight
/// dispatch, so a presentation is recorded when the stream shows it and never
/// when it is merely intended. The stream is the producer's own account: a
/// worker turn the producer stamps `delivered` is the turn that opened on a
/// note, and a supervisor turn that opens after it is one the judge takes with
/// every delivered note in hand. A dispatch that ends between the two — cancelled,
/// or a worker turn that fails — drops this with it, and the record keeps only
/// the presentations that happened.
///
/// A note recorded `carried` is watched too, and this is where the record can
/// say something the delivery could not: the seam took nothing, so it predicted
/// nothing, and a turn that then opens on the note's whole text is a
/// presentation that happened with no receipt anywhere else.
#[derive(Debug, Clone, Default)]
pub(crate) struct Presentations {
    routed: Vec<Routed>,
}

impl Presentations {
    /// A note the run delivered while this dispatch was live, whatever the
    /// conversation answered: routed onward by it, as [`Reached::routed_to`]
    /// says, or recorded `carried` and watched all the same, because a lever
    /// outside the seam can still read it into a turn.
    ///
    /// `envelope` is the command envelope that delivered it, which each
    /// `note-shown` it leads to names.
    pub(crate) fn delivered_while_live(
        &mut self,
        note: RecordedNote,
        at: u64,
        envelope: Option<u64>,
    ) {
        let Some(routing) = Routing::of(&note.reached) else {
            return;
        };
        self.routed.push(Routed {
            note,
            routing,
            routed_at: at,
            envelope,
        });
    }

    /// Take over every presentation another watch still owes, behind this one's.
    ///
    /// What a watch built for one note joins the dispatch's own watch with, once
    /// it has read what the stream relayed while that note's delivery was
    /// outstanding.
    pub(crate) fn absorb(&mut self, other: Self) {
        self.routed.extend(other.routed);
    }

    /// A note composed into the dispatch's own task, which its opening worker
    /// turn carries and every supervisor turn after that reads.
    pub(crate) fn composed_into_the_task(&mut self, note: RecordedNote, at: u64) {
        self.routed.push(Routed {
            note,
            routing: Routing::ComposedIntoTheTask(WorkerThenJudge::AwaitingWorker),
            routed_at: at,
            envelope: None,
        });
    }

    /// Read one relayed envelope of the conversation, and answer every
    /// presentation it shows happening.
    ///
    /// Only a `turn-started` the producer published, opened no earlier than the
    /// routing it would confirm, on the member the notes were addressed to — the
    /// caller decides the member. The payload is read through the producer's
    /// **own** declared type, which refuses a shape that library does not write;
    /// a turn this build cannot read that way is no evidence of a presentation,
    /// and answers none. It is not refused further up, because the envelope
    /// itself was already relayed whole and a producer newer than this build is
    /// held to its floor in `src/agentgraph.rs` rather than here.
    pub(crate) fn observe(&mut self, envelope: &Envelope) -> Vec<Shown> {
        if self.routed.is_empty()
            || envelope.source != crate::event::Source::Agentgraph
            || envelope.kind.0 != oneagentgraph::event::EventKind::TurnStarted.as_str()
        {
            return Vec::new();
        }
        let Ok(opened) = serde_json::from_value::<oneagentgraph::event::TurnStarted>(
            Value::Object(envelope.payload.clone()),
        ) else {
            return Vec::new();
        };
        let Some(started_at) = crate::projection::millis_of(&opened.started_at) else {
            return Vec::new();
        };
        let party = if opened.role == oneagentgraph::event::Party::Assistant.as_str() {
            Party::Worker
        } else if opened.role == oneagentgraph::event::Party::User.as_str() {
            Party::Supervisor
        } else {
            return Vec::new();
        };
        // llmlint: ignore-block[changed_behavior_has_e2e] the unresolved half — a turn
        // whose referenced prompt is gone or unreadable at the moment this run reads it —
        // has no journey, because no interface reaches it on purpose: the linked sibling
        // resolves the prompt itself before it stamps a reference (`Transcript::available`)
        // and keeps the bounded copy where it cannot, and this run reads the record the
        // instant it is relayed, so the file would have to vanish inside that window. The
        // half is held by `a_referenced_prompt_that_cannot_be_read_confirms_no_note` below,
        // over this very `observe`, the real resolver and history files oneharness's own
        // writer wrote; the resolved half by `tests/note`'s past-the-bound journey.
        let resolved =
            crate::views::transcript::entry_of_record(&envelope.kind.0, &envelope.payload);
        let instruction = match &resolved {
            Some(Ok(crate::views::transcript::Entry {
                text: crate::views::transcript::Text::Instruction(instruction),
                ..
            })) => Some(instruction.as_str()),
            _ => None,
        };
        // llmlint: ignore-end[changed_behavior_has_e2e]
        let mut shown = Vec::new();
        for routed in &mut self.routed {
            if started_at < routed.routed_at {
                continue;
            }
            let Some(evidence) =
                routed
                    .routing
                    .presented_by(party, &opened, instruction, routed.note.text.as_str())
            else {
                continue;
            };
            shown.push(Shown {
                turn: opened.turn,
                evidence,
                note: routed.note.clone(),
                envelope: routed.envelope,
            });
        }
        self.routed.retain(|routed| !routed.routing.settled());
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Operation;
    use crate::event::{Labels, Source, ENVELOPE_VERSION};
    use crate::journal::{self, labels, payload};
    use serde_json::json;

    /// A note carried to a node waits in that node's own carry store, is taken
    /// out once by the dispatch composed with it, and what that dispatch is
    /// composed with is the fold's — so a store emptied early loses nothing and a
    /// store the fold no longer owes adds nothing.
    #[test]
    fn a_carried_note_waits_in_its_nodes_store_and_one_dispatch_takes_it() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-note-carry-{}", crate::sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let texts = |standing: &Standing| -> Vec<String> {
            standing
                .carried()
                .iter()
                .map(|note| note.text.as_str().to_owned())
                .collect()
        };
        let stored = |node: &str| {
            onemessagebus::Carry::read(&carry_store(&paths, node)).map(|entries| entries.len())
        };

        let text = |said: &str| -> NoteText { said.parse().expect("a readable note") };
        carry(&paths, "later", Addressee::Worker, &text("first"), None).expect("carried");
        carry(&paths, "later", Addressee::Worker, &text("second"), None).expect("carried");
        carry(
            &paths,
            "a/../b",
            Addressee::Worker,
            &text("elsewhere"),
            None,
        )
        .expect("carried");
        assert_eq!(stored("later").expect("a store"), 2);
        assert_eq!(
            carry_store(&paths, "a/../b")
                .file_name()
                .and_then(|name| name.to_str()),
            Some("a%2F%2E%2E%2Fb.carried.jsonl"),
            "a node id that navigates was not kept to one segment"
        );

        let journal = vec![
            delivered(1, "later", "first", Reached::Carried { reason: None }),
            delivered(2, "later", "second", Reached::Carried { reason: None }),
        ];
        let owed = standing(&journal, "later").expect("the fold reads");
        let adopted = drain_carried(&paths, "later", owed.clone()).expect("the store reads");
        assert_eq!(texts(&adopted), vec!["first", "second"]);
        assert_eq!(
            adopted, owed,
            "the store decided what a dispatch is composed with"
        );
        assert_eq!(
            stored("later").expect("a store"),
            0,
            "the store was not drained"
        );
        assert_eq!(
            stored("a/../b").expect("a store"),
            1,
            "another node's store was drained"
        );

        // Drained already, the fold still owes both until a dispatch is announced.
        let again = drain_carried(&paths, "later", owed).expect("an empty store reads");
        assert_eq!(texts(&again), vec!["first", "second"]);
        // A node nothing was carried to has no store, and that is no refusal.
        let none = drain_carried(&paths, "never", Standing::default()).expect("no store");
        assert!(none.held.is_empty());

        std::fs::write(carry_store(&paths, "later"), "not a carry store\n").expect("written");
        let refused = drain_carried(&paths, "later", Standing::default())
            .expect_err("a store this build cannot read is refused");
        assert!(
            refused.to_string().contains("node 'later'")
                && refused.to_string().contains("later.carried.jsonl"),
            "{refused}"
        );

        // A store the bus cannot carry into is refused naming the node and the
        // store, and nothing is carried.
        std::fs::create_dir_all(carry_store(&paths, "blocked"))
            .expect("a directory where the store would go");
        let refused = carry(&paths, "blocked", Addressee::Worker, &text("held"), None)
            .expect_err("a store that is a directory is refused");
        assert!(
            refused.to_string().contains("node 'blocked'")
                && refused.to_string().contains("blocked.carried.jsonl"),
            "{refused}"
        );

        // And a run whose notes directory cannot be made is refused naming it.
        let filed = RunPaths::under(&root, "filed");
        filed.create().expect("the run directory");
        std::fs::write(filed.dir.join(CARRY_DIR), "not a directory").expect("written");
        let refused = carry(&filed, "later", Addressee::Worker, &text("held"), None)
            .expect_err("a notes directory that cannot be made is refused");
        assert!(
            matches!(&refused, Error::Ledger { path, .. } if path == &filed.dir.join(CARRY_DIR)),
            "{refused}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn pipeline(
        kind: journal::PipelineKind,
        seq: u64,
        node: Option<&str>,
        fields: &[(&str, Value)],
    ) -> Envelope {
        Envelope {
            v: ENVELOPE_VERSION,
            ts: crate::sys::rfc3339_from_millis(1_786_000_000_000 + seq * 1_000),
            stream: "s".into(),
            seq,
            source: Source::Pipeline,
            kind: kind.into(),
            dimensions: Default::default(),
            labels: Labels {
                node: node.map(str::to_string),
                ..labels("demo", None)
            },
            payload: payload(fields),
            artifacts: Vec::new(),
        }
    }

    /// One committed `note`, as the reconciler journals it: unlabelled, because a
    /// committed edit may touch several nodes, with the node on the operation.
    fn delivered(seq: u64, node: &str, text: &str, reached: Reached) -> Envelope {
        pipeline(
            journal::PipelineKind::EditCommitted,
            seq,
            None,
            &[(
                "operations",
                json!([Operation::NoteDelivered {
                    node: node.into(),
                    addressee: Addressee::Worker,
                    text: text.parse().expect("a usable note"),
                    criterion: None,
                    shown_to: reached.shown_at_delivery().to_vec(),
                    routed_to: reached.routed_to().to_vec(),
                    reached,
                    envelope: None,
                    index: None,
                    provenance: crate::provenance::Provenance::Manager,
                    offer: None,
                }]),
            )],
        )
    }

    fn texts(notes: &[RecordedNote]) -> Vec<&str> {
        notes.iter().map(|note| note.text.as_str()).collect()
    }

    /// What stands for a node is what its last dispatch was composed with plus
    /// what reached it since — and nothing from before that dispatch, which a
    /// record composed without it already spent.
    #[test]
    fn what_stands_for_a_node_starts_at_its_last_dispatch_and_reads_forward() {
        let journal = vec![
            pipeline(
                journal::PipelineKind::NodeDispatched,
                1,
                Some("build"),
                &[("attempt", json!(1))],
            ),
            delivered(2, "build", "first ruling", Reached::Worker { turn: None }),
            // Another node's note, on an unlabelled record like every committed
            // edit: matched on the operation's own node, so it stays out.
            delivered(3, "other", "not yours", Reached::Worker { turn: None }),
            delivered(
                4,
                "build",
                "landed nowhere",
                Reached::Carried { reason: None },
            ),
        ];
        let before = standing(&journal, "build").expect("the record reads");
        assert_eq!(texts(&before.notes()), ["first ruling", "landed nowhere"]);
        // Read by this dispatch's conversation: the one a turn took. The one
        // that landed nowhere is owed forward and not yet read by anybody.
        assert_eq!(texts(&before.read()), ["first ruling"]);

        let composed = payload_of(&before.notes());
        assert_eq!(composed[1]["reached"], json!("carried"));
        assert!(
            composed[0].get("shown_to").is_none(),
            "a dispatch's record claimed a presentation it has not made: {composed}"
        );

        // A continuation composed with them resets the fold to exactly them, and
        // a dispatch composed with none resets it to nothing: what an earlier
        // dispatch read is spent by the first dispatch that does not carry it.
        let mut continued = journal.clone();
        continued.push(pipeline(
            journal::PipelineKind::NodeDispatched,
            5,
            Some("build"),
            &[("attempt", json!(2)), (CARRIED_KEY, composed)],
        ));
        continued.push(delivered(
            6,
            "build",
            "second ruling",
            Reached::Supervisor { turn: None },
        ));
        let after = standing(&continued, "build").expect("the record reads");
        assert_eq!(
            texts(&after.notes()),
            ["first ruling", "landed nowhere", "second ruling"]
        );
        // The note that landed nowhere was composed into this dispatch's task,
        // so its conversation has read it: nothing is owed forward, and a
        // dispatch composed without it would spend it.
        assert_eq!(
            texts(&after.read()),
            ["first ruling", "landed nowhere", "second ruling"]
        );

        let mut fresh = continued.clone();
        fresh.push(pipeline(
            journal::PipelineKind::NodeDispatched,
            7,
            Some("build"),
            &[("attempt", json!(1))],
        ));
        assert_eq!(
            standing(&fresh, "build").expect("the record reads"),
            Standing::default()
        );
    }

    /// A record of this crate's own that cannot be read as what it says it
    /// carries is refused, naming the record — never read past, because a
    /// dispatch composed without the notes it cannot read is the silent loss the
    /// fold exists to end.
    #[test]
    fn a_record_the_fold_cannot_read_is_refused_by_name_rather_than_read_past() {
        let carried_wrong = vec![pipeline(
            journal::PipelineKind::NodeDispatched,
            1,
            Some("build"),
            &[("attempt", json!(2)), (CARRIED_KEY, json!("a ruling"))],
        )];
        let refused =
            standing(&carried_wrong, "build").expect_err("a string is not a list of notes");
        let said = refused.to_string();
        assert!(
            said.contains("node-dispatched") && said.contains("s/1") && said.contains(CARRIED_KEY),
            "the refusal does not name the record or the field: {said}"
        );

        let operations_wrong = vec![pipeline(
            journal::PipelineKind::EditCommitted,
            2,
            None,
            &[("operations", json!([{"kind": "from-the-future"}]))],
        )];
        let refused = standing(&operations_wrong, "build")
            .expect_err("an operation this build does not know is not read past");
        assert!(
            refused.to_string().contains("`operations`"),
            "the refusal does not name the field: {refused}"
        );

        // A sibling's record is not this crate's to read, whatever it is called.
        let mut foreign = pipeline(
            journal::PipelineKind::EditCommitted,
            3,
            None,
            &[("operations", json!("not ours"))],
        );
        foreign.source = Source::Agentgraph;
        assert_eq!(
            standing(&[foreign], "build").expect("a sibling's record is passed over"),
            Standing::default()
        );
    }

    /// What each disposition confirms at the acknowledgement and what it only
    /// routes onward, written on the record as two facts rather than one.
    #[test]
    fn each_disposition_tells_a_confirmed_presentation_from_a_routed_one() {
        assert!(Reached::Worker { turn: None }
            .shown_at_delivery()
            .is_empty());
        assert_eq!(
            Reached::Worker { turn: None }.routed_to(),
            [Party::Worker, Party::Supervisor]
        );
        assert_eq!(
            Reached::Supervisor { turn: None }.shown_at_delivery(),
            [Party::Supervisor]
        );
        assert_eq!(
            Reached::Supervisor { turn: None }.routed_to(),
            [Party::Worker]
        );
        let judged = Reached::JudgedWith {
            completion_reason: "done".into(),
        };
        assert_eq!(judged.shown_at_delivery(), [Party::Supervisor]);
        assert!(judged.routed_to().is_empty());
        assert!(Reached::Queued.shown_at_delivery().is_empty());
        assert_eq!(
            Reached::Queued.routed_to(),
            [Party::Worker, Party::Supervisor]
        );
        assert!(Reached::Carried { reason: None }
            .shown_at_delivery()
            .is_empty());
        assert!(Reached::Carried { reason: None }.routed_to().is_empty());

        // And on the wire each field is omitted where it is empty, so a record
        // of a carried note reads exactly as it did before either field.
        let record = |reached: Reached| Operation::NoteDelivered {
            node: "build".into(),
            addressee: Addressee::Both,
            text: "ship it".parse().expect("a usable note"),
            criterion: None,
            shown_to: reached.shown_at_delivery().to_vec(),
            routed_to: reached.routed_to().to_vec(),
            reached,
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
        };
        let wire =
            serde_json::to_value(record(Reached::Carried { reason: None })).expect("it serializes");
        assert!(
            wire.get("shown_to").is_none() && wire.get("routed_to").is_none(),
            "{wire}"
        );
        let wire =
            serde_json::to_value(record(Reached::Worker { turn: None })).expect("it serializes");
        assert!(wire.get("shown_to").is_none(), "{wire}");
        assert_eq!(wire["routed_to"], json!(["worker", "supervisor"]), "{wire}");
        let wire = serde_json::to_value(record(Reached::Supervisor { turn: None }))
            .expect("it serializes");
        assert_eq!(wire["shown_to"], json!(["supervisor"]), "{wire}");
        assert_eq!(wire["routed_to"], json!(["worker"]), "{wire}");
        assert_eq!(
            serde_json::from_value::<Operation>(wire).expect("it reads back"),
            record(Reached::Supervisor { turn: None })
        );
    }

    /// A relayed turn, as the producer publishes it.
    fn turn(seq: u64, at: u64, role: &str, turn: u64, origin: Option<&str>) -> Envelope {
        turn_on(seq, at, role, turn, origin, "do it")
    }

    /// A worker turn whose record references its history confirms a carried
    /// note only off the prompt that history holds: one whose referenced file is
    /// gone, or whose prompt cannot be read, confirms nothing — and one whose
    /// file holds the note's text past the bound a copy was cut to confirms it.
    #[test]
    fn a_referenced_prompt_that_cannot_be_read_confirms_no_note() {
        use oneharness_core::io::history::HistoryWriter;
        let root = std::env::temp_dir().join(format!("onepipeline-note-ref-{}", crate::sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("a project directory");
        let writer = HistoryWriter::open(
            &root.join("store"),
            &project,
            "worker-skill",
            oneharness_core::domain::history::HistoryLabels::default(),
        )
        .expect("a history session opens");
        let identity = "claude-code".parse().expect("a harness identity");
        let prompt = format!(
            "{}The manager says: stop re-running the tier.",
            "Read the whole log first.\n".repeat(200)
        );
        assert!(prompt
            .find("stop re-running")
            .is_some_and(|at| at > crate::event::MAX_PAYLOAD_TEXT_BYTES));
        let run_id = writer.begin_harness_run(&identity, &prompt);
        let begun = serde_json::to_value(writer.run_begun(&identity, run_id)).expect("serializes");
        let reference = |session: &str| {
            json!({
                "history_dir": begun["history_dir"],
                "history_project": begun["history_project"],
                "history_session": session,
                "history_id": run_id.to_string(),
            })
        };
        let referencing = |seq: u64, at: u64, turn: u64, reference: Value| {
            let mut opened = turn_on(seq, at, "assistant", turn, Some("supervisor"), "");
            opened.payload.remove("instruction");
            opened.payload.insert("transcript".into(), reference);
            opened
        };

        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded(
                "stop re-running the tier",
                Reached::Carried { reason: None },
            ),
            5_000,
            None,
        );
        let gone = referencing(1, 5_100, 2, reference("a-session-never-written"));
        assert!(
            watch.observe(&gone).is_empty(),
            "a turn whose referenced history is gone confirmed a note"
        );
        let session = begun["history_session"].as_str().expect("a session");
        std::fs::write(writer.path(), "not a history line\n").expect("the history is corrupted");
        let corrupt = referencing(2, 5_200, 3, reference(session));
        assert!(
            watch.observe(&corrupt).is_empty(),
            "a turn whose referenced prompt cannot be read confirmed a note"
        );
        let _ = std::fs::remove_file(writer.path());
        let rewritten = writer.begin_harness_run(&identity, &prompt);
        let mut whole = reference(session);
        whole["history_id"] = json!(rewritten.to_string());
        let shown = watch.observe(&referencing(3, 5_300, 4, whole));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence, Evidence::InstructionText);
    }

    /// The same, opening on `instruction`.
    fn turn_on(
        seq: u64,
        at: u64,
        role: &str,
        turn: u64,
        origin: Option<&str>,
        instruction: &str,
    ) -> Envelope {
        let mut payload = payload(&[
            ("turn", json!(turn)),
            ("role", json!(role)),
            ("instruction", json!(instruction)),
            ("started_at", json!(crate::sys::rfc3339_from_millis(at))),
        ]);
        if let Some(origin) = origin {
            payload.insert("origin".into(), json!(origin));
        }
        Envelope {
            v: 1,
            ts: crate::sys::rfc3339_from_millis(at),
            stream: "node-scope-1".into(),
            seq,
            source: Source::Agentgraph,
            kind: crate::event::EventKind(
                oneagentgraph::event::EventKind::TurnStarted.as_str().into(),
            ),
            dimensions: Default::default(),
            labels: labels("demo", Some("build")),
            payload,
            artifacts: Vec::new(),
        }
    }

    fn recorded(text: &str, reached: Reached) -> RecordedNote {
        RecordedNote {
            addressee: Addressee::Both,
            text: text.parse().expect("a usable note"),
            criterion: None,
            reached,
            provenance: crate::provenance::Provenance::Manager,
            ruling: None,
        }
    }

    /// A presentation is recorded when the stream shows it and not before: a
    /// note the worker's reopened turn carries is shown to the worker by the
    /// turn the producer stamps `delivered`, and to the supervisor by the turn
    /// that answers it — never by a turn that opened before the note was
    /// offered, and never to the supervisor ahead of the worker.
    ///
    /// The shape an interrupted conversation leaves is the unit half of what
    /// `tests/note` drives against a real one: the worker's turn shown and the
    /// supervisor's never confirmed, because nothing here invents it.
    #[test]
    fn a_presentation_is_recorded_when_the_stream_shows_it_and_in_the_producers_order() {
        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded("stop", Reached::Worker { turn: None }),
            1_000,
            None,
        );

        // A supervisor turn that opened before the note was offered, and a
        // worker turn that opened before it too, confirm nothing — whatever
        // order the writer meets them in.
        assert!(watch.observe(&turn(1, 900, "user", 1, None)).is_empty());
        assert!(watch
            .observe(&turn(2, 950, "assistant", 1, Some("task")))
            .is_empty());
        // Nor does a worker turn after it that the producer does not stamp as a
        // delivery: that turn opened on something else.
        assert!(watch
            .observe(&turn(3, 1_100, "assistant", 2, Some("supervisor")))
            .is_empty());
        // Nor a supervisor turn ahead of the worker's delivered one.
        assert!(watch.observe(&turn(4, 1_200, "user", 2, None)).is_empty());
        // Nor a delivered turn that opened on some **other** note: the stamp
        // says a note, and the instruction says which.
        assert!(watch
            .observe(&turn_on(
                5,
                1_250,
                "assistant",
                3,
                Some("delivered"),
                "## Notes delivered to you during this run\n\n- carry on"
            ))
            .is_empty());

        let shown = watch.observe(&turn_on(
            5,
            1_300,
            "assistant",
            3,
            Some("delivered"),
            "## Notes delivered to you during this run\n\n- stop",
        ));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Worker);
        assert_eq!(shown[0].turn, 3);
        assert_eq!(shown[0].evidence, Evidence::DeliveredOrigin);
        assert_eq!(shown[0].payload()["party"], json!("worker"));
        assert_eq!(shown[0].payload()["evidence"], json!("delivered-origin"));
        assert_eq!(shown[0].payload()["text"], json!("stop"));
        assert_eq!(shown[0].payload()["reached"], json!("worker"));

        // The supervisor answers that reply under the same turn number, and
        // that is the presentation; a second supervisor turn confirms nothing
        // twice.
        let shown = watch.observe(&turn(6, 1_400, "user", 3, None));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Supervisor);
        assert!(watch.observe(&turn(7, 1_500, "user", 4, None)).is_empty());

        // A note the judge re-took its decision with is confirmed to the judge at
        // delivery and owed only to the worker, by the delivered turn that rides
        // the decision.
        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded("ruling", Reached::Supervisor { turn: None }),
            2_000,
            None,
        );
        assert!(watch.observe(&turn(8, 2_100, "user", 5, None)).is_empty());
        let shown = watch.observe(&turn_on(
            9,
            2_200,
            "assistant",
            6,
            Some("delivered"),
            "the supervisor was told: ruling",
        ));
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].evidence.party(), Party::Worker);

        // One composed into the task is carried by the opening turn as the
        // task, and read by the supervisor that answers it.
        let mut watch = Presentations::default();
        watch.composed_into_the_task(
            recorded("carried in", Reached::Carried { reason: None }),
            3_000,
        );
        let shown = watch.observe(&turn(10, 3_100, "assistant", 1, Some("task")));
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].evidence.party(), Party::Worker);
        assert_eq!(shown[0].evidence, Evidence::OpeningTask);
        let shown = watch.observe(&turn(11, 3_200, "user", 1, None));
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].evidence.party(), Party::Supervisor);

        // A note recorded `carried` is owed nothing by the conversation, and is
        // watched all the same: a worker turn that opens on its whole text —
        // however that text got there — is the presentation the seam could not
        // predict, the judge's answer follows, and each says what it was read
        // from. A turn cut short of the text, or carrying other words, is not.
        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded(
                "stop re-running the tier",
                Reached::Carried { reason: None },
            ),
            5_000,
            None,
        );
        // An instruction the payload bound cut short of the text says nothing
        // either way, and confirms nothing.
        let mut cut = turn_on(
            13,
            5_100,
            "assistant",
            2,
            Some("supervisor"),
            "The manager says: stop re-running",
        );
        cut.payload
            .insert("instruction_truncated".into(), json!(true));
        assert!(
            watch.observe(&cut).is_empty(),
            "an instruction cut short of the text was read as carrying it"
        );
        let mut other = turn(14, 5_200, "assistant", 3, Some("supervisor"));
        other
            .payload
            .insert("instruction".into(), json!("carry on as you were"));
        assert!(watch.observe(&other).is_empty());
        let mut read_aloud = turn(15, 5_300, "assistant", 4, Some("supervisor"));
        read_aloud.payload.insert(
            "instruction".into(),
            json!("The manager says: stop re-running the tier. Do that."),
        );
        let shown = watch.observe(&read_aloud);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Worker);
        assert_eq!(shown[0].evidence, Evidence::InstructionText);
        assert_eq!(shown[0].payload()["evidence"], json!("instruction-text"));
        let shown = watch.observe(&turn(16, 5_400, "user", 4, None));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Supervisor);
        assert_eq!(shown[0].evidence, Evidence::AnsweringTurn);

        // Two notes routed at one instant — one envelope, acknowledged a turn
        // apart — are each recorded on the turn that opened on them, and a
        // supervisor turn answering the first's turn is shown the first alone.
        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded("first ruling", Reached::Worker { turn: None }),
            6_000,
            None,
        );
        watch.delivered_while_live(
            recorded("second ruling", Reached::Worker { turn: None }),
            6_000,
            None,
        );
        let shown = watch.observe(&turn_on(
            17,
            6_100,
            "assistant",
            2,
            Some("delivered"),
            "## Notes delivered to you during this run\n\n- first ruling",
        ));
        assert_eq!(
            shown
                .iter()
                .map(|shown| shown.note.text.as_str())
                .collect::<Vec<_>>(),
            ["first ruling"],
            "{shown:?}"
        );
        let shown = watch.observe(&turn_on(
            18,
            6_200,
            "assistant",
            3,
            Some("delivered"),
            "## Notes delivered to you during this run\n\n- second ruling",
        ));
        assert_eq!(
            shown
                .iter()
                .map(|shown| (shown.note.text.as_str(), shown.turn))
                .collect::<Vec<_>>(),
            [("second ruling", 3)],
            "{shown:?}"
        );
        let shown = watch.observe(&turn(19, 6_300, "user", 3, None));
        assert_eq!(
            shown.len(),
            2,
            "both were carried by turns the judge's answer follows: {shown:?}"
        );

        // A note the conversation queued — offered with no turn live, for the
        // next turn to open — is owed to both parties in whichever order the
        // stream shows them: the worker by the turn stamped `delivered` that
        // carries its text, the judge by the first supervisor turn after the
        // note was offered. A turn from before the offer confirms nothing, a
        // worker turn the producer did not stamp as a delivery confirms nothing,
        // and once both have been shown a further turn confirms nothing more.
        let mut watch = Presentations::default();
        watch.delivered_while_live(recorded("queued ruling", Reached::Queued), 7_000, None);
        assert!(watch.observe(&turn(20, 6_900, "user", 1, None)).is_empty());
        assert!(watch
            .observe(&turn(21, 7_050, "assistant", 2, Some("supervisor")))
            .is_empty());
        let shown = watch.observe(&turn_on(
            22,
            7_100,
            "assistant",
            3,
            Some("delivered"),
            "## Notes delivered to you during this run\n\n- queued ruling",
        ));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Worker);
        assert_eq!(shown[0].evidence, Evidence::DeliveredOrigin);
        assert_eq!(shown[0].payload()["reached"], json!("queued"));
        let shown = watch.observe(&turn(23, 7_200, "user", 3, None));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Supervisor);
        assert_eq!(shown[0].evidence, Evidence::AnsweringTurn);
        assert!(watch.observe(&turn(24, 7_300, "user", 4, None)).is_empty());

        // And the judge first, where the supervisor's turn is the one to open.
        let mut watch = Presentations::default();
        watch.delivered_while_live(recorded("queued ruling", Reached::Queued), 8_000, None);
        let shown = watch.observe(&turn(25, 8_100, "user", 5, None));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Supervisor);
        let shown = watch.observe(&turn_on(
            26,
            8_200,
            "assistant",
            6,
            Some("delivered"),
            "## Notes delivered to you during this run\n\n- queued ruling",
        ));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].evidence.party(), Party::Worker);
        assert!(watch
            .observe(&turn_on(
                27,
                8_300,
                "assistant",
                7,
                Some("delivered"),
                "## Notes delivered to you during this run\n\n- queued ruling",
            ))
            .is_empty());

        // Nothing the conversation routes nowhere is watched at all.
        let mut watch = Presentations::default();
        watch.delivered_while_live(
            recorded(
                "passed",
                Reached::JudgedWith {
                    completion_reason: "done".into(),
                },
            ),
            4_000,
            None,
        );
        assert!(watch
            .observe(&turn(12, 4_100, "assistant", 7, Some("delivered")))
            .is_empty());
    }

    /// The names this module writes are the ones divergence entry 70 states, so
    /// the record and the document cannot drift apart: the two payload keys, the
    /// field a delivery is stamped with, and the heading a re-dispatch renders
    /// the notes under.
    ///
    /// Read here rather than in `tests/contract.rs` because the constants are
    /// the crate's own and not part of its published surface; the table of what
    /// each disposition confirms and routes is held there, through the public
    /// [`Reached::shown_at_delivery`] and [`Reached::routed_to`].
    #[test]
    fn the_names_this_module_writes_are_the_ones_the_divergence_record_states() {
        let record = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("70."))
            .expect("the record carries entry 70");
        let block: Value = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .map(|block| serde_json::from_str(block).expect("entry 70's block is JSON"))
            .expect("entry 70 carries the json block this test drives");
        assert_eq!(
            block["node_dispatched_keys"],
            json!([CARRIED_KEY, SPENT_KEY]),
            "the keys a `node-dispatched` carries are not the ones entry 70 names"
        );
        assert_eq!(
            block["heading"],
            json!(crate::plan::MANAGER_NOTES_HEADING),
            "the heading a re-dispatch renders the notes under is not the one entry 70 names"
        );
        // The field name is read off what the operation really writes rather
        // than off a constant, because serde's attribute is the one source of it.
        let written = serde_json::to_value(Operation::NoteDelivered {
            node: "build".into(),
            addressee: Addressee::Worker,
            text: "ship it".parse().expect("a usable note"),
            criterion: None,
            shown_to: Reached::Supervisor { turn: None }
                .shown_at_delivery()
                .to_vec(),
            routed_to: Reached::Supervisor { turn: None }.routed_to().to_vec(),
            reached: Reached::Supervisor { turn: None },
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
        })
        .expect("it serializes");
        let fields: Vec<String> = serde_json::from_value(block["note_delivered_fields"].clone())
            .expect("entry 70 names the fields");
        for field in &fields {
            assert!(
                written.get(field).is_some(),
                "a delivery is not stamped under the field entry 70 names (`{field}`): {written}"
            );
        }
        assert_eq!(
            block["event_kinds"],
            json!([crate::event::PipelineKind::NoteShown.as_str()]),
            "the kind a presentation is recorded under is not the one entry 70 names"
        );
        // Every kind of evidence a presentation is decided from, spelled as the
        // record writes it, and no other: a match rather than a list, so a
        // variant added here has to be named there.
        let every = |evidence: Evidence| match evidence {
            Evidence::DeliveredOrigin
            | Evidence::OpeningTask
            | Evidence::InstructionText
            | Evidence::AnsweringTurn => serde_json::to_value(evidence).expect("it serializes"),
        };
        assert_eq!(
            block["note_shown_evidence"],
            json!([
                every(Evidence::DeliveredOrigin),
                every(Evidence::OpeningTask),
                every(Evidence::InstructionText),
                every(Evidence::AnsweringTurn),
            ]),
            "the evidence a `note-shown` can name is not what entry 70 states"
        );
    }

    /// A note as a dispatch is handed it is the delivery's own record, field for
    /// field, less the node and the two presentation fields — so the two shapes
    /// cannot drift apart without this saying so.
    #[test]
    fn a_recorded_note_is_the_deliverys_own_fields_less_the_node_and_the_presentations() {
        let delivery = Operation::NoteDelivered {
            node: "build".into(),
            addressee: Addressee::Both,
            text: "ship it".parse().expect("a usable note"),
            criterion: Some(
                "`version.txt` holds `v: 2`"
                    .parse()
                    .expect("a usable criterion"),
            ),
            shown_to: Reached::Supervisor { turn: None }
                .shown_at_delivery()
                .to_vec(),
            routed_to: Reached::Supervisor { turn: None }.routed_to().to_vec(),
            reached: Reached::Supervisor { turn: None },
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
        };
        let note = RecordedNote::of_delivery(&delivery).expect("a delivery carries a note");
        let mut written = serde_json::to_value(&delivery).expect("it serializes");
        let written = written.as_object_mut().expect("an object");
        for not_the_notes_own in ["kind", "node", "shown_to", "routed_to"] {
            assert!(
                written.remove(not_the_notes_own).is_some(),
                "the delivery no longer writes `{not_the_notes_own}`; this gate is stale"
            );
        }
        assert_eq!(
            serde_json::to_value(&note).expect("it serializes"),
            Value::Object(written.clone()),
            "a recorded note and the delivery it came from no longer share the note's fields"
        );
        assert!(RecordedNote::of_delivery(&Operation::HumanAttested {
            node: "approve".into()
        })
        .is_none());
    }
}
