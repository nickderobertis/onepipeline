//! The `oneagentgraph` seam.
//!
//! Agent, harness, and model selection stay in that library, so every verb this
//! crate needs is one of its **library** entry points: [`oneagentgraph::run::start`]
//! for a graph, [`oneagentgraph::control::interrupt`] for a live redirection, and
//! [`oneagentgraph::health::read`] for the provider block. Composition, not
//! reimplementation: nothing here decides a harness, a chain, or a model, and
//! envelopes cross the same serialized boundary as the former NDJSON relay.
//!
//! [`BINARY_ENV`] remains an explicit compatibility override, and it is
//! all-or-nothing: naming an executable sends *every* verb to it, so an operator
//! pinning an install never gets half a run from one build and half from
//! another. Detached launches still retain a process, because a library
//! scheduler thread cannot outlive the process that is about to exit — but the
//! process they retain is **this executable**, at [`DRIVE_VERB`], composing this
//! build's own `oneagentgraph`. So the override is the only way an installed
//! sibling is composed, and one build decides what a graph document may contain
//! whichever way a run was launched. See [`retained_command`].
//!
//! # What moving in-process changed, and what it did not
//!
//! **Isolation.** The process boundary did not disappear — it moved one layer
//! down, to where the risk is. What can wedge or burn is the *agent turn*, and
//! `oneagentgraph` spawns that as its own `oneharness` process either way. What
//! became a thread is the graph *scheduler*, and a scheduler that panics is
//! reported rather than fatal: [`oneagentgraph::run::Running::wait`] answers a
//! panicked thread with `InvalidConfig`, which [`exit_for`] turns into the same
//! exit code the process path carried, and [`GraphRun::wait`] settles the run on
//! it. A run that must be stopped is stopped through the sibling's own
//! [`cancel`](oneagentgraph::run::Running::cancel), which writes the run's stop
//! signal and reaps its member process trees — the same reap the `cancel` verb
//! performs.
//!
//! **The stream.** Envelopes arrive as they occur, and they arrive as the same
//! value the subprocess path relayed. Both are held by tests:
//! `a_relayed_envelope_is_the_same_whether_it_crossed_as_a_value_or_as_a_line`
//! for the content, and, for the timing,
//! `status_says_what_a_live_dispatch_is_doing_and_the_readout_advances` in
//! `tests/e2e/dispatch.rs`, which reads a dispatch's tool summary out of the
//! merged store twice while the node is still in flight.
//!
//! **Interrupts and exit codes.** The three answers stay three: a redirection
//! delivered, the *fact* that there was no controllable turn, and a lever that
//! broke. The library hands back a [`Delivery`](oneagentgraph::control::Delivery)
//! where the process path handed back an exit code, so [`interrupt`] applies the
//! CLI's own mapping — and publishes the `turn-interrupted` envelope the verb
//! publishes, through the sibling's own emitter.
//!
//! **Concurrency.** One thing in the sibling's library path is process-wide: a
//! graph's `env:` block is exported into the running process, and
//! `ONEHARNESS_HARNESSES` is removed from it. That is deliberate upstream — a
//! two-party member is a thread there, and the `oneharness run` it spawns has to
//! inherit what the contract promises it — and it was safe while one graph run
//! was one process. This crate dispatches several nodes at once, so a pair that
//! differs *per dispatch* cannot live there:
//! `a_graphs_env_block_is_exported_into_this_process_and_not_into_the_run_alone`
//! observes the export, and the shipped graphs declare no `env:` block, so
//! nothing here trips that half today.
//!
//! What a dispatch's own environment does instead is declare itself
//! [`Environment::PerLaunch`], which sends the launch down the subprocess
//! backend above — a process whose environment is its own, and which is *this*
//! executable at [`DRIVE_VERB`] rather than an installed sibling. That is what
//! makes `ONEPIPELINE_NODE_SCRATCH_DIR` a value no concurrent dispatch can read
//! or overwrite, and it is driven end to end by
//! `dispatch::concurrent_dispatches_each_hold_their_own_scratch_directory_throughout`.
//!
//! From `oneagentgraph 0.2.18` that model covers a **single-sided** member too:
//! its turn is an `oneharness_core` library call, so the harness process
//! oneharness spawns inherits this process's environment rather than one
//! composed per member. [`export`] is what keeps [`Launch::env`] meaning the
//! same thing on both backends under it, and says why the pairs it carries are
//! safe to put there.

use crate::spans::Timed as _;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::event::{Envelope, Labels};
use crate::filter::EventFilter;

/// The environment variable naming the `oneagentgraph` executable.
pub const BINARY_ENV: &str = "ONEPIPELINE_ONEAGENTGRAPH_BIN";

/// The executable's name when the environment names none.
pub const DEFAULT_BINARY: &str = "oneagentgraph";

/// The verb this executable retains a detached launch's driver with.
///
/// Named once, because [`retained_command`] spells it into a command line and
/// [`crate::cli`] parses it back off one; the two spellings agreeing is what
/// makes a detached launch start at all.
pub const DRIVE_VERB: &str = "drive";

/// The flag that tells a retained [`drive`] its caller reads the ending off the
/// graph's own record, so it may not exit before that record carries one.
///
/// Named here for the reason the verb is: [`retained_command`] spells it onto a
/// command line and [`crate::cli`] parses it back off one, and a launch whose
/// two spellings disagreed would be released inside the very interval the flag
/// exists to close — silently, because the flag's whole effect is *when* the
/// process goes.
pub const AWAIT_ENDING_FLAG: &str = "--await-ending";

/// The test failpoint a library graph's relay meets once it has been asked to
/// cancel, before it hands the ask to the sibling. See [`GraphRun::stop`].
const RELAYED_CANCEL_GATE_ENV: &str = "ONEPIPELINE_TEST_RELAYED_CANCEL_GATE";

/// Where `oneagentgraph` keeps its runs.
///
/// Restated rather than imported, and that is a duplicated configuration
/// surface rather than a choice: the sibling declares this name — and the one
/// below — as a private `const` in its **binary**, so there is no library item
/// to name. A library entry point that took its environment as a parameter but
/// left the caller to spell the keys is the gap; `docs/contract-divergences.md`
/// records the surface that would close it.
const STATE_DIR_ENV: &str = "ONEAGENTGRAPH_STATE_DIR";

/// The `oneharness` executable a run — and an interrupt's delivery — drives.
const ONEHARNESS_BIN_ENV: &str = "ONEAGENTGRAPH_ONEHARNESS_BIN";

/// This process's environment, as the sibling's entry points take it.
///
/// Every library call below is handed one of these rather than left to read the
/// process's own: the sibling's surface is written so that a consumer holding
/// two runs on two installs can give each its own, and taking that parameter
/// from one place here keeps this crate's default — *this* process's
/// environment, which is what the subprocess path inherited — stated once.
fn process_env() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// Where the sibling keeps its run state, resolved exactly as its CLI resolves
/// it — `HOME` on every platform, because that is what the sibling reads.
fn state_dir(env: &BTreeMap<String, String>) -> PathBuf {
    env.get(STATE_DIR_ENV).map_or_else(
        || {
            env.get("HOME")
                .map_or_else(std::env::temp_dir, PathBuf::from)
                .join(".local/state/oneagentgraph/runs")
        },
        PathBuf::from,
    )
}

/// The `oneharness` executable the sibling drives, resolved as its CLI does.
fn oneharness_bin(env: &BTreeMap<String, String>) -> String {
    env.get(ONEHARNESS_BIN_ENV)
        .cloned()
        .unwrap_or_else(|| "oneharness".into())
}

/// The environment variable the dag-scope graph substitutes the run id into.
pub const RUN_ID_ENV: &str = "ONEPIPELINE_RUN_ID";

/// The environment variable every dispatch of every node carries, naming the
/// **absolute** runs root this run reads and writes, beside [`RUN_ID_ENV`].
///
/// The pair is what `onepipeline transcript <RUN> <NODE>` reads, so a dispatch
/// that runs it — a drafter reading the worker's transcript for the evidence it
/// left — reaches this run's store from wherever it is working rather than from
/// a `runs` directory beside its own worktree. The observer graph already gets
/// both; this is the node-scope half. One spelling: the name is the ledger's own,
/// declared here beside the other name a dispatch's environment is read against.
pub const RUNS_DIR_ENV: &str = crate::ledger::RUNS_DIR_ENV;

/// The environment variable a lifecycle node's dispatches carry, naming the
/// `onevcs` session token whose worktree the dispatch runs in.
///
/// Every agent step of a lifecycle node, first and later, and its drafting
/// dispatch: each works in one session's worktree, and this is the token a
/// worker hands `onevcs publish --draft`, `onevcs change describe`, or any other
/// verb that addresses its own session. A direct node's dispatch runs in no
/// session and carries none. Under `onevcs`'s own prefix, because the value is
/// that library's handle and the verbs that take it are that library's.
pub const SESSION_ENV: &str = "ONEVCS_SESSION";

/// The prefix every label this crate stamps on a sibling's run carries.
///
/// A run of this library is not a run of `oneagentgraph`: one plan's node is
/// dispatched as its own graph run, so both libraries have a `run_id` and the
/// two mean different things. `oneagentgraph` reserves the keys it stamps
/// itself — `run_id`, `member`, `persona` — and **refuses** a `--label` naming
/// one, which is a correct and general contract rather than anything to work
/// around: a consumer of the merged stream has to be able to tell the two
/// identities apart. So every key this crate sends is namespaced under a prefix
/// it owns, including the ones that do not collide today, because a label added
/// later must not be able to start colliding.
pub const LABEL_PREFIX: &str = "onepipeline.";

/// The backstop on the startup handshake — not the handshake itself.
///
/// The handshake below waits for an *answer*: the graph's first envelope, or its
/// exit. This bound only covers the third case, a process that gives neither,
/// and reaching it fails the launch rather than passing it. Nothing is ever
/// reported as started because a stopwatch ran out — that reading is the defect
/// this replaced, where a refusal a little slower than the window was announced
/// as a running driver.
pub const DEFAULT_STARTUP_TIMEOUT_SECONDS: u64 = 30;

/// The environment variable that moves the backstop above.
pub const STARTUP_TIMEOUT_ENV: &str = "ONEPIPELINE_STARTUP_TIMEOUT_SECONDS";

/// How long a launch waits for an answer before reporting that it got none.
///
/// An unusable value falls back to the default rather than to zero: a `0` would
/// make every launch time out before its graph could answer, which fails every
/// run rather than the one the operator was configuring.
pub(crate) fn startup_timeout() -> Duration {
    let seconds = std::env::var(STARTUP_TIMEOUT_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_STARTUP_TIMEOUT_SECONDS);
    Duration::from_secs(seconds)
}

/// How often a logged launch's output is re-read while it is waited on.
const LAUNCH_POLL: Duration = Duration::from_millis(10);

/// How much of a refused launch's own output is carried into the failure.
const EVIDENCE_CHARS: usize = crate::event::MAX_PAYLOAD_TEXT_BYTES / 4;

/// Say when this sibling's stream carried lines this build could not read.
///
/// Skipping them is right — a sibling emitting a kind this build does not know
/// must not stop the ones it does — but skipping them *quietly* turns a schema
/// mismatch into a run that merely looks uneventful. A line can only arrive
/// unreadable where one is *read* — the [`BINARY_ENV`] override's stdout, and
/// the serialized hop the library path's envelopes make — so this is what both
/// of those report through.
fn report_skipped(skipped: usize) {
    if skipped > 0 {
        eprintln!("onepipeline: skipped {skipped} oneagentgraph line(s) this build cannot read");
    }
}

/// The executable this process invokes.
pub fn binary() -> String {
    overriding_binary().unwrap_or_else(|| DEFAULT_BINARY.to_string())
}

/// Whether [`BINARY_ENV`] names an executable to compose instead of this build's.
///
/// One predicate, because two callers ask it: [`binary`] resolves the name and
/// [`retained_command`] chooses a whole launch shape from it. Asked as
/// "is the variable set", an empty or unreadable value sends the launch down the
/// override path and then resolves to the default executable anyway — half a run
/// from each answer, which is the skew the override exists to make deliberate.
fn overridden() -> bool {
    overriding_binary().is_some()
}

/// The executable [`BINARY_ENV`] names, when it names a usable one.
fn overriding_binary() -> Option<String> {
    std::env::var(BINARY_ENV)
        .ok()
        .filter(|value| !value.is_empty())
}

fn sibling(message: impl Into<String>) -> Error {
    Error::Sibling {
        tool: "oneagentgraph",
        message: message.into(),
    }
}

/// The exit code the sibling's own CLI carries one of its failures out on.
///
/// The subprocess path read a code and the library path is handed an `Error`,
/// so this is the CLI's rule applied here — including its fall-through, because
/// `oneagentgraph::error::Error` is `#[non_exhaustive]` and a variant added
/// later must still settle a run with the code the contract assigns it rather
/// than fail to compile.
fn exit_for(error: &oneagentgraph::error::Error) -> i32 {
    match error {
        oneagentgraph::error::Error::InvalidConfig(_) => oneagentgraph::error::EXIT_INVALID_CONFIG,
        _ => oneagentgraph::error::EXIT_MEMBER_FAILED,
    }
}

/// How a graph run the sibling itself waited out ended, as this crate reports it.
///
/// The *fallback* answer rather than the usual one: a run that announced its
/// settlement is settled by that announcement, and this is what a run that
/// ended without one leaves. A refusal is given the code the **process** path
/// would have carried for it — the sibling's CLI turns its `Error` into an exit
/// code and the library hands the `Error` over instead, so a caller of both has
/// to apply that rule itself or the two paths settle the same graph differently.
fn settled_by(ended: std::result::Result<i32, oneagentgraph::error::Error>) -> Settled {
    match ended {
        Ok(code) => Settled {
            code: Some(code),
            stderr: String::new(),
        },
        Err(error) => Settled {
            code: Some(exit_for(&error)),
            stderr: error.to_string(),
        },
    }
}

/// How a process of the sibling's ended, in words.
///
/// One phrasing for both ways a process can stop, so a caller reporting a
/// refusal never has to branch on which: a signal leaves no code, and reading
/// that absence as a code would report `exited 0` for a killed process.
fn ended(status: &std::process::ExitStatus) -> String {
    status.code().map_or_else(
        || "was ended by a signal".to_string(),
        |code| format!("exited {code}"),
    )
}

/// The envelope a line the graph wrote carries, when this build can read one.
///
/// What the startup handshake accepts as an announcement, so the bar is the
/// schema rather than "some JSON": a graph writes its refusal and its warnings
/// to the same place, and a newer build's envelope shape is a line this one
/// cannot read. Neither is a run saying it started.
///
/// The parsed value rather than a yes/no, because the announcement is also
/// where the graph's *own* run id arrives on the retained-process path — the
/// only place a detached launcher can learn it.
fn envelope_of(line: &str) -> Option<Envelope> {
    serde_json::from_str::<Envelope>(line.trim()).ok()
}

/// Whether a line the graph wrote is an envelope this build can read.
fn is_envelope(line: &str) -> bool {
    envelope_of(line).is_some()
}

/// The `oneagentgraph` run an announcement belongs to.
///
/// The sibling stamps its own run onto every envelope it emits, and this crate
/// has no second way to learn it: a run of this library is not a run of that
/// one. [`adopt_labels`] never overwrites a producer's own `run_id`, so the
/// value read here is the graph's rather than this crate's.
///
/// Through the sibling's own parser, so what comes back is a run id that
/// library would answer to rather than whatever string was on the line — an
/// announcement this build cannot read as one leaves no address at all, which
/// is the same answer as a graph that never announced itself.
fn announced_run(envelope: &Envelope) -> Option<GraphRunId> {
    GraphRunId::parse(envelope.labels.run_id.as_deref()?.trim()).ok()
}

/// The id `oneagentgraph` minted for one of its runs.
///
/// The sibling's own type, not a second copy of it: it is the value that
/// library's signals are addressed by, and it is what refuses a string that
/// would name a path outside its run store. Aliased here so the rest of this
/// crate can name it without naming the sibling's module path everywhere, and
/// so it is visibly *not* a `onepipeline` run id — the two are different runs,
/// and a signal addressed by the wrong one reaches nothing.
pub type GraphRunId = oneagentgraph::run::RunId;

/// One graph run id read back off this crate's own launch record.
///
/// The record is a file on disk that a later, unrelated process re-reads, so
/// this field is external input like any other: it arrives as a string and only
/// becomes an address by passing the sibling's parser. Both refusals are
/// phrased for the operator reading them off `next`'s stderr, because that is
/// the only place a check-in clock that could not be restarted is reported.
pub fn recorded_graph_run(recorded: &str, run: &str) -> Result<GraphRunId> {
    let recorded = recorded.trim();
    if recorded.is_empty() {
        return Err(Error::Invalid(format!(
            "run '{run}' records no agent-graph run to address it by"
        )));
    }
    GraphRunId::parse(recorded)
        .map_err(|error| sibling(format!("run '{run}' records '{recorded}': {error}")))
}

/// Whether the graph run a launch record names has **stopped running**, as the
/// sibling's own ownership records say.
///
/// Two of them, because a graph killed outright never wrote the ending a graph
/// that settles does — so the `owner.lock` answers where `finished_ms` cannot.
/// Nothing here sweeps a process table, which knows nothing about whose work it
/// matched.
///
/// Anything this host cannot prove is `false`: a run reported unwatched invites
/// an operator to intervene, and doing that to a working observer is worse than
/// saying nothing.
pub fn graph_run_ended(recorded: &str, run: &str) -> bool {
    let root = state_dir(&process_env());
    recorded_graph_run(recorded, run)
        .ok()
        .and_then(|graph_run| {
            let record = crate::spans::within("oneagentgraph:history::show", || {
                oneagentgraph::history::show(&root, graph_run.as_str())
            })
            .ok()?;
            Some(
                record.finished_ms.is_some()
                    || crate::spans::within("oneagentgraph:scratch::reclaimable", || {
                        oneagentgraph::scratch::reclaimable(&root.join(&graph_run))
                    })
                    .is_ok(),
            )
        })
        .unwrap_or(false)
}

/// Give a library observer's members time to cancel before its host is ended.
/// A blocked command provider needs the graph's reaper, not just a signal to
/// the hosting process. Executable overrides retain their process-tree teardown.
pub(crate) fn stop_observer(recorded: &str, run: &str, patience: Duration) -> Result<bool> {
    if recorded.trim().is_empty() || std::env::var_os(BINARY_ENV).is_some() {
        return Ok(false);
    }
    let id = recorded_graph_run(recorded, run)?;
    let state = state_dir(&process_env());
    // A missing record belongs to another host or to a run already swept.
    // Never manufacture a graph directory from a stale launch record.
    if crate::spans::within("oneagentgraph:history::show", || {
        oneagentgraph::history::show(&state, id.as_str())
    })
    .is_err()
        || graph_run_ended(recorded, run)
    {
        return Ok(false);
    }
    crate::spans::within("oneagentgraph:run::cancel", || {
        oneagentgraph::run::cancel(
            &state.join(&id),
            &id,
            &oneagentgraph::run::CancelScope::run(),
            oneagentgraph::run::CancelMode::Stop,
        )
    })
    .map_err(|error| sibling(format!("cancel observer {id}: {error}")))?;
    let deadline = Instant::now() + patience;
    while !graph_run_ended(recorded, run) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(true)
}

/// Render the reserved label keys as the `k=v` pairs the CLI takes, each under
/// [`LABEL_PREFIX`].
///
/// `round` is not among them and never is: execution is continuous, so nothing
/// this crate writes stamps one.
pub fn label_args(labels: &Labels) -> Vec<String> {
    let mut args = Vec::new();
    let mut push = |key: &str, value: String| args.push(format!("{LABEL_PREFIX}{key}={value}"));
    if let Some(run) = &labels.run_id {
        push("run_id", run.clone());
    }
    if let Some(node) = &labels.node {
        push("node", node.clone());
    }
    if let Some(step) = &labels.step {
        push("step", step.clone());
    }
    if let Some(persona) = &labels.persona {
        push("persona", persona.clone());
    }
    args
}

/// Read this crate's own place in the run back off a relayed envelope.
///
/// The namespaced keys arrive in [`Labels::extra`], because that is where a key
/// the schema does not name lands. A view, a stall watch, and a per-node
/// evidence list all ask a relayed envelope which node it belongs to, so the
/// answer is put where every other envelope carries it.
///
/// This is an enricher, and enrichers never rewrite what is already there: a
/// key the producer stamped itself stands, and the namespaced copy stays in
/// `extra` beside it rather than being consumed. That is what keeps the two
/// `run_id`s — the graph run's and this run's — both readable on the one line.
///
/// It is also why a namespaced key this crate no longer reads — the retired
/// `round`, which an older build's envelopes carry — is left rather than
/// reported: nothing is dropped, because the value stays under its own key
/// exactly as it arrived. The envelope's *own* boundary is
/// [`GraphRun::events`], which parses the line or skips it; a label the schema
/// does not name has already crossed it.
pub fn adopt_labels(labels: &mut Labels) {
    let stamped = |key: &str| {
        labels
            .extra
            .get(&format!("{LABEL_PREFIX}{key}"))
            .and_then(|value| value.as_str())
            .map(str::to_string)
    };
    let (run, node, step, persona) = (
        stamped("run_id"),
        stamped("node"),
        stamped("step"),
        stamped("persona"),
    );
    labels.run_id = labels.run_id.take().or(run);
    labels.node = labels.node.take().or(node);
    labels.step = labels.step.take().or(step);
    labels.persona = labels.persona.take().or(persona);
}

/// One envelope the sibling handed over, as this crate's own.
///
/// The library gives a typed [`oneagentgraph::event::Envelope`] where the
/// subprocess path gave a line of that type's own NDJSON. Both cross the same
/// boundary — the sibling's `Serialize` — so an envelope relayed either way is
/// the same value, and the crossing is kept rather than skipped for exactly
/// that reason: a direct field-by-field copy would be a second reading of a
/// schema the sibling owns, and would silently drop the first field it added.
/// `a_relayed_envelope_is_the_same_whether_it_crossed_as_a_value_or_as_a_line`
/// holds the two to each other.
///
/// **What a member settled with is the sibling's, all of it.** A
/// `member-settled` payload — `completed`, `verdict`, `completion_reason`,
/// `report_path` — is composed by `oneagentgraph`'s own `member::settle_report`
/// and crosses here untouched. So a member that ended incomplete carrying an
/// empty `reason` and a null `completion_reason` is that library saying nothing
/// about why, and the fix belongs there: filling one in on this side would be
/// this crate inventing a verdict it did not reach. `journal::Journal::relay`
/// says the same thing about the whole envelope.
fn relayed(envelope: oneagentgraph::event::Envelope) -> Result<Envelope> {
    serde_json::to_value(envelope)
        .map_err(|error| sibling(format!("serializing graph event: {error}")))
        .and_then(|value| {
            serde_json::from_value::<Envelope>(value)
                .map_err(|error| sibling(format!("reading graph event: {error}")))
        })
        .map(|mut envelope| {
            adopt_labels(&mut envelope.labels);
            envelope
        })
}

/// The terminal answer carried by the sibling's final event.
///
/// `oneagentgraph` emits this before its final scratch reap. Its event channel
/// remains connected until that teardown returns, so channel disconnection is
/// not the graph's settlement boundary.
fn terminal_settlement(envelope: &oneagentgraph::event::Envelope) -> Option<Settled> {
    (envelope.kind == oneagentgraph::event::EventKind::GraphSettled)
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the kind is
        // the sibling's typed enum above; its payload has no public typed shape.
        // `a_plan_dispatches_through_the_real_oneagentgraph_and_its_members_run`
        // drives the linked producer and asserts this terminal event settles the
        // node, so a renamed or removed field fails at the producing boundary.
        .then(|| envelope.payload.get("exit_code")?.as_i64())
        .flatten()
        .and_then(|code| i32::try_from(code).ok())
        .map(|code| Settled {
            code: Some(code),
            stderr: String::new(),
        })
}

/// One `oneagentgraph run`, started and streaming.
#[derive(Debug)]
pub struct GraphRun {
    backend: GraphBackend,
}

#[derive(Debug)]
enum GraphBackend {
    Library(LibraryGraphRun),
    Process(ProcessGraphRun),
}

#[derive(Debug)]
struct LibraryGraphRun {
    events: Option<mpsc::Receiver<Result<Envelope>>>,
    settled: mpsc::Receiver<Result<Settled>>,
    /// How the relay is asked to end the graph: [`CancelMode::Kill`] by a
    /// [cancel](GraphRun::cancel), [`CancelMode::Stop`] by a
    /// [stop](GraphRun::stop), which ends nothing before the members have seen it.
    /// [`CancelMode::Finish`] the relay passes on as it does a stop, though
    /// [finish](GraphRun::finish) writes its signal directly.
    ///
    /// [`CancelMode::Kill`]: oneagentgraph::run::CancelMode::Kill
    /// [`CancelMode::Stop`]: oneagentgraph::run::CancelMode::Stop
    /// [`CancelMode::Finish`]: oneagentgraph::run::CancelMode::Finish
    cancel: mpsc::Sender<oneagentgraph::run::CancelMode>,
    /// The graph run's own id, as the sibling minted it.
    run_id: GraphRunId,
    /// The graph run's directory, which every member process it starts is
    /// stamped with. See [`GraphRun::stop`].
    root: PathBuf,
    exited: Arc<AtomicBool>,
}

/// The retained process implementation for detached launches. A scheduler
/// thread cannot outlive the embedding process, so the SDK cannot implement a
/// launch whose caller deliberately exits immediately afterward.
#[derive(Debug)]
struct ProcessGraphRun {
    /// The graph process, shared because the relayed stream asks it a question
    /// of its own: whether the process this launch started is over, which is what
    /// ends that stream when the pipe does not. Every other holder takes the lock
    /// for one call, and the stream never blocks on it — see [`over`].
    child: Arc<Mutex<Child>>,
    /// The graph process's id, kept beside the process rather than read off it.
    ///
    /// [`cancel`](GraphRun::cancel) takes `&self` and is called from the engine's
    /// drain while other holders have the lock, so the one thing a teardown needs
    /// is the one thing that must never wait for it.
    pid: u32,
    /// Where this launch's output went, and what reads it back.
    output: Output,
    /// Everything the handshake read on its way to an answer. These are the
    /// graph's own lines — its announcement, and anything it wrote before one —
    /// so they are put back at the head of the stream rather than spent on the
    /// handshake.
    started_with: Vec<String>,
    /// The graph run's own id, read off its announcement.
    run_id: Option<GraphRunId>,
    /// The same id, read off the first of the graph's own envelopes the relayed
    /// stream carries — for a launch nothing ran the handshake on, which is every
    /// node dispatch: the engine reads the stream straight off the pipe, and a
    /// [finish](GraphRun::finish) it asks for has to know which run to address.
    /// Shared because the stream is handed to the caller and read on its thread.
    streamed_run_id: Arc<std::sync::OnceLock<GraphRunId>>,
    /// The file the task was handed over in, held for as long as this launch is.
    /// See [`TaskFile`] for why its holding is what keeps it, and its closing
    /// what removes it.
    _task: TaskFile,
}

/// A retained launch's task, handed to its child as a file that no other process
/// can find on disk once the child exists.
///
/// A file rather than an argument because an argv is bounded per argument —
/// Linux refuses any one over 128 KiB before the child exists — and a task is
/// prose of whatever length its plan wrote. Both binaries a retained launch can
/// run read it the same way: this build's own `drive` and the sibling's `run`
/// each take `--task-file`, and hand the members the file's text unchanged.
///
/// What it must never do is outlive its launch in the host's temporary
/// directory, and a launcher that removes it on drop cannot promise that: a
/// launcher killed outright runs no drop. So the file's lifetime is the
/// kernel's to keep, not this process's:
///
/// - **Unix:** the file is created, written, and unlinked before the child is
///   started, so nothing is left in the directory by the time there is a child.
///   The open descriptor is what the child is given: inherited by it alone —
///   close-on-exec is cleared in the forked child, never here, so no other spawn
///   of this process inherits it — and named to it as `/dev/fd/N`. The text
///   lives as long as some process holds that descriptor, which the child does
///   for as long as it runs.
/// - **Windows:** the file is opened delete-on-close and shared for deletion, and
///   the child is created already holding a handle of its own to it: a duplicate
///   of this launch's handle is the child's **standard input**, and the standard
///   library makes a stdio handle inheritable only inside the spawn, under the
///   lock every one of its spawns takes, so that child alone receives it and it
///   holds it from the instant it exists. There is no moment at which the child
///   exists and the file is this launch's alone. The file is removed only once
///   every handle to it has closed, so it stays there to be opened by name for as
///   long as the child runs, whatever becomes of this launch, and is gone once
///   the child and whatever inherited its standard input have ended. Read as
///   input it is empty: the duplicate shares this handle's position, which the
///   write left at its end.
///
/// Either way the child reads the whole task once, at its start, and nothing
/// reads the file again.
#[derive(Debug)]
struct TaskFile {
    /// What `--task-file` names to the child.
    arg: PathBuf,
    /// The open file: the descriptor the child inherits, or the handle whose
    /// close removes the file. Held for as long as this launch is.
    file: std::fs::File,
}

impl TaskFile {
    /// What every file a launch writes is named with, ahead of the pid and the
    /// count that make it the launch's own.
    const PREFIX: &'static str = "onepipeline-task-";

    /// Write `task` to a file of this launch's own, already as unfindable as the
    /// platform allows.
    ///
    /// Uniqueness is the file's *creation*: `create_new` refuses one already
    /// there, which a minted name alone would not, since a host reissues pids.
    fn write(task: &str) -> Result<Self> {
        use std::io::Write as _;
        /// Enough names that a file another process left behind is never why
        /// this one fails, and few enough that a directory nothing can be
        /// created in fails rather than spinning.
        const TRIES: u64 = 4096;
        static MINTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let cannot = |path: &Path, error: std::io::Error| {
            sibling(format!(
                "cannot write the task file for a retained launch at {}: {error}",
                path.display()
            ))
        };
        // Absolute, because on Windows the child is started in a working
        // directory of its own choosing and opens the path it is given from there.
        let base = std::env::temp_dir();
        let base = std::path::absolute(&base).map_err(|error| cannot(&base, error))?;
        let pid = std::process::id();
        for _ in 0..TRIES {
            let path = base.join(format!(
                "{}{pid}-{}.md",
                Self::PREFIX,
                MINTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            match Self::create(&path) {
                Ok(mut file) => {
                    let written = file.write_all(task.as_bytes());
                    #[cfg(unix)]
                    {
                        // Gone from the directory before anything can fail and
                        // return, and before there is a child to have outlived.
                        let _ = std::fs::remove_file(&path);
                    }
                    written.map_err(|error| cannot(&path, error))?;
                    return Self::handed(file, path).map_err(|error| cannot(&base, error));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(cannot(&path, error)),
            }
        }
        Err(cannot(
            &base,
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "no file of this launch's own could be created",
            ),
        ))
    }

    #[cfg(unix)]
    fn create(path: &Path) -> std::io::Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            // A task is a plan's prose, readable by this user alone.
            .mode(0o600)
            .open(path)
    }

    #[cfg(windows)]
    fn create(path: &Path) -> std::io::Result<std::fs::File> {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            // The child opens it by name while this handle is open, which a
            // delete-on-close file permits only to an open that shares deletion
            // — as the standard library's own opens do.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)
    }

    /// The written file, as the child is to be handed it.
    #[cfg(unix)]
    fn handed(mut file: std::fs::File, _path: PathBuf) -> std::io::Result<Self> {
        use std::io::Seek as _;
        use std::os::fd::AsRawFd as _;
        // Back to the start: where `/dev/fd/N` duplicates the descriptor rather
        // than reopening it, as on macOS, the child reads from this offset.
        file.rewind()?;
        Ok(Self {
            arg: PathBuf::from(format!("/dev/fd/{}", file.as_raw_fd())),
            file,
        })
    }

    /// The written file, as the child is to be handed it.
    #[cfg(windows)]
    fn handed(file: std::fs::File, path: PathBuf) -> std::io::Result<Self> {
        Ok(Self { arg: path, file })
    }

    /// Start `command`, its child inheriting this file and holding it for as
    /// long as it runs.
    #[cfg(unix)]
    fn spawn(&self, command: &mut Command) -> std::io::Result<Child> {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::process::CommandExt as _;
        let fd = self.file.as_raw_fd();
        // SAFETY: the closure runs in the forked child before `exec` and calls
        // only `fcntl`, which is async-signal-safe, on a descriptor this launch
        // holds open across the spawn; it allocates nothing and touches no lock.
        // Cleared there and never here, so no other spawn of this process
        // inherits the descriptor.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn()
    }

    /// Start `command`, its child created holding a handle of its own to this
    /// file — as its standard input — for as long as it runs.
    ///
    /// Not an inheritable handle of this process's, which every process it
    /// started while so would receive, nor one duplicated into the child once it
    /// exists, which leaves a moment in which a killed launcher takes the file
    /// from a child that has not opened it yet: a stdio handle is the one the
    /// standard library hands to exactly the child it creates, at its creation.
    #[cfg(windows)]
    fn spawn(&self, command: &mut Command) -> std::io::Result<Child> {
        command.stdin(Stdio::from(self.file.try_clone()?));
        command.spawn()
    }
}

/// The test failpoint a retained launch meets the instant its child exists,
/// before this process does anything more for it.
const TASK_HANDED_GATE_ENV: &str = "ONEPIPELINE_TEST_TASK_HANDED_GATE";

/// How long the relayed stream goes quiet before it asks whether the graph
/// process is still there.
///
/// It is asked *only* on a silence, so a launch whose pipe closes the moment its
/// graph exits — every launch on a host that leaves nothing holding it — ends on
/// the pipe as it always did and pays nothing for this. What the interval bounds
/// is the other case: how long after the graph is gone a stream held open by
/// something else waits before it ends. Long enough that a burst still in the
/// pipe is delivered before the silence is read as one, and short enough that a
/// node's settlement is not held on an interval's convenience.
const RELAY_POLL: Duration = Duration::from_millis(250);

/// How long a reader of a graph's stderr waits for the drain to reach the end of
/// the pipe before taking what has arrived.
///
/// Every caller asks after the process has exited, so what is left is whatever
/// it flushed on its way out — already in the pipe, and read by the drain as soon
/// as that thread is scheduled. The bound is what makes this a read rather than a
/// wait: a pipe something else is holding open never reaches its end, and a
/// launch's message is not worth hanging a run on.
const SAID_PATIENCE: Duration = Duration::from_secs(2);

/// How often [`Said::settled`] looks again while it waits out that bound.
const SAID_POLL: Duration = Duration::from_millis(10);

/// What a launch has said on its stderr, drained off the pipe as it arrives.
///
/// A pipe is read to its end, and its end is every writing handle closed — not
/// the process this launch started exiting. Anything that inherited that handle
/// holds the stream open after the graph is gone, and on Windows that is a wider
/// set than the graph's own children: a console process is given a `conhost` and
/// a `.bat` a `cmd`, and either can outlive what it was started for. So the
/// stream is drained on a thread of its own and read here as a snapshot, rather
/// than read to its end by whoever is asking what the graph said.
#[derive(Debug, Clone)]
struct Said {
    /// Everything the drain has read so far, as it was read.
    bytes: Arc<Mutex<Vec<u8>>>,
    /// Set once the pipe reached its end, so a reader can tell a stream that has
    /// finished from one that has merely said nothing yet.
    ended: Arc<AtomicBool>,
}

impl Said {
    /// Start draining `pipe` on a thread of its own.
    ///
    /// `None` is a host that gave a piped launch no handle back — the same
    /// silence [`Output::Relayed`] records for the other stream — and it is a
    /// drain with nothing to read rather than a second state to carry.
    ///
    /// Nothing here branches on whether the thread started. A [`Drained`] goes
    /// with the closure either way, and going is what marks the drain finished,
    /// so a host that would not start the thread takes the path every launch
    /// takes rather than one of its own.
    fn draining(pipe: Option<std::process::ChildStderr>) -> Self {
        let said = Self {
            bytes: Arc::new(Mutex::new(Vec::new())),
            ended: Arc::new(AtomicBool::new(false)),
        };
        let drain = Drained(said.clone());
        let _ = std::thread::Builder::new()
            .name(format!("{}-stderr", binary()))
            .spawn(move || {
                use std::io::Read;
                let mut buffer = [0u8; 4096];
                if let Some(mut pipe) = pipe {
                    loop {
                        match pipe.read(&mut buffer) {
                            // The end of the pipe, or a host that will not say
                            // more about it. Either way there is nothing further.
                            Ok(0) => break,
                            Ok(read) => held(&drain.0.bytes).extend_from_slice(&buffer[..read]),
                            // A read the signal handling interrupted read nothing
                            // and is not the stream ending; every other failure is.
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(_) => break,
                        }
                    }
                }
            });
        said
    }

    /// Everything the graph said, once the drain has finished or the patience has
    /// run out.
    ///
    /// Decoded here rather than as it arrives: a read ends wherever the pipe
    /// filled, which is not where a character does, so converting each chunk
    /// would put a replacement character in the middle of every message that
    /// crossed one.
    fn settled(&self) -> String {
        let deadline = Instant::now() + SAID_PATIENCE;
        while !self.ended.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(SAID_POLL);
        }
        String::from_utf8_lossy(&held(&self.bytes)).into_owned()
    }
}

/// A drain that marks itself finished when it goes, however it went.
///
/// The pipe reaching its end and a thread this host would not start are the same
/// answer to the one question a reader of [`Said`] has — nothing more is coming —
/// and putting that answer on `Drop` is what makes them one path instead of two,
/// only one of which any run reaches. The thread body ends and this drops with
/// it; the thread never starts and the closure holding this is dropped instead.
/// Every launch takes it, so nothing here is a branch a journey cannot reach.
struct Drained(Said);

impl Drop for Drained {
    fn drop(&mut self) {
        self.0.ended.store(true, Ordering::Release);
    }
}

/// A lock taken past a holder that panicked while it had it.
///
/// Nothing guarded here has an invariant a panic could break — one is a buffer
/// being appended to and the other a `Child` — so a poisoned lock is a thread
/// that died, not state to refuse. Refusing would turn a panic in a relay into a
/// run that cannot say what its graph said.
fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the graph process is over, without ever waiting to find out.
///
/// `try_lock`, because the only other holders are this launch's own `wait` and
/// its handshake — and a relay that blocked on `wait` would be waiting on
/// precisely the answer it is asking for. A lock it could not take is *not
/// known to be over*, which is the same safe direction an unanswerable liveness
/// question takes everywhere else in this crate.
fn over(child: &Mutex<Child>) -> bool {
    child
        .try_lock()
        .is_ok_and(|mut child| matches!(child.try_wait(), Ok(Some(_))))
}

/// The lines a relayed launch wrote, as a stream that ends when the **graph
/// process** ends.
///
/// The pipe's own end is not that question. A pipe reaches its end when every
/// handle that may write to it is closed, and a process that inherited one holds
/// it open long after the graph that was given it has exited — so a relay that
/// read to the end waited on processes this run never started, and the node whose
/// dispatch it was never settled. Reading on a thread of its own is what
/// separates the two: what has arrived is yielded as it arrives, and a silence is
/// the moment to ask whether there is still anything that could write.
///
/// A silence ends the stream only when it **began** with the graph already known
/// to be over. What the graph wrote before it exited is in the pipe, but it is
/// the reading thread that carries it from there to here, and that thread has no
/// claim on the processor: a poll that expires as the graph's last burst lands
/// finds the graph gone and the burst still unread, and a stream that ended on
/// that finding lost the turn that settles the node. So the first silence in
/// which the graph is found over is the one that says so, and the stream ends on
/// the next full silence after it — with a line arriving in between starting the
/// count again, so the burst is delivered whole before the stream ends on the
/// quiet after it. A launch whose pipe closes the moment its graph exits still
/// ends on the pipe and pays nothing for this.
///
/// `over` answers whether the graph process has ended, without waiting to find
/// out; the launch's own answer is [`over`], and a test hands in one of its own.
// llmlint: ignore-block[changed_behavior_has_e2e] what changed is which silence ends the
// stream, and the case it exists for is a scheduling race: the graph's last burst is in the
// pipe, the relay thread has not run, and the poll expires in that gap. No invocation a user
// can type arranges the scheduler, and a journey through the compiled binary meets the race
// only under load — which is how it was found, as a dropped `turn-activity` failing an
// unrelated journey on CI. The pipe and the liveness answer are handed in so the unit tests
// below script the gap exactly: `a_burst_the_graph_wrote_before_exiting_is_delivered_however_late_the_relay_reads_it`
// fails under the old rule and passes under this one, and its two siblings hold that a pipe
// an orphan holds open still ends and a running graph is never ended on a silence. Every
// dispatch journey in `tests/e2e/` then reads its events through this relay.
fn relayed_lines(
    reader: impl BufRead + Send + 'static,
    over: impl Fn() -> bool + Send + 'static,
) -> impl Iterator<Item = std::io::Result<String>> + Send {
    let (lines, arriving) = mpsc::channel();
    // Not waited on, and not branched on: the channel closing is what says the
    // stream ended, and the sender goes with the closure whether the thread ran
    // it or a host refused to start it. So a thread that never started ends the
    // stream down the same arm every launch ends down — a relay that reported
    // what the graph said and then finished — rather than down one of its own.
    let _ = std::thread::Builder::new()
        .name(format!("{}-relay", binary()))
        .spawn(move || {
            for line in reader.lines() {
                if lines.send(line).is_err() {
                    return;
                }
            }
        });
    // Whether the silence now being waited out began with the graph over.
    let mut found_over = false;
    std::iter::from_fn(move || loop {
        match arriving.recv_timeout(RELAY_POLL) {
            Ok(line) => {
                found_over = false;
                return Some(line);
            }
            // The pipe reached its end, which is the stream ending as it always
            // did on a host that leaves nothing holding it.
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) if found_over => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => found_over = over(),
        }
    })
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// Where a started graph's own stdout and stderr go.
///
/// Not a detail: a pipe is only a place to write if something holds its read
/// end. A launcher that starts a graph and then exits leaves the graph writing
/// into a pipe with no reader, and the graph dies on its first line — so a
/// launcher that will not stay to read says so here.
#[derive(Debug, Clone, Copy)]
pub enum GraphOutput<'a> {
    /// Piped, for a caller that stays and reads the envelopes.
    Relayed,
    /// Appended to a file, for a caller that is about to exit.
    Logged(&'a Path),
}

/// One graph launch, as the two backends both receive it.
///
/// A value rather than eight positional arguments: the two backends and the
/// retained-process command line all take exactly this, and a launch that
/// reached one of them missing a field the others got is the drift this removes.
/// The source filter in particular has three ways to arrive — a library
/// `Request`, this build's own `drive`, and an overridden sibling's
/// `--event-filter` — and all three read it from here.
// llmlint: ignore-block[invalid_states_unrepresentable] `graph` is the resolved
// reference this struct's own callers already held as a string, gathered rather than
// retyped: the same launch-recorded, `resolve_graph`-checked value `src/lifecycle.rs`
// carries under the same reasoning, and the same one `retained_command` has to spell onto
// an argv either way. `oneagentgraph::config::ConfigRef` is transparent over exactly this
// string and adds no invariant, and one of the two callers here holds a `String` off the
// launch record rather than a `ConfigRef` — so taking one would mint the sibling's type
// at this seam only to unwrap it again two functions down.
/// Whose environment a launch's [`Launch::env`] pairs are.
///
/// The question is *where the launch can run*, because the two backends hold an
/// environment in different places. The subprocess one sets the pairs on the
/// command it spawns, so they are that launch's and nobody else's. The library
/// one has nowhere per-launch to put them — `oneagentgraph` composes a member's
/// environment from the hosting process's, and says so — so [`export`] writes
/// them onto *this* process, where every concurrent launch shares them.
///
/// That is exact for a pair constant across a driver's launches and wrong for
/// any other, so the caller that knows says which it has and
/// [`GraphRun::start`] picks the backend that can keep it.
///
/// Each variant names **whose the pairs are**, which is the caller's own
/// statement about its values, rather than the backend that keeps them — because
/// which backend a launch reaches is [`GraphRun::start`]'s answer and depends on
/// the host as well as on the launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Environment {
    /// Constant for the life of a driver — the run's own id, where its ledger
    /// lives — so one process-wide copy is every launch's own answer.
    Shared,
    /// This launch's own: a value no other launch may read or overwrite.
    ///
    /// A request for isolation rather than a promise of it, which is why it is
    /// not named for the process it usually gets: [`GraphRun::start`] gives such
    /// a launch a process of its own wherever the host has one to give, and a
    /// host that has none — see [`retainable`] — runs it in this process,
    /// sharing the pairs exactly as it did before this variant existed. Every
    /// dispatch the `onepipeline` binary makes is on the first side of that
    /// line, because [`crate::run`] is what puts it there.
    PerLaunch,
}

/// How this launch's **caller** learns that the graph has stopped.
///
/// Not a preference: it decides what the launch has to hold on to. The sibling
/// emits `graph-settled`, *then* stamps `finished_ms` onto its run record and
/// writes it, and only then reaps whatever its members left running — three
/// steps on one scheduler thread, and a launch released by the announcement
/// alone is released inside them. Where the launch is a retained process, what
/// is released reaches its own exit and takes that thread with it, wherever it
/// was: a caller reading the record in there meets a graph that has said it is
/// done and a record that does not say so, and one reading it after such a
/// teardown meets a record that never will — or, when the exit landed between
/// the write's truncation and its bytes on a sibling before 0.9.2, no record at
/// all, which is a run the sibling's own `history` no longer lists.
///
/// So neither launch exits inside the **write**. What the two differ on is the
/// reap: the launch that will be *read off its record* holds until the sibling's
/// own wait returns, reap included, and the one whose caller settles on the
/// envelope it relayed holds only until the record carries its ending — see
/// [`hold_until_ending_recorded`] — which is what keeps a dispatch settling on
/// its terminal event rather than on the graph's final teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ending {
    /// The terminal envelope this launch relays. The caller is reading the
    /// stream — every dispatch — and it has the graph's answer the moment the
    /// graph gives it, held only for the record's write and never for the reap.
    Announced,
    /// The graph's own run record, and the process holding it. The observer's
    /// launcher is the one caller that never waits for what it started: it
    /// probes whether the graph is gone and reads the ending off the record, so
    /// neither may say so before that record carries one.
    Recorded,
}

/// How long an announced launch is held for the sibling's write of its ending
/// before it is released without one.
///
/// Nothing sits between the announcement and that write on the sibling's
/// scheduler thread, so on any host that is running it the write lands within
/// the relay's next few polls; the bound is only for a thread that died or
/// blocked between the two, and it caps what a settled node's dispatch can be
/// held for a record nobody will read.
const RECORD_WRITE_BOUND: Duration = Duration::from_secs(5);

/// Hold until the sibling's run record carries its ending, or
/// [`RECORD_WRITE_BOUND`] has passed — whichever comes first.
///
/// The ending is what the sibling writes onto its record after announcing
/// `graph-settled` and before its final reap, by renaming a finished record onto
/// the name while holding that record's lock. What releases this is the record
/// **read back whole with `finished_ms` on it**, as the sibling's own `Record`,
/// so a launch released here cannot exit ahead of that rename and leave a record
/// that never says how it ended.
///
/// Every poll is a read that **cannot block** and that never opens what is not
/// a regular file — see [`ending_recorded`] for both and why each is needed —
/// so the bound is the bound whatever stands at the path. The interval this
/// closes is the one
/// `dispatch::a_dispatch_records_its_ending_before_its_launch_can_exit` widens
/// by holding the record's lock, which is why this poll never takes it: a read
/// that waited on that lock would outlast the bound. That journey also keeps the
/// lock past the bound, and holds that the launch is released on it.
///
/// Not the sibling's own `wait`, which returns only after its final reap — the
/// boundary `a_dispatch_settles_on_its_terminal_event_while_the_graphs_final_
/// reaper_runs` keeps a dispatch's settlement ahead of: a release on the bound
/// rather than on the record would let that reap's kill land first, so the
/// same journey is what holds that this releases on the record.
fn hold_until_ending_recorded(state_dir: &Path, run_id: &GraphRunId) {
    let record = state_dir.join(run_id).join(oneagentgraph::run::RECORD_FILE);
    let until = Instant::now() + RECORD_WRITE_BOUND;
    while Instant::now() < until {
        if ending_recorded(&record) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the sibling's run record at `record` parses and carries its ending,
/// read without ever blocking on the path.
///
/// Two readings of what stands there, because each closes a hole the other
/// leaves. The **path** is asked first, and one that is not a regular file is
/// not opened at all: opening a FIFO's reading end releases a writer held at
/// its other end before a byte is read, and a poll must never act on the path.
/// Then the open is **non-blocking** and judged by the **handle**: a path
/// answered by one call and opened by the next can be replaced between them,
/// and what is read here is only ever what was opened, through an open that
/// returns at once whatever it met — so the bound above is the bound whatever
/// the path becomes.
fn ending_recorded(record: &Path) -> bool {
    use std::io::Read as _;

    if !std::fs::metadata(record).is_ok_and(|shape| shape.is_file()) {
        return false;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let Ok(mut opened) = options.open(record) else {
        return false;
    };
    if !opened.metadata().is_ok_and(|shape| shape.is_file()) {
        return false;
    }
    let mut text = String::new();
    if opened.read_to_string(&mut text).is_err() {
        return false;
    }
    serde_json::from_str::<oneagentgraph::run::Record>(&text)
        .is_ok_and(|record| record.finished_ms.is_some())
}

/// One in-process graph launch, as [`GraphRun::in_library`] receives it.
///
/// The [`Launch`] both backends take, narrowed to what a library run needs and
/// carrying the labels **already rendered** as the `k=v` pairs the sibling
/// parses: [`drive`] receives them that way, because it is the retained process
/// and what reached it came off a command line. [`GraphRun::start`] renders its
/// own with [`label_args`], so both callers hand the sibling's parser the same
/// spelling. A value rather than eight arguments, for the reason [`Launch`] is
/// one.
#[derive(Debug, Clone, Copy)]
struct LibraryLaunch<'a> {
    graph: &'a str,
    task: &'a str,
    dir: &'a Path,
    labels: &'a [String],
    env: &'a [(String, String)],
    sets: &'a [String],
    filter: Option<&'a EventFilter>,
    follow_events: Option<&'a Path>,
    ending: Ending,
    continues: Option<&'a oneagentgraph::run::Continues>,
}

#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    /// The agent-graph config to run.
    pub graph: &'a str,
    /// The task prose every member without its own is given.
    pub task: &'a str,
    /// The directory the graph's members work in.
    pub dir: &'a Path,
    /// The labels stamped on every envelope this launch relays.
    pub labels: &'a Labels,
    /// Environment exported to the launch, beyond this process's own.
    pub env: &'a [(String, String)],
    /// Whose environment [`env`](Self::env) is, which decides where the launch
    /// can run.
    pub environment: Environment,
    /// Opaque graph-config overrides, applied in order.
    pub sets: &'a [String],
    /// What this launch may relay onto the run's merged store, or everything.
    ///
    /// The run's own say over a source it does not itself produce: filtering
    /// belongs to the library that owns the stream, so what a launch is told not
    /// to emit is never emitted rather than read and dropped here.
    pub filter: Option<&'a EventFilter>,
    /// The NDJSON stream the graph follows, its `reset_on` clocks reading what is
    /// appended to it after graph start. An observer's is its run's own journal;
    /// a node's launch follows nothing.
    pub follow_events: Option<&'a Path>,
    /// Where the started graph's own output goes.
    pub output: GraphOutput<'a>,
    /// How this launch's caller learns the graph has stopped, which is what
    /// decides whether the launch is held until its record says so.
    pub ending: Ending,
    /// An earlier graph run whose two-party members' conversations this launch continues:
    /// a redone draft's worker, reopened in the directory its conversation was filed under.
    /// `None` starts every conversation fresh.
    pub continues: Option<&'a oneagentgraph::run::Continues>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// A started graph's output, from the reading side.
///
/// One value rather than a field per destination: a launch's output went to a
/// pipe or to a file, never to both and never to neither, and which one decides
/// where its announcement and its refusal are read from. Held as two `Option`s
/// those two questions could disagree — a launch with neither would be asked for
/// its answer in a file it does not have, and wait out the backstop for a
/// refusal already sitting on its pipe.
#[derive(Debug)]
enum Output {
    /// Piped here, and read on this side: both streams belong to the arm that
    /// has them, so a logged launch cannot be holding a drain of a pipe it was
    /// never given.
    Relayed {
        /// The reader lives on this side rather than on the child because the
        /// handshake reads the first line off it and
        /// [`events`](GraphRun::events) reads the rest; `None` is that stream
        /// handed on, not a relayed launch that never had one.
        stdout: Option<BufReader<std::process::ChildStdout>>,
        /// This launch's stderr, drained as it arrives rather than read when
        /// somebody asks — see [`Said`].
        stderr: Said,
    },
    /// Appended to this file, from the offset this launch's own output starts
    /// at. It is the only place a refusal's message exists for a launch that
    /// logs.
    ///
    /// The offset is what makes a *second* launch into one log readable, and a
    /// driver that restarts the graph watching its run makes exactly that: it
    /// starts the replacement into the log it has been writing all along. A
    /// handshake reading that file from the top would find the announcement of
    /// the observer that already died and take it for this one's — reporting a
    /// graph that refused as a graph that started, under the run id of a graph
    /// that is gone — and a refusal's evidence would be whatever the file
    /// happened to end with rather than what this launch said.
    Logged {
        path: PathBuf,
        /// The file's length when this launch was started: everything before it
        /// belongs to somebody else.
        from: u64,
        /// How far [`logged_envelopes`](GraphRun::logged_envelopes) has read,
        /// so a caller polling it is handed each envelope once. Starts at
        /// `from`, and never moves into a line the writer has not terminated.
        read_to: u64,
    },
}

/// What a logged launch has written into its file, from where its own output
/// begins.
///
/// Leniently, like every other read of a file a live writer is appending to: a
/// file that is not there yet, a tail that is not whole UTF-8 because a write is
/// half-done, and an offset past the end are all "nothing yet" rather than
/// failures — the caller is polling, and it asks again.
fn logged_since(path: &Path, from: u64) -> String {
    use std::io::{Read, Seek};
    let mut said = String::new();
    let _ = std::fs::File::open(path).and_then(|mut file| {
        file.seek(std::io::SeekFrom::Start(from))?;
        file.read_to_string(&mut said)
    });
    said
}

/// The executable that answers this crate's own command line, once the caller
/// that owns that command line has said which one it is.
///
/// A retained launch is *this build* asked to [`drive`] a graph, and knowing
/// which file that is cannot be guessed: `std::env::current_exe` answers with
/// whatever program is running, and this crate is a **library** as well as a
/// binary — so an embedding consumer that reached the executor seam directly
/// would have had its own program spawned with a verb it has never heard of.
/// [`crate::run`] is what knows, because parsing this crate's `Cli` is what makes
/// a process one that speaks it, and it says so once.
static SPEAKS_THIS_CLI: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Record that this process's executable answers this crate's command line.
///
/// Called by [`crate::run`] and nowhere else: that function *is* the command
/// line, so reaching it is the proof. Idempotent — a driver calls it once and a
/// retained `drive` child calls it again in its own process.
pub fn speaks_this_cli(exe: PathBuf) {
    let _ = SPEAKS_THIS_CLI.set(exe);
}

/// The executable that answers this crate's command line, where this process is one.
pub(crate) fn this_cli() -> Option<&'static Path> {
    SPEAKS_THIS_CLI.get().map(PathBuf::as_path)
}

/// Whether a launch can be given a process of its own, and with what.
///
/// Two ways and no third: an installed sibling the operator named at
/// [`BINARY_ENV`], or this executable — when something has said which file that
/// is. A consumer that linked this crate and never went through [`crate::run`]
/// has neither, and its launches stay in its own process.
fn retainable() -> bool {
    overridden() || SPEAKS_THIS_CLI.get().is_some()
}

/// The command a retained launch runs its graph with: *this executable*, asked
/// to [`drive`] the graph.
///
/// Self-exec rather than resolving `oneagentgraph` by name, which would compose
/// whatever the host installed — a second parser that can refuse what the
/// attached path accepts. [`BINARY_ENV`] is the explicit, all-or-nothing
/// override, and the only way an installed sibling is composed instead.
///
/// The task is never spelled on that command line: it goes as `--task-file`,
/// naming `task_file`, to whichever binary this is. See [`TaskFile`].
fn retained_command(launch: &Launch<'_>, task_file: &Path) -> Result<Command> {
    let Launch {
        graph,
        dir,
        sets,
        filter,
        follow_events,
        ending,
        ..
    } = *launch;
    let labels = label_args(launch.labels);
    let mut command = match overridden() {
        true => {
            let mut command = Command::new(binary());
            command.arg("run").arg(graph);
            // The override's own CLI has to be told which of its renderings to
            // emit; this build's `drive` has only the one.
            command.arg("--output").arg("json");
            command
        }
        false => {
            let exe = SPEAKS_THIS_CLI.get().cloned().map_or_else(
                || {
                    // Only a caller that never went through `crate::run` reaches
                    // this, and only for a `Logged` launch — which that caller
                    // cannot ask for either, because `--detach` is a verb of the
                    // command line it did not use.
                    std::env::current_exe().map_err(|e| {
                        sibling(format!(
                            "cannot find this executable to retain a driver: {e}"
                        ))
                    })
                },
                Ok,
            )?;
            let mut command = Command::new(exe);
            command.arg(DRIVE_VERB).arg(graph);
            // A launch read off its record is one this process must not exit
            // ahead of the sibling's own wait for, reap included. The sibling's
            // `run` already blocks until it has written one, so the flag is this
            // build's own `drive` and nothing is spelled onto an overridden
            // binary's command line that it has never heard of.
            if ending == Ending::Recorded {
                command.arg(AWAIT_ENDING_FLAG);
            }
            command
        }
    };
    command.arg("--task-file").arg(task_file);
    command.arg("--dir").arg(dir);
    for label in &labels {
        command.arg("--label").arg(label);
    }
    for value in sets {
        command.arg("--set").arg(value);
    }
    // Spelled the same to both, because both parse it the same way: this build's
    // own `drive` and the sibling's `run` each read a `--event-filter` that
    // starts with `{` as the document itself. Rendered rather than passed as the
    // spec an operator typed, so a launch never re-reads a file that may have
    // changed — or vanished — since the launch that validated it.
    if let Some(filter) = filter {
        command.arg("--event-filter").arg(
            serde_json::to_string(filter)
                .map_err(|error| sibling(format!("rendering the event filter: {error}")))?,
        );
    }
    // Spelled the same to both too: the sibling's `run` takes this flag, and this
    // build's `drive` takes it so the retained graph is told what the attached
    // one is.
    if let Some(path) = follow_events {
        command.arg("--follow-events").arg(path);
    }
    // Spelled the same to both, as the sibling's `run` spells them, which this build's `drive`
    // takes too.
    if let Some(continues) = launch.continues {
        command.arg("--continues").arg(continues.run.as_str());
        if let Some(tokens) = continues.compact_above_tokens {
            command
                .arg("--compact-above-tokens")
                .arg(tokens.to_string());
        }
    }
    Ok(command)
}

/// This crate's filter, as the sibling's own type.
///
/// Through the wire shape rather than field by field, because the wire shape is
/// what the grammar is: the two types are the same document by contract, and
/// crossing at their `Serialize`/`Deserialize` is what makes a field one of them
/// grows and the other has not a refusal here rather than a value silently
/// dropped on the way through. The sibling's own reader is also the one that
/// decides whether it will accept the spec, which is the answer that matters —
/// this is the value it is about to filter with.
fn sibling_filter(filter: &EventFilter) -> Result<oneagentgraph::event::EventFilter> {
    let document = serde_json::to_string(filter)
        .map_err(|error| sibling(format!("rendering the event filter: {error}")))?;
    serde_json::from_str(&document)
        .map_err(|error| sibling(format!("`oneagentgraph` refused the event filter: {error}")))
}

impl ProcessGraphRun {
    /// Start a graph, with its envelopes going wherever `output` says.
    pub fn start(launch: &Launch<'_>) -> Result<Self> {
        let output = launch.output;
        let task = TaskFile::write(launch.task)?;
        let mut command = retained_command(launch, &task.arg)?;
        for (key, value) in launch.env {
            command.env(key, value);
        }
        // Nothing to read — except on Windows, where the child's standard input
        // is the handle by which it holds its task: see [`TaskFile::spawn`].
        command.stdin(Stdio::null());
        // Where this launch's own output will start, read **before** the child
        // exists so that nothing it writes is counted as somebody else's. A file
        // that is not there yet begins at nought, which is the ordinary case: the
        // first launch into a fresh run directory.
        let mut logged_from = 0;
        match output {
            GraphOutput::Relayed => {
                command.stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            GraphOutput::Logged(path) => {
                logged_from = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
                // One file, opened twice: the two streams interleave the way
                // they would on a terminal, which is how they are read.
                let log = |path: &Path| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .map_err(|e| {
                            sibling(format!(
                                "cannot open {} for the driver: {e}",
                                path.display()
                            ))
                        })
                };
                command.stdout(log(path)?).stderr(log(path)?);
            }
        }
        let mut child = task
            .spawn(&mut command)
            .map_err(|e| sibling(format!("cannot start `{} run`: {e}", binary())))?;
        // The instant the child exists and has been handed its task: where a
        // journey ends this launcher, to show the child owns its task from its
        // creation rather than from anything this process does after it.
        if let Err(error) = crate::ordering::meet(TASK_HANDED_GATE_ENV) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let pid = child.id();
        // The destination asked for is the destination recorded, so the two
        // cannot come apart: a relayed launch reads its pipe even on the host
        // where taking the handle back off the child somehow gave nothing, and
        // reports that silence as the launch failing to answer.
        //
        // The stderr drain starts here rather than reading when somebody asks:
        // the reader of a pipe waits for every writing handle to close, and what
        // this launch is owed is what *its* process said.
        let output = match output {
            GraphOutput::Relayed => Output::Relayed {
                stdout: child.stdout.take().map(BufReader::new),
                stderr: Said::draining(child.stderr.take()),
            },
            GraphOutput::Logged(path) => Output::Logged {
                path: path.to_path_buf(),
                from: logged_from,
                read_to: logged_from,
            },
        };
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            pid,
            output,
            started_with: Vec::new(),
            run_id: None,
            streamed_run_id: Arc::default(),
            _task: task,
        })
    }

    /// Wait for the graph to say it started, and report it if it did not.
    ///
    /// Spawning proves a program was found, and nothing else. A graph that
    /// rejects its arguments — an unreadable config, a label it reserves — has
    /// exited before it drove anything, and a launcher that only asked whether
    /// the *spawn* worked answers with an exit 0 and the pid of a dead process.
    /// The run then sits with nothing driving it, and the message saying why is
    /// in a stream nobody read.
    ///
    /// So this waits for an **answer** rather than for a stopwatch: a graph
    /// announces itself with an envelope before it does any work, so the launch
    /// returns on whichever comes first — that envelope, or the process's exit —
    /// and, in the one case that is neither, when it has been silent for the
    /// [backstop](DEFAULT_STARTUP_TIMEOUT_SECONDS). A window a refusal merely
    /// has to outlast is what this replaced: it passed the launch on "still
    /// alive", which a graph delayed by scheduling or by its own startup work
    /// satisfies right up until it exits non-zero a moment later.
    ///
    /// **Whichever comes first**, and nothing after it. A graph that announced
    /// itself and then died has started, and its driver dying afterwards is what
    /// `DRIVER DEAD` and `adopt` are for; looking again after the answer would
    /// only make the same scenario land differently depending on which process
    /// the scheduler ran next.
    ///
    /// A graph that *succeeded* before answering is not a failure either. It ran
    /// whatever it was given and finished, which the caller reads from the
    /// stream and the ledger like any other settlement.
    pub fn confirm_started(&mut self) -> Result<()> {
        // On where the output went, not on whether a stream happens to be in
        // hand: those are the same question only as long as they agree.
        let piped = match &mut self.output {
            Output::Relayed { stdout, .. } => stdout.take(),
            // Written to a file, so the answer is read from there.
            Output::Logged { .. } => return self.await_logged_line(),
        };
        match piped {
            // Piped here, so the first line is the answer — and it is an
            // envelope the caller is owed, not a token to spend.
            Some(reader) => self.await_first_line(reader),
            // A pipe was asked for and there is nothing to read it with, so the
            // graph cannot answer through it. Its exit is the whole answer.
            None => self.settle_unstarted(),
        }
    }

    /// The handshake for a launch whose output is piped here.
    fn await_first_line(&mut self, reader: BufReader<std::process::ChildStdout>) -> Result<()> {
        // On a thread, because a read of a pipe blocks until the graph writes,
        // dies, or neither — and the third is exactly what this call must not
        // hang on. The reader is handed back with what was read, so the stream is
        // whole again whichever way the answer came.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name(format!("{}-handshake", binary()))
            .spawn(move || {
                let mut reader = reader;
                let mut read = Vec::new();
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Err(error) => break tx.send((Some(error), read, reader)),
                        // End of stream: it will say nothing more.
                        Ok(0) => break tx.send((None, read, reader)),
                        Ok(_) => {
                            let announced = is_envelope(&line);
                            read.push(line);
                            if announced {
                                break tx.send((None, read, reader));
                            }
                        }
                    }
                }
            })
            .map_err(|e| sibling(format!("cannot wait for `{} run` to start: {e}", binary())))?;

        match rx.recv_timeout(startup_timeout()) {
            // Everything read on the way to the answer is the caller's, whether
            // or not it was the answer: a line this build cannot parse is one
            // `events` reports as skipped, and a handshake that ate it would
            // hide the gap it leaves.
            Ok((error, read, reader)) => {
                let announcement = read.last().and_then(|line| envelope_of(line));
                let announced = announcement.is_some();
                self.run_id = announcement.as_ref().and_then(announced_run);
                // Put back rather than reassigned: this arm is the one the
                // reader came off a moment ago, and its drain of the other
                // stream has been running since the launch.
                if let Output::Relayed { stdout, .. } = &mut self.output {
                    *stdout = Some(reader);
                }
                self.started_with = read;
                match error {
                    Some(error) => Err(sibling(format!(
                        "cannot read `{} run`'s first envelope: {error}",
                        binary()
                    ))),
                    // It announced itself, so it started.
                    None if announced => Ok(()),
                    // The stream ended without one, so its exit is the whole
                    // answer.
                    None => self.settle_unstarted(),
                }
            }
            Err(_) => self.gave_no_answer(),
        }
    }

    /// The handshake for a launch whose output goes to a file.
    ///
    /// The announcement is looked for first, so this reads the same way the
    /// piped side does: whichever answer the graph gave first is the answer. A
    /// graph that announced itself and then died started — the launch is what
    /// starts it, and a driver that dies afterwards is what `DRIVER DEAD` and
    /// `adopt` are for.
    ///
    /// Whether it has exited is asked *before* the log is read, never after. A
    /// graph writes its announcement before it exits, so a log read after an
    /// exit was seen holds every line the graph will ever write; read the other
    /// way round, a graph that announced itself and exited between the two would
    /// be taken as started with no run id to address it by.
    fn await_logged_line(&mut self) -> Result<()> {
        let deadline = Instant::now() + startup_timeout();
        loop {
            // llmlint: ignore-block[changed_behavior_has_e2e] the two orders differ only for an
            // announcement written inside one iteration, between these two statements, which no
            // driver outside this process can schedule: a graph that announced and exited before
            // the look reads the same either way. The journey that exposes the race is
            // `driver::the_shipped_bound_is_eight_restarts_and_an_unreadable_one_falls_back_to_it`,
            // which counts every observer's run id and failed intermittently with the read first.
            let waited = held(&self.child).try_wait();
            if let Some(announcement) = self.logged_envelope() {
                self.run_id = announced_run(&announcement);
                return Ok(());
            }
            // llmlint: ignore-end[changed_behavior_has_e2e]
            match waited {
                Err(error) => {
                    return Err(sibling(format!(
                        "cannot tell whether `{} run` started: {error}",
                        binary()
                    )))
                }
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return self.refused(status),
                Ok(None) => {}
            }
            if Instant::now() >= deadline {
                return self.gave_no_answer();
            }
            std::thread::sleep(LAUNCH_POLL);
        }
    }

    /// The first whole envelope this launch has written into its log, if any.
    ///
    /// A *complete* line — one the writer has terminated — that the envelope
    /// schema accepts. Both streams share the file, so this looks past whatever
    /// the graph said on stderr, and past a line from a build whose shape this
    /// one cannot read, rather than taking either for an announcement.
    fn logged_envelope(&self) -> Option<Envelope> {
        let Output::Logged { path, from, .. } = &self.output else {
            return None;
        };
        let text = logged_since(path, *from);
        text.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .find_map(envelope_of)
    }

    /// The envelopes a **logged** launch has written since this was last asked,
    /// each handed out once.
    ///
    /// The reader a driver that retained a run's observer has of what that
    /// observer says: a logged launch's stream is its file, and
    /// [`events`](Self::events) — which is the pipe — has nothing for it. Read on
    /// [`logged_envelope`](Self::logged_envelope)'s terms — whole lines the
    /// writer has terminated, past whatever the graph said on stderr and past a
    /// line this build cannot read — from where the last read stopped, so a
    /// caller polling it sees each envelope once and a line still being written
    /// is left for the next poll. Empty for a relayed launch, whose envelopes
    /// are on its pipe.
    fn logged_envelopes(&mut self) -> Vec<Envelope> {
        let Output::Logged { path, read_to, .. } = &mut self.output else {
            return Vec::new();
        };
        let text = logged_since(path, *read_to);
        let mut envelopes = Vec::new();
        for line in text.split_inclusive('\n') {
            if !line.ends_with('\n') {
                break;
            }
            *read_to += line.len() as u64;
            if let Some(mut envelope) = envelope_of(line) {
                adopt_labels(&mut envelope.labels);
                envelopes.push(envelope);
            }
        }
        envelopes
    }

    /// The graph closed its stream without announcing itself: report whatever it
    /// exited with.
    fn settle_unstarted(&mut self) -> Result<()> {
        let deadline = Instant::now() + startup_timeout();
        loop {
            let waited = held(&self.child).try_wait();
            match waited {
                Err(error) => {
                    return Err(sibling(format!(
                        "cannot tell whether `{} run` started: {error}",
                        binary()
                    )))
                }
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return self.refused(status),
                Ok(None) if Instant::now() >= deadline => return self.gave_no_answer(),
                Ok(None) => std::thread::sleep(LAUNCH_POLL),
            }
        }
    }

    /// A launch the graph ended instead of driving.
    fn refused(&mut self, status: std::process::ExitStatus) -> Result<()> {
        Err(sibling(format!(
            "`{} run` {} instead of driving the run: {}",
            binary(),
            ended(&status),
            self.evidence()
        )))
    }

    /// A launch that neither started nor ended. It is not left running: nothing
    /// would ever collect it, and the caller is being told it did not start.
    fn gave_no_answer(&mut self) -> Result<()> {
        {
            let mut child = held(&self.child);
            let _ = child.kill();
            let _ = child.wait();
        }
        Err(sibling(format!(
            "`{} run` neither started nor exited within {}s, so nothing is driving the run: {}",
            binary(),
            startup_timeout().as_secs(),
            self.evidence()
        )))
    }

    /// What the graph itself said, from wherever its output went.
    ///
    /// The tail rather than the head: a refusal is the last thing a program
    /// writes, and a logged launch's file also holds whatever it managed to emit
    /// first.
    fn evidence(&mut self) -> String {
        let text = match &self.output {
            Output::Logged { path, from, .. } => logged_since(path, *from),
            Output::Relayed { .. } => self.said(),
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return "it said nothing".to_string();
        }
        let mut tail: Vec<char> = trimmed.chars().rev().take(EVIDENCE_CHARS).collect();
        tail.reverse();
        tail.into_iter().collect()
    }

    /// The envelopes it has produced, taken once.
    ///
    /// A line the envelope schema does not accept is skipped rather than ending
    /// the stream: a sibling emitting a kind this build does not know is not a
    /// reason to stop relaying the ones it does.
    ///
    /// The line the handshake read is put back at the head: it is the graph's
    /// own `graph-started`, and a launcher that swallowed it would leave the
    /// merged store without the event that says the driver began.
    pub fn events(&mut self) -> Box<dyn Iterator<Item = Result<Envelope>> + Send> {
        let piped = match &mut self.output {
            // Taken for good: the stream is the caller's from here.
            Output::Relayed { stdout, .. } => stdout.take(),
            // A logged launch's envelopes are in its file, which stays named —
            // its refusal is still read from there.
            Output::Logged { .. } => None,
        };
        let Some(stdout) = piped else {
            return Box::new(std::iter::empty());
        };
        let announced: Vec<_> = std::mem::take(&mut self.started_with);
        let streamed_run_id = Arc::clone(&self.streamed_run_id);
        Box::new(
            announced
                .into_iter()
                .map(Ok)
                .chain(relayed_lines(stdout, {
                    let child = Arc::clone(&self.child);
                    move || over(&child)
                }))
                .filter_map(move |line| match line {
                    // A stream that broke is not a stream that ended. Read as the same
                    // thing, a relay stops mid-run and reports a clean finish, and the
                    // turns after the break are lost with nothing saying so.
                    Err(error) => Some(Err(sibling(format!(
                        "reading `{} run` output: {error}",
                        binary()
                    )))),
                    Ok(line) if line.trim().is_empty() => None,
                    Ok(line) => match serde_json::from_str::<Envelope>(&line) {
                        Ok(mut envelope) => {
                            // Before the labels are adopted, which fills an
                            // absent `run_id` with this crate's own run.
                            if streamed_run_id.get().is_none()
                                && envelope.source == crate::event::Source::Agentgraph
                            {
                                if let Some(id) = announced_run(&envelope) {
                                    let _ = streamed_run_id.set(id);
                                }
                            }
                            adopt_labels(&mut envelope.labels);
                            Some(Ok(envelope))
                        }
                        Err(_) => {
                            report_skipped(1);
                            None
                        }
                    },
                }),
        )
    }

    /// Block until the graph settles, and report whether it succeeded.
    pub fn wait(&mut self) -> Result<Settled> {
        let status = held(&self.child)
            .wait()
            .map_err(|e| sibling(format!("waiting for `{} run`: {e}", binary())))?;
        Ok(Settled {
            code: status.code(),
            stderr: self.said(),
        })
    }

    /// Everything this launch said on its stderr, as the drain has it.
    ///
    /// A logged launch has no drain — its stderr is the file — and its own
    /// reader of that file is [`evidence`](Self::evidence).
    fn said(&self) -> String {
        match &self.output {
            Output::Relayed { stderr, .. } => stderr.settled(),
            Output::Logged { .. } => String::new(),
        }
    }

    /// The started process's id, for the ledger's record of what is running.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The graph run's own id, once its announcement or its relayed stream has
    /// named it.
    pub fn run_id(&self) -> Option<&GraphRunId> {
        self.run_id.as_ref().or_else(|| self.streamed_run_id.get())
    }

    /// Whether the graph process has ended, reaping it if it has.
    ///
    /// Reaping is the point. A child nobody waits on stays a zombie, and a
    /// zombie answers a liveness probe as alive — so an attach that never
    /// collected its driver would report a run as driven long after nothing
    /// was driving it.
    pub fn has_exited(&mut self) -> bool {
        matches!(held(&self.child).try_wait(), Ok(Some(_)))
    }
}

/// Put a launch's own pairs on **this** process, so the library path exports
/// what [`Launch::env`] promises.
///
/// The subprocess path sets them on the command it spawns, and every member of
/// that graph inherits them. The library path had the same effect until
/// `oneagentgraph 0.2.18` composed a member's environment per launch; from there
/// a member's turn is an `oneharness_core` call whose harness child inherits
/// *the hosting process's* environment, and the map handed to
/// [`oneagentgraph::run::start`] reaches only the `${VAR}` expansion of the
/// graph's own `env:` block. A pair set nowhere else therefore reached nothing —
/// silently, and on one backend of two. That is the split
/// [`GraphRun::start`]'s `dir` exists to prevent, so it is closed the same way:
/// both backends give a graph's members one answer.
///
/// Process-wide, which is what the module's **Concurrency** note is about, and
/// what makes it safe here is *which* pairs these are: a launch carries the
/// run's own id and where its ledger lives, both constant for the life of a
/// driver, and one driver drives one run. A per-node value must never come
/// through here — and cannot, because a launch that carries one declares
/// [`Environment::PerLaunch`] and never reaches this backend at all.
fn export(env: &[(String, String)]) {
    for (key, value) in env {
        // A pair already holding what it is about to be given is left alone. The
        // caller that made this per-dispatch is `crate::executor`, and a driver's
        // several concurrent dispatches all carry the same run id — so writing it
        // once and then reading it is the difference between one process-wide
        // mutation per driver and one per node.
        if std::env::var(key).is_ok_and(|held| &held == value) {
            continue;
        }
        std::env::set_var(key, value);
    }
}

impl GraphRun {
    /// Start a graph through the sibling library. Detached launches retain the
    /// process boundary because a library scheduler thread cannot survive this
    /// process exiting.
    ///
    /// `dir` is required: the two backends have no common default for an absent
    /// one — the CLI's is `.`, resolved against whatever process spawns the
    /// graph, and the library's would be this process's own — so a caller that
    /// said nothing would send a different `--cwd` to the harness depending on
    /// which backend it happened to take. Naming it is the only way a run gets
    /// one answer.
    ///
    /// A launch whose environment is [`Environment::PerLaunch`] takes the
    /// subprocess backend wherever there is one to take, because that is the
    /// only place its pairs can be its own: see [`Environment`] and [`export`].
    /// [`retainable`] is where there is not — a consumer that linked this crate
    /// and never went through [`crate::run`], which has no executable to retain
    /// and no sibling named to run instead — and that launch runs here, sharing
    /// the pairs as it always did. Both arms are driven through the public
    /// executor seam:
    /// `dispatch::a_dispatchs_scratch_directory_reaches_the_turn_the_library_backend_runs`
    /// is the retained one, and
    /// `contract::a_dispatch_built_outside_a_run_still_carries_its_controls_into_the_launch`
    /// is the other — a `PerLaunch` dispatch from a test binary that never
    /// parsed this crate's `Cli`, which is exactly the consumer this arm is for.
    pub fn start(launch: &Launch<'_>) -> Result<Self> {
        if matches!(launch.output, GraphOutput::Logged(_))
            || (launch.environment == Environment::PerLaunch && retainable())
            || std::env::var_os(BINARY_ENV).is_some()
        {
            return ProcessGraphRun::start(launch).map(|run| Self {
                backend: GraphBackend::Process(run),
            });
        }
        Self::in_library(&LibraryLaunch {
            graph: launch.graph,
            task: launch.task,
            dir: launch.dir,
            labels: &label_args(launch.labels),
            env: launch.env,
            sets: launch.sets,
            filter: launch.filter,
            follow_events: launch.follow_events,
            ending: launch.ending,
            continues: launch.continues,
        })
    }

    /// Start a graph through the sibling library, in this process.
    fn in_library(launch: &LibraryLaunch<'_>) -> Result<Self> {
        let LibraryLaunch {
            graph,
            task,
            dir,
            labels,
            env,
            sets,
            filter,
            follow_events,
            ending,
            continues,
        } = *launch;
        let mut run_env = process_env();
        run_env.extend(env.iter().cloned());
        export(env);
        let labels = labels
            .iter()
            .map(|label| {
                oneagentgraph::run::parse_label(label).map_err(|error| sibling(error.to_string()))
            })
            .collect::<Result<Vec<_>>>()?;
        let overrides = sets
            .iter()
            .map(|value| {
                oneagentgraph::run::parse_set(value).map_err(|error| sibling(error.to_string()))
            })
            .collect::<Result<Vec<_>>>()?;
        let state_dir = state_dir(&run_env);
        let request = oneagentgraph::run::Request {
            graph: oneagentgraph::config::ConfigRef(graph.to_string()),
            task: Some(task.to_string()),
            dir: dir.to_path_buf(),
            labels,
            overrides,
            filter: filter.map(sibling_filter).transpose()?,
            state_dir,
            oneharness_bin: oneharness_bin(&run_env),
            follow_events: follow_events.map(Path::to_path_buf),
            continues: continues.cloned(),
        };
        let running = crate::spans::within("oneagentgraph:run::start", || {
            oneagentgraph::run::start(&request, &run_env)
        })
        .map_err(|error| sibling(error.to_string()))?;
        let run_id = running.started().run_id.clone();
        let root = request.state_dir.join(&run_id);
        // Where the sibling keeps the record the relay below holds for. See
        // [`hold_until_ending_recorded`].
        let recorded_under = request.state_dir.clone();
        let recorded_as = run_id.clone();
        let relay_root = root.clone();
        let (events_tx, events_rx) = mpsc::channel();
        let (settled_tx, settled_rx) = mpsc::channel();
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let exited = Arc::new(AtomicBool::new(false));
        let thread_exited = Arc::clone(&exited);
        std::thread::Builder::new()
            .name("oneagentgraph-relay".into())
            .spawn(move || {
                let mut graph_settled = None;
                loop {
                    if let Ok(mode) = cancel_rx.try_recv() {
                        // Test failpoint only, and nothing at all where its
                        // variable is unset: a journey holds the relay here to
                        // delay its cancel past a caller's patience.
                        if let Err(error) = crate::ordering::meet(RELAYED_CANCEL_GATE_ENV) {
                            eprintln!("onepipeline: {error}");
                        }
                        // Exhaustive, so a mode the sibling adds is a compile
                        // error here rather than a kill it was never asked for.
                        let _ = match mode {
                            oneagentgraph::run::CancelMode::Stop
                            | oneagentgraph::run::CancelMode::Finish => {
                                crate::spans::within("oneagentgraph:run::cancel", || {
                                    oneagentgraph::run::cancel(
                                        &relay_root,
                                        &recorded_as,
                                        &oneagentgraph::run::CancelScope::run(),
                                        mode,
                                    )
                                })
                            }
                            oneagentgraph::run::CancelMode::Kill => running.cancel(),
                        };
                    }
                    match running.recv_timeout(Duration::from_millis(10)) {
                        Ok(Some(envelope)) => {
                            graph_settled = terminal_settlement(&envelope);
                            let envelope = relayed(envelope);
                            if events_tx.send(envelope).is_err() {
                                let _ = running.cancel();
                                break;
                            }
                            if graph_settled.is_some() {
                                break;
                            }
                        }
                        // Nothing yet. Round again — which is also what makes
                        // the cancel above reachable while the graph is quiet,
                        // so the poll is the design rather than a busy wait.
                        //
                        // The sibling reports a timeout as `Ok(None)` and keeps
                        // `Err` for a channel that is finished, so the second
                        // arm is what a newer build could start answering with.
                        // Rounding again is the safe reading of both: a relay
                        // that panicked here would take a live run down over a
                        // wait that had simply expired.
                        Ok(None) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                // The ordering [`Ending`] describes, applied: a launch read
                // off its record waits for the sibling's own `wait`, which
                // returns after that record is written and its members reaped,
                // and one settled on its announcement answers once the record
                // carries the ending — without waiting for the reap. The
                // announcement still supplies the answer where there was one —
                // the wait adds the ordering, not a second opinion about how the
                // run ended.
                let settled = match (graph_settled, ending) {
                    (Some(announced), Ending::Announced) => {
                        hold_until_ending_recorded(&recorded_under, &recorded_as);
                        announced
                    }
                    (announced, _) => {
                        let ended = settled_by(running.wait());
                        announced.unwrap_or(ended)
                    }
                };
                thread_exited.store(true, Ordering::Release);
                let _ = settled_tx.send(Ok(settled));
            })
            .map_err(|error| sibling(format!("cannot start graph relay: {error}")))?;
        Ok(Self {
            backend: GraphBackend::Library(LibraryGraphRun {
                events: Some(events_rx),
                settled: settled_rx,
                cancel: cancel_tx,
                run_id,
                root,
                exited,
            }),
        })
    }

    pub fn confirm_started(&mut self) -> Result<()> {
        match &mut self.backend {
            GraphBackend::Library(_) => Ok(()),
            GraphBackend::Process(run) => run.confirm_started(),
        }
    }

    pub fn events(&mut self) -> Box<dyn Iterator<Item = Result<Envelope>> + Send> {
        match &mut self.backend {
            GraphBackend::Library(run) => run.events.take().map_or_else(
                || {
                    Box::new(std::iter::empty())
                        as Box<dyn Iterator<Item = Result<Envelope>> + Send>
                },
                |events| Box::new(events.into_iter()),
            ),
            GraphBackend::Process(run) => run.events(),
        }
    }

    pub fn wait(&mut self) -> Result<Settled> {
        match &mut self.backend {
            GraphBackend::Library(run) => run
                .settled
                .recv()
                .map_err(|error| sibling(format!("waiting for graph run: {error}")))?,
            GraphBackend::Process(run) => run.wait(),
        }
    }

    /// The `oneagentgraph` run id this launch minted, whichever way it ran.
    ///
    /// **Not this crate's run id**, and that distinction is the whole reason
    /// this exists: the sibling addresses a run's signals — a stop among them —
    /// by the id it minted, and a caller that handed it a
    /// `onepipeline` run id would be naming a run the sibling has never heard
    /// of. The library backend is told at startup; the retained-process backend
    /// reads it off the announcement its handshake already waits for, so a
    /// detached launch knows it too — or, where no handshake ran, off the first
    /// of the graph's own envelopes its relayed stream carries.
    ///
    /// `None` only where the graph started without announcing itself — a run
    /// that succeeded before it said anything — which is the same case that
    /// leaves nothing to address.
    pub fn run_id(&self) -> Option<&GraphRunId> {
        match &self.backend {
            GraphBackend::Library(run) => Some(&run.run_id),
            GraphBackend::Process(run) => run.run_id(),
        }
    }

    /// The process this graph run's work is happening in, where it is one this
    /// crate started.
    ///
    /// `None` for the library backend, and that is not "no process": the graph
    /// is running *in this one*, and a caller recording where a run's work is
    /// records its own pid for it. The distinction is which process a teardown
    /// would have to aim at, and only the caller knows whether it is willing to
    /// name itself.
    pub fn process(&self) -> Option<u32> {
        match &self.backend {
            GraphBackend::Library(_) => None,
            GraphBackend::Process(run) => Some(run.pid()),
        }
    }

    /// Whether the graph has ended, reaping a retained process if it has.
    ///
    /// Reaping is the point for the process backend. A child nobody waits on
    /// stays a zombie, and a zombie answers a liveness probe as alive.
    pub fn has_exited(&mut self) -> bool {
        match &mut self.backend {
            GraphBackend::Library(run) => run.exited.load(Ordering::Acquire),
            GraphBackend::Process(run) => run.has_exited(),
        }
    }

    /// The envelopes a **logged** process launch has written since this was last
    /// asked, each handed out once — see [`ProcessGraphRun::logged_envelopes`].
    ///
    /// Empty for the library backend, whose envelopes are on its relay, and for
    /// a relayed process launch, whose envelopes are on its pipe.
    pub fn logged_envelopes(&mut self) -> Vec<Envelope> {
        match &mut self.backend {
            GraphBackend::Library(_) => Vec::new(),
            GraphBackend::Process(run) => run.logged_envelopes(),
        }
    }

    /// Stop the graph, whichever way it is running.
    ///
    /// Both backends, and that is the whole point of the name: a caller asking
    /// a run to stop must not get silence because of how the run happens to be
    /// reached. The library backend hands the ask to the relay, which calls the
    /// sibling's own [`cancel`](oneagentgraph::run::Running::cancel) — the same
    /// stop signal and process-tree reap the `cancel` verb performs. The
    /// process backend has no signal file to write, so it is the child that is
    /// taken down, and its descendants with it: the harness the graph started
    /// is one of them, and stopping only the parent would leave it holding the
    /// workspace.
    ///
    /// Best-effort and non-blocking in both, because a cancel is a caller
    /// changing its mind rather than an operation whose failure it can act on.
    /// [`wait`](Self::wait) is what reports how the run actually ended.
    pub fn cancel(&self) {
        match &self.backend {
            GraphBackend::Library(run) => {
                let _ = run.cancel.send(oneagentgraph::run::CancelMode::Kill);
            }
            GraphBackend::Process(run) => {
                // A cancel is best-effort by contract — the caller has changed
                // its mind rather than asked a question — so how far the
                // teardown reached is not reported back here. `wait` is what
                // says how the run actually ended.
                let _ = crate::sys::stop(run.pid(), crate::sys::Stop::Now);
            }
        }
    }

    /// Ask the graph to **finish**: every member lets its live turn close and
    /// then ends, without opening another turn of either party.
    ///
    /// The sibling's `CancelMode::Finish`, written on the caller's thread on
    /// both backends — the library one's relay is a poll away, and the engine
    /// interrupts the live turn straight after this returns, so the signal has
    /// to be on disk before that turn can close. A two-party member reads it at
    /// that close and ends rather than letting its supervisor ask the worker to
    /// carry on, which is the whole difference from a bare interrupt. Nothing is
    /// reaped: a member that never closes its turn is the deadline's
    /// [cancel](Self::cancel) to end.
    ///
    /// Best-effort, as [cancel](Self::cancel) is: a graph that never announced a
    /// run has nothing to address, and one whose signal cannot be written is
    /// said so on stderr and left to the deadline.
    pub fn finish(&self) {
        // llmlint: ignore[changed_behavior_has_e2e] covered: `cancellation.rs`'s
        // `a_cancel_of_a_silent_dispatch_asks_nothing_and_still_carries_a_deadline`
        // cancels a process-backend dispatch held before its graph says anything,
        // which is this branch, and asserts the deadline it is left to.
        let (Some(root), Some(id)) = (self.root(), self.run_id()) else {
            return;
        };
        // llmlint: ignore[changed_behavior_has_e2e] a journey cannot make this one write
        // fail without failing the backstop it would assert: the run's own `signals`
        // directory is where the deadline's kill writes its stop too, and the graph
        // reads any entry named `finish`, a directory included, as the finish itself.
        // A failure leaves the dispatch where every cooperative cancel was before.
        if let Err(error) = crate::spans::within("oneagentgraph:run::cancel", || {
            oneagentgraph::run::cancel(
                &root,
                id,
                &oneagentgraph::run::CancelScope::run(),
                oneagentgraph::run::CancelMode::Finish,
            )
        }) {
            eprintln!("onepipeline: finish graph run {id}: {error}");
        }
    }

    /// Stop the graph and end every process it started before returning —
    /// answering whether the graph itself also ended within `patience`.
    ///
    /// What a caller about to exit needs instead of a [cancel](Self::cancel)
    /// alone. The library backend's cancel is handed to a relay thread, so a
    /// process that exits on it can end before the sibling has reaped a thing,
    /// leaving a command provider running under init. So the graph's stop signal
    /// is written here, on the caller's thread; the graph is given `patience` to
    /// end and record its ending; and then the sibling's reaper is run against
    /// the graph's directory, whose contract is that nothing stamped for it is
    /// still running when it returns.
    ///
    /// The stop is asked **before** anything is ended, and the [cancel](Self::cancel)
    /// is held back to a graph that outlives `patience` or that no stop could be
    /// written for. A library graph's cancel reaps the graph's processes at once,
    /// ahead of the member that owns them seeing the stop — so a two-party member
    /// whose harness it ended read its own shutdown as a lost turn and put that to
    /// its judge side, which a host bus raises as that member failing. Asked to stop,
    /// the member marks itself stopping before it tears its harness down, and
    /// onejudge answers that rather than asking the judge
    /// (`dispatch::an_observer_stopped_at_settlement_mid_turn_raises_no_monitor_failure`).
    ///
    /// Every process that reap ends is one the sibling stamped with this graph's
    /// directory as it started it, signalled only after its pid and kernel start
    /// token are re-checked: nothing is matched by name, and a run beside this
    /// one, in a directory of its own, is never in reach. The stamp is read off
    /// each process rather than off the directory, so a graph whose directory is
    /// gone still has its processes ended.
    pub fn stop(&mut self, patience: Duration) -> bool {
        if let GraphBackend::Library(run) = &self.backend {
            let _ = run.cancel.send(oneagentgraph::run::CancelMode::Stop);
        }
        let root = self.root();
        let asked = match (&root, self.run_id()) {
            (Some(root), Some(id)) => {
                match crate::spans::within("oneagentgraph:run::cancel", || {
                    oneagentgraph::run::cancel(
                        root,
                        id,
                        &oneagentgraph::run::CancelScope::run(),
                        oneagentgraph::run::CancelMode::Stop,
                    )
                }) {
                    Ok(_) => true,
                    Err(error) => {
                        eprintln!(
                            "onepipeline: cancel observer {id}: {error}; ending its processes"
                        );
                        false
                    }
                }
            }
            _ => false,
        };
        if !asked {
            self.cancel();
        }
        let deadline = Instant::now() + patience;
        while !self.has_exited() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !self.has_exited() {
            self.cancel();
        }
        if let Some(root) = &root {
            crate::spans::within("oneagentgraph:scratch::reap", || {
                oneagentgraph::scratch::reap(root)
            });
        }
        self.has_exited()
    }

    /// The directory the sibling keeps this graph run in, where it announced one.
    fn root(&self) -> Option<PathBuf> {
        match &self.backend {
            GraphBackend::Library(run) => Some(run.root.clone()),
            GraphBackend::Process(run) => run.run_id().map(|id| state_dir(&process_env()).join(id)),
        }
    }
}

/// The task a `drive` invocation names, from whichever of its two flags carries
/// it.
///
/// The parser has already refused both and neither, so exactly one is here. The
/// file is read whole and must be UTF-8: a task is prose, and one that is not
/// text is refused naming the file rather than handed on with its bytes
/// replaced, because the members would then work on a task nobody wrote.
/// Modelled on the sibling's own `run`, which takes the same pair.
fn requested_task(args: &crate::cli::DriveArgs) -> Result<String> {
    match (&args.task, &args.task_file) {
        (Some(text), None) => Ok(text.clone()),
        (None, Some(path)) => std::fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                String::from_utf8(bytes).map_err(|error| format!("it is not UTF-8: {error}"))
            })
            .map_err(|why| {
                Error::Invalid(format!("cannot read --task-file {}: {why}", path.display()))
            }),
        _ => Err(Error::Invalid(
            "give the task with exactly one of --task and --task-file".into(),
        )),
    }
}

/// Run a graph in **this** process, streaming its envelopes as NDJSON on stdout.
///
/// The retained half of [`retained_command`]. What it writes is the same NDJSON
/// `oneagentgraph run --output json` writes, because both cross the sibling's
/// own `Serialize`, so a launcher's handshake reads either the same way.
///
/// Each line is flushed as it is written: a launcher is waiting on the
/// announcement, and a buffered one arrives after the launch has given up on it.
///
/// A refusal is left to the caller — printed by the binary with every other one,
/// into the launch log the launcher reads its evidence from.
///
/// Its `await_ending` is [`AWAIT_ENDING_FLAG`], parsed: it decides whether this process
/// may exit on the graph's announcement or has to outlive the sibling's own
/// write of the record its launcher reads. See [`Ending`].
pub fn drive(args: &crate::cli::DriveArgs) -> Result<i32> {
    use std::io::Write;

    // Read here rather than in the launcher that spelled it: this is a process
    // boundary, so the spec arrives as text and this is where it becomes a value
    // again — refused, with the offending matcher named, before a graph starts.
    let filter = args
        .event_filter
        .as_deref()
        .map(EventFilter::read)
        .transpose()?;
    let ending = match args.await_ending {
        true => Ending::Recorded,
        false => Ending::Announced,
    };
    // The earlier run a retained launch continues, read back off its argv into the sibling's
    // own type: a run id it refuses is refused here, before a graph starts.
    let continues = args
        .continues
        .as_deref()
        .map(|run| {
            oneagentgraph::run::RunId::parse(run)
                .map(|run| oneagentgraph::run::Continues {
                    run,
                    compact_above_tokens: args.compact_above_tokens,
                })
                .map_err(|error| sibling(format!("`--continues`: {error}")))
        })
        .transpose()?;
    let task = requested_task(args)?;
    let mut run = GraphRun::in_library(&LibraryLaunch {
        graph: &args.graph,
        task: &task,
        dir: &args.dir,
        labels: &args.labels,
        env: &[],
        sets: &args.sets,
        filter: filter.as_ref(),
        follow_events: args.follow_events.as_deref(),
        ending,
        continues: continues.as_ref(),
    })?;
    let mut out = std::io::stdout();
    for envelope in run.events() {
        let envelope = envelope?;
        let line = serde_json::to_string(&envelope)
            .map_err(|error| sibling(format!("rendering graph event: {error}")))?;
        writeln!(out, "{line}")
            .map_err(|error| sibling(format!("relaying graph event: {error}")))?;
        out.flush()
            .map_err(|error| sibling(format!("relaying graph event: {error}")))?;
    }
    let settled = run.wait()?;
    let said = settled.stderr.trim();
    if !said.is_empty() {
        eprintln!("{said}");
    }
    // The graph's own code, so a launcher reading this process's exit reads the
    // sibling's answer rather than a second opinion about it. A run ended by a
    // signal carries none, and the sibling's own CLI reports that as the
    // member-failed code.
    Ok(settled
        .code
        .unwrap_or(oneagentgraph::error::EXIT_MEMBER_FAILED))
}

/// How a graph run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// Its exit code, or `None` when a signal ended it.
    pub code: Option<i32>,
    /// What it wrote to stderr, for the failure's own evidence.
    pub stderr: String,
}

impl Settled {
    /// Whether the graph completed successfully.
    pub fn succeeded(&self) -> bool {
        self.code == Some(0)
    }
}

/// Where one member's in-flight turn is addressed.
///
/// Read off the sibling's own relayed envelopes rather than derived: the graph
/// run's id and the member within it are labels `oneagentgraph` stamps, and this
/// crate has no second way to know either. A node whose dispatch has not
/// produced one yet has no address, which is the same answer as a node with no
/// turn to reach.
///
/// The fields are private and [`of`](Self::of) is the only way to build one, so
/// an address that exists is one the verb can act on: a blank run id or a member
/// name that would name a path outside the run is not an address this type can
/// hold. The member is judged by the **sibling's own** predicate, because that
/// is the rule the verb applies and a second copy of it here would drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnAddress {
    /// The `oneagentgraph` run — not this crate's, which is a different run.
    run: String,
    /// The member within it whose turn is in flight.
    member: String,
}

impl TurnAddress {
    /// One address, or `None` when what was read is not one.
    pub fn of(run: &str, member: &str) -> Option<Self> {
        let mut address = Self {
            run: String::new(),
            member: String::new(),
        };
        address.set(run, member).then_some(address)
    }

    /// Make this the address [`of`](Self::of) reads `run` and `member` as, reusing what
    /// it holds; where they are not one, leave it as it was and answer `false`.
    pub(crate) fn set(&mut self, run: &str, member: &str) -> bool {
        let (run, member) = (run.trim(), member.trim());
        if run.is_empty() || !oneagentgraph::config::is_member_name(member) {
            return false;
        }
        self.run.clear();
        self.run.push_str(run);
        self.member.clear();
        self.member.push_str(member);
        true
    }

    /// The graph run this turn belongs to.
    pub fn run(&self) -> &str {
        &self.run
    }

    /// The member within it.
    pub fn member(&self) -> &str {
        &self.member
    }
}

/// How an address is written where a checkpoint keeps one: its two parts, by name.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenAddress {
    run: String,
    member: String,
}

impl serde::Serialize for TurnAddress {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        WrittenAddress {
            run: self.run.clone(),
            member: self.member.clone(),
        }
        .serialize(serializer)
    }
}

/// Read back through [`TurnAddress::of`], so a written address holds the same
/// invariant one read off a relayed record does.
impl<'de> serde::Deserialize<'de> for TurnAddress {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let written = WrittenAddress::deserialize(deserializer)?;
        Self::of(&written.run, &written.member).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "run '{}' and member '{}' are no turn address",
                written.run, written.member
            ))
        })
    }
}

/// What one `oneagentgraph interrupt` answered.
///
/// The three outcomes are not interchangeable, which is the whole reason that
/// verb has an exit code of its own for the middle one: a redirection that
/// landed, a **fact** that there was no controllable turn to land it in, and a
/// lever that was pulled and broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interrupted {
    /// The running turn took the redirection.
    Delivered,
    /// There was no controllable turn in flight, and this is which reason
    /// applied. Not an error: the member may be between turns, already settled,
    /// or running on a harness with no out-of-band control at all.
    NoTurn(String),
    /// The delivery was attempted and failed, or was one the sibling refused.
    Failed(String),
}

/// The envelopes an `interrupt` produced, and what it answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Interrupt {
    /// Delivered, no turn, or failed.
    pub outcome: Interrupted,
    /// The `turn-interrupted` envelope the verb published, for the merged
    /// store. It is emitted for every interrupt, delivered or not, so "the lever
    /// was pulled and nothing happened" reaches the run's own record.
    pub events: Vec<Envelope>,
}

/// Ask a member's in-flight turn to do something else.
///
/// The whole mechanism is `oneagentgraph`'s: which harnesses have a lever, where
/// the socket is, and what a turn does with a redirection are all decided there,
/// and nothing about them is rebuilt here. This composes that verb and reads its
/// exit code — including [`EXIT_NO_CONTROLLABLE_TURN`], which is a fact rather
/// than a failure and is what the `auto` fall-through and the `live` refusal are
/// both made of.
///
/// [`EXIT_NO_CONTROLLABLE_TURN`]: oneagentgraph::error::EXIT_NO_CONTROLLABLE_TURN
pub fn interrupt(address: &TurnAddress, input: &str) -> Interrupt {
    if std::env::var_os(BINARY_ENV).is_some() {
        return interrupt_by_process(address, input);
    }
    let env = process_env();
    let addressed = oneagentgraph::run::RunId::parse(address.run())
        .map_err(|error| error.to_string())
        .and_then(|run_id| {
            oneagentgraph::run::MemberName::parse(address.member())
                .map_err(|error| error.to_string())
                .map(|member| (run_id, member))
        });
    let (run_id, member) = match addressed {
        Ok(addressed) => addressed,
        // Not an address the sibling can act on, so nothing was delivered and
        // no lever was pulled — the same answer, and the same silence on the
        // stream, that the verb's own argument refusal gave.
        Err(reason) => {
            return Interrupt {
                outcome: Interrupted::Failed(format!(
                    "`oneagentgraph interrupt {} {}` was refused: {reason}",
                    address.run(),
                    address.member()
                )),
                events: Vec::new(),
            }
        }
    };
    let delivered = crate::spans::within("oneagentgraph:control::interrupt", || {
        oneagentgraph::control::interrupt(
            &state_dir(&env),
            &run_id,
            &member,
            Some(input),
            &oneharness_bin(&env),
        )
    });
    // llmlint: ignore-block[changed_behavior_has_e2e] three of these five answers cannot
    // be reached offline, and the reason is the sibling's rather than a gap in the suite.
    // `Delivered`, `Failed`, and `Invalid` are all what `control::deliver` came back with,
    // and it is only ever called for a member whose scratch holds an *open* turn — which
    // `oneagentgraph` writes from `judge.rs` alone, for a `kind: onejudge` member. The
    // graphs these journeys run declare `kind: oneharness` members, deliberately: the
    // two-party kind runs its conversation against a provider this repository has no
    // offline stand-in for, which is divergence 21. So a real dispatch here reaches
    // `NoTurn`, and `a_note_delivered_through_the_real_sibling_records_what_its_lever_answered`
    // is the journey that drives it, envelope and all. The other two arms — an address the
    // sibling cannot parse, and a run it cannot find — are driven directly by this module's
    // own tests, which is the only entry point either has.
    let (outcome, reason) = match delivered {
        Ok(oneagentgraph::control::Delivery::Delivered) => (Interrupted::Delivered, None),
        Ok(oneagentgraph::control::Delivery::NoTurn(reason)) => {
            (Interrupted::NoTurn(reason.clone()), Some(reason))
        }
        Ok(oneagentgraph::control::Delivery::Failed(reason)) => (
            Interrupted::Failed(format!(
                "`oneagentgraph interrupt {} {}` could not deliver: {reason}",
                address.run(),
                address.member()
            )),
            Some(reason),
        ),
        // A redirection the sibling would not take, and a run or member it
        // cannot address, are both arguments this caller got wrong: the verb
        // refuses them *before* any event claims a lever was pulled, so neither
        // publishes one here either.
        Ok(oneagentgraph::control::Delivery::Invalid(reason)) => {
            return Interrupt {
                outcome: Interrupted::Failed(format!("--input: {reason}")),
                events: Vec::new(),
            }
        }
        Err(error) => {
            return Interrupt {
                outcome: Interrupted::Failed(format!(
                    "`oneagentgraph interrupt {} {}` was refused: {error}",
                    address.run(),
                    address.member()
                )),
                events: Vec::new(),
            }
        }
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    Interrupt {
        outcome,
        events: published(&run_id, address.member(), input.len() as u64, reason),
    }
}

/// Why the turn a note to `addressee` at `address` would interrupt cannot be
/// interrupted, in `oneagentgraph`'s own words: the reason its turn-control
/// record states where that party's turn was opened without interrupt control
/// (`control::Turn::Unavailable`), and `None` where it was opened with it, is
/// sealed, or no record says either way.
///
/// A note to both parties reaches the worker's turn first, so the worker's record
/// is the one read for it. The record is read where the sibling writes it — its
/// run state, `members/<member>/` — as [`offer_note`] resolves it.
pub(crate) fn uninterruptible(
    address: &TurnAddress,
    addressee: oneagentgraph::note::Addressee,
) -> Option<String> {
    if std::env::var_os(BINARY_ENV).is_some() {
        return None;
    }
    let scratch = state_dir(&process_env())
        .join(address.run())
        .join("members")
        .join(address.member());
    let record = oneagentgraph::control::record(&scratch).ok()?;
    let turn = match addressee {
        oneagentgraph::note::Addressee::Supervisor => record.supervisor?,
        oneagentgraph::note::Addressee::Worker | oneagentgraph::note::Addressee::Both => {
            record.turn
        }
    };
    match turn {
        oneagentgraph::control::Turn::Unavailable { reason } => Some(reason),
        oneagentgraph::control::Turn::Open { .. } | oneagentgraph::control::Turn::Sealed { .. } => {
            None
        }
    }
}

/// Offer one note to the conversation a member is having, and hand back the offer
/// its sender waits on.
///
/// The whole routing is `oneagentgraph`'s and `onejudge`'s: which side of a
/// two-party member is live, whether that turn is interrupted or reached at its
/// end, and how the other party receives the note with that party's response are
/// all decided there. This composes [`oneagentgraph::control::offer_note`]: what
/// comes back is either the admitted note's [`NoteOffer`] — the note is then in
/// the conversation's inbox, untaken — or the conversation's reason it never
/// will be.
///
/// It is a **library** entry point with no verb behind it, which is the one place
/// [`BINARY_ENV`] cannot be honoured: the sibling publishes this seam as a call and
/// its command line has no `note`, so an operator who has pinned an executable is
/// told that rather than being quietly served by a different mechanism. A note is
/// never half-delivered on a fall-back nobody asked for.
///
/// [`NoteOffer`]: oneagentgraph::note::NoteOffer
///
/// # Errors
///
/// [`Undelivered`], in the conversation's own words, for a note it will never read.
pub fn offer_note(
    address: &TurnAddress,
    note: &oneagentgraph::note::Note,
) -> std::result::Result<oneagentgraph::note::NoteOffer, oneagentgraph::note::Undelivered> {
    if let Some(named) = std::env::var_os(BINARY_ENV) {
        return Err(oneagentgraph::note::Undelivered::NoConversation {
            reason: format!(
                "this run composes the `oneagentgraph` executable named at {BINARY_ENV} ({}), \
                 and the note seam is a library call that command line has no verb for",
                Path::new(&named).display()
            ),
        });
    }
    let env = process_env();
    let addressed = oneagentgraph::run::RunId::parse(address.run())
        .map_err(|error| error.to_string())
        .and_then(|run_id| {
            oneagentgraph::run::MemberName::parse(address.member())
                .map_err(|error| error.to_string())
                .map(|member| (run_id, member))
        });
    let (run_id, member) = match addressed {
        Ok(addressed) => addressed,
        Err(reason) => {
            return Err(oneagentgraph::note::Undelivered::NoConversation {
                reason: format!(
                    "'{} {}' is not a member this run can address: {reason}",
                    address.run(),
                    address.member()
                ),
            })
        }
    };
    match crate::spans::within("oneagentgraph:control::offer_note", || {
        oneagentgraph::control::offer_note(
            &state_dir(&env),
            &run_id,
            &member,
            note,
            &oneharness_bin(&env),
        )
    }) {
        Ok(oneagentgraph::note::NoteOffered::Admitted(offer)) => Ok(offer),
        Ok(oneagentgraph::note::NoteOffered::Undelivered(undelivered)) => Err(undelivered),
        // A run the sibling cannot find, or a member it does not have. Not a
        // disposition of the conversation — there is none — so it is reported as
        // the channel nothing ever read, which is what it is.
        Err(error) => Err(oneagentgraph::note::Undelivered::NoConversation {
            reason: error.to_string(),
        }),
    }
}

/// The `turn-interrupted` envelope this interrupt is owed, for the merged store.
///
/// The library call hands back the [`Delivery`](oneagentgraph::control::Delivery)
/// and nothing else, deliberately: the verb's other two halves are an exit code
/// and an envelope on *a process's* stdout, and a library caller has neither.
/// So this crate publishes the envelope — but through the sibling's own
/// [`Emitter`](oneagentgraph::event::Emitter) and its own
/// [`TurnInterrupted`](oneagentgraph::event::TurnInterrupted) payload, into a
/// buffer instead of onto stdout. The bytes are the ones the CLI wrote, because
/// the code that writes them is the same; a hand-rolled JSON object here would
/// be a second producer of a shape the sibling owns, and the first field it
/// added or renamed would land only on the process path.
fn published(
    run_id: &oneagentgraph::run::RunId,
    member: &str,
    input_bytes: u64,
    reason: Option<String>,
) -> Vec<Envelope> {
    let sink = Captured::new();
    let emitter = oneagentgraph::event::Emitter::new(
        // The verb's own stream id: an envelope's `stream` is a unique id per
        // producing process, and this process is the one producing it.
        format!("{run_id}-interrupt-{}", std::process::id()),
        Box::new(sink.clone()),
    )
    .with_labels(oneagentgraph::event::Labels {
        run_id: Some(run_id.to_string()),
        member: Some(member.to_string()),
        ..oneagentgraph::event::Labels::default()
    });
    let payload = oneagentgraph::event::TurnInterrupted {
        domain: None,
        outcome: None,
        member: member.to_string(),
        delivered: reason.is_none(),
        input_bytes,
        reason,
        truncated: false,
        // An interrupt offers no note, so there is no offer to name and no
        // acceptance to report.
        offer: None,
        accepted: None,
        party: None,
    };
    emitter.emit(
        oneagentgraph::event::EventKind::TurnInterrupted,
        match serde_json::to_value(&payload) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        },
    );
    read_envelopes(&sink.written())
}

/// A sink that keeps what was written to it.
///
/// [`Emitter`](oneagentgraph::event::Emitter) takes ownership of its sink and
/// hands nothing back, so the way to read what it wrote is to write into
/// something shared. One line is ever emitted through it, and it is read after
/// the emit returns.
#[derive(Debug, Clone)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl Captured {
    fn new() -> Self {
        Self(Arc::new(std::sync::Mutex::new(Vec::new())))
    }

    /// What has been written to it so far, as text.
    fn written(&self) -> String {
        self.0.lock().map_or_else(
            |held| String::from_utf8_lossy(&held.into_inner()).into_owned(),
            |held| String::from_utf8_lossy(&held).into_owned(),
        )
    }
}

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut held) = self.0.lock() {
            held.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Read a verb's NDJSON into envelopes, saying how many lines were skipped.
///
/// A line this build cannot read is skipped rather than ending the read — a
/// sibling emitting a shape this build does not know must not stop the ones it
/// does — but never *quietly*: the same rule, and the same report, as the
/// relayed run stream.
fn read_envelopes(text: &str) -> Vec<Envelope> {
    let mut skipped = 0;
    let envelopes: Vec<Envelope> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| match serde_json::from_str::<Envelope>(line.trim()) {
            Ok(envelope) => Some(envelope),
            Err(_) => {
                skipped += 1;
                None
            }
        })
        .collect();
    report_skipped(skipped);
    envelopes
}

/// The same interrupt, through an executable an operator named at
/// [`BINARY_ENV`].
fn interrupt_by_process(address: &TurnAddress, input: &str) -> Interrupt {
    let output = Command::new(binary())
        .arg("interrupt")
        .arg(address.run())
        .arg(address.member())
        .arg("--input")
        .arg(input)
        .stdin(Stdio::null())
        .timed_output();
    let output = match output {
        Ok(output) => output,
        // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
        // reaches this arm. The executable is resolved from one variable the whole run
        // inherits, and a run whose `oneagentgraph` is missing fails at its launch — the
        // journey would be over before an arrival note could be delivered to it. The unit
        // test below drives this function directly, which is the only entry point that
        // exists for it; `tests/e2e/adoption.rs` drives every arm a run can reach,
        // including a delivery the sibling attempted and failed.
        Err(error) => {
            return Interrupt {
                outcome: Interrupted::Failed(format!(
                    "cannot start `{} interrupt`: {error}",
                    binary()
                )),
                events: Vec::new(),
            }
        } // llmlint: ignore-end[changed_behavior_has_e2e]
    };
    let events = read_envelopes(&String::from_utf8_lossy(&output.stdout));
    // The published event's own words first, because that is where the verb puts
    // the reason a delivery did not land; its exit code says which kind of
    // answer it is.
    let reason = || {
        events
            .iter()
            .rev()
            .find_map(|event| event.payload.get("reason").and_then(|v| v.as_str()))
            .map(str::to_string)
            .unwrap_or_else(|| {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if stderr.is_empty() {
                    "it said nothing".to_string()
                } else {
                    stderr
                }
            })
    };
    // Three answers, and everything that is not one of the first two is the
    // third: a delivery that broke is one outcome however the process ended, so
    // a signal and a non-zero exit take the same arm and differ only in the
    // words [`ended`] gives them.
    let outcome = match output.status.code() {
        Some(oneagentgraph::error::EXIT_SUCCESS) => Interrupted::Delivered,
        Some(oneagentgraph::error::EXIT_NO_CONTROLLABLE_TURN) => Interrupted::NoTurn(reason()),
        _ => Interrupted::Failed(format!(
            "`{} interrupt {} {}` {}: {}",
            binary(),
            address.run(),
            address.member(),
            ended(&output.status),
            reason()
        )),
    };
    Interrupt { outcome, events }
}

/// The provider-health block a view reports, sourced from `oneagentgraph
/// health`.
///
/// A health probe that cannot run is silence rather than a failure: a view whose
/// provider block is missing still reports everything else it knows.
pub fn health() -> Option<String> {
    if std::env::var_os(BINARY_ENV).is_some() {
        let output = Command::new(binary())
            .arg("health")
            .stdin(Stdio::null())
            .timed_output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return (!text.is_empty()).then_some(text);
    }
    crate::spans::within("oneagentgraph:health::read", || {
        oneagentgraph::health::read()
    })
    .ok()
    .and_then(|report| serde_json::to_string_pretty(&report).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A written address reads back only as one [`TurnAddress::of`] accepts.** What
    /// a checkpoint keeps of a node's last turn round-trips, and one holding a member
    /// name that would name a path outside the run, or a blank run, is refused, so a
    /// checkpoint carrying it is rebuilt rather than addressing a note there.
    #[test]
    fn a_written_turn_address_reads_back_only_as_one_the_check_accepts() {
        let address = TurnAddress::of("graph-run-1", "worker").expect("an address");
        let written = serde_json::to_value(&address).expect("an address writes");
        assert_eq!(
            written,
            serde_json::json!({"run": "graph-run-1", "member": "worker"})
        );
        assert_eq!(
            serde_json::from_value::<TurnAddress>(written).expect("it reads back"),
            address
        );
        for refused in [
            serde_json::json!({"run": "graph-run-1", "member": "../outside"}),
            serde_json::json!({"run": "  ", "member": "worker"}),
            serde_json::json!({"run": "graph-run-1", "member": "worker", "extra": 1}),
        ] {
            assert!(
                serde_json::from_value::<TurnAddress>(refused.clone()).is_err(),
                "{refused} read as an address"
            );
        }
    }

    /// Serialises every test below that reads or writes one of this module's
    /// process-global variables — `STATE_DIR_ENV`, `BINARY_ENV`, and
    /// `ONEHARNESS_BIN_ENV`.
    ///
    /// nextest — the runner this repository uses — gives each test its own
    /// process, so under it these variables reach nothing else. Plain `cargo
    /// test` runs a module's tests as *threads of one process*, and under that
    /// runner a test reads whichever value another test set last:
    /// `an_oneagentgraph_that_cannot_be_started_is_a_failed_delivery` points
    /// `BINARY_ENV` at a binary that does not exist, and `state_dir_holding`
    /// clears it, so either one can decide the other's assertion. The lock costs
    /// nothing under nextest and makes both runners say the same thing.
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Held for the length of a test that touches those variables. A poisoned
    /// lock is recovered rather than propagated: the test that panicked holding
    /// it has already failed, and refusing to run the next one would report a
    /// second failure belonging to nobody.
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A state directory holding one real `oneagentgraph` run record.
    ///
    /// The sibling's **own** [`Record`](oneagentgraph::run::Record), serialized
    /// by the sibling's own `serde` impl into the file name the sibling names,
    /// so what the calls below read back is the on-disk contract they read in
    /// production rather than a shape restated here. A record this crate
    /// hand-wrote as JSON would keep passing against a sibling that had renamed
    /// a field — the exact drift the subprocess doubles used to hide.
    ///
    /// The variable is set rather than passed because these entry points read
    /// the process's environment, which is what a run of the binary gives them.
    /// Its root is unique to the *call* rather than to the process, and every
    /// caller holds [`env_lock`] for the length of the test, so the variable a
    /// call sets is still the one that call's assertions read however the suite
    /// is run.
    fn state_dir_holding(run: &str, members: &[&str]) -> PathBuf {
        static NTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "op-graphstate-{}-{}",
            std::process::id(),
            NTH.fetch_add(1, Ordering::SeqCst)
        ));
        let run_id = oneagentgraph::run::RunId::parse(run).expect("a run id the sibling accepts");
        let dir = root.join(run_id.as_str());
        std::fs::create_dir_all(&dir).expect("a run directory");
        let record = oneagentgraph::run::Record {
            schema_version: oneagentgraph::run::RECORD_SCHEMA_VERSION,
            run_id,
            graph: "node-scope.yaml".into(),
            name: "node-scope".into(),
            started_ms: 1_786_304_152_340,
            finished_ms: None,
            exit_code: None,
            members: std::collections::BTreeMap::new(),
            declared_members: members.iter().map(|m| (*m).to_string()).collect(),
            refs: Vec::new(),
            events_path: dir
                .join(oneagentgraph::run::EVENTS_FILE)
                .display()
                .to_string(),
        };
        std::fs::write(
            dir.join(oneagentgraph::run::RECORD_FILE),
            serde_json::to_string(&record).expect("the sibling's record serialises"),
        )
        .expect("the run record is written");
        std::env::set_var(STATE_DIR_ENV, &root);
        std::env::remove_var(BINARY_ENV);
        root
    }

    /// A graph's `env:` block lands in **this** process, which is what stops
    /// concurrent dispatches from being isolated from one another.
    ///
    /// This is the answer to "what in the sibling's library path is
    /// process-wide", and it is observed rather than argued: the graph below
    /// declares one variable and removes nothing, and after the launch this
    /// process is carrying it.
    ///
    /// The mechanism is `oneagentgraph::run::run` calling its private `export`,
    /// which does `std::env::remove_var` and `std::env::set_var` on the running
    /// process — correct while a graph run *was* a process, and load-bearing
    /// even now, because a two-party member is a thread here and the
    /// `oneharness run` it spawns has to inherit what the contract promises it.
    /// One process per graph made that safe. One thread per graph does not:
    /// this crate dispatches several nodes at once, so two concurrent runs each
    /// write the other's members' environment, and `ONEHARNESS_HARNESSES` is
    /// cleared out from under whichever run did not ask for that. It is also a
    /// data race — `set_var` is why Rust 2024 made it `unsafe`.
    ///
    /// The shipped graphs declare no `env:` block, so nothing in this
    /// repository trips it today; a graph that adds one would. Held as a test
    /// rather than as a note so the day upstream confines it, this fails and
    /// says so.
    #[test]
    fn a_graphs_env_block_is_exported_into_this_process_and_not_into_the_run_alone() {
        let _env = env_lock();
        let root = state_dir_holding("node-scope-1786304152340-30", &["worker"]);
        let probe = "ONEPIPELINE_GRAPH_ENV_PROBE";
        std::env::remove_var(probe);
        // A harness that is not there, so the member fails immediately: the
        // export happens before anything launches, which is exactly the point.
        std::env::set_var(ONEHARNESS_BIN_ENV, "oneharness-that-is-not-installed");
        std::fs::write(
            root.join("oneharness.toml"),
            "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n",
        )
        .expect("the harness config is written");
        let graph = root.join("exports.yaml");
        std::fs::write(
            &graph,
            format!(
                "version: 1\nname: exports\nenv:\n  {probe}: \"from the graph\"\nmembers:\n  \
                 worker:\n    kind: oneharness\n    oneharness_config: ./oneharness.toml\n"
            ),
        )
        .expect("the graph config is written");

        // Whether it *ran* is not the claim — the member cannot, by
        // construction. The claim is what the launch did to this process.
        let started = GraphRun::start(&Launch {
            graph: &graph.to_string_lossy(),
            task: "## What\nNothing.\n\n## Why\nThe export is the subject.\n\n## Acceptance \
                   criteria\n- None.",
            dir: &root,
            labels: &Labels::default(),
            env: &[],
            // The claim is about the library backend's own export, so this is
            // the launch shape that reaches it.
            environment: Environment::Shared,
            sets: &[],
            filter: None,
            follow_events: None,
            output: GraphOutput::Relayed,
            ending: Ending::Announced,
            continues: None,
        });
        if let Ok(mut run) = started {
            run.cancel();
            let _ = run.wait();
        }

        assert_eq!(
            std::env::var(probe).ok().as_deref(),
            Some("from the graph"),
            "the graph's env block did not reach this process — if upstream has confined it to \
             the run, this test has done its job and the concurrency note above is stale"
        );
        std::env::remove_var(probe);
        std::env::remove_var(ONEHARNESS_BIN_ENV);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The linked `oneagentgraph` produces the session conversation this crate
    /// relays.
    ///
    /// The floor it holds, and why it is carried by `Cargo.lock` rather than by
    /// the requirement, are with the pin in `Cargo.toml`.
    ///
    /// What is not obvious here is the **spelling**: both halves are written in
    /// items the *older* resolution also has — [`Emitter`], [`Labels`], and
    /// [`EventKind`]'s own deserializer — and the label key is the literal
    /// string rather than that library's `SESSION_LABEL` constant. 0.3.3's new
    /// vocabulary would make this a *compile* error below the floor, and a
    /// compile error names a missing symbol rather than a stale lock.
    ///
    /// [`Emitter`]: oneagentgraph::event::Emitter
    /// [`EventKind`]: oneagentgraph::event::EventKind
    #[test]
    fn the_linked_oneagentgraph_produces_the_session_conversation_this_crate_relays() {
        let run_id =
            oneagentgraph::run::RunId::parse("node-scope-1786304152340-19").expect("a run id");
        let [envelope] = &published(&run_id, "worker", 12, None)[..] else {
            panic!("an interrupt publishes exactly one envelope");
        };
        let conversation = format!("{}.worker", envelope.stream);
        assert_eq!(
            envelope
                .labels
                .extra
                .get("session")
                .and_then(serde_json::Value::as_str),
            Some(conversation.as_str()),
            "the linked oneagentgraph stamps no `session` on a turn it names: the \
             session-conversation producer ships in 0.3.3, and `Cargo.toml` requires the \
             newest release, which is above that floor — so `Cargo.lock` is behind the \
             manifest too and `cargo update -p oneagentgraph` is the whole of the fix"
        );
        assert!(
            serde_json::from_value::<oneagentgraph::event::EventKind>(serde_json::Value::String(
                "oneharness-session".to_string()
            ))
            .is_ok(),
            "the linked oneagentgraph does not know the `oneharness-session` kind, so no run \
             this engine drives can say where an agent's conversation was written down: that \
             event ships in 0.3.3 and `Cargo.lock` predates it — `cargo update -p \
             oneagentgraph`"
        );
    }

    /// The linked `oneagentgraph` produces the **whole** turn a transcript is
    /// rendered from, and not an outline of one.
    ///
    /// The second floor carried by `Cargo.lock`; what it holds is with the pin.
    ///
    /// The **spelling** is this test's own concern, as it is the sibling
    /// above's: every assertion is written in an item the older resolution also
    /// has — [`EventKind`]'s deserializer, and the [`TurnActivity`] and
    /// [`TurnCompleted`] payload types, which existed there with fewer fields
    /// and `deny_unknown_fields` over them. `turn-started` is the one field set
    /// that cannot be, because its payload type is new at the floor;
    /// `tests/e2e/turns.rs` holds that one against a real dispatch instead.
    ///
    /// [`EventKind`]: oneagentgraph::event::EventKind
    /// [`TurnActivity`]: oneagentgraph::event::TurnActivity
    /// [`TurnCompleted`]: oneagentgraph::event::TurnCompleted
    #[test]
    fn the_linked_oneagentgraph_produces_the_whole_turn_this_crate_relays() {
        /// What every assertion here has to say, because it is the only thing
        /// that fixes any of them.
        const MOVE_THE_LOCK: &str = "`Cargo.toml` requires the newest release, which is \
             above this floor, so a resolution that fails here is behind the manifest too and \
             `cargo update -p oneagentgraph` is the whole of the fix; `just engines-current` \
             names it without running the suite";

        assert!(
            serde_json::from_value::<oneagentgraph::event::EventKind>(serde_json::Value::String(
                "turn-message".to_string()
            ))
            .is_ok(),
            "the linked oneagentgraph does not know the `turn-message` kind, so no dispatch \
             this engine drives relays a word any party said while it was saying it: that kind \
             ships in 0.3.6 and the resolution predates it. {MOVE_THE_LOCK}"
        );
        // The observation half of an activity: a `tool_result` may name no tool
        // (one whose call the run never saw), carries what came back, and
        // joins to its call by id. Below the floor `name` is a bare `String`
        // and the other three are unknown fields, so this is refused there.
        serde_json::from_value::<oneagentgraph::event::TurnActivity>(serde_json::json!({
            "kind": "tool_result",
            "name": null,
            "detail": "",
            "output": "ok",
            "tool_call_id": "toolu_1",
            "index": 1,
        }))
        .unwrap_or_else(|error| {
            panic!(
                "the linked oneagentgraph has no reading of the observation that answered a \
                 tool call, so a relayed turn carries what the agent asked for and never what \
                 came back: {error}. {MOVE_THE_LOCK}"
            )
        });
        // And a turn's close is **one turn's** close: which turn, whose, over
        // what interval, and what that turn alone consumed. Below the floor the
        // payload is a lone `usage` whose figures are spelled differently, so
        // every field named here is unknown there.
        serde_json::from_value::<oneagentgraph::event::TurnCompleted>(serde_json::json!({
            "turn": 1,
            "role": "assistant",
            "usage": {"input_tokens": 1, "output_tokens": 1, "cost_usd": 0.0},
            "started_at": "2026-08-21T09:15:02.847Z",
            "finished_at": "2026-08-21T09:15:04.912Z",
        }))
        .unwrap_or_else(|error| {
            panic!(
                "the linked oneagentgraph does not close a turn on that turn's own account, so \
                 a run this engine drives cannot say which turn spent what: {error}. \
                 {MOVE_THE_LOCK}"
            )
        });
    }

    /// The linked `oneagentgraph` stamps a turn with **who authored it**, and
    /// the ordinary relay carries that stamp to the journal intact.
    ///
    /// The third floor carried by `Cargo.lock`; what it holds is with the pin.
    /// It is the one floor that is as much about this crate as about the
    /// sibling: [`relayed`] promises that a field the sibling adds crosses
    /// whole, and `origin` is exactly the field that promise was made for — a
    /// consumer cannot tell a member's own simulated supervisor from a note its
    /// manager delivered by any other means, and the stamp is no use to it if
    /// the relay drops it on the way to the store. Both halves are driven here:
    /// a payload the linked producer stamped reaches the journal with the stamp,
    /// and one it did not is written as before, without the field.
    ///
    /// The **spelling** is this test's own concern, as it is the two siblings'
    /// above: every assertion is written in items the older resolution also has
    /// — [`TurnMessage`], [`TurnStarted`] and the [`Emitter`] — and the stamp is
    /// spelled as the wire string, never as the release's new `Origin` type.
    /// Both payload types carry `deny_unknown_fields`, so below the floor the
    /// sibling's own reader **refuses** the stamped payload and the panic names
    /// the lock; naming the type instead would make this a compile error that
    /// says a symbol was added, not that the provenance a reader needs is
    /// missing.
    ///
    /// [`Emitter`]: oneagentgraph::event::Emitter
    /// [`TurnMessage`]: oneagentgraph::event::TurnMessage
    /// [`TurnStarted`]: oneagentgraph::event::TurnStarted
    #[test]
    fn the_linked_oneagentgraph_stamps_who_authored_a_turn_and_the_relay_carries_it() {
        const MOVE_THE_LOCK: &str = "`Cargo.toml` requires the newest release, which is \
             above this floor, so a resolution that fails here is behind the manifest too and \
             `cargo update -p oneagentgraph` is the whole of the fix; `just engines-current` \
             names it without running the suite";

        // What the linked producer stamps. Read through the sibling's own
        // types so the stamp is that library's and not a key this test put in
        // a map: below the floor both of these are unknown fields and refused.
        let announced =
            serde_json::from_value::<oneagentgraph::event::TurnStarted>(serde_json::json!({
                "turn": 2,
                "role": "user",
                "instruction": "Wrap up and report.",
                "started_at": "2026-09-11T09:15:02.847Z",
                "origin": "supervisor",
            }))
            .unwrap_or_else(|error| {
                panic!(
                    "the linked oneagentgraph does not say who authored a turn's instruction, so \
                 a reader of this crate's journal cannot tell a member's own simulated \
                 supervisor from a note its manager delivered: {error}. The stamp ships in \
                 0.3.16 and the resolution predates it. {MOVE_THE_LOCK}"
                )
            });
        let said = serde_json::from_value::<oneagentgraph::event::TurnMessage>(serde_json::json!({
            "turn": 2,
            "role": "user",
            "text": "Stop and hand the branch back.",
            "origin": "delivered",
        }))
        .unwrap_or_else(|error| {
            panic!(
                "the linked oneagentgraph does not say who authored a turn's words, so a \
                 stop order a manager really delivered and one a simulated supervisor \
                 generated reach this crate's journal as the same thing: {error}. The stamp \
                 ships in 0.3.16 and the resolution predates it. {MOVE_THE_LOCK}"
            )
        });
        // And what a producer that says nothing writes: no stamp, spelled the
        // way every release below the floor spelled the same turn.
        let unstamped =
            serde_json::from_value::<oneagentgraph::event::TurnMessage>(serde_json::json!({
                "turn": 1,
                "role": "assistant",
                "text": "Reading the task.",
            }))
            .expect("the linked oneagentgraph reads a turn message nobody stamped");

        // Published by the linked producer's own emitter, which is the process
        // boundary the subprocess path reads across and the value the library
        // path hands over. Both relays are driven, and both must carry the stamp.
        let sink = Captured::new();
        let emitter = oneagentgraph::event::Emitter::new(
            format!("node-scope-1786304152340-19-{}", std::process::id()),
            Box::new(sink.clone()),
        )
        .with_labels(oneagentgraph::event::Labels {
            run_id: Some("node-scope-1786304152340-19".into()),
            member: Some("worker".into()),
            ..oneagentgraph::event::Labels::default()
        });
        let produced: Vec<oneagentgraph::event::Envelope> = [
            (
                oneagentgraph::event::EventKind::TurnStarted,
                serde_json::to_value(&announced),
            ),
            (
                oneagentgraph::event::EventKind::TurnMessage,
                serde_json::to_value(&said),
            ),
            (
                oneagentgraph::event::EventKind::TurnMessage,
                serde_json::to_value(&unstamped),
            ),
        ]
        .into_iter()
        .map(|(kind, payload)| match payload {
            Ok(serde_json::Value::Object(map)) => emitter.emit(kind, map),
            other => panic!("the sibling's turn payload serialises as an object: {other:?}"),
        })
        .collect();

        let off_the_wire: Vec<Envelope> = read_envelopes(&sink.written())
            .into_iter()
            .map(|mut envelope| {
                adopt_labels(&mut envelope.labels);
                envelope
            })
            .collect();
        let in_process: Vec<Envelope> = produced
            .into_iter()
            .map(|envelope| relayed(envelope).expect("the library path relays a stamped turn"))
            .collect();
        assert_eq!(
            in_process, off_the_wire,
            "a stamped turn reaches the merged stream differently depending on which path \
             relayed it"
        );

        // Through the journal, which is where a reader meets it: the store's
        // own writer and its own reader, over a run root of this test's making.
        let root = std::env::temp_dir().join(format!(
            "op-origin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        ));
        let paths = crate::ledger::RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = crate::journal::Journal::open(&paths);
        for envelope in &in_process {
            journal
                .relay(envelope)
                .expect("the journal appends a relayed turn");
        }
        let [announcement, delivered, silent] = &crate::journal::read(&paths.journal())[..] else {
            panic!("the journal read back a different number of records than it was handed");
        };
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(
            announcement
                .payload
                .get("origin")
                .and_then(serde_json::Value::as_str),
            Some("supervisor"),
            "the relay dropped the stamp the linked producer put on a turn announcement, so \
             the journal says which role spoke and never who authored it: {announcement:?}"
        );
        assert_eq!(
            delivered
                .payload
                .get("origin")
                .and_then(serde_json::Value::as_str),
            Some("delivered"),
            "the relay dropped the stamp the linked producer put on a turn message, so a \
             reader of the journal cannot tell a delivered note from supervision: \
             {delivered:?}"
        );
        assert!(
            !silent.payload.contains_key("origin"),
            "a turn nobody stamped reached the journal carrying an `origin`, so the relay \
             is inventing provenance the producer never claimed: {silent:?}"
        );
        // And the unstamped turn is what it always was — the field is absent
        // rather than null, so a store written before the stamp existed and one
        // written after it spell the same turn the same way.
        assert_eq!(
            silent.payload,
            match serde_json::to_value(&unstamped) {
                Ok(serde_json::Value::Object(map)) => map,
                other => panic!("the sibling's turn payload serialises as an object: {other:?}"),
            },
            "a turn nobody stamped is not relayed exactly as the producer wrote it"
        );
    }

    /// The linked `onevcs` reads the schema this repository's declaration is
    /// written against.
    ///
    /// The floor `onevcs` 0.16.2 holds is with the pin in `Cargo.toml`. It sits
    /// beside the `oneagentgraph` floors above because a floor is one fact —
    /// which release a resolution may not fall below, and why — whichever engine
    /// carries it. It reaches this repository because it is a *producer* of that
    /// document: the number `release-targets.toml` states is the one the linked
    /// build writes, and `tests/release_targets.rs` holds the file to it.
    ///
    /// Every assertion is written in items the *older* resolution also has —
    /// [`validate_release_declaration`] and [`SCHEMA_VERSION`], which 0.16.0
    /// exports too — and the scoped identifier is asserted **first**. That is
    /// this test's own concern rather than an accident: naming the release's new
    /// `OLDEST_SCHEMA_VERSION` would make this a *compile* error below the floor,
    /// and a compile error says a constant was added, not that the behaviour this
    /// crate depends on is missing. Below the floor this compiles and fails
    /// naming the refusal.
    ///
    /// [`validate_release_declaration`]: onevcs::validate_release_declaration
    /// [`SCHEMA_VERSION`]: onevcs::declaration::SCHEMA_VERSION
    #[test]
    fn the_linked_onevcs_reads_the_release_declaration_schema_this_repository_writes() {
        use onevcs::declaration::{FILE, SCHEMA_VERSION};

        /// The checked-in declaration with exactly one thing changed, so a
        /// refusal is attributable to that change rather than to a fixture
        /// written to fail — and a mutation that stopped applying fails here
        /// rather than leaving the document untouched and asserting nothing.
        fn declared_with(find: &str, replace: &str) -> String {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FILE);
            let document = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{FILE} is checked in at this root: {error}"));
            assert_eq!(
                document.matches(find).count(),
                1,
                "{FILE} no longer carries `{find}` exactly once, so this mutates nothing"
            );
            document.replace(find, replace)
        }

        /// What every assertion here has to say, because it is the only thing
        /// that fixes any of them.
        const MOVE_THE_LOCK: &str = "`Cargo.toml` requires the newest release, which is \
             above this floor, so a resolution that fails here is behind the manifest too and \
             `cargo update -p onevcs` is the whole of the fix; `just engines-current` names \
             it without running the suite";

        // The identifier the schema moved for: npm serves a scoped package, and
        // 0.16.0 refuses the spelling outright as a name no registry serves.
        // Driven through the reader, so this asserts what a declaration naming
        // one is *read* as rather than what a parser accepts in isolation — and
        // asserted before the version number, so a resolution below the floor
        // fails here, on the behaviour, rather than on the constant that
        // accompanies it.
        let scoped = declared_with(
            "id = \"npm:onepipeline-cli\"",
            "id = \"npm:@onepipeline/cli\"",
        );
        let read = onevcs::validate_release_declaration(&scoped, FILE).unwrap_or_else(|error| {
            panic!(
                "the linked onevcs refuses `npm:@onepipeline/cli`, a name npm genuinely \
                 serves, so a producer here cannot declare a scoped package it publishes: \
                 {error}. {MOVE_THE_LOCK}"
            )
        });
        assert!(
            read.targets
                .iter()
                .any(|target| target.id.name() == "@onepipeline/cli"),
            "the scoped identifier was read as some other name, so what a consumer would wait \
             on is not what the document declared"
        );

        // And the version a producer writes, which is what decides the number
        // `release-targets.toml` states. 0.16.0 writes 1, 0.16.2 writes 2, and
        // 0.18.0 writes 3 — the version that added a target's own adoption
        // instructions, which nothing here declares and every reader from 1 up
        // therefore still reads whole.
        assert_eq!(
            SCHEMA_VERSION, 3,
            "the linked onevcs writes a release-declaration schema this repository's own \
             document is not written against. {MOVE_THE_LOCK}"
        );

        // The other half of the range the release split out: a version-1
        // declaration does not stop being read when version 2 starts being
        // written, which is what keeps a consumer able to read the siblings that
        // have not moved their own document.
        let older = declared_with("\nschema_version = 3\n", "\nschema_version = 1\n");
        let read = onevcs::validate_release_declaration(&older, FILE).unwrap_or_else(|error| {
            panic!(
                "the linked onevcs refuses a schema_version 1 declaration, so a consumer \
                 reading the repositories that have not moved theirs learns nothing about \
                 what they publish: {error}"
            )
        });
        assert_eq!(read.schema_version, 1);
    }

    /// The linked `onevcs` brings a session clone's own base branch up to the
    /// `origin/<base>` ref the clone carries.
    ///
    /// The floor it holds, and why it is carried by `Cargo.lock` rather than by
    /// the requirement, are with the pin in `Cargo.toml`.
    ///
    /// The **subject** is this test's own concern. The carry is private — that
    /// library publishes no type for what became of the base — so there is
    /// nothing to assert a return value against, and what is read instead is the
    /// worktree a dispatch is really handed, opened through
    /// [`crate::vcs::session_open`] because that is the only way one is got.
    ///
    /// Both halves in one test, because `ONEVCS_HOME` is process-global and two
    /// would point it at two roots at once; [`crate::vcs::scratch_home_held`] is
    /// what they take turns through.
    // llmlint: ignore-block[no_panics_on_recoverable_errors] every failure below
    // is a fixture step — a scratch directory, a `git` invocation, a session
    // opened on it — and a `#[test]` has no caller to propagate one to: the panic
    // *is* how a test reports that what it meant to assert against never got
    // built, which is why every test in this module builds its fixture this way.
    #[test]
    fn the_linked_onevcs_carries_a_session_clones_base_up_to_the_origin_ref_beside_it_and_not_off_work_origin_has_never_seen(
    ) {
        let _home = crate::vcs::scratch_home_held();
        let root = std::env::temp_dir().join(format!("op-sessionbase-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("a scratch onevcs state root");
        std::env::set_var("ONEVCS_HOME", &home);
        // Hermetic git. `onevcs` cuts its clones in *this* process's environment,
        // so a developer's own global configuration — a hooks path, a signing
        // key, a commit template — would otherwise reach them.
        let gitconfig = root.join("gitconfig");
        std::fs::write(&gitconfig, "[core]\n\tlongpaths = true\n")
            .expect("the scratch git config is written");
        std::env::set_var("GIT_CONFIG_GLOBAL", &gitconfig);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        for (name, value) in [
            ("GIT_AUTHOR_NAME", "onepipeline"),
            ("GIT_COMMITTER_NAME", "onepipeline"),
            ("GIT_AUTHOR_EMAIL", "onepipeline@example.invalid"),
            ("GIT_COMMITTER_EMAIL", "onepipeline@example.invalid"),
        ] {
            std::env::set_var(name, value);
        }

        let git = |cwd: &Path, args: &[&str]| -> String {
            let output = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .expect("git runs");
            assert!(
                output.status.success(),
                "git {args:?} in {} failed: {}",
                cwd.display(),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        let clone_of = |origin: &Path, name: &str| -> PathBuf {
            git(&root, &["clone", &origin.to_string_lossy(), name]);
            root.join(name)
        };
        let commit = |repo: &PathBuf, file: &str, subject: &str| -> String {
            std::fs::write(repo.join(file), format!("{subject}\n"))
                .expect("the working file is written");
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-m", subject]);
            git(repo, &["rev-parse", "HEAD"])
        };

        let origin = root.join("origin.git");
        std::fs::create_dir_all(&origin).expect("a scratch origin");
        git(&origin, &["init", "--bare", "--initial-branch=main"]);
        let checkout = clone_of(&origin, "service");
        commit(&checkout, "README.md", "chore: seed the repository");
        git(&checkout, &["push", "-u", "origin", "main"]);

        // The identity a session is opened against. Hosted, as every registered
        // identity on this host is, but nothing here asks a host for anything:
        // the clone takes its remote from the *checkout*, which points at the
        // bare origin above, so this journey stays on this disk.
        let code = {
            use clap::Parser;
            onevcs::run(&onevcs::cli::Cli::parse_from([
                "onevcs",
                "register",
                &checkout.to_string_lossy(),
                "--origin",
                "https://github.com/owner/service.git",
            ]))
        };
        assert_eq!(code, 0, "onevcs refused to register the scratch checkout");

        // Origin moves without the execution checkout's own `main` moving with
        // it, which is every checkout a host opens sessions from: somebody
        // else's change lands, and the lender's local branch stands where it
        // stood until a person checks it out and pulls. A session's own `refresh`
        // fetches, so what is stale by the time the clone is cut is exactly the
        // local branch and nothing else.
        let elsewhere = clone_of(&origin, "elsewhere");
        let landed = commit(&elsewhere, "landed.md", "feat: land somebody else's change");
        git(&elsewhere, &["push", "origin", "main"]);
        assert_ne!(
            landed,
            git(&checkout, &["rev-parse", "main"]),
            "the execution checkout's own base was not left behind, so this proves nothing"
        );

        let request = onevcs::SessionRequest {
            placement: Default::default(),
            resume_bundle: None,
            repo: checkout.to_string_lossy().into_owned(),
            branch: None,
            branch_name: None,
            branch_prefix: None,
            base: Some("main".to_owned()),
            execution_checkout: None,
            pool: None,
            overflow: None,
            labels: Default::default(),
            refuse_conflicts: false,
            caller_merges_base: false,
            worktree_of: None,
        };
        let opened = crate::vcs::session_open(&request).expect("a session opens on the checkout");

        assert_eq!(
            git(&opened.worktree, &["rev-parse", "origin/main"]),
            landed,
            "the session clone does not carry origin's own view of the base at all, so the \
             assertion below would be about the wrong thing"
        );
        assert_eq!(
            git(&opened.worktree, &["rev-parse", "main"]),
            landed,
            "the base a dispatch names inside its own worktree stands somewhere `origin/main` \
             does not, so a diff taken against the bare name counts commits that already \
             landed as this dispatch's own work. `Cargo.toml`'s requirement already permits \
             a release above this floor, so a resolution failing here is behind the manifest \
             too and `cargo update -p onevcs` is the whole of the fix; `just engines-current` \
             names it without running the suite"
        );

        let unpushed = commit(
            &checkout,
            "unpushed.md",
            "chore: work origin has never seen",
        );
        let second = crate::vcs::session_open(&request).expect("a second session opens");
        assert_eq!(
            git(&second.worktree, &["rev-parse", "main"]),
            unpushed,
            "a base carrying a commit origin has never seen was moved off it: that is unpushed \
             work whose only other copy is the lender's, and carrying it forward is a fast \
             forward this must refuse rather than perform"
        );
        assert_eq!(
            git(&second.worktree, &["rev-parse", "origin/main"]),
            landed,
            "the session's view of origin's base was not what origin holds"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
    // llmlint: ignore-end[no_panics_on_recoverable_errors]

    /// The `engineer` bar as the judge reviewing a dispatch is handed it, with
    /// its wrapping collapsed.
    ///
    /// Read through [`merge`] rather than off the YAML, because the merged
    /// config is what a judge is handed; a bar that arrived some other way is
    /// not the one under review. Every item named is one the resolutions *below*
    /// each floor asserted against this string also export, so a stale lock
    /// fails those tests naming the resolution to move rather than failing to
    /// compile on a symbol that was added.
    ///
    /// [`merge`]: oneagentgraph::persona::merge
    fn shipped_engineer_stance() -> String {
        let document = oneagentgraph::persona::shipped("engineer")
            .expect("the linked oneagentgraph ships the role this crate dispatches under");
        let persona = oneagentgraph::persona::Persona::parse(document, "engineer")
            .expect("the shipped engineer role loads");
        // An empty base, so what the merge leaves under `user:` is the shipped
        // role's own bar rather than an operator's layered under it.
        let effective = oneagentgraph::persona::merge("{}\n", "an empty base config", &persona)
            .expect("the shipped engineer role layers onto a base config");
        // A bar is a wrapped block scalar, so match on its words and not its
        // line breaks.
        effective["user"]["persona"]
            .as_str()
            .expect("the engineer role hands its judge a stance")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The linked `oneagentgraph` holds the `engineer` bar to what a dispatch
    /// can settle inside its own run.
    ///
    /// `engineer` is the role [`crate::executor`] names on `members.worker` for
    /// an ordinary implementation node, so the bar its judge reviews against is
    /// the linked library's file rather than anything this crate ships. Until
    /// 0.3.5 that bar refused "done" until the behaviour was *proven end to
    /// end* — a demand no dispatch can meet now that no gate runs inside the
    /// publication and verification is the merge path's, so every node would
    /// fail its review. The requirement is above that floor, so a resolution
    /// below it is behind the manifest too and moving the lock is the fix.
    ///
    /// Both halves are asserted — that the demand is gone, and that what
    /// replaced it still reviews the change the member produced — so a
    /// resolution that softened the bar rather than narrowing it fails here too.
    /// [`shipped_engineer_stance`] says where the bar is read from and why.
    #[test]
    fn the_linked_oneagentgraph_holds_the_engineer_bar_to_what_a_dispatch_can_prove() {
        let stance = shipped_engineer_stance();

        assert!(
            !stance.contains("proven end to end"),
            "the linked oneagentgraph's `engineer` bar still refuses to accept work until it is \
             proven end to end, which no dispatch can satisfy from inside its own run: the \
             correction ships in 0.3.5, and `Cargo.toml` requires the newest release, which is \
             above that floor — so `Cargo.lock` is behind the manifest too and \
             `cargo update -p oneagentgraph` is the whole of the fix:\n{stance}"
        );
        for demand in [
            "the task's acceptance criteria are met",
            "proven at the level this run can reach",
            "no regression is introduced in what it touched",
        ] {
            assert!(
                stance.contains(demand),
                "the linked oneagentgraph's `engineer` bar no longer demands {demand:?}, so \
                 narrowing what it may ask for has softened what it must:\n{stance}"
            );
        }
    }

    /// The linked `oneagentgraph` releases a dispatch on a blocker only when the
    /// dispatch could not have cleared it by running the thing again.
    ///
    /// The same `engineer` bar as the test above. Until 0.3.14 it released the
    /// conversation on whatever the worker *called* terminal, with the final
    /// verdict false — so a run that timed out once, or lost a tool call to a
    /// network that would have answered on the retry, was settled `failed` and
    /// its finished work discarded.
    ///
    /// Both halves are asserted because either alone passes on a build this crate
    /// does not work: the narrowed definition has to be *there*, and the release
    /// it governs has to still be there — a resolution that answered the same
    /// defect by dropping the release outright would strand a genuinely blocked
    /// worker in a conversation it cannot leave.
    #[test]
    fn the_linked_oneagentgraph_releases_a_dispatch_only_on_a_blocker_it_cannot_retry_past() {
        let stance = shipped_engineer_stance();

        assert!(
            !stance.contains(
                "When the worker clearly reports a terminal blocker it cannot resolve within \
                 this run"
            ),
            "the linked oneagentgraph's `engineer` bar still releases a dispatch on whatever the \
             worker calls terminal, so a run this engine drives is settled `failed` on a timed \
             out command or a tool call that would have answered on the retry: the definition \
             ships in 0.3.14, and `Cargo.toml` requires the newest release, which is above that \
             floor — so `Cargo.lock` is behind the manifest too and `cargo update -p \
             oneagentgraph` is the whole of the fix:\n{stance}"
        );
        assert!(
            stance.contains(
                "A blocker is terminal only when nothing the worker can do inside this run would \
                 clear it"
            ),
            "the linked oneagentgraph's `engineer` bar does not say what makes a blocker \
             terminal, so nothing holds a judge to the distinction: `cargo update -p \
             oneagentgraph`, which `just engines-current` names without running this \
             suite:\n{stance}"
        );
        assert!(
            stance.contains("anything else the worker could simply run again are not terminal"),
            "the linked oneagentgraph's `engineer` bar defines a terminal blocker without ruling \
             the retryable failures out of it, which is the half that costs a node its finished \
             work:\n{stance}"
        );
        assert!(
            stance.contains("Begin that verdict's reason with `terminal blocker reported:`"),
            "the linked oneagentgraph's `engineer` bar no longer releases a genuinely blocked \
             worker at all, so narrowing what counts as terminal has stranded the case it was \
             narrowed around:\n{stance}"
        );
    }

    /// The linked `oneagentgraph` accepts a **paced** two-party member — a
    /// `kind: onejudge` member on a `schedule` — under graph schema version 9.
    /// The floor, and why the lock rather than the requirement carries it, are
    /// with the pin in `Cargo.toml`.
    ///
    /// Below the floor the version-9 half fails at **parse** — `OnejudgeMember`
    /// denies unknown fields and has no `schedule` — so the refusal names the
    /// field rather than the version. The version-8 half is asserted in the
    /// wording the `paced-conversations` contract states.
    #[test]
    fn the_linked_oneagentgraph_accepts_a_paced_two_party_member() {
        fn document(version: u32) -> String {
            format!(
                "version: {version}\n\
                 name: paced\n\
                 members:\n\
                 \x20 watcher:\n\
                 \x20   kind: onejudge\n\
                 \x20   base_config: ./onejudge.base.yaml\n\
                 \x20   agent:\n\
                 \x20     oneharness_config: ./oneharness.toml\n\
                 \x20   judge:\n\
                 \x20     oneharness_config: ./oneharness.judge.toml\n\
                 \x20   mode: bypass\n\
                 \x20   schedule:\n\
                 \x20     every: 300\n\
                 \x20     start_after: 0\n\
                 \x20   background: false\n\
                 \x20 reporter:\n\
                 \x20   kind: oneharness\n\
                 \x20   oneharness_config: ./oneharness.toml\n\
                 \x20   schedule:\n\
                 \x20     every: 1800\n"
            )
        }

        fn read(version: u32) -> std::result::Result<(), String> {
            let graph: oneagentgraph::config::GraphConfig =
                crate::yaml::from_str(&document(version))?;
            oneagentgraph::config::validate(&graph).map_err(|refusal| refusal.to_string())
        }

        if let Err(refusal) = read(9) {
            panic!(
                "the linked oneagentgraph refuses a `kind: onejudge` member on a `schedule` under \
                 graph schema version 9, so the observer graph this crate is launched with on \
                 its operator's host cannot run at all: the paced two-party member ships in \
                 0.3.19, and `Cargo.toml` requires the newest release, which is above that \
                 floor — so `Cargo.lock` is behind the manifest too and `cargo update -p \
                 oneagentgraph` is the whole of the fix; `just engines-current` names it \
                 without running the suite:\n{refusal}"
            );
        }

        let refusal = read(8).expect_err(
            "the linked oneagentgraph accepts a `kind: onejudge` member on a `schedule` under \
             graph schema version 8, which never declared one, so a document is run under a \
             capability its own version does not state",
        );
        assert!(
            refusal.contains("member \"watcher\" uses onejudge `schedule`, which requires graph schema version 9"),
            "the linked oneagentgraph refuses the version-8 document without naming the field \
             and the version it needs, which is the wording the `paced-conversations` contract \
             states:\n{refusal}"
        );
    }

    /// An envelope is the same value whichever way it crossed.
    ///
    /// This is the *content* half of the streaming promise: the subprocess path
    /// read a line of the sibling's NDJSON and the library path is handed the
    /// typed envelope that line is written from, so a relay that had drifted
    /// would put a different value into the merged store depending on which
    /// path a run took. Held by sending one envelope both ways and comparing —
    /// the `serde` round-trip is the *same* boundary in both, which is the
    /// property being kept rather than an implementation detail.
    ///
    /// The *timing* half is
    /// `status_says_what_a_live_dispatch_is_doing_and_the_readout_advances` in
    /// `tests/e2e/dispatch.rs`, which runs on this path: it reads a live
    /// dispatch's tool summary out of the merged store while the node is still
    /// in flight, and then reads it again — advanced — while it still is. An
    /// envelope buffered to the end of the turn would fail both readings.
    #[test]
    fn a_relayed_envelope_is_the_same_whether_it_crossed_as_a_value_or_as_a_line() {
        let mut labels = oneagentgraph::event::Labels {
            run_id: Some("node-scope-1786304152340-19".into()),
            member: Some("worker".into()),
            ..oneagentgraph::event::Labels::default()
        };
        labels
            .extra
            .insert("onepipeline.node".into(), "build".into());
        labels
            .extra
            .insert("onepipeline.step".into(), "implement".into());
        let produced = oneagentgraph::event::Envelope {
            v: 1,
            ts: "2026-08-13T09:15:00.123Z".into(),
            stream: "node-scope-1786304152340-19".into(),
            seq: 7,
            source: oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD),
            kind: oneagentgraph::event::EventKind::TurnActivity.into(),
            dimensions: Default::default(),
            labels,
            payload: serde_json::Map::new(),
            artifacts: Vec::new(),
        };

        // The line the subprocess path read, off the sibling's own serializer.
        let line = serde_json::to_string(&produced).expect("the sibling's envelope serialises");
        let [off_the_wire] = &read_envelopes(&line)[..] else {
            panic!("the sibling's own NDJSON did not read back as one envelope: {line}");
        };
        let mut off_the_wire = off_the_wire.clone();
        adopt_labels(&mut off_the_wire.labels);

        let in_process = relayed(produced).expect("the library path relays it");

        assert_eq!(
            in_process, off_the_wire,
            "the same envelope reaches the merged stream differently depending on which path \
             relayed it"
        );
        // Not a vacuous comparison: the enrichment both paths apply really ran.
        assert_eq!(in_process.labels.node.as_deref(), Some("build"));
        assert_eq!(in_process.labels.step.as_deref(), Some("implement"));
    }

    /// A relayed envelope is written into the run's journal as the bytes its
    /// producer serialised, whichever path relayed it.
    ///
    /// The bus's `Labels` holds `member` in a slot of its own ahead of `persona`
    /// and every key nobody reserves, which is where `oneagentgraph` writes it;
    /// this crate's copy before the bus kept `member` among the extras, after
    /// `persona`. Entry 75 of `docs/contract-divergences.md` records the move as
    /// the bus's wire rule, and this holds it at the one place a relayed record
    /// reaches the store: the line the journal appends is compared with the
    /// producer's line byte for byte, not decoded and compared as a value.
    #[test]
    fn a_relayed_envelope_is_journalled_in_its_producers_own_byte_order() {
        let mut labels = oneagentgraph::event::Labels {
            run_id: Some("node-scope-1786304152340-20".into()),
            member: Some("worker".into()),
            persona: Some("engineer".into()),
            ..oneagentgraph::event::Labels::default()
        };
        labels.extra.insert("attempt".into(), "1".into());
        let mut payload = serde_json::Map::new();
        payload.insert("text".into(), "reading the task".into());
        payload.insert("exit".into(), 0.into());
        let produced = oneagentgraph::event::Envelope {
            v: 1,
            ts: "2026-08-13T09:15:00.123Z".into(),
            stream: "node-scope-1786304152340-20".into(),
            seq: 8,
            source: oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD),
            kind: oneagentgraph::event::EventKind::TurnActivity.into(),
            dimensions: Default::default(),
            labels,
            payload,
            artifacts: Vec::new(),
        };
        let line = serde_json::to_string(&produced).expect("the sibling's envelope serialises");
        assert!(
            line.contains(r#""labels":{"run_id":"node-scope-1786304152340-20","member":"worker","persona":"engineer","attempt":"1"}"#),
            "the producer no longer writes `member` before `persona`, so this compares \
             nothing about that order: {line}"
        );

        let [off_the_wire] = &read_envelopes(&line)[..] else {
            panic!("the sibling's own NDJSON did not read back as one envelope: {line}");
        };
        let mut off_the_wire = off_the_wire.clone();
        adopt_labels(&mut off_the_wire.labels);
        let in_process = relayed(produced).expect("the library path relays it");

        let root =
            std::env::temp_dir().join(format!("onepipeline-relayed-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::ledger::RunPaths::under(&root, "relayed-bytes");
        paths.create().expect("a scratch run root");
        let mut journal = crate::journal::Journal::open(&paths);
        journal
            .relay(&off_the_wire)
            .expect("the journal appends the envelope relayed as a line");
        journal
            .relay(&in_process)
            .expect("the journal appends the envelope relayed as a value");

        let written = std::fs::read_to_string(paths.journal()).expect("the journal reads");
        assert_eq!(
            written,
            format!("{line}\n{line}\n"),
            "a relayed envelope reached the journal in bytes its producer did not write"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A turn record carrying a `transcript` reference is journalled byte for
    /// byte as its producer wrote it — whichever path relayed it, and however
    /// long a text beside the reference is: the ingest re-bound is for records
    /// still carrying a copy, and a reference record carries none.
    #[test]
    fn a_relayed_reference_record_is_journalled_byte_for_byte_as_received() {
        let reference: oneagentgraph::event::ActivityTranscript =
            serde_json::from_value(serde_json::json!({
                "history_dir": "/state/oneharness/history",
                "history_project": "home-operator-worktree",
                "history_session": "node-scope-1-worker-skill-20261023T000000Z-1",
                "history_id": "01a12345-6789-7000-8000-0123456789ab",
                "index": 3,
                "tool_call_id": "toolu_3",
            }))
            .expect("the sibling's reference shape");
        let activity = oneagentgraph::event::TurnActivity {
            category: None,
            chars: None,
            domain: None,
            transcript: Some(reference),
            kind: "tool_call".into(),
            // Past the payload bound: a copy record's text this long is cut at
            // ingest, and a reference record's is not.
            name: Some(format!(
                "mcp__{}",
                "x".repeat(crate::event::MAX_PAYLOAD_TEXT_BYTES)
            )),
            detail: None,
            truncated: false,
            output: None,
            output_truncated: false,
            tool_call_id: Some("toolu_3".into()),
            index: 3,
        };
        let serde_json::Value::Object(payload) =
            serde_json::to_value(&activity).expect("the sibling's payload serialises")
        else {
            panic!("a turn activity serialises as an object");
        };
        let produced = oneagentgraph::event::Envelope {
            v: 1,
            ts: "2026-10-23T06:00:00.123Z".into(),
            stream: "node-scope-1".into(),
            seq: 12,
            source: oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD),
            kind: oneagentgraph::event::EventKind::TurnActivity.into(),
            dimensions: Default::default(),
            labels: oneagentgraph::event::Labels {
                run_id: Some("node-scope-1".into()),
                member: Some("worker".into()),
                ..oneagentgraph::event::Labels::default()
            },
            payload,
            artifacts: Vec::new(),
        };
        let line = serde_json::to_string(&produced).expect("the sibling's envelope serialises");
        assert!(line.contains(r#""transcript":{"history_dir""#), "{line}");

        let [off_the_wire] = &read_envelopes(&line)[..] else {
            panic!("the sibling's own NDJSON did not read back as one envelope: {line}");
        };
        let mut off_the_wire = off_the_wire.clone();
        adopt_labels(&mut off_the_wire.labels);
        let in_process = relayed(produced).expect("the library path relays it");

        let root = std::env::temp_dir().join(format!(
            "onepipeline-relayed-reference-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::ledger::RunPaths::under(&root, "relayed-reference");
        paths.create().expect("a scratch run root");
        let mut journal = crate::journal::Journal::open(&paths);
        journal
            .relay(&off_the_wire)
            .expect("the journal appends the reference relayed as a line");
        journal
            .relay(&in_process)
            .expect("the journal appends the reference relayed as a value");
        let written = std::fs::read_to_string(paths.journal()).expect("the journal reads");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            written,
            format!("{line}\n{line}\n"),
            "a relayed reference record reached the journal in bytes its producer did not write"
        );
    }

    /// `oneagentgraph` publishes its terminal event before its final process
    /// reap. The sender held here is that still-running teardown: settlement
    /// must be available while disconnection is deliberately impossible.
    #[test]
    fn a_library_run_settles_on_graph_settled_without_waiting_for_channel_disconnect() {
        let (sent, events) = std::sync::mpsc::channel();
        sent.send(
            serde_json::from_value::<oneagentgraph::event::Envelope>(serde_json::json!({
                "v": 1,
                "ts": "2026-08-25T00:00:00.000Z",
                "stream": "node-scope-1",
                "seq": 9,
                "source": "agentgraph",
                "kind": "graph-settled",
                "labels": {},
                "payload": {"exit_code": 0},
                "artifacts": []
            }))
            .expect("the sibling's terminal envelope reads"),
        )
        .expect("the terminal event is sent");

        let envelope = events.recv().expect("the terminal event arrives");
        let settled = terminal_settlement(&envelope)
            .expect("the terminal event settles the library run before teardown");
        assert!(settled.succeeded());
        assert!(
            matches!(events.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)),
            "the source disconnected, so the test did not exercise a final teardown still running"
        );
        drop(sent);
    }

    /// A recorded value that is not an address leaves the observer reported as
    /// watching.
    ///
    /// The record is a file a later process re-reads, so this is the interfered-with
    /// launch record `recorded_graph_run` exists for — and the direction is the
    /// point: this verdict is what tells an operator a run is executing unwatched,
    /// and saying that because a *field* was unreadable would send somebody to
    /// relaunch a graph that is working. What the sibling's record says, in both
    /// directions, is driven through the views themselves by
    /// `dispatch::a_run_whose_observer_graph_is_watching_and_then_is_not_reads_as_each`
    /// and `views::an_observer_this_host_cannot_ask_about_is_never_reported_dead`.
    #[test]
    fn a_recorded_value_that_is_not_an_address_leaves_the_observer_watching() {
        let _env = env_lock();
        let root = state_dir_holding("dag-scope-1786304152340-19", &["watcher"]);
        for recorded in ["   ", "../elsewhere"] {
            assert!(
                !graph_run_ended(recorded, "demo"),
                "'{recorded}' was read as a graph run that had ended"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A graph run read back off a launch record only becomes an address by
    /// passing the sibling's own parser.
    ///
    /// The record is a file a later process re-reads, so this field is a
    /// stranger's string: one that would name a path outside the sibling's run
    /// store must not reach a call that joins it onto that store, and an absent
    /// one is a different answer from a malformed one — the first is a record
    /// from a build that had no such field, the second is a record that has been
    /// interfered with.
    #[test]
    fn a_recorded_graph_run_is_an_address_only_if_the_sibling_would_answer_to_it() {
        assert_eq!(
            recorded_graph_run("node-scope-1786304152340-19", "demo")
                .expect("the sibling's own alphabet")
                .as_str(),
            "node-scope-1786304152340-19"
        );
        let absent = recorded_graph_run("   ", "demo").expect_err("no address at all");
        assert!(
            absent.to_string().contains("records no agent-graph run"),
            "{absent} does not say the record named none"
        );
        for interfered in ["../elsewhere", "Node-Scope-1", "a/b"] {
            let refused = recorded_graph_run(interfered, "demo")
                .expect_err("a string the sibling would not answer to");
            assert!(
                refused.to_string().contains(interfered),
                "{refused} does not name the value it refused"
            );
        }
    }

    /// An interrupt against a run the sibling cannot find is a delivery that
    /// *failed*, and it publishes nothing.
    ///
    /// The silence is the assertion: the verb refuses an address before any
    /// event claims a lever was pulled, so a `turn-interrupted` here would put
    /// an interrupt into the merged store that never happened.
    #[test]
    fn an_interrupt_against_a_run_that_is_not_there_is_a_failed_delivery_that_publishes_nothing() {
        let _env = env_lock();
        let root = state_dir_holding("node-scope-1786304152340-21", &["worker"]);
        let interrupt = interrupt(
            &TurnAddress::of("node-scope-1786304152340-99", "worker").expect("an address"),
            "the fixture moved",
        );
        assert!(
            matches!(&interrupt.outcome, Interrupted::Failed(reason)
                if reason.contains("node-scope-1786304152340-99")),
            "{:?} does not name the run that could not be reached",
            interrupt.outcome
        );
        assert!(
            interrupt.events.is_empty(),
            "a delivery that was never addressed published an event anyway"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A member with no controllable turn answers `NoTurn` — and still publishes
    /// the envelope, because "the lever was pulled and nothing happened" is
    /// exactly what the merged store has to carry.
    ///
    /// The envelope is the sibling's, emitted through the sibling's own emitter,
    /// so this checks the fields the contract names rather than a shape this
    /// crate composed.
    #[test]
    fn an_interrupt_with_no_turn_to_reach_still_publishes_what_the_lever_did() {
        let _env = env_lock();
        let root = state_dir_holding("node-scope-1786304152340-22", &["worker"]);
        let interrupt = interrupt(
            &TurnAddress::of("node-scope-1786304152340-22", "worker").expect("an address"),
            "the fixture moved",
        );
        let Interrupted::NoTurn(reason) = &interrupt.outcome else {
            panic!(
                "{:?} is not the no-controllable-turn answer a member with no lever gives",
                interrupt.outcome
            );
        };
        assert!(!reason.is_empty(), "the answer carried no reason");
        let [published] = &interrupt.events[..] else {
            panic!(
                "an interrupt published {} envelopes, not the one the contract names",
                interrupt.events.len()
            );
        };
        assert_eq!(published.kind.0, "turn-interrupted");
        assert_eq!(published.payload["member"], serde_json::json!("worker"));
        assert_eq!(published.payload["delivered"], serde_json::json!(false));
        assert_eq!(
            published.payload["input_bytes"],
            serde_json::json!("the fixture moved".len())
        );
        assert_eq!(
            published.payload["reason"],
            serde_json::json!(reason),
            "the envelope's reason and the answer's are the same fact"
        );
        assert_eq!(
            published.labels.run_id.as_deref(),
            Some("node-scope-1786304152340-22"),
            "the envelope does not say which run's lever was pulled"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_binary_comes_from_the_environment_or_falls_back() {
        // The variable is read per call rather than cached, so a test harness
        // and an operator both reach the executable they named. Read under the
        // lock, because a sibling test points it at a binary that is not there.
        let _env = env_lock();
        assert_eq!(
            std::env::var(BINARY_ENV)
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| DEFAULT_BINARY.to_string()),
            binary()
        );
    }

    #[test]
    fn only_the_reserved_labels_the_contract_names_are_rendered_and_each_is_namespaced() {
        let labels = Labels {
            run_id: Some("demo".into()),
            // Set, and deliberately not rendered: the key is retired, so a
            // value that reached this type from an older record must not be
            // sent on as a label the contract no longer names.
            round: Some(2),
            node: Some("build".into()),
            step: Some("implement".into()),
            member: None,
            persona: Some("engineer".into()),
            extra: serde_json::Map::new(),
        };
        assert_eq!(
            label_args(&labels),
            vec![
                "onepipeline.run_id=demo",
                "onepipeline.node=build",
                "onepipeline.step=implement",
                "onepipeline.persona=engineer",
            ]
        );
        assert!(label_args(&Labels::default()).is_empty());
    }

    /// The sibling's own rule, driven through the sibling's own parser — not a
    /// second copy of the list it reserves. A key this crate starts sending
    /// fails here rather than at the launch it would have refused.
    #[test]
    fn every_label_this_crate_sends_is_one_oneagentgraph_accepts() {
        let labels = Labels {
            run_id: Some("demo".into()),
            node: Some("build".into()),
            step: Some("implement".into()),
            persona: Some("engineer".into()),
            ..Labels::default()
        };
        for arg in label_args(&labels) {
            let parsed = oneagentgraph::run::parse_label(&arg)
                .unwrap_or_else(|error| panic!("oneagentgraph refuses `--label {arg}`: {error}"));
            assert!(
                parsed.key().starts_with(LABEL_PREFIX),
                "{} escaped the namespace",
                parsed.key()
            );
        }
    }

    #[test]
    fn a_relayed_envelopes_namespaced_labels_are_adopted_without_rewriting_the_producers() {
        let mut labels = Labels {
            // The graph run's own identity, which is not this run's.
            run_id: Some("node-scope-1786304152340-19".into()),
            ..Labels::default()
        };
        for (key, value) in [
            ("onepipeline.run_id", "demo"),
            ("onepipeline.round", "2"),
            ("onepipeline.node", "build"),
            ("onepipeline.step", "implement"),
            ("onepipeline.persona", "engineer"),
        ] {
            labels.extra.insert(key.into(), value.into());
        }
        adopt_labels(&mut labels);

        assert_eq!(
            labels.run_id.as_deref(),
            Some("node-scope-1786304152340-19"),
            "the graph run's own id was overwritten"
        );
        assert_eq!(labels.node.as_deref(), Some("build"));
        assert_eq!(labels.step.as_deref(), Some("implement"));
        assert_eq!(labels.persona.as_deref(), Some("engineer"));
        assert_eq!(
            labels.extra["onepipeline.run_id"], "demo",
            "the namespaced copy is what tells the two runs apart"
        );
        // The retired key is neither read nor dropped: an older build's
        // envelopes carry it, and it stays exactly where it arrived.
        assert_eq!(labels.round, None, "a retired label was adopted");
        assert_eq!(labels.extra["onepipeline.round"], "2");
    }

    #[test]
    fn a_relayed_envelope_stamped_with_nothing_of_this_crates_is_left_as_it_arrived() {
        let mut labels = Labels {
            run_id: Some("elsewhere".into()),
            ..Labels::default()
        };
        labels.member = Some("worker".into());
        let untouched = labels.clone();
        adopt_labels(&mut labels);
        assert_eq!(labels, untouched);
    }

    /// A sibling that is not installed is a delivery that *failed*, not a turn
    /// that was found to be absent. The two are different exit codes on the
    /// verb and different answers to the planner: one defers the note under
    /// `auto`, and this one refuses it.
    ///
    /// The seam is named rather than left to `PATH` — `oneagentgraph` is a
    /// published CLI, so a host that has it installed would otherwise decide
    /// this assertion. The variable is this whole process's, so it is set under
    /// [`env_lock`] and removed again: under a runner that runs tests as threads
    /// it would otherwise decide every sibling's assertion too.
    #[test]
    fn an_oneagentgraph_that_cannot_be_started_is_a_failed_delivery() {
        let _env = env_lock();
        std::env::set_var(BINARY_ENV, "oneagentgraph-that-is-not-installed");
        let interrupt = interrupt(
            &TurnAddress {
                run: "node-scope-1".into(),
                member: "worker".into(),
            },
            "the fixture moved",
        );
        assert!(
            matches!(&interrupt.outcome, Interrupted::Failed(reason)
                if reason.contains("oneagentgraph-that-is-not-installed")),
            "{:?} does not name the binary that could not be started",
            interrupt.outcome
        );
        assert!(
            interrupt.events.is_empty(),
            "a delivery nothing ran produced envelopes"
        );
        // Put back what this test pointed at a binary that is not there, so it
        // decides nothing but its own assertions.
        std::env::remove_var(BINARY_ENV);
    }

    #[test]
    fn a_settled_run_reports_only_a_zero_exit_as_success() {
        assert!(Settled {
            code: Some(0),
            stderr: String::new()
        }
        .succeeded());
        assert!(!Settled {
            code: Some(1),
            stderr: String::new()
        }
        .succeeded());
        assert!(!Settled {
            code: None,
            stderr: String::new()
        }
        .succeeded());
    }

    /// A pipe as the relay's reading thread meets it, scripted in time: `held`
    /// is waited out before the first byte is handed over, then the burst is
    /// read whole, and then the pipe is either at its end or held open by
    /// something that never writes, which `held_open` keeps it until the test
    /// lets go of its sender.
    struct ScriptedPipe {
        held: Duration,
        burst: std::io::Cursor<Vec<u8>>,
        held_open: Option<mpsc::Receiver<()>>,
    }

    impl std::io::Read for ScriptedPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.held.is_zero() {
                std::thread::sleep(std::mem::take(&mut self.held));
            }
            let read = self.burst.read(buf)?;
            if read > 0 {
                return Ok(read);
            }
            // A handle some orphan of the graph still holds: nothing more ever
            // arrives, and the end comes only when the test drops the sender.
            if let Some(held_open) = self.held_open.take() {
                let _ = held_open.recv();
            }
            Ok(0)
        }
    }

    fn lines_relayed_from(pipe: ScriptedPipe, over: bool) -> Vec<String> {
        relayed_lines(BufReader::new(pipe), move || over)
            .map(|line| line.expect("a scripted pipe reads"))
            .collect()
    }

    /// The race the relay used to lose: the graph wrote its last burst and
    /// exited, and its reading thread had not yet been scheduled when the poll
    /// expired. The stream must wait out one more silence and deliver the burst
    /// rather than end on the exit it found.
    #[test]
    fn a_burst_the_graph_wrote_before_exiting_is_delivered_however_late_the_relay_reads_it() {
        let lines = lines_relayed_from(
            ScriptedPipe {
                held: RELAY_POLL + Duration::from_millis(100),
                burst: std::io::Cursor::new(b"{\"seq\":1}\n{\"seq\":2}\n".to_vec()),
                held_open: None,
            },
            true,
        );
        assert_eq!(
            lines,
            vec!["{\"seq\":1}".to_string(), "{\"seq\":2}".to_string()],
            "the burst the graph wrote before it exited was not delivered whole"
        );
    }

    /// The case the poll exists for: the graph is over, its burst was read, and
    /// an orphan still holds the pipe open. The stream ends on the silence after
    /// the burst rather than waiting on a process this run never started.
    #[test]
    fn a_pipe_an_orphan_holds_open_ends_on_the_silence_after_the_graph_is_over() {
        assert_the_stream_ends_on_a_pipe_an_orphan_holds(Duration::ZERO);
    }

    /// The same end, with the answer to whether the graph is over arriving
    /// later than the whole bound this test once held the stream to: what ends
    /// it is the silence after the graph is found over, however long the
    /// finding took.
    #[test]
    fn a_pipe_an_orphan_holds_open_ends_however_late_the_graph_is_found_over() {
        assert_the_stream_ends_on_a_pipe_an_orphan_holds(RELAY_POLL * 4 + RELAY_POLL / 2);
    }

    /// Relay a pipe an orphan holds open past the graph's end, with `over`
    /// answering after `answering`, and hold that the stream ended **while the
    /// pipe was still held** — which no end of the pipe can explain.
    ///
    /// Decided by what ended the stream rather than by how long it took: the
    /// orphan's handle is held until the relayed lines are back, so a stream
    /// that waited for the pipe never comes back at all. The deadline is a guard
    /// against hanging the suite on that defect, not a bound on the relay.
    fn assert_the_stream_ends_on_a_pipe_an_orphan_holds(answering: Duration) {
        let (holder, held_open) = mpsc::channel::<()>();
        let (relayed, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let pipe = ScriptedPipe {
                held: Duration::ZERO,
                burst: std::io::Cursor::new(b"{\"seq\":1}\n".to_vec()),
                held_open: Some(held_open),
            };
            let over = move || {
                std::thread::sleep(answering);
                true
            };
            let lines: Vec<String> = relayed_lines(BufReader::new(pipe), over)
                .map(|line| line.expect("a scripted pipe reads"))
                .collect();
            let _ = relayed.send(lines);
        });
        let lines = lines.recv_timeout(Duration::from_secs(60));
        drop(holder);
        assert_eq!(
            lines.expect("the stream waited on a pipe the graph had already left"),
            vec!["{\"seq\":1}".to_string()]
        );
    }

    /// A graph still running is never ended on a silence, however long: the
    /// stream waits for the pipe.
    #[test]
    fn a_silence_with_the_graph_still_running_ends_nothing() {
        let (holder, held_open) = mpsc::channel::<()>();
        // Taken before the releasing thread exists, so the pipe is held for at
        // least the three polls measured from here. Taken after, a test thread
        // descheduled between the spawn and this line started the clock late and
        // measured less than the stream had in fact waited.
        let started = Instant::now();
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(RELAY_POLL * 3);
            drop(holder);
        });
        let lines = lines_relayed_from(
            ScriptedPipe {
                held: Duration::ZERO,
                burst: std::io::Cursor::new(b"{\"seq\":1}\n".to_vec()),
                held_open: Some(held_open),
            },
            false,
        );
        releasing.join().expect("the releasing thread finishes");
        assert_eq!(lines, vec!["{\"seq\":1}".to_string()]);
        assert!(
            started.elapsed() >= RELAY_POLL * 3,
            "the stream ended on a silence while the graph was still running"
        );
    }
}
