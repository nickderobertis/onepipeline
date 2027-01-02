//! The post-launch verbs, as typed calls: what the binary does after a run is
//! launched, reachable without the binary.
//!
//! **The CLI is argument parsing over these calls.** One function per verb,
//! each answering the facts behind what `onepipeline <verb>` prints, and beside
//! each a renderer producing exactly the text the binary prints — so an
//! embedding program reads the facts and the binary reads the rendering, off
//! one call. A post-launch behaviour the binary has and one of these lacks is a
//! defect, and `tests/parity.rs` is the gate that holds the two to one another:
//! it drives the compiled binary and the call here over one run and holds
//! stdout and exit code byte for byte.
//!
//! Exit codes do not move. A typed result carries the outcome — a
//! [`Receipt`]'s state, [`Stopped::clean`], a [`WatchOutcome`] — and the binary
//! maps it to the code `docs/contract.md` assigns, through the `exit_code`
//! each result answers. What the binary reads from its environment — the
//! launching session, the runs root, the profile a reader named — is passed in
//! here rather than read inside, so a consumer that is not this binary is not
//! answered out of the binary's environment.
//!
//! The launch verbs — `start`, `plan check` and the hidden retained verbs — are
//! not here: a launch is what makes a run, and these are what a run is reached
//! with afterwards. The one exception is [`drive_run`], the body of the hidden
//! `drive-run` verb, published so an embedding binary can carry a hidden driver
//! verb of its own and be its own detached driver.

// llmlint: ignore-file[invalid_states_unrepresentable] a run id, a launching session and a
// project id are `String`s on every result here for the reason `src/ledger.rs` states of
// the records they are read off: each is a *serialized* field an older build wrote and a
// consumer parses, and `docs/contract.md` names no `RunId`, `Session` or `ProjectId` — the
// signatures it fixes for this module spell `&RunPaths`, `session: &str` and `run: String`,
// which the downstream nodes are written against, so a newtype here would be a public
// vocabulary the contract did not ask for. What is enforced is the boundary that matters:
// `resolved` is where an externally supplied run id is checked before it is joined onto
// anything, and `ledger::owned_by` is the one place ownership is decided. The shapes the
// contract fixes field by field — `Next`, `ChannelQueue`, `StopRequest`, `Stopped` — are
// answered at each, beside the field.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::channel::{
    Author, ChannelState, Command, CommandOutcome, QueuedCommands, QueuedReply, Reply, Surface,
    SurfaceKind,
};
use crate::driver::{self, Submitted};
use crate::error::{Error, Result, EXIT_REFUSED, EXIT_SUCCESS};
use crate::event::Envelope;
use crate::filter::EventFilter;
use crate::journal::{self, Journal};
use crate::ledger::{self, RunPaths};
use crate::telemetry::{ChangeTelemetry, RunTelemetry};
use crate::templates::{
    self, ListedTemplate, ResolvedTemplate, TemplateCheck, TemplateChecked, TemplateList,
    TemplateOptions,
};
use crate::views::{self, Listing, Projects, RunView, Survey};

pub use crate::agents::{AgentRun, AgentScope, AgentSession, Agents};
pub use crate::driver::{Retained, Settlement};
pub use crate::journal::StopTeardown;
pub use crate::shutdown::{
    BranchPreserved, DispatchEnding, DispatchStopped, Preserved, RunShutdown, Shutdown,
    ShutdownRequest, ShutdownScope,
};
pub use crate::unpublished::{
    acknowledgement_file as unpublished_acknowledgement_file,
    default_acknowledgements as default_unpublished_acknowledgements,
    pr_author_graph as unpublished_pr_author_graph, AcknowledgeRequest,
    Acknowledged as UnpublishedAcknowledged, AcknowledgedBranch, AcknowledgementFile,
    DiscardOutcome, DiscardRequest, Discarded as UnpublishedDiscarded,
    DiscardedBranch as UnpublishedDiscardedBranch, Disk as UnpublishedDisk, Row as UnpublishedRow,
    Target as UnpublishedTarget, Unpublished, UnpublishedRequest, Verdict as UnpublishedVerdict,
    ACKNOWLEDGEMENTS_UNDER, ACKNOWLEDGEMENT_FILE_VERSION, BUILD_OUTPUT_DIRECTORIES, EXIT_COUNTED,
    EXIT_NOTHING_COUNTED, EXIT_UNANSWERED,
};
pub use crate::unwatched::{
    Acknowledgement, Unwatched, UnwatchedRun, WakeBudget, ACKNOWLEDGEMENT_SCHEMA_VERSION,
};
pub use crate::watch::{
    Ending as WatchEnding, Frame as WatchFrame, Lines as WatchLines, Monitored,
    Outcome as WatchOutcome, Request as WatchRequest,
};

/// The paths for a run that exists under `root`, or a refusal naming the root
/// searched.
///
/// A run id that navigates is refused before it is joined onto anything: it is
/// not a run this root holds, and reporting it as merely missing would leave a
/// caller believing the path they typed was looked for where they meant.
///
/// A name that is no run directory is looked up as the public id a run's launch recorded,
/// through [`crate::publicid::run_named`], so a run is read by the id the engine handed out
/// as well as by its own. A directory of that exact name always wins, and the run found is
/// the directory's own, so a read by public id answers exactly what a read by run id does.
pub(crate) fn resolved(root: &Path, run: &str) -> Result<RunPaths> {
    let _span = crate::spans::span("configuration:run");
    if !ledger::is_valid_run_id(run) {
        return Err(Error::Invalid(format!(
            "'{run}' is not a run id: a run id names one directory under the runs root, \
             so it may not be a path"
        )));
    }
    let paths = RunPaths::under(root, run);
    if paths.exists() {
        return Ok(paths);
    }
    crate::publicid::run_named(root, run)
        .map(|dir| RunPaths::under(root, &dir))
        .ok_or_else(|| Error::NoSuchRun {
            run: run.to_string(),
            root: root.to_path_buf(),
        })
}

/// How a listing lays its runs out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grouping {
    /// By project, newest activity first, under a header line each. The
    /// default.
    Grouped,
    /// One row per run, by run id: `runs --flat`.
    Flat,
}

/// `onepipeline runs [--mine]`: every run under `root`, grouped by project.
///
/// `mine` narrows each group to the runs `session` owns; a group none of whose
/// runs it owns stays, empty, so a consumer can still tell a root holding other
/// sessions' work from one holding nothing — the listing says `no runs recorded`
/// for the first and names what it refused for the second. A bounded read: it
/// opens no run's merged event store for a run whose summary document is
/// current. [`Projects::flat`] is the ungrouped list.
pub fn runs(root: &Path, session: &str, mine: bool) -> Projects {
    let mut projects = Projects::of(&Listing::of(root));
    if mine {
        for group in &mut projects.groups {
            group
                .runs
                .retain(|summary| ledger::owned_by(&summary.session, session));
        }
    }
    projects
}

/// The text `onepipeline runs` prints, laid out either way, for a reader in
/// `session` — which is what decides the ownership marker on each row.
pub fn render_runs(projects: &Projects, grouping: Grouping, session: &str) -> String {
    views::runs_of(projects, grouping, session)
}

/// `onepipeline status [RUN]`: one run's detail, or every run's standing.
///
/// The two are two different reads, deliberately so. A named run is a
/// **detail** read that folds that run's merged store and reports what each of
/// its nodes is doing; no run named is a **listing**, which never folds — it
/// answers the run-level lines out of each run's bounded summary document.
#[allow(
    clippy::large_enum_variant,
    reason = "built once per call and matched on by a consumer, so the size of a folded \
              run costs nothing a box would save; boxing the variant would change the shape \
              of a public enum the contract fixes as `Status::Run(RunStatus)`"
)]
#[derive(Debug)]
pub enum Status {
    /// The run named, folded.
    Run(RunStatus),
    /// Every run under the root, grouped by project.
    Listing(Projects),
}

/// One run's detail.
#[derive(Debug)]
pub struct RunStatus {
    /// The run, read off its checkpoint and the records appended past it, as
    /// [`status`] states: its state is the whole run's and `view.events` holds no
    /// history. A reader of the store opens the run with [`RunView::open`].
    pub view: RunView,
}

/// `onepipeline status [RUN]`.
///
/// A run named is read through its checkpoint rather than by folding its whole
/// journal: every line of its text is folded or kept whole there. So the returned
/// [`RunStatus::view`] carries the run's whole state and no event of its history.
///
/// # Errors
///
/// A run named that is not under `root`, or one whose store cannot be read.
pub fn status(root: &Path, run: Option<&str>) -> Result<Status> {
    Ok(match run {
        Some(run) => Status::Run(RunStatus {
            view: RunView::open_current(&resolved(root, run)?)?,
        }),
        None => Status::Listing(Projects::of(&Listing::of(root))),
    })
}

/// The text `onepipeline status [RUN]` prints: what the run is, and nothing about
/// the host's providers, which are not asked.
pub fn render_status(status: &Status) -> String {
    match status {
        Status::Run(detail) => views::status_of(&detail.view),
        Status::Listing(projects) => views::status_listed(projects),
    }
}

impl Status {
    /// The text `onepipeline status [RUN] --no-providers` prints: the text
    /// [`render_status`] renders, the flag having stayed accepted when the report
    /// stopped being the default.
    ///
    /// A method rather than a second `render_` function beside
    /// [`render_status`], because the contract's verbs paragraph names every
    /// function this module publishes and is amended only by the planner who
    /// owns it — `docs/contract-divergences.md` entry 95 proposes the name.
    pub fn render_without_providers(&self) -> String {
        render_status(self)
    }

    /// The text `onepipeline status [RUN] --providers` prints: what
    /// [`render_status`] renders, with the host's provider report, which this
    /// asks for, where it has always been printed.
    ///
    /// A method for the reason [`render_without_providers`](Self::render_without_providers)
    /// is one.
    pub fn render_with_providers(&self) -> String {
        match self {
            Self::Run(detail) => views::status_reporting(&detail.view, views::Providers::Reported),
            Self::Listing(projects) => views::status_listed(projects),
        }
    }
}

/// `onepipeline host`: every live dispatch on this host, read off every run
/// under the root.
#[derive(Debug)]
pub struct Host {
    /// Every run root the view refused. From this verb `views` is empty: no run
    /// is opened whole any more — see [`Survey::views`].
    pub survey: Survey,
    /// The reading both forms render: `--json` prints it, and [`render_host`]
    /// renders it as text.
    pub reading: views::HostReading,
}

/// `onepipeline host`.
pub fn host(root: &Path) -> Host {
    let reading = crate::hostview::read(root);
    let mut skipped: Vec<crate::ledger::Skipped> = reading
        .skipped
        .iter()
        .map(|refused| crate::ledger::Skipped {
            path: refused.path.clone(),
            reason: refused.reason.clone(),
        })
        .collect();
    if let Some(why) = &reading.root_error {
        skipped.insert(
            0,
            crate::ledger::Skipped {
                path: root.to_path_buf(),
                reason: why.clone(),
            },
        );
    }
    Host {
        survey: Survey {
            root: root.to_path_buf(),
            views: Vec::new(),
            skipped,
        },
        reading,
    }
}

/// The text `onepipeline host` prints.
pub fn render_host(host: &Host) -> String {
    crate::hostview::render(&host.reading)
}

/// `onepipeline goals [RUN]`: what each run is for, and how far it has got.
///
/// The goal lines come off each run's projected plan, so the runs are folded;
/// given no run, the grouping says which run goes under which project's header
/// and in what order, and is read off the bounded listing beside the fold.
#[derive(Debug)]
pub struct Goals {
    /// The runs read, folded, and the roots that refused.
    pub survey: Survey,
    /// How a listing groups them — `None` when one run was named.
    pub projects: Option<Projects>,
}

/// `onepipeline goals [RUN]`.
///
/// # Errors
///
/// A run named that is not under `root`, or one whose store cannot be read.
pub fn goals(root: &Path, run: Option<&str>) -> Result<Goals> {
    Ok(match run {
        Some(run) => Goals {
            survey: Survey::of_one(RunView::open(&resolved(root, run)?)?),
            projects: None,
        },
        None => Goals {
            survey: Survey::of(root),
            projects: Some(Projects::of(&Listing::of(root))),
        },
    })
}

/// The text `onepipeline goals [RUN]` prints.
pub fn render_goals(goals: &Goals) -> String {
    match &goals.projects {
        Some(projects) => views::goals_grouped(&goals.survey, projects),
        None => views::goals(&goals.survey),
    }
}

/// `onepipeline results RUN`: per-node outcomes, with each node's own evidence.
#[derive(Debug)]
pub struct Results {
    /// The run, read once.
    pub view: RunView,
}

/// `onepipeline results RUN`.
///
/// # Errors
///
/// A run whose store cannot be read.
pub fn results(paths: &RunPaths) -> Result<Results> {
    Ok(Results {
        view: RunView::open(paths)?,
    })
}

/// The text `onepipeline results RUN` prints.
pub fn render_results(results: &Results) -> String {
    views::results(&results.view)
}

/// Render node outcomes and current host-derived review state as JSON.
///
/// # Errors
/// A host read or serialization failure.
pub fn render_results_json(results: &Results) -> Result<String> {
    let view = &results.view;
    let mut said = crate::review::ask(&view.paths, &view.state, || !view.liveness().is_undriven())
        .said(&view.paths, &view.state)?;
    let aged = said
        .values()
        .any(|said| !matches!(said, crate::review::Said::Now(_)));
    let mut comments = |node: &str| match said.remove(node) {
        None => (Vec::new(), None, false),
        Some(crate::review::Said::Now(comments)) => (comments, None, false),
        Some(crate::review::Said::Last(read)) => (read.comments, Some(read.read_at), false),
        Some(crate::review::Said::Fetching | crate::review::Said::Unanswered) => {
            (Vec::new(), None, true)
        }
    };
    let statuses = view.state.statuses();
    to_json(&crate::review::ResultsDocument {
        schema_version: if aged {
            crate::review::RESULTS_AGED_SCHEMA_VERSION
        } else {
            crate::review::RESULTS_SCHEMA_VERSION
        },
        run: &view.paths.run,
        nodes: view
            .state
            .graph
            .iter()
            .map(|node| (node, comments(&node.id)))
            .map(
                |(node, (comments, comments_read_at, comments_unanswered))| {
                    crate::review::ResultNode {
                        id: &node.id,
                        status: statuses
                            .get(&node.id)
                            .copied()
                            .unwrap_or(crate::graph::NodeStatus::Pending),
                        outcome: view.state.outcomes.get(&node.id).map(String::as_str),
                        // The standing settlement's own words, as `status --json` reads them: only
                        // for a node settled, never for one still to run or running again.
                        detail: statuses
                            .get(&node.id)
                            .filter(|status| {
                                !matches!(
                                    status,
                                    crate::graph::NodeStatus::Pending
                                        | crate::graph::NodeStatus::Ready
                                        | crate::graph::NodeStatus::Running
                                )
                            })
                            .and_then(|_| view.state.settled_details.get(&node.id))
                            .map(String::as_str),
                        comments,
                        comments_read_at,
                        comments_unanswered,
                        provisioning_failures: view
                            .state
                            .provisioning_failures
                            .get(&node.id)
                            .map_or(&[], Vec::as_slice),
                    }
                },
            )
            .collect(),
    })
}

/// `onepipeline transcript RUN [NODE]`: a dispatched turn's tools and reasoning,
/// from the evidence it retained.
#[derive(Debug)]
pub struct Transcript {
    /// The run, read once.
    pub view: RunView,
    /// The one node asked for, or every node with a record.
    pub node: Option<String>,
}

/// `onepipeline transcript RUN [NODE]`.
///
/// # Errors
///
/// A node this run never dispatched is refused rather than answered with an
/// empty transcript: the two read alike, and only one of them means the reader
/// typed a name that is not in this run.
pub fn transcript(paths: &RunPaths, node: Option<&str>) -> Result<Transcript> {
    let view = RunView::open(paths)?;
    if let Some(node) = node {
        if views::nodes_with_agent_records(&view, Some(node)).is_empty() {
            let recorded = views::nodes_with_agent_records(&view, None);
            return Err(Error::Refused(format!(
                "run '{}' has recorded nothing for node '{node}'; it has records for: {}",
                paths.run,
                if recorded.is_empty() {
                    "nothing yet".to_string()
                } else {
                    recorded.join(", ")
                }
            )));
        }
    }
    Ok(Transcript {
        view,
        node: node.map(str::to_owned),
    })
}

/// The text `onepipeline transcript RUN [NODE]` prints.
pub fn render_transcript(transcript: &Transcript) -> String {
    views::transcript(&transcript.view, transcript.node.as_deref())
}

/// `onepipeline agents RUN [NODE]`: every oneharness session a run's launches
/// wrote — every one, or the ones a node's dispatches wrote — read off the run's
/// own pointer file and nothing else.
///
/// One entry per session, grouped by `history_session`, carrying the three
/// fields a reader opens it to its transcript through: `history_dir`,
/// `history_project`, `history_session`. See [`crate::agents`] for what is
/// stamped and why the store is never opened here.
///
/// # Errors
///
/// A pointer file that exists and cannot be read. A run with no pointer file —
/// one an earlier build launched, or one that has dispatched nothing yet — is
/// an empty list rather than an error.
pub fn agents(paths: &RunPaths, scope: AgentScope<'_>) -> Result<Agents> {
    Agents::of_run(paths, scope)
}

/// `onepipeline agents --project PROJECT`: the union of [`agents`] over every
/// run under `root` whose summary names `project`, in the listing's order.
///
/// # Errors
///
/// A project no run under `root` was launched from, naming the ones that were;
/// and a pointer file that exists and cannot be read.
pub fn project_agents(root: &Path, project: &str) -> Result<Agents> {
    let listing = Listing::of(root);
    let mut agents = Agents::default();
    let mut found = false;
    for summary in listing
        .summaries
        .iter()
        .filter(|summary| summary.project == project)
    {
        found = true;
        agents.absorb(
            &RunPaths::under(root, &summary.run_id).oneharness_sessions(),
            AgentScope::Run,
        )?;
    }
    if !found {
        let mut launched: Vec<&str> = listing
            .summaries
            .iter()
            .map(|summary| summary.project.as_str())
            .filter(|project| !project.is_empty())
            .collect();
        launched.sort_unstable();
        launched.dedup();
        return Err(Error::Refused(format!(
            "no run under {} was launched from project '{project}'; runs were launched from: {}",
            root.display(),
            if launched.is_empty() {
                "no project at all".to_string()
            } else {
                launched.join(", ")
            }
        )));
    }
    Ok(agents)
}

/// The text `onepipeline agents` prints.
pub fn render_agents(agents: &Agents) -> String {
    crate::agents::render(agents)
}

/// `onepipeline telemetry [RUN]`: each run's timing and usage, one document per
/// run — the run named, or every run under the root, oldest id first.
///
/// Through [`telemetry::of_run`](crate::telemetry::of_run), the fold over a
/// view the caller holds; this is that fold over the views this reads.
///
/// # Errors
///
/// A run named that is not under `root`, or one whose store cannot be read.
pub fn telemetry(root: &Path, run: Option<&str>) -> Result<Vec<RunTelemetry>> {
    let survey = match run {
        Some(run) => Survey::of_one(RunView::open(&resolved(root, run)?)?),
        None => Survey::of(root),
    };
    Ok(survey
        .views
        .iter()
        .map(|view| crate::telemetry::of_run(&view.paths, &view.events))
        .collect())
}

/// The text `onepipeline telemetry [RUN] [--breakdown]` prints: one JSON line
/// per run, or each run's breakdown.
///
/// # Errors
///
/// A document that cannot be serialised, which none this crate folds is.
pub fn render_telemetry(measured: &[RunTelemetry], breakdown: bool) -> Result<String> {
    let mut out = String::new();
    for telemetry in measured {
        if breakdown {
            out.push_str(&render_telemetry_breakdown(telemetry));
        } else {
            out.push_str(
                &serde_json::to_string(telemetry)
                    .map_err(|e| Error::Invalid(format!("telemetry: {e}")))?,
            );
            out.push('\n');
        }
    }
    Ok(out)
}

/// `onepipeline telemetry RUN --changes`: each change the run made, with its
/// cycle time and where that time went.
///
/// Through [`telemetry::changes_of_run`](crate::telemetry::changes_of_run)'s
/// fold, over the run's own view.
///
/// # Errors
///
/// A run that is not under `root`, or one whose store cannot be read.
pub fn change_telemetry(root: &Path, run: &str) -> Result<ChangeTelemetry> {
    let view = RunView::open(&resolved(root, run)?)?;
    Ok(crate::changes::changes(
        &view.paths.run,
        &view.state,
        &view.events,
    ))
}

/// The text `onepipeline telemetry RUN --changes [--json]` prints: one line per
/// change, or the document as one JSON line.
///
/// # Errors
///
/// A document that cannot be serialised, which none this crate folds is.
pub fn render_change_telemetry(changes: &ChangeTelemetry, json: bool) -> Result<String> {
    if !json {
        return Ok(crate::telemetry::render_changes(changes));
    }
    let mut out = serde_json::to_string(changes)
        .map_err(|e| Error::Invalid(format!("change telemetry: {e}")))?;
    out.push('\n');
    Ok(out)
}

/// One run's breakdown, as `telemetry --breakdown` prints it.
pub fn render_telemetry_breakdown(telemetry: &RunTelemetry) -> String {
    crate::telemetry::render_breakdown(telemetry)
}

/// `onepipeline monitor RUN [--cursor C]`: one pass over the merged stream, from
/// the cursor or from the start, shown through `filter`.
///
/// # Errors
///
/// A run whose store cannot be read, or a cursor this run cannot place.
pub fn monitor(paths: &RunPaths, filter: &EventFilter, cursor: Option<&str>) -> Result<Monitored> {
    let view = RunView::open(paths)?;
    crate::watch::monitored(paths, view, filter, cursor)
}

/// The text `onepipeline monitor` prints: the event lines, the run's trailer,
/// and the resume line last.
pub fn render_monitor(monitored: &Monitored) -> String {
    monitored.render()
}

/// `onepipeline watch RUN`: block until the run needs a supervisor, or until
/// the wait runs out, handing every frame to `sink` as it happens.
///
/// It registers the calling process as the run's watcher for the length of the
/// wait and removes the record on a clean return, exactly as the verb does; a
/// sink that refuses a frame ends the wait with that refusal.
///
/// # Errors
///
/// A cursor this run cannot place, a condition it cannot return on, a run that
/// cannot be read, or the sink's own refusal.
pub fn watch(
    paths: &RunPaths,
    request: &WatchRequest,
    sink: &mut dyn FnMut(WatchFrame<'_>) -> Result<()>,
) -> Result<WatchOutcome> {
    crate::watch::watch(paths, request, sink)
}

/// The two lines the binary prints for one frame: the human one on standard
/// error, the machine one on standard output.
///
/// # Errors
///
/// A record that cannot be rendered, which none this crate builds is.
pub fn render_watch_frame(frame: &WatchFrame<'_>) -> Result<WatchLines> {
    WatchLines::of(frame)
}

/// `onepipeline unwatched --session ID`: which of `session`'s runs under `root`
/// has nothing watching it.
///
/// # Errors
///
/// A runs root that exists and cannot be read.
pub fn unwatched(root: &Path, session: &str) -> Result<Unwatched> {
    crate::unwatched::unwatched(root, session)
}

/// The text `onepipeline unwatched` prints on standard output: one line per
/// reported run, and nothing when there is nothing to report. What could not be
/// resolved is [`Unwatched::unresolved`], which the binary prints on standard
/// error.
pub fn render_unwatched(unwatched: &Unwatched) -> String {
    unwatched
        .reported
        .iter()
        .map(UnwatchedRun::line)
        .collect::<Vec<_>>()
        .concat()
}

/// `onepipeline unpublished`: the target's preserved branches, read in process
/// through the linked `onevcs`, and whether any is owed.
///
/// # Errors
///
/// A refusal made before anything is read: a blank session, an unknown session
/// token. A read that fails is [`UnpublishedVerdict::Unanswered`], not an error.
pub fn unpublished(request: &UnpublishedRequest) -> Result<Unpublished> {
    crate::unpublished::unpublished(request)
}

/// `onepipeline unpublished --project ID --discard [--label KEY=VALUE]... [--dry-run]`:
/// discard, or say what would become of, every preserved branch the host listing names for a
/// run whose recorded group is the project and which carries every label named, each through
/// `onevcs reclaim --discard`.
///
/// # Errors
///
/// A project that is not a qualified id.
pub fn discard_unpublished(request: &DiscardRequest) -> Result<UnpublishedDiscarded> {
    crate::unpublished::discard(request)
}

/// The text `onepipeline unpublished` prints on standard output. What could not
/// be resolved is [`Unpublished::unresolved`], which the binary prints on
/// standard error; `--format json` prints [`Unpublished::json`] instead.
pub fn render_unpublished(listing: &Unpublished) -> String {
    crate::unpublished::render(listing)
}

/// `onepipeline unpublished --acknowledge BRANCH --reason TEXT`: record it, and
/// answer with the session listing read after it. `graph` is the drafting graph
/// that listing's landing commands name.
///
/// # Errors
///
/// Every refusal the verb makes before writing, each leaving the file as it was.
pub fn acknowledge_unpublished(
    request: &AcknowledgeRequest,
    graph: Option<PathBuf>,
) -> Result<UnpublishedAcknowledged> {
    crate::unpublished::acknowledge(request, graph)
}

/// The text `onepipeline unpublished --acknowledge` prints on standard output:
/// the receipt, then the session listing.
pub fn render_unpublished_acknowledged(acknowledged: &UnpublishedAcknowledged) -> String {
    format!(
        "{}{}",
        acknowledged.line(),
        crate::unpublished::render(&acknowledged.listing)
    )
}

/// What `onepipeline next` answered.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NextStatus {
    /// Nothing was waiting, and the run has settled.
    Finished,
    /// Nothing was waiting, and the run is still being driven.
    Running,
    /// A surface was claimed, and it is the one on the answer.
    Surface,
}

/// One read of the channel: the surface claimed, if one was, and the run's
/// events shown through the reader's profile.
// llmlint: ignore[invalid_states_unrepresentable] the three fields are the three keys the line has always carried — `{"status", "surface", "events"}` — and the shape the contract fixes as `Next { status, surface, events }`, which the downstream nodes read by name; the one place a `Next` is built is `next` below, where the status and the surface are decided by one `match` on the claim, so no caller assembles a `Surface` status beside no surface.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Next {
    /// Whether a surface was claimed, and if not, whether the run is over.
    pub status: NextStatus,
    /// The surface claimed, consumed by this read.
    pub surface: Option<Surface>,
    /// The run's merged store, shaped through the profile.
    pub events: Vec<Envelope>,
}

/// `onepipeline next RUN` — the channel's only consumer.
///
/// Rendering is not reading: `monitor` shows a pending surface without
/// consuming it, and this is what advances the queue and journals
/// `planner-surfaced`. It signals nothing to the observer graph: a graph whose
/// clock a read should restart declares `reset_on` over the journal it follows
/// (`docs/contract-divergences.md` entry 155).
///
/// One surface is never handed out: a `release-wait` whose hold has cleared
/// since it was queued — `release::wait_outlived`
/// says which record cleared it. It is claimed, so the queue moves past it, and
/// withheld rather than delivered: said on stderr, and recorded neither as
/// `planner-surfaced`, which it was not, so no `reset_on` reads it as a
/// reading. The next surface waiting is handed out
/// in its place.
///
/// # Errors
///
/// A run whose store cannot be read, or a channel that refuses the claim.
pub fn next(paths: &RunPaths, filter: &EventFilter) -> Result<Next> {
    let view = RunView::open(paths)?;
    let events: Vec<Envelope> = views::shaped(&view, filter).into_iter().cloned().collect();
    let channel = ChannelState::new(paths);

    let surface = loop {
        let Some(surface) = channel.claim()? else {
            let settled = view.liveness().is_undriven();
            return Ok(Next {
                status: if settled {
                    NextStatus::Finished
                } else {
                    NextStatus::Running
                },
                surface: None,
                events,
            });
        };
        match crate::release::wait_outlived(&view.events, &surface) {
            Some(cleared) => eprintln!(
                "onepipeline: withheld a stale `{}` surface queued at {}: {}",
                surface.kind,
                surface.queued_at,
                cleared.said(surface.workstream.as_deref().unwrap_or_default()),
            ),
            None => break surface,
        }
    };

    let mut journal = Journal::open(paths);
    journal.emit(
        journal::PipelineKind::PlannerSurfaced,
        journal::labels(&paths.run, surface.workstream.as_deref()),
        journal::payload(&[
            ("surface", json!(surface.id)),
            ("kind", json!(surface.kind)),
            ("message", json!(surface.message)),
            ("source", json!(surface.source)),
            ("blocking", json!(surface.blocking)),
            ("correlation", json!(surface.correlation)),
            // When the text was true, beside the text: a surface is written in
            // the present tense and this record's own stamp is the reading.
            // Divergence 66 is why it is the queued instant and not an age.
            ("queued_at", json!(surface.queued_at)),
        ]),
    )?;

    // The surface is delivered whatever the profile said. A profile shapes the
    // **event view** and nothing else: which surfaces exist, and the unread
    // accounting over them, belong to the channel, so a blocking surface reaches
    // its planner under the narrowest profile a run has.
    Ok(Next {
        status: NextStatus::Surface,
        surface: Some(surface),
        events,
    })
}

/// The line `onepipeline next` prints: one JSON object.
///
/// Beside the three keys `Next` carries, `check_lines` holds the one line each
/// `change-check` event among `events` reads as — the line `monitor` and `watch`
/// print for it — and is omitted when there is none, so a reader of the three keys
/// is unaffected.
pub fn render_next(next: &Next) -> String {
    let mut line = json!({"status": next.status, "surface": next.surface, "events": next.events});
    let checks: Vec<String> = next
        .events
        .iter()
        .filter_map(crate::checkwatch::change_check_line)
        .collect();
    if !checks.is_empty() {
        line["check_lines"] = json!(checks);
    }
    line.to_string()
}

/// The run's channel as it stands: every surface it has raised and where each
/// is, the replies the planner has written, and the edit envelopes on the
/// durable command queue with the reconciler's answers to them.
///
/// A reading, never a record: nothing here consumes, claims or answers. What
/// `next` hands out and what the views count as unread are decided from the same
/// queues this reads.
// llmlint: ignore[invalid_states_unrepresentable] the fields are the channel's own queues as the bus's layout keeps them — the surfaces log, its projection's `waiting` and its pending slot, and the three other logs — read as one snapshot by `channel` below, which is the one place a `ChannelQueue` is built; the shape is the one the planner ruled on for the downstream nodes (`ChannelQueue { surfaces, waiting, held, replies, commands, outcomes }`), and a reading of six logs that folded them into one structure would be a projection of this crate's own beside the bus's, which is what the channel paragraph of the contract forbids.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ChannelQueue {
    /// Every surface the run has raised, in the order it raised them.
    pub surfaces: Vec<Surface>,
    /// The surfaces nobody has read yet, oldest first.
    pub waiting: Vec<Surface>,
    /// Whatever the pending slot holds: the surface a planner consumed and has
    /// not answered, abandoned or not.
    pub held: Option<Surface>,
    /// Every reply the planner has written, in order.
    pub replies: Vec<QueuedReply>,
    /// The edit envelopes the reconciler has not claimed yet.
    pub commands: Vec<QueuedCommands>,
    /// The reconciler's answer to every envelope it has answered, in order.
    pub outcomes: Vec<CommandOutcome>,
}

impl ChannelQueue {
    /// The surface waiting for an answer, if one is: the held surface, unless
    /// nobody is waiting on it any more.
    pub fn pending(&self) -> Option<&Surface> {
        self.held.as_ref().filter(|surface| !surface.abandoned)
    }

    /// The held surface nobody is waiting on any more, if that is what the
    /// slot holds.
    pub fn abandoned(&self) -> Option<&Surface> {
        self.held.as_ref().filter(|surface| surface.abandoned)
    }

    /// The surfaces that have been read and answered: every one raised that is
    /// neither waiting nor held.
    pub fn answered(&self) -> Vec<&Surface> {
        self.surfaces
            .iter()
            .filter(|surface| {
                !self.waiting.iter().any(|waiting| waiting.id == surface.id)
                    && self.held.as_ref().is_none_or(|held| held.id != surface.id)
            })
            .collect()
    }
}

/// `onepipeline channel queue RUN`: read the run's channel.
///
/// # Errors
///
/// A run that is not there.
pub fn channel(paths: &RunPaths) -> Result<ChannelQueue> {
    if !paths.exists() {
        return Err(Error::NoSuchRun {
            run: paths.run.clone(),
            root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
        });
    }
    let channel = ChannelState::new(paths);
    let queue = channel.queue();
    Ok(ChannelQueue {
        surfaces: channel.every_surface(),
        waiting: queue.waiting,
        held: queue.pending,
        replies: channel.replies(),
        commands: channel.claimable_commands().envelopes,
        outcomes: channel.outcomes(),
    })
}

/// The line `onepipeline channel queue` prints: one JSON object.
///
/// # Errors
///
/// A record that cannot be serialised, which none the channel holds is.
pub fn render_channel(queue: &ChannelQueue) -> Result<String> {
    serde_json::to_string(queue).map_err(|e| Error::Invalid(format!("channel: {e}")))
}

/// What became of an envelope's verdict half.
///
/// **Two variants and not three**: what happens to a verdict that reaches a
/// receipt is not a variable — it was queued, on every path a submission can
/// take — so the only thing left to say is whether the envelope carried one. The
/// other thing that can happen to a verdict is a refusal, which is an error and
/// never a receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictHalf {
    /// The envelope carried none, so the receipt names none.
    NotCarried,
    /// Carried, and on the reply queue for whichever reader claims it.
    OnTheQueue,
    /// Carried, and a hook dropped it: nothing reached the reply queue.
    Dropped,
}

impl VerdictHalf {
    /// The word the receipt writes, and nothing for the half it never carried.
    ///
    /// `delivered` for the same reason `state` has always spelled it so:
    /// **delivery on this channel is acceptance**, a planner writing when it has
    /// something to say with nothing obliged to be listening at that moment. So
    /// the two keys cannot disagree about one half. Which question it answers is
    /// bound as `ChannelState::answer` states and entry 63 of
    /// `docs/contract-divergences.md` records, and which listener then reads it
    /// is not something a receipt written at submission could answer.
    fn word(self) -> Option<&'static str> {
        match self {
            Self::NotCarried => None,
            Self::OnTheQueue => Some("delivered"),
            Self::Dropped => Some("dropped"),
        }
    }
}

/// What one submitted envelope became: one variant per outcome a submission can
/// reach, so the receipt cannot be built out of parts that contradict each other.
///
/// Which words `state` and `commands` spell, and which identifier `reply` names,
/// are decided by the same choice rather than carried as three fields a caller
/// assembles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyOutcome {
    /// A commandless verdict, queued for whichever reader the run owes one —
    /// or, for a `complete` verdict to a settled run nothing drives, written to
    /// the run's own record, with no queue behind it and so `reply` `0`.
    Answered {
        /// Its id in the channel, or `0` where it was written to the run's record.
        reply: u64,
        /// Whether the envelope carried a verdict at all: an envelope carrying
        /// neither half is answered here too, and names neither.
        verdict: VerdictHalf,
    },
    /// Every command applied by this process, which took the run's ownership
    /// lock because nothing was driving it. The envelope is still recorded in the
    /// run's command record, under the next id the queue numbers envelopes by,
    /// so a note of it is withdrawn by that id as any other note is.
    AppliedHere {
        /// The envelope's durable id in the run's command record.
        reply: u64,
        /// The verdict half that rode along, if one did.
        verdict: VerdictHalf,
    },
    /// Every command applied by the run's own reconciler, over the durable
    /// queue.
    AppliedByRun {
        /// The envelope's id in the command queue.
        reply: u64,
        /// The verdict half that rode along, if one did.
        verdict: VerdictHalf,
    },
    /// Accepted and durable, and not reconciled within the reply timeout. Still
    /// queued: **not** an instruction to send it again.
    Queued {
        /// The envelope's id in the command queue.
        reply: u64,
        /// The verdict half that rode along, if one did.
        verdict: VerdictHalf,
    },
    /// Hooks dropped the whole envelope: nothing was queued, applied or
    /// delivered, and the bus's drop log records it.
    Dropped {
        /// The verdict half, as carried and dropped, if the envelope carried one.
        verdict: VerdictHalf,
    },
}

/// `onepipeline reply`'s answer, whose shape entry 64 of
/// `docs/contract-divergences.md` states.
///
/// The receipt is a transport's answer and stays exactly what it was; what
/// rides beside it — what a queued envelope is waiting for, and a landing
/// settled with no release stated for it — is [`advice`](Self::advice), which the
/// binary prints on standard error and a consumer shows however it shows advice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// What the envelope became.
    pub outcome: ReplyOutcome,
    /// What the person who sent it should know beside the receipt, each a
    /// sentence of its own, in the order the binary says them.
    pub advice: Vec<String>,
    /// Each node a `note` of the envelope named, with what the envelope's answer
    /// says of that note: [`CommandVerdict::Queued`](crate::channel::CommandVerdict::Queued) while it waits in its
    /// receiver's inbox for that receiver's turn — any one of several notes to
    /// one node waiting is that node's word — and otherwise that note's own
    /// verdict. Empty, and absent from the wire, where the envelope carried no
    /// note or its commands are not answered yet. Entry 64 of
    /// `docs/contract-divergences.md` states the key.
    pub notes: std::collections::BTreeMap<String, crate::channel::CommandVerdict>,
    /// Whether a hook changed or rerouted any part of the envelope before it was
    /// queued, so what was applied is the changed envelope. The receipt's
    /// `hooked` key, present with `changed` only when this holds.
    pub changed: bool,
    /// Whether a hook dropped a commands half the envelope carried. The
    /// receipt's `commands` key then answers `dropped`.
    pub commands_dropped: bool,
}

impl Receipt {
    /// The identifier in the channel: the envelope's id in the run's command
    /// record for every outcome that applied or queued commands, whichever process
    /// applied them, and a verdict's id — or `0` for one written to the run's own
    /// record — for an envelope answered with no commands.
    pub fn reply(&self) -> u64 {
        match self.outcome {
            ReplyOutcome::Answered { reply, .. }
            | ReplyOutcome::AppliedHere { reply, .. }
            | ReplyOutcome::AppliedByRun { reply, .. }
            | ReplyOutcome::Queued { reply, .. } => reply,
            ReplyOutcome::Dropped { .. } => 0,
        }
    }

    /// The word `state` has spelled since before the two halves were named.
    pub fn state(&self) -> &'static str {
        match self.outcome {
            ReplyOutcome::Answered { .. } => "delivered",
            ReplyOutcome::AppliedHere { .. } | ReplyOutcome::AppliedByRun { .. } => "applied",
            ReplyOutcome::Queued { .. } => "queued",
            ReplyOutcome::Dropped { .. } => "dropped",
        }
    }

    /// The same word again where there were commands to have one, under a name
    /// saying whose it is, and nothing where the envelope carried none.
    pub fn commands(&self) -> Option<&'static str> {
        if self.commands_dropped {
            return Some("dropped");
        }
        match self.outcome {
            ReplyOutcome::Answered { .. } | ReplyOutcome::Dropped { .. } => None,
            _ => Some(self.state()),
        }
    }

    /// The verdict half, whichever outcome the commands reached.
    pub fn verdict(&self) -> VerdictHalf {
        match self.outcome {
            ReplyOutcome::Answered { verdict, .. }
            | ReplyOutcome::AppliedHere { verdict, .. }
            | ReplyOutcome::AppliedByRun { verdict, .. }
            | ReplyOutcome::Queued { verdict, .. }
            | ReplyOutcome::Dropped { verdict } => verdict,
        }
    }

    /// The status the binary exits with: [`EXIT_SUCCESS`] for every receipt,
    /// a queued envelope included — entry 67 of `docs/contract-divergences.md`
    /// records why the two outcomes share it and are told apart by `state`. A
    /// refusal is an error and never a receipt, and exits [`EXIT_REFUSED`].
    pub const fn exit_code(&self) -> i32 {
        EXIT_SUCCESS
    }
}

/// Written by hand rather than derived, because every key is read off the one
/// variant and a derive would need them stored as fields that could disagree.
/// The advice is not on the wire: the receipt is the record entry 64 states.
impl serde::Serialize for Receipt {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut receipt = serializer.serialize_map(None)?;
        receipt.serialize_entry("reply", &self.reply())?;
        receipt.serialize_entry("state", self.state())?;
        if let Some(verdict) = self.verdict().word() {
            receipt.serialize_entry("verdict", verdict)?;
        }
        if let Some(commands) = self.commands() {
            receipt.serialize_entry("commands", commands)?;
        }
        if !self.notes.is_empty() {
            receipt.serialize_entry("notes", &self.notes)?;
        }
        if self.changed {
            receipt.serialize_entry("hooked", "changed")?;
        }
        receipt.end()
    }
}

/// The line `onepipeline reply` and `onepipeline attest` print: the receipt, as
/// entry 64 states it. The advice beside it is the caller's to say.
///
/// # Errors
///
/// A receipt that cannot be serialised, which none is.
pub fn render_receipt(receipt: &Receipt) -> Result<String> {
    serde_json::to_string(receipt).map_err(|e| Error::Invalid(format!("receipt: {e}")))
}

/// `onepipeline reply RUN [--correlation C]`, over the envelope's **bytes**.
///
/// Parsed and validated here, through the whole submission path the verb runs:
/// the declared author and its grants, the completion grant, the node validator
/// and the envelope reviewer the launch retained and the reviewer's bar, a local
/// apply when nothing drives the run and the durable queue with the reply
/// timeout otherwise. A refusal anywhere is an error, exiting [`EXIT_REFUSED`],
/// and never a receipt.
///
/// # Errors
///
/// A malformed envelope — read a second time, leniently, to say when a retired
/// plan field is why — and every refusal the channel, its hooks and the
/// reconciler can make.
pub fn reply(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope_json: &str,
) -> Result<Receipt> {
    reply_parsed(paths, correlation, &parse_reply(envelope_json)?)
}

/// The envelope `envelope_json` holds, as [`reply`] reads it: a launch's export
/// declaration and an envelope this schema refuses are refused here.
///
/// # Errors
///
/// [`reply`]'s malformed-envelope refusals.
pub(crate) fn parse_reply(envelope_json: &str) -> Result<Reply> {
    let text = envelope_json.trim();
    if serde_json::from_str::<serde_json::Value>(text)
        .as_ref()
        .is_ok_and(crate::boundary::launch_export_declaration)
    {
        return Err(Error::Refused(crate::boundary::LAUNCH_EXPORT_ONLY.into()));
    }

    // A reply this schema refuses is read a second time, leniently, to see
    // whether a retired plan field is why — an `add` carrying one is the same
    // planner mistake as a task carrying one, and deserves the same answer — and
    // otherwise which node it carries does not read, named as the loader names it.
    let envelope: Reply = serde_json::from_str(text).map_err(|e| {
        let lenient = serde_json::from_str::<serde_json::Value>(text).ok();
        let why = lenient
            .as_ref()
            .and_then(crate::plan::retired_field_refusal)
            .or_else(|| {
                lenient
                    .as_ref()
                    .and_then(crate::plan::unreadable_node_refusal)
            })
            .unwrap_or_else(|| e.to_string());
        Error::Refused(format!("the reply is malformed: {why}"))
    })?;
    Ok(envelope)
}

/// [`reply`] of an envelope already parsed: what is queued is `envelope` itself,
/// never bytes read again.
///
/// # Errors
///
/// Every refusal [`reply`] makes past parsing.
pub(crate) fn reply_parsed(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope: &Reply,
) -> Result<Receipt> {
    // Under `user` provenance, every text a dispatch would be shown as the user's
    // words must be in the acting session's user turns before anything is queued.
    crate::user_words::check_reply(envelope)?;
    submit(paths, correlation, envelope)
}

/// `onepipeline reply RUN [FILE] --as manager|user`: [`reply`], recording whose
/// words the envelope carries as `provenance` rather than as the envelope says.
///
/// The envelope may say it too, and then it must say the same: an envelope
/// stating one provenance while `provenance` names the other is refused, with
/// nothing queued, because which of two contradicting statements is true is not
/// this call's to guess.
///
/// # Errors
///
/// Every refusal [`reply`] makes, and the conflict above.
pub fn reply_as(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope_json: &str,
    provenance: crate::provenance::Provenance,
) -> Result<Receipt> {
    reply(paths, correlation, &stated_as(envelope_json, provenance)?)
}

/// `envelope_json` with its `provenance` set to `provenance`, or the refusal for
/// an envelope that states the other one. Text that is not a JSON object is
/// returned as it came, so the caller's own parse refuses it in its own words.
pub(crate) fn stated_as(
    envelope_json: &str,
    provenance: crate::provenance::Provenance,
) -> Result<String> {
    let Ok(serde_json::Value::Object(mut envelope)) =
        serde_json::from_str::<serde_json::Value>(envelope_json.trim())
    else {
        return Ok(envelope_json.to_owned());
    };
    if let Some(stated) = envelope.get("provenance") {
        if stated != &json!(provenance) {
            return Err(Error::Refused(format!(
                "the envelope states `\"provenance\": {stated}` and `--as` names `{provenance}`; \
                 say whose words these are once. Nothing was queued"
            )));
        }
    }
    envelope.insert("provenance".to_owned(), json!(provenance));
    Ok(serde_json::Value::Object(envelope).to_string())
}

/// `onepipeline attest RUN REF` — the shorthand for a reply carrying one
/// `attest`.
///
/// # Errors
///
/// Every refusal [`reply`] can make of the envelope this builds.
pub fn attest(paths: &RunPaths, reference: &str) -> Result<Receipt> {
    submit(
        paths,
        None,
        &Reply {
            version: Some(crate::channel::REPLY_ENVELOPE_VERSION),
            // The person who took the action, through the planner's own channel:
            // `attest` is not an op an observer may issue at all.
            author: Author::planner(),
            commands: vec![Command::Attest {
                reference: reference.to_owned(),
            }],
            ..Reply::default()
        },
    )
}

/// Validate a reply, queue it, and report which of the four true things happened.
///
/// The object [`render_receipt`] prints is stated in entry **64** of
/// `docs/contract-divergences.md` and nowhere else;
/// `channel::the_reply_receipt_names_each_half_the_envelope_carried` gates this
/// code against it.
fn submit(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope: &Reply,
) -> Result<Receipt> {
    let (submitted, offered) = driver::submit_offered(paths, correlation, envelope)?;
    let verdict = if offered.verdict_dropped {
        VerdictHalf::Dropped
    } else if offered.envelope.carries_verdict() {
        VerdictHalf::OnTheQueue
    } else {
        VerdictHalf::NotCarried
    };
    // What a hook left, from here on: the receipt describes the envelope as it
    // was queued.
    let envelope = &offered.envelope;
    let mut advice = Vec::new();
    let outcome = match submitted {
        Submitted::Dropped => ReplyOutcome::Dropped { verdict },
        Submitted::Answered { reply } => ReplyOutcome::Answered { reply, verdict },
        Submitted::AppliedHere { reply, .. } => ReplyOutcome::AppliedHere { reply, verdict },
        Submitted::AppliedByRun { reply } => ReplyOutcome::AppliedByRun { reply, verdict },
        // llmlint: ignore-block[cli_output_contract] the two outcomes this status shares are
        // told apart on stdout, by the receipt's `state`; the status answers whether the
        // envelope was accepted, which sharing it is the whole point of. Divergence 67.
        Submitted::Queued { reply } => {
            // The status cannot say what is left to happen, so the words do.
            advice.push(format!(
                "onepipeline: the edits are on run '{}'s durable command queue and have \
                 not been reconciled yet, so something has to drive the run for them to \
                 take effect: they are applied by the driver holding it, or by \
                 `onepipeline adopt {}` if nothing is driving it. They are not to be sent \
                 again — a second copy is a second edit.",
                paths.run, paths.run
            ));
            ReplyOutcome::Queued { reply, verdict }
        } // llmlint: ignore-end[cli_output_contract]
    };
    // Beside the receipt rather than in it — the receipt is a transport's answer and
    // stays exactly what it was — and only once the settle has been applied: a
    // landing settled with no release stated for it, which no probe answer will ever
    // release, is said to the person who settled it now rather than discovered later
    // from a dependent that is still waiting.
    if matches!(
        outcome,
        ReplyOutcome::AppliedHere { .. } | ReplyOutcome::AppliedByRun { .. }
    ) && envelope.commands.iter().any(|command| {
        matches!(
            command,
            Command::Settle {
                landing: Some(_),
                release: None,
                ..
            }
        )
    }) {
        // The settle is applied whatever this read finds, so a run that cannot be
        // read back now costs the advice and never the exit status the receipt has.
        // llmlint: ignore-block[changed_behavior_has_e2e] a run whose store cannot be
        // read in the instant after this process applied an edit to it is not a state an
        // invocation can put a run into; the read that succeeds is driven end to end by
        // `tests/e2e/adoption.rs`.
        match RunView::open_current(paths) {
            Ok(view) => advice.extend(crate::release::hold_warnings_for_stated_landings(
                &view.state,
                &envelope.commands,
            )),
            Err(unread) => advice.push(format!(
                "onepipeline: the settle was applied, and whether its landing has a release \
                 baseline could not be asked, because the run could not be read back: {unread}"
            )),
        } // llmlint: ignore-end[changed_behavior_has_e2e]
    }
    let notes = note_verdicts(paths, &envelope.commands, outcome);
    Ok(Receipt {
        outcome,
        advice,
        notes,
        changed: offered.changed,
        commands_dropped: offered.commands_dropped,
    })
}

/// What a receipt says of each node a note of `commands` named — see
/// [`Receipt::notes`]: read off the answer the run's reconciler gave the
/// envelope, and `applied` for every note this process applied itself, which
/// reached its node's conversation or was carried to its next dispatch before
/// the receipt was written. Nothing for an envelope with no answer yet.
fn note_verdicts(
    paths: &RunPaths,
    commands: &[Command],
    outcome: ReplyOutcome,
) -> std::collections::BTreeMap<String, crate::channel::CommandVerdict> {
    use crate::channel::CommandVerdict;
    let mut notes = std::collections::BTreeMap::new();
    if !commands
        .iter()
        .any(|command| matches!(command, Command::Note { .. }))
    {
        return notes;
    }
    let verdicts: Vec<CommandVerdict> = match outcome {
        ReplyOutcome::AppliedByRun { reply, .. } => crate::channel::ChannelState::new(paths)
            .outcome_of(reply)
            .map(|answer| answer.results.iter().map(|result| result.outcome).collect())
            .unwrap_or_default(),
        ReplyOutcome::AppliedHere { .. } => vec![CommandVerdict::Applied; commands.len()],
        ReplyOutcome::Answered { .. }
        | ReplyOutcome::Queued { .. }
        | ReplyOutcome::Dropped { .. } => Vec::new(),
    };
    for (command, verdict) in commands.iter().zip(verdicts) {
        if let Command::Note { id, .. } = command {
            let word = notes.entry(id.clone()).or_insert(verdict);
            if verdict == CommandVerdict::Queued {
                *word = verdict;
            }
        }
    }
    notes
}

/// What `onepipeline surface` queued.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Surfaced {
    /// The surface's id in the channel, or `0` where a hook dropped it or
    /// rerouted it.
    pub surface: u64,
    /// What became of it.
    pub state: SurfaceState,
}

/// What a surface offered through a verb became.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceState {
    /// On the channel.
    Queued,
    /// A hook dropped it: the channel holds nothing of it.
    Dropped,
    /// A hook sent it to another queue.
    Rerouted,
}

impl SurfaceState {
    /// The word the verb prints.
    const fn word(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Dropped => "dropped",
            Self::Rerouted => "rerouted",
        }
    }
}

/// What a surface offer becomes for the two verbs that print it: a hook's refusal
/// is the verb's, and what was dropped or rerouted names no id.
pub(crate) fn surfaced_of(offer: crate::channel::SurfaceOffer) -> Result<Surfaced> {
    use crate::channel::SurfaceOffer;
    match offer {
        SurfaceOffer::Queued(queued) => Ok(Surfaced {
            surface: queued.id,
            state: SurfaceState::Queued,
        }),
        SurfaceOffer::Dropped { .. } => Ok(Surfaced {
            surface: 0,
            state: SurfaceState::Dropped,
        }),
        SurfaceOffer::Elsewhere => Ok(Surfaced {
            surface: 0,
            state: SurfaceState::Rerouted,
        }),
        SurfaceOffer::Refused(reason) => Err(Error::Refused(reason)),
    }
}

/// `onepipeline surface RUN --kind KIND --message TEXT`: raise a surface to the
/// planner.
///
/// What it is about, and what raised it, are two facts: a check-in is the
/// scheduled member's own, and a finding raised here is advice like any other.
/// Neither is a request, so neither blocks a subtree.
///
/// # Errors
///
/// A message with nothing in it once trimmed, and a channel that refuses the
/// push.
pub fn surface(paths: &RunPaths, kind: SurfaceKind, message: String) -> Result<Surfaced> {
    let message = message.trim().to_owned();
    if message.is_empty() {
        return Err(Error::Refused(
            "a surface carries what it has to say and this one carried nothing".to_owned(),
        ));
    }
    // The publication boundary, before anything is queued: a check-in or a finding is text
    // addressed to no node, which a public node may yet be shown.
    let view = crate::views::RunView::open(paths)?;
    crate::boundary::guard(&view.state, &json!({ "message": message }))?;
    let source = if kind.as_str() == SurfaceKind::CHECK_IN {
        crate::channel::source::CHECK_IN
    } else {
        crate::channel::source::PROPOSAL
    };
    let message_offered = message.clone();
    let offer = ChannelState::of_paths(paths)?.push_checked(
        Surface {
            domain: crate::sealed::send::stamped(),
            id: 0,
            kind: kind.as_str().to_string(),
            message,
            source: source.to_string(),
            // Neither is a request: a check-in update and a finding raised at this
            // verb are reports, and never hold a subtree back waiting for a
            // decision. A finding that means to stop one says so through the
            // envelope's `finding` op, which carries `blocking`.
            blocking: false,
            queued_at: crate::sys::now_millis(),
            abandoned: false,
            // Raised by a call that answers its caller and is gone, so there is no
            // listener to name and none to come back: nothing abandons this and
            // nothing adopts it.
            asker: None,
            workstream: None,
            correlation: None,
            declined_ruling: None,
        },
        |changed| {
            // llmlint: ignore[changed_behavior_has_e2e] this is the same `boundary::guard` the surface met before the hooks, held end to end by `tests/e2e/publication_boundary.rs`; a hook rewriting a surface into a boundary violation is that path over changed input.
            crate::boundary::guard(&view.state, &json!({ "message": changed.get("message") }))
        },
    )?;
    let mut journal = Journal::open(paths);
    if let crate::channel::SurfaceOffer::Dropped { hook, .. } = &offer {
        crate::engine::record_surface_dropped(
            paths,
            &mut journal,
            &Surface {
                domain: crate::sealed::send::stamped(),
                id: 0,
                kind: kind.as_str().to_string(),
                message: message_offered,
                source: source.to_string(),
                blocking: false,
                queued_at: crate::sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: None,
                correlation: None,
                declined_ruling: None,
            },
            &crate::payload::SurfaceDropCause::Dropped { hook: hook.clone() },
        )?;
    }
    let surfaced = surfaced_of(offer.clone())?;
    let crate::channel::SurfaceOffer::Queued(queued) = offer else {
        return Ok(surfaced);
    };
    crate::engine::record_surface_queued(paths, &mut journal, &queued, &queued.message, &[])?;
    Ok(surfaced)
}

/// `onepipeline decline-ruling RUN --ruling REF [FILE]`: decline a manager's
/// ruling with a reason, raising one non-blocking surface of kind
/// [`SurfaceKind::DECLINED_RULING`] that carries what was declined as the typed
/// [`DeclinedRuling`](crate::channel::DeclinedRuling) record.
///
/// The engine acts on the surface no further: it is a report to the manager,
/// who may take it to the user. A user's ruling binds, so it cannot be declined.
///
/// # Errors
///
/// [`Error::Refused`], with nothing appended, for a reason with nothing in it
/// once trimmed, a reference the run does not know, a ruling that is the user's,
/// and a channel that refuses the push.
pub fn decline_ruling(paths: &RunPaths, ruling: &str, reason: &str) -> Result<Surfaced> {
    let reason = reason.trim().to_owned();
    if reason.is_empty() {
        return Err(Error::Refused(
            "a declined ruling carries the reason it was declined, and this one carried none; \
             nothing was appended"
                .to_owned(),
        ));
    }
    let ruling = ruling.trim().to_owned();
    let resolved = crate::ruling::resolve(paths, &ruling)?;
    if resolved.provenance != crate::provenance::Provenance::Manager {
        return Err(Error::Refused(format!(
            "ruling `{ruling}` is the user's, relayed by the manager: a user's ruling binds and \
             cannot be declined. Raise what is wrong with it through `onepipeline ask` instead; \
             nothing was appended"
        )));
    }
    let view = crate::views::RunView::open(paths)?;
    let declined = crate::channel::DeclinedRuling {
        node: resolved.node,
        ruling,
        provenance: resolved.provenance,
        kind: resolved.kind,
        reply: resolved.reply,
        text: resolved.text,
        reason,
    };
    let kind_word = match declined.kind {
        crate::channel::RulingKind::Note => "note",
        crate::channel::RulingKind::Amendment => "amendment",
        crate::channel::RulingKind::Answer => "answer to its question",
    };
    let message = format!(
        "node '{}' declined the manager's {kind_word} (ruling `{}`, reply {}).\n\nThe ruling:\n{}\n\n\
         Why it was declined:\n{}",
        declined.node, declined.ruling, declined.reply, declined.text, declined.reason
    );
    let surface = Surface {
        domain: crate::sealed::send::stamped(),
        id: 0,
        kind: SurfaceKind::DECLINED_RULING.to_owned(),
        message,
        source: crate::channel::source::PROPOSAL.to_owned(),
        // A report to the manager rather than a request: it holds nothing.
        blocking: false,
        queued_at: crate::sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(declined.node.clone()),
        correlation: None,
        declined_ruling: Some(declined),
    };
    // The publication boundary, as every surface meets it — over the typed record
    // as well as the message, since a reader takes its facts from the record.
    crate::boundary::guard(
        &view.state,
        &json!({ "message": surface.message, "declined_ruling": surface.declined_ruling }),
    )?;
    let offer = ChannelState::of_paths(paths)?.push_checked(surface.clone(), |changed| {
        // llmlint: ignore[changed_behavior_has_e2e] this is the same `boundary::guard` the decline met before the hooks, held end to end by `tests/e2e/publication_boundary.rs`'s decline journey; a hook rewriting a surface into a boundary violation is that path over changed input, as `surface` above says of its own.
        crate::boundary::guard(
            &view.state,
            &json!({
                "message": changed.get("message"),
                "declined_ruling": changed.get("declined_ruling"),
            }),
        )
    })?;
    let mut journal = Journal::open(paths);
    if let crate::channel::SurfaceOffer::Dropped { hook, .. } = &offer {
        crate::engine::record_surface_dropped(
            paths,
            &mut journal,
            &surface,
            &crate::payload::SurfaceDropCause::Dropped { hook: hook.clone() },
        )?;
    }
    let surfaced = surfaced_of(offer.clone())?;
    let crate::channel::SurfaceOffer::Queued(queued) = offer else {
        return Ok(surfaced);
    };
    crate::engine::record_surface_queued(paths, &mut journal, &queued, &queued.message, &[])?;
    Ok(surfaced)
}

/// The line `onepipeline surface` prints.
pub fn render_surfaced(surfaced: &Surfaced) -> String {
    json!({"surface": surfaced.surface, "state": surfaced.state.word()}).to_string()
}

/// Who is stopping a run, and whether they may stop one they do not own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopRequest<'a> {
    /// The session acting. Passed in, never read from the environment here:
    /// the binary reads `ONEPIPELINE_LAUNCHER_SESSION` and passes it.
    pub session: &'a str,
    /// Stop a run another session owns, naming the owner.
    // llmlint: ignore[invalid_states_unrepresentable] the flag the contract fixes for this
    // request — `StopRequest { session, force }`, which `ui-api` and `aio-adopt` are written
    // against — and the one the CLI parses (`--force`); the two answers it has are the two
    // the verb has, and a named enum over them would be that boolean under another name.
    pub force: bool,
}

/// What `onepipeline stop` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// The run.
    pub run: String,
    /// Who owned it, as the stop journalled it.
    pub owner: String,
    /// Whether the stop overrode another session's ownership.
    pub forced: bool,
    /// What the teardown established, as journalled on `run-stopped`.
    pub teardown: StopTeardown,
    /// Whether the run is stopped: every process it named was reached, or none
    /// was left to reach. A teardown that was not clean is journalled and is
    /// **not** a stop — the run is still running — and [`refusal`](Self::refusal)
    /// says so.
    // llmlint: ignore[invalid_states_unrepresentable] derivable from `teardown`, and the
    // contract fixes it as a field — `Stopped { run, owner, forced, teardown, clean }` is
    // what the downstream nodes read — so it is written from the teardown in the one place a
    // `Stopped` is built, `driver::stop_run`, and nothing else assembles one. `forced` is
    // independent of both: it says whose run was stopped, not how the teardown went.
    pub clean: bool,
}

impl Stopped {
    /// The status the binary exits with: [`EXIT_SUCCESS`] for a clean stop and
    /// [`EXIT_REFUSED`] otherwise.
    pub const fn exit_code(&self) -> i32 {
        if self.clean {
            EXIT_SUCCESS
        } else {
            EXIT_REFUSED
        }
    }

    /// Why this was not a stop, for a teardown that was not clean, in the words
    /// the binary refuses with. `None` for a clean stop.
    ///
    /// Each teardown says something different because it leaves the operator in
    /// a different place: a host that gave no answer is a stop to run again, and
    /// a tree that refused this user's signal is one to end as the user that
    /// owns it.
    pub fn refusal(&self) -> Option<String> {
        teardown_refusal(&self.run, self.teardown)
    }
}

/// Why a teardown that was not clean is not a stop, in the words the binary
/// refuses with.
///
/// Apart from [`Stopped::refusal`] because two verbs report one teardown —
/// `stop`, which is what this is, and `shutdown`, whose report says the teardown
/// in `stop`'s own words rather than in a second wording of the same six
/// outcomes. A `Stopped` is assembled in exactly one place, `driver::stop_run`,
/// and this is how the other reader reaches the sentences without assembling
/// one.
///
/// Each teardown says something different because it leaves the operator in a
/// different place: a host that gave no answer is a stop to run again, and a
/// tree that refused this user's signal is one to end as the user that owns it.
pub(crate) fn teardown_refusal(run: &str, teardown: StopTeardown) -> Option<String> {
    match teardown {
        StopTeardown::NotAttempted => Some(format!(
            "run '{run}' was not stopped: this host gave no answer its tree could be \
             read from — no process listing, or nothing that says whether a pid it \
             recorded is still the process it named, each said above — so the \
             processes the run started could not be found, and ending its driver \
             alone would have orphaned them. The run is untouched — run \
             `onepipeline stop {run}` again once this host answers"
        )),
        StopTeardown::PartlySignalled => Some(format!(
            "run '{run}' was only partly stopped: part of its process tree was \
             signalled and at least one process in it is still running — one this \
             session could not signal, or one that took the ask and stayed. Find it \
             in this host's process list and end it as the user that owns it"
        )),
        StopTeardown::IdentityDeclined => Some(format!(
            "run '{run}' was not stopped: live processes were found, but every recorded \
             identity disagreed with the process now holding its pid, so none was safe \
             to signal. This is distinct from a run with nothing left to stop; inspect \
             the declined claims above and retry only after correcting the run records"
        )),
        // llmlint: ignore-block[changed_behavior_has_e2e] this arm has no journey and
        // cannot have one: reaching it takes a run every process of which refuses this
        // user's signal, and a process this user may not signal is not a thing for a
        // suite to go and make — the same reason `sys::established` is a fold driven
        // from the answers a round of signalling gives rather than from signals. What the
        // arm is built from is proved there, at
        // `a_teardown_refused_by_everything_it_aimed_at_reports_no_signal_at_all` and
        // `a_stop_that_could_signal_nothing_it_aimed_at_says_so`; every other outcome
        // this match renders is driven end to end in `tests/e2e/driver.rs`.
        StopTeardown::Refused => Some(format!(
            "run '{run}' was not stopped: its process tree was found and every \
             process in it refused this session's signal, so nothing was signalled \
             and all of it is still running. Running `onepipeline stop {run}` again \
             as this user will be refused the same way — find the tree in this \
             host's process list and end it as the user that owns it"
        )), // llmlint: ignore-end[changed_behavior_has_e2e]
        StopTeardown::Signalled | StopTeardown::NothingToStop | StopTeardown::Elsewhere => None,
    }
}

/// `onepipeline stop RUN [--force]`: end a run and its whole dispatch tree.
///
/// Refuses a run another session owns with [`Error::NotOwned`] unless forced,
/// and a forced stop journals the owner it overrode. Every teardown that reached
/// the run is journalled as `run-stopped`; only a clean one releases what the run
/// claimed and fires the run's stop hook.
///
/// # Errors
///
/// [`Error::NotOwned`] for a run another session owns, and [`Error::Refused`]
/// where this build cannot establish what the run is running — nothing is
/// signalled and nothing is recorded on that path.
pub fn stop(paths: &RunPaths, request: StopRequest<'_>) -> Result<Stopped> {
    driver::stop_run(paths, request.session, request.force)
}

/// The line `onepipeline stop` prints for a clean stop. `teardown` qualifies
/// `stopped`: the ledger record is what stops a run, and it is written either
/// way.
pub fn render_stopped(stopped: &Stopped) -> String {
    json!({
        "run_id": stopped.run,
        "stopped": true,
        "owner": stopped.owner,
        journal::STOP_TEARDOWN: stopped.teardown,
    })
    .to_string()
}

/// `onepipeline shutdown [RUN] [--mine] [--host]`: end the running work on this
/// host the way a person would want it ended.
///
/// Per run: nothing new starts, every live dispatch is asked to stop with the
/// lever a `cancel` already pulls, the grace is waited out, whatever is still
/// standing and then the run's own driver are ended the way `stop` ends them,
/// and every branch the run's records name is put on its identity's origin with
/// `onevcs::preserve`. The pushes are attempted whether or not the teardown
/// ended everything.
///
/// **It is not a stop.** No `run-stopped` is journalled and no run-end hook
/// fires: the run has not ended, nothing is parked or settled, nothing is
/// written back to the plan store, and `onepipeline adopt RUN` picks it up
/// again. What it journals instead is one `dispatch-stopped` per live dispatch
/// and one `host-shutdown` per run.
///
/// # Errors
///
/// [`Error::NotOwned`] for a run another session owns under the two scopes that
/// keep `stop`'s ownership rule — `--host` deliberately does not keep it — and
/// [`Error::NoSuchRun`] for a run id this root does not hold, each refused
/// before anything is signalled. A run whose dispatch registry cannot be read
/// is reported rather than refused: its teardown is `not-attempted`, which is
/// the exit status's refusal, and its branches are still pushed.
pub fn shutdown(root: &Path, request: ShutdownRequest) -> Result<Shutdown> {
    crate::shutdown::shutdown(root, request)
}

/// The report `onepipeline shutdown` prints.
pub fn render_shutdown(shutdown: &Shutdown) -> String {
    crate::shutdown::render_shutdown(shutdown)
}

/// The program a detached adoption retains as the run's driver, and its
/// arguments, exactly as they will be spawned — nothing is appended.
///
/// The binary passes itself with `["drive-run", RUN, "--adopt"]`; an embedding
/// program carrying a hidden driver verb of its own passes that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retain {
    /// The executable.
    pub program: PathBuf,
    /// Its arguments, in order.
    pub args: Vec<String>,
}

/// How a run is adopted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adopt {
    /// This process drives the run until it settles, as `adopt` does.
    Attached,
    /// A retained process drives it, as `adopt --detach` does: validated and
    /// displaced here, then `program args…` spawned in a process group of its
    /// own with stdin null and stdout and stderr on the run's driver log, and
    /// waited for until it has claimed the run.
    Detached(Retain),
}

/// What `onepipeline adopt` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adopted {
    /// This process drove the run to where it settled.
    Attached {
        /// The run.
        run: String,
        /// How it settled.
        settlement: Settlement,
    },
    /// A retained driver has claimed the run.
    Detached {
        /// The run.
        run: String,
        /// The driver's pid.
        pid: u32,
    },
}

impl Adopted {
    /// The status the binary exits with: the settlement's for an attached
    /// adoption, [`EXIT_SUCCESS`] for a detached one that claimed the run.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Attached { settlement, .. } => settlement.exit_code(),
            Self::Detached { .. } => EXIT_SUCCESS,
        }
    }
}

/// `onepipeline adopt RUN [--attach|--detach]`: attach a fresh driver to a run
/// whose ledger is intact.
///
/// Both refuse for the same reasons and refuse here, before anything is
/// written: a run another session owns ([`Error::NotOwned`]), and a run
/// something is still driving — `PARKED` among them, a live driver gone quiet. A
/// run the liveness verdict has called undriven is taken over, ending a driver a
/// recorded stop names politely first.
///
/// # Errors
///
/// Those refusals; a lock that cannot be taken; and, detached, a retained
/// driver that did not claim the run, with what it said in its log.
pub fn adopt(paths: &RunPaths, how: Adopt) -> Result<Adopted> {
    adopt_with_writeback_item_budget(paths, how, None)
}

/// Adopt a run, optionally replacing its persisted per-item write-back budget.
///
/// Naming no budget keeps the recorded value. Zero is refused before any write.
/// The environment is never consulted during adoption.
///
/// # Errors
///
/// The refusals of [`adopt`], and a zero budget.
pub fn adopt_with_writeback_item_budget(
    paths: &RunPaths,
    how: Adopt,
    budget: Option<u64>,
) -> Result<Adopted> {
    if budget == Some(0) {
        return Err(Error::Refused(crate::writeback::refused_zero_budget(
            "--writeback-item-budget",
        )));
    }
    Ok(match how {
        Adopt::Attached => Adopted::Attached {
            run: paths.run.clone(),
            settlement: driver::adopt_attached(paths, budget, &mut |_, _| {})?,
        },
        Adopt::Detached(retain) => Adopted::Detached {
            run: paths.run.clone(),
            pid: driver::adopt_detached(paths, &retain, budget)?,
        },
    })
}

/// The line `onepipeline adopt` prints: the settlement of an attached
/// adoption, or the run, the driver's pid and the two verbs that reach it for a
/// detached one — one shape for both detaching verbs, so `--detach` means on
/// `adopt` exactly what it means on `start`.
pub fn render_adopted(adopted: &Adopted) -> String {
    match adopted {
        Adopted::Attached { run, settlement } => settlement.line(run),
        Adopted::Detached { run, pid } => driver::announce_launch(run, *pid),
    }
}

/// `onepipeline drive-run RUN [--adopt]` — the body of the hidden retained
/// driver verb, published so an embedding binary can be its own detached
/// driver.
///
/// The same loop an attached launch runs in-process: it takes the ownership
/// lock, claims the run in the launch record, launches the observer graph the
/// run declares inside its own process tree, and drives the run until it
/// settles, answering the code a driver exits with — `0` for a complete graph
/// and `1` for one that settled unfinished. [`Retained::Adopting`] records the
/// adoption under the lock first. Whoever carries the verb calls
/// `agentgraph::speaks_this_cli` on its own executable first, as the binary's
/// `run` does.
///
/// # Errors
///
/// A lock another driver holds, a ledger that cannot be read, and an observer
/// graph that refuses to start.
pub fn drive_run(paths: &RunPaths, retained: Retained) -> Result<i32> {
    driver::drive_run(paths, retained)
}

/// `template list`: every registered name — [`BUILT_IN`](crate::templates::BUILT_IN) first,
/// then the host's in name order — with its role, its description, and the layer and file
/// it resolves to now, or none where no layer supplies it.
///
/// # Errors
///
/// A registration the host root holds that this build refuses, and a single `--repository`
/// whose checkout cannot be resolved.
pub fn template_list(options: &TemplateOptions) -> Result<TemplateList> {
    let registry = templates::Registry::load(options.template_root.as_deref())?;
    let checkout = templates::verb_checkout(options)?;
    let search = templates::Search {
        explicit: None,
        repo: Some(&checkout),
        root: options.template_root.as_deref(),
    };
    let mut listed = Vec::with_capacity(registry.names().len());
    for registered in registry.names() {
        // No layer supplying the name is what a null layer says; a layer's file that is there
        // and cannot be read is refused, as `resolve` refuses it.
        let (layer, path) = match templates::locate(&registered.name, search) {
            Ok((layer, path)) => (Some(layer), path),
            Err(Error::Refused(_)) => (None, None),
            Err(other) => return Err(other),
        };
        listed.push(ListedTemplate {
            name: registered.name.clone(),
            role: registered.role(),
            description: registered.description.clone(),
            layer,
            path,
            plan_output: registered.renders.is_plan_output(),
        });
    }
    Ok(TemplateList {
        registration: registry.file(),
        templates: listed,
    })
}

/// What `template list` prints: one line per name, or with `json` the whole list as one
/// object.
///
/// # Errors
///
/// Only a list that does not serialise, which a well-formed one always does.
pub fn render_template_list(list: &TemplateList, json: bool) -> Result<String> {
    if json {
        return to_json(list);
    }
    Ok(list
        .templates
        .iter()
        .map(|listed| {
            let at = match (listed.layer, &listed.path) {
                (Some(layer), Some(path)) => format!("{layer} {}", path.display()),
                (Some(layer), None) => layer.to_string(),
                (None, _) => "no layer supplies it".to_owned(),
            };
            let output = if listed.plan_output {
                " (plan output)"
            } else {
                ""
            };
            format!(
                "{} [{}]{output} {at}: {}",
                listed.name, listed.role, listed.description
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// `template resolve <NAME>`: the name resolved through its layers — explicit, repository,
/// host, built-in — and stated as `onetaskgraph`'s loader document.
///
/// # Errors
///
/// `template <name> is not registered`, `no template for <name>` naming every path
/// searched, and a chain that does not load, each naming the layer and file.
pub fn template_resolve(name: &str, options: &TemplateOptions) -> Result<ResolvedTemplate> {
    let registry = templates::Registry::load(options.template_root.as_deref())?;
    let checkout = templates::verb_checkout(options)?;
    let explicit = templates::verb_explicit(options);
    templates::resolve(
        &registry,
        name,
        templates::Search {
            explicit: explicit.as_deref(),
            repo: Some(&checkout),
            root: options.template_root.as_deref(),
        },
    )
    .map(|resolution| resolution.stated)
}

/// What `template resolve` prints: where the name resolved and its digest, or with `json`
/// the loader document itself.
///
/// # Errors
///
/// Only a document that does not serialise, which a well-formed one always does.
pub fn render_template_resolved(resolved: &ResolvedTemplate, json: bool) -> Result<String> {
    if json {
        return to_json(resolved);
    }
    let at = match &resolved.path {
        Some(path) => format!("{} layer, {}", resolved.layer, path.display()),
        None => format!("{} layer", resolved.layer),
    };
    Ok(format!(
        "{} [{}]: {at}\ndigest: {}",
        resolved.name, resolved.role, resolved.digest
    ))
}

/// `template check <NAME>`: C6a on the resolved template; with a rendering, C6b on it for a
/// role-`task` name; with a stored item, C6b for a role-`task` name and C7's three checks.
/// It writes nothing anywhere.
///
/// # Errors
///
/// [`Error::Refused`] naming the rule broken and where: the layer and file for the
/// template, the rendering, or the item — and every refusal of [`template_resolve`].
pub fn template_check(
    name: &str,
    options: &TemplateOptions,
    check: &TemplateCheck,
) -> Result<TemplateChecked> {
    let registry = templates::Registry::load(options.template_root.as_deref())?;
    let checkout = templates::verb_checkout(options)?;
    let explicit = templates::verb_explicit(options);
    let search = templates::Search {
        explicit: explicit.as_deref(),
        repo: Some(&checkout),
        root: options.template_root.as_deref(),
    };
    let resolution = templates::resolve(&registry, name, search)?;
    templates::validate(&resolution).map_err(|rule| {
        Error::Refused(format!("template {name} ({}): {rule}", resolution.whence()))
    })?;
    let role = resolution.stated.role;
    let checked = match check {
        TemplateCheck::Template => templates::Checked::Template,
        TemplateCheck::Rendering(text) => {
            if role == templates::Role::Task {
                templates::check_rendering(text).map_err(|rule| {
                    Error::Refused(format!("template {name}: the rendering: {rule}"))
                })?;
            }
            templates::Checked::Rendering
        }
        TemplateCheck::Item(id) => {
            let qualified: crate::taskgraph::QualifiedId = id.parse()?;
            let stored = crate::taskgraph::Store::discovered()?.item(
                &qualified,
                match role {
                    templates::Role::Task => crate::taskgraph::StoredKind::Task,
                    templates::Role::Document => crate::taskgraph::StoredKind::Document,
                    templates::Role::Project => crate::taskgraph::StoredKind::Project,
                },
            )?;
            let refused = |why: &str| Error::Refused(format!("item {id}: {why}"));
            if role == templates::Role::Task {
                templates::check_rendering(&stored.content).map_err(&refused)?;
            }
            templates::check_rendered(
                &registry,
                explicit.as_deref(),
                options.template_root.as_deref(),
                || Ok(checkout.clone()),
                role,
                Some(name),
                &templates::Stored {
                    qualified: &qualified,
                    metadata: &stored.metadata,
                    content: &stored.content,
                },
            )
            .map_err(|why| refused(&why))?;
            templates::Checked::Item(qualified.as_str().to_owned())
        }
    };
    Ok(TemplateChecked {
        name: resolution.stated.name,
        role,
        layer: resolution.stated.layer,
        path: resolution.stated.path,
        digest: resolution.stated.digest,
        checked,
    })
}

/// What `template check` prints when everything it was asked about passed.
pub fn render_template_checked(checked: &TemplateChecked) -> String {
    let at = match &checked.path {
        Some(path) => format!("{} layer, {}", checked.layer, path.display()),
        None => format!("{} layer", checked.layer),
    };
    let mut line = format!("template {} [{}]: ok ({at})", checked.name, checked.role);
    match &checked.checked {
        templates::Checked::Template => {}
        templates::Checked::Rendering => line.push_str("; rendering: ok"),
        templates::Checked::Item(item) => line.push_str(&format!("; item {item}: ok")),
    }
    line
}

/// `plan outputs <PROJECT>`: every output of the plan — each document the linked store files
/// under the project whose provenance names a name the host root registers with `plan_output:
/// true` — by ascending qualified id, with every attestation of a kind its metadata records and
/// the state the store's own document attestation check answers for it.
/// A review `plan review` recorded against the plan as it no longer stands answers `void` with
/// `plan-changed`, and one recorded before reviews bound an image's bytes, of a document
/// referencing a local image, with `images-unbound`. A host root registering no output answers
/// none.
///
/// # Errors
///
/// A registration the host root holds that this build refuses, a project id that is not
/// qualified, a project the store cannot read, a plan-output name no layer supplies, and an
/// attestation check the store cannot answer — a hosted document holding two approval comments of
/// one kind among them.
pub fn plan_outputs(
    project: &str,
    options: &TemplateOptions,
) -> Result<crate::templates::PlanOutputs> {
    crate::planoutputs::list(project, options, None)
}

/// [`plan_outputs`], also checking each of `kinds` on every output — a record its source holds
/// only as an approval comment included — and holding each to the review bar `bar` bound to the
/// plan's current digest, as `plan review` records it: `void` with `bar-moved` when it was
/// recorded under another review bar, and with `plan-changed` when only the plan has changed.
///
/// # Errors
///
/// As [`plan_outputs`], and no kind, or a kind or bar no attestation can carry.
pub fn plan_outputs_under(
    project: &str,
    options: &TemplateOptions,
    kinds: &[&str],
    bar: &str,
) -> Result<crate::templates::PlanOutputs> {
    crate::planoutputs::list(project, options, Some((kinds, bar)))
}

/// One value as the pretty JSON the `template` verbs print under `--json`.
fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map_err(|error| Error::Invalid(format!("the answer does not serialise: {error}")))
}

/// The removal or conservative refusal of `onepipeline scratch discard RUN`.
#[derive(Debug)]
pub struct ScratchDiscard {
    pub(crate) outcome: crate::scratch::DiscardOutcome,
}

impl ScratchDiscard {
    /// Zero for removal (including no scratch), one for partial failure, two for refusal.
    pub fn exit_code(&self) -> i32 {
        self.outcome.exit_code()
    }
}

/// Remove only the dispatch scratch of an ended, undriven run named under `root`.
///
/// Unknown or path-like names, non-ended runs, live drivers and a symlink scratch root
/// are refused without deletion. Links within scratch are removed without following them.
///
/// # Errors
///
/// A run's store cannot be read, its handover cannot be held, or its removal cannot be journalled.
pub fn scratch_discard(root: &Path, run: &str) -> Result<ScratchDiscard> {
    Ok(ScratchDiscard {
        outcome: crate::scratch::discard(root, run)?,
    })
}

/// The removal report on stdout, empty for a refusal.
pub fn render_scratch_discard(discarded: &ScratchDiscard) -> String {
    discarded.outcome.stdout()
}

/// The refusal or each directory removal failure on stderr, empty for complete removal.
pub fn render_scratch_discard_errors(discarded: &ScratchDiscard) -> String {
    discarded.outcome.stderr()
}

/// Receipt for one explicitly requested review discovery pass.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum ReviewReceipt {
    /// The single writer completed discovery.
    Performed {
        /// A host read failed after successful reads were journalled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The drafts whose check verdict is still owed by a later trigger's read.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outstanding: Vec<String>,
    },
    /// The request is durable and the driver has not yet answered.
    Requested {
        /// Its durable command queue id.
        request: u64,
    },
}

impl From<crate::trigger::Answered> for ReviewReceipt {
    fn from(answered: crate::trigger::Answered) -> Self {
        match answered {
            crate::trigger::Answered::Performed { error, outstanding } => {
                Self::Performed { error, outstanding }
            }
            crate::trigger::Answered::Requested(request) => Self::Requested { request },
        }
    }
}

/// Readjust a run's drafts, then discover their feedback, starting no work from it.
///
/// Readjusts first: the run's drafts are read where they stand on the host, in one
/// batched read per repository and root, and what that read found is recorded before
/// discovery reads each draft's feedback out of the same read. Bringing the drafts a
/// landing moved onto their placement follows: a run something drives does it in its
/// loop, and on a run nothing drives this call drives the run until those settle.
///
/// # Errors
/// An unknown run, another session's undriven run, or a ledger/channel refusal.
/// A host read failure is carried by the performed receipt.
pub fn review(
    paths: &RunPaths,
    session: &str,
    timeout: std::time::Duration,
) -> Result<ReviewReceipt> {
    crate::trigger::requested(paths, session, timeout, crate::trigger::Asked::Review)
        .map(ReviewReceipt::from)
}

/// The drafts a receipt says still owe their verdict, as a clause of its line.
fn outstanding_clause(outstanding: &[String]) -> String {
    if outstanding.is_empty() {
        String::new()
    } else {
        format!("; check verdict outstanding: {}", outstanding.join(", "))
    }
}

/// Render the review receipt as one document or one terminal line.
///
/// # Errors
/// A receipt that could not be serialized.
pub fn render_review(receipt: &ReviewReceipt, json: bool) -> Result<String> {
    if json {
        to_json(receipt)
    } else {
        Ok(match receipt {
            ReviewReceipt::Performed {
                error: None,
                outstanding,
            } => format!("review performed{}", outstanding_clause(outstanding)),
            ReviewReceipt::Performed {
                error: Some(error),
                outstanding,
            } => format!("review failed: {error}{}", outstanding_clause(outstanding)),
            ReviewReceipt::Requested { request } => format!("review requested ({request})"),
        })
    }
}

impl ReviewReceipt {
    /// Success or a durable request exits 0; a performed pass with a host failure exits 1.
    pub const fn exit_code(&self) -> i32 {
        match self {
            Self::Performed { error: Some(_), .. } => 1,
            _ => 0,
        }
    }
}

/// Receipt for one explicitly requested readjustment.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum ReadjustReceipt {
    /// The single writer read the drafts and readjusted them.
    Performed {
        /// A repository's standings read failed; its drafts were left as they were.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The drafts whose check verdict is still owed by a later trigger's read.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outstanding: Vec<String>,
    },
    /// The request is durable and the driver has not yet answered.
    Requested {
        /// Its durable command queue id.
        request: u64,
    },
}

impl From<crate::trigger::Answered> for ReadjustReceipt {
    fn from(answered: crate::trigger::Answered) -> Self {
        match answered {
            crate::trigger::Answered::Performed { error, outstanding } => {
                Self::Performed { error, outstanding }
            }
            crate::trigger::Answered::Requested(request) => Self::Requested { request },
        }
    }
}

/// Readjust a run's drafts onto what has landed on the host, surfacing no comment.
///
/// Every draft is read in one batched standings read per repository and root; each
/// landing, absorption and close is recorded, every draft a landing moved is brought
/// onto its placement and its change request moved after its push, and each deferred
/// verdict is read. A run something drives is asked through its driver; one nothing
/// drives is readjusted under its lock.
///
/// # Errors
/// An unknown run, another session's undriven run, or a ledger/channel refusal.
/// A host read failure is carried by the performed receipt.
pub fn readjust(
    paths: &RunPaths,
    session: &str,
    timeout: std::time::Duration,
) -> Result<ReadjustReceipt> {
    crate::trigger::requested(paths, session, timeout, crate::trigger::Asked::Readjust)
        .map(ReadjustReceipt::from)
}

/// Render the readjust receipt as one document or one terminal line.
///
/// # Errors
/// A receipt that could not be serialized.
pub fn render_readjust(receipt: &ReadjustReceipt, json: bool) -> Result<String> {
    if json {
        to_json(receipt)
    } else {
        Ok(match receipt {
            ReadjustReceipt::Performed {
                error: None,
                outstanding,
            } => format!("readjust performed{}", outstanding_clause(outstanding)),
            ReadjustReceipt::Performed {
                error: Some(error),
                outstanding,
            } => format!(
                "readjust failed: {error}{}",
                outstanding_clause(outstanding)
            ),
            ReadjustReceipt::Requested { request } => format!("readjust requested ({request})"),
        })
    }
}

impl ReadjustReceipt {
    /// Success or a durable request exits 0; a performed readjustment with a failed
    /// host read exits 1.
    pub const fn exit_code(&self) -> i32 {
        match self {
            Self::Performed { error: Some(_), .. } => 1,
            _ => 0,
        }
    }
}

/// Validated label keys, values and groups, and the typed overlay document.
pub use crate::labels::{
    LabelAuthor, LabelGroup, LabelKey, LabelOverlay, LabelTimestamp, LabelValue, RunGroup,
};

/// A whole replacement of the run's label overlay; launch metadata is immutable.
pub struct LabelRequest<'a> {
    /// Validated labels to overlay.
    pub labels: &'a std::collections::BTreeMap<LabelKey, LabelValue>,
    /// Launch keys to remove before overlaying labels.
    pub unlabel: &'a [LabelKey],
    /// Preserve, override, or suppress the resolved launch group.
    pub group: LabelGroup,
    /// Override another driving session's ownership.
    pub force: bool,
    /// The calling launcher.
    pub launcher: &'a str,
    /// The calling session.
    pub session: &'a str,
}

/// Replace `labels.json` without rewriting the launch or journalling.
pub fn label(paths: &RunPaths, request: LabelRequest<'_>) -> Result<LabelOverlay> {
    crate::labels::replace(paths, request)
}

/// The complete replacement overlay, rendered as one JSON object.
pub fn render_labelled(overlay: &LabelOverlay) -> String {
    serde_json::to_string(overlay).expect("an overlay contains only JSON-compatible fields")
}

/// The `hook-migrated` record `onepipeline hook migrate` appended, as the run's
/// journal holds it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MigratedHook {
    /// The hook, spelled as the launch record spells it.
    pub hook: crate::cli::LaunchHook,
    /// The command in force before: the launch's own, or the latest earlier
    /// migration's.
    pub from: String,
    /// The replacement, in force from this record on.
    pub to: String,
    /// Why it moved.
    pub reason: String,
    /// When it was recorded, RFC 3339.
    pub at: String,
    /// Who submitted it.
    pub author: String,
    /// Whose words it carried.
    pub provenance: crate::provenance::Provenance,
    /// The command envelope that carried it to the run's driver; absent where
    /// nothing was driving the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envelope: Option<u64>,
}

/// What `onepipeline hook migrate` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookMigration {
    /// The migration is in the run's journal, appended by its one writer.
    Recorded(MigratedHook),
    /// The request is on the driver's command queue, which had not answered it
    /// before the reply timeout: its driver appends it, or `adopt` does.
    Requested {
        /// Its durable command queue id.
        request: u64,
    },
}

/// Move one of a run's launch-recorded hooks onto a replacement command.
///
/// Recovery for a run whose hook a host retired, and never a way to swap hooks in
/// normal execution. Validated before anything is written — the hook is one the
/// launch recorded, the replacement resolves to an executable, and the reason is
/// not blank — and recorded as one `hook-migrated` journal record: by the run's
/// driver, through its own command queue, where something drives the run, and by
/// this call under the run's ownership lock where nothing does. Every later reply,
/// adoption, dispatch and run-end hook of the run runs the latest migration's
/// command; `launch.json` is not rewritten.
///
/// # Errors
/// An unknown run, or a refusal naming the problem — a hook the launch did not
/// record, a replacement that is not an executable, a blank reason — with nothing
/// appended; the driver's own refusal of a queued request; a ledger, channel or
/// journal failure.
pub fn migrate_hook(
    paths: &RunPaths,
    hook: crate::cli::LaunchHook,
    to: &str,
    reason: &str,
    timeout: std::time::Duration,
) -> Result<HookMigration> {
    Ok(
        match crate::hookmigrate::migrate(paths, hook, to, reason, timeout)? {
            crate::hookmigrate::Outcome::Recorded(record) => {
                HookMigration::Recorded(MigratedHook {
                    hook: record.hook,
                    from: record.from,
                    to: record.to,
                    reason: record.reason,
                    at: record.at,
                    author: serde_json::to_value(&record.author)
                        .ok()
                        .and_then(|word| word.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    provenance: record.provenance,
                    envelope: record.envelope,
                })
            }
            crate::hookmigrate::Outcome::Requested(request) => HookMigration::Requested { request },
        },
    )
}

/// The text `onepipeline hook migrate` prints: the recorded migration as one JSON
/// object on one line, or the queued request's id.
///
/// # Errors
/// A record that could not be serialized.
pub fn render_migrated_hook(migration: &HookMigration) -> Result<String> {
    match migration {
        HookMigration::Recorded(record) => serde_json::to_string(record)
            .map_err(|error| Error::Invalid(format!("the answer does not serialise: {error}"))),
        HookMigration::Requested { request } => Ok(format!(
            "hook migration requested ({request}): it is on the run's durable command queue, \
             and the driver holding the run appends it — or `onepipeline adopt` does if nothing \
             is driving it. It is not to be sent again."
        )),
    }
}
