//! The driver contract: launching a run, owning it, attaching to it, and
//! handing it to a fresh driver when its own dies.
//!
//! `onepipeline start` drives the run itself: it runs [`engine::drive`]'s
//! continuous loop under the run's ownership lock, in this process. No agent is
//! required to execute a plan. `--dag-graph REF` attaches an agent graph as an
//! **observer** — it watches the stream and authors channel surfaces, and it
//! never drives the engine. This crate never decides what the graph should be;
//! it schedules, dispatches, and closes out.
//!
//! Runs belong to the session that launched them. `stop` refuses another
//! session's run and `--force` names the owner; `adopt` has no `--force` at all,
//! because taking over ongoing work is exactly the case where a second opinion
//! is worth more than an override.

use std::io::Write;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::agentgraph;
use crate::channel::{Author, ChannelState, Command, Reply};
use crate::cli::{Cli, StartArgs, TelemetryArgs, ADOPT_FLAG, DAG_GRAPH_OFF};
use crate::concurrency::{self, Liveness, State};
use crate::edits::{self, Frontier};
use crate::engine;
use crate::error::{Error, Result, EXIT_NOTHING_DRIVING, EXIT_SUCCESS};
use crate::filter::{self, EventFilter};
use crate::graph::{self, GraphState};
use crate::journal::{self, Journal};
use crate::ledger::{self, LaunchRecord, RunPaths};
use crate::plan::{Node, Plan};
use crate::sys::{self, Claim};
use crate::views::{self, RunView};

/// How often an attach re-reads the run to see whether it has settled.
const ATTACH_POLL: Duration = Duration::from_millis(50);

/// How long an attach collects a departed observer's last envelopes before
/// settling without them.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// How long `start --detach` waits for its retained driver to claim the run.
///
/// Process startup plus one read of the ledger, with room for a loaded host: a
/// launch that waited less would report a driver that had not started, and one
/// that waited longer would make a genuinely failed launch look like a slow one.
const DRIVER_HANDOVER: Duration = Duration::from_secs(30);

/// How long a `stop` watches the tree it signalled before saying it is still
/// there.
///
/// The polite signal is `SIGTERM` and nothing a run is made of installs a
/// handler for it — the one handler this crate has is an out-of-band landing's,
/// held across its drafting turn alone and never inside a run — so a process
/// that has taken one is gone in milliseconds; what this waits out is a loaded
/// host and the moment between a parent dying and `init` reaping what it left.
/// Long enough that an ordinary teardown never reports a survivor it merely
/// outran, short enough that an operator whose run really is wedged hears about
/// it rather than watching a command hang.
pub(crate) const TEARDOWN_PATIENCE: Duration = Duration::from_secs(5);

/// The file in the run's directory a `stop` holds locked for the whole of its
/// teardown, and a driver's observer watch holds across each restart.
///
/// A stop cancels the observer the launch record names and then signals the
/// tree its driver heads, and the watch starts another observer the moment it
/// sees one stop — which the stop's own cancel is. Unheld, a restart landing
/// between the cancel and the signal started a judge the signal then met and
/// could not end, and one landing after the stop listed the tree started a judge
/// nothing ended at all. Held, every restart is either recorded before the stop
/// reads which observer to cancel, or never made. See [`hold_observer_restarts`].
const OBSERVER_RESTART_LOCK_FILE: &str = "observer-restart.lock";

/// The test failpoint a driver's observer watch meets the first time it sees an
/// observer stop, before it asks whether to start another.
const OBSERVER_SETTLED_GATE_ENV: &str = "ONEPIPELINE_TEST_OBSERVER_SETTLED_GATE";

/// The test failpoint an attached launch meets once it has seen its engine
/// finish, before it collects the observer's last envelopes.
const ATTACH_CONCLUDED_GATE_ENV: &str = "ONEPIPELINE_TEST_ATTACH_CONCLUDED_GATE";

/// The test failpoint a `stop` meets once it has cancelled the run's observer,
/// before it signals the run's tree.
const STOP_OBSERVER_CANCELLED_GATE_ENV: &str = "ONEPIPELINE_TEST_STOP_OBSERVER_CANCELLED_GATE";

/// The test failpoint a retained driver meets once it has written its claim
/// into the launch record, before its loop appends anything.
const DRIVER_CLAIMED_GATE_ENV: &str = "ONEPIPELINE_TEST_DRIVER_CLAIMED_GATE";

/// How often a stop looks again at a restart lock a restart in flight holds.
const RESTART_LOCK_POLL: Duration = Duration::from_millis(20);

/// Open the run's observer restart lock, making it where it is not there yet.
///
/// An existing lock is opened for reading, which is all a lock needs, so a run
/// directory that has since gone read-only still has one to take: the driver
/// makes it when it opens its watch — see [`ObserverWatch::of`] — and a run
/// whose launch record can no longer be written is still a run to keep watched.
/// Anything at the path that is not a file is refused rather than locked.
fn observer_restart_lock(paths: &RunPaths) -> std::io::Result<std::fs::File> {
    let path = paths.dir.join(OBSERVER_RESTART_LOCK_FILE);
    let file = match std::fs::File::open(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?,
        opened => opened?,
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("it is not a file"));
    }
    Ok(file)
}

/// Hold the run's observer restarts still for a teardown: wait out a restart in
/// flight, so it is recorded before the teardown reads which observer to cancel,
/// and keep the next from starting for as long as the answer is held.
///
/// The wait is bounded by what one restart is allowed — the graph's startup
/// backstop, and the record write after it — and said on standard error while it
/// lasts. A lock that cannot be opened or taken, or a restart still holding it
/// past that bound, is refused rather than gone on without: a teardown that
/// signalled the driver unheld is the race this lock exists to close, and would
/// leave behind whatever observer the driver starts next. The refusal names the
/// lock and why, so the caller signals nothing and says the run is untouched.
fn hold_observer_restarts(paths: &RunPaths) -> Result<std::fs::File> {
    let path = paths.dir.join(OBSERVER_RESTART_LOCK_FILE);
    let refused = |source: std::io::Error| Error::Ledger {
        path: path.clone(),
        source,
    };
    let file = observer_restart_lock(paths).map_err(refused)?;
    let mut until = None;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                let bound = agentgraph::startup_timeout() + TEARDOWN_PATIENCE;
                let until = *until.get_or_insert_with(|| {
                    eprintln!(
                        "onepipeline: run '{}': waiting up to {} seconds for the observer its \
                         driver is restarting before the driver is stopped",
                        paths.run,
                        bound.as_secs()
                    );
                    Instant::now() + bound
                });
                if Instant::now() >= until {
                    return Err(refused(std::io::Error::other(format!(
                        "the driver's observer restart still holds it after {} seconds",
                        bound.as_secs()
                    ))));
                }
                std::thread::sleep(RESTART_LOCK_POLL);
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(refused(error)),
        }
    }
}

/// How many of a failed driver's last lines a refusal repeats.
///
/// Enough for the sibling's own refusal and the sentence around it, and few
/// enough that a driver that failed after working for an hour does not put its
/// whole log on one line.
const DRIVER_LOG_LINES: usize = 8;

/// Execute one parsed command line.
///
/// **Argument parsing over the [`verbs`](crate::verbs)**: every post-launch arm
/// here is parse → call → render → exit code and nothing else, so a behaviour
/// the binary has and the SDK lacks cannot be added here without being added
/// there. `tests/parity.rs` holds the two to one another. What keeps an arm of
/// its own is a launch — `start`, `plan check`, and the two hidden retained
/// verbs — which is not a post-launch verb.
pub fn dispatch(cli: Cli) -> Result<i32> {
    crate::scratch::telemetry_to(std::env::var_os("ONEPIPELINE_SCRATCH_TELEMETRY_DIR"));
    use crate::cli::Command as Verb;
    // The verbs that drive a run on this thread are routed before the rest, so a drive's
    // whole depth stands on this small frame rather than on [`dispatch_verb`]'s: an
    // unoptimised build gives every temporary of every arm of that match its own slot,
    // which came to 170 KB, and a drive reaching a GitHub Projects board under a rewriting
    // write policy then overflowed Windows' 1 MB main-thread stack. The Windows job's run of
    // `tests/narrow_write`'s settlement journey is what holds it; under Linux's 8 MB it would
    // take `ulimit -s 1024` to see. `human-items` projects an item onto the same board on
    // this thread, and `tests/e2e/human_items.rs`'s stale design review holds that one; the
    // process such a command leaves running writes the same board the same way.
    match cli.command {
        Verb::HumanItems(args) => crate::human_items::dispatch(args),
        Verb::FinishHumanItems(args) => crate::human_items::finishing::run(&args),
        Verb::Start(args) => start(&args),
        Verb::Adopt(args) => adopt(&args),
        Verb::DriveRun(args) => drive_run_verb(&args),
        command => dispatch_verb(command),
    }
}

/// Every verb [`dispatch`] does not route itself.
#[inline(never)]
fn dispatch_verb(command: crate::cli::Command) -> Result<i32> {
    use crate::cli::Command as Verb;
    use crate::verbs;
    // llmlint: ignore-block[no_panics_on_recoverable_errors] how this binary writes a verb's
    // answer to its streams is one decision for every arm here, not any one arm's: each
    // prints its rendering the same way, and `src/AGENTS.md` records the exit codes as spent
    // — `0`/`1`/`2` are `reply`'s verdicts, `3` is "nothing is driving the run" — so a write
    // one arm returned as an error would have to carry a code that already means something
    // else. Making a closed pipe a first-class outcome is a change to the whole command
    // surface and to the contract's exit codes, which belongs with the planner who owns them
    // rather than in the one arm a diff happens to touch. `monitor` and `watch` are the two
    // that already answer for their pipe, because a line-oriented document and a blocking
    // stream are what a closed pipe cuts short.
    match command {
        Verb::HumanItems(args) => crate::human_items::dispatch(args),
        Verb::Start(args) => start(&args),
        Verb::Label(args) => {
            let labels = crate::labels::parse(&args.labels)?;
            let unlabel = args
                .unlabel
                .into_iter()
                .map(verbs::LabelKey::try_from)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(Error::Refused)?;
            let group = if args.no_group {
                verbs::LabelGroup::Clear
            } else {
                crate::labels::group(args.group.as_deref())?
                    .map_or(verbs::LabelGroup::Keep, verbs::LabelGroup::Set)
            };
            let overlay = verbs::label(
                &resolve(&args.run)?,
                verbs::LabelRequest {
                    labels: &labels,
                    unlabel: &unlabel,
                    group,
                    force: args.force,
                    launcher: &sys::launcher(),
                    session: &sys::launching_session(),
                },
            )?;
            println!("{}", verbs::render_labelled(&overlay));
            Ok(EXIT_SUCCESS)
        }
        Verb::Scratch(crate::cli::ScratchCommand::Discard { run }) => {
            let discarded = verbs::scratch_discard(&ledger::runs_root(), &run)?;
            print!("{}", verbs::render_scratch_discard(&discarded));
            eprint!("{}", verbs::render_scratch_discard_errors(&discarded));
            Ok(discarded.exit_code())
        }
        Verb::Plan(crate::cli::PlanCommand::Check(args)) => crate::plancheck::check(&args),
        Verb::Plan(crate::cli::PlanCommand::Task(args)) => crate::plancheck::task(&args),
        Verb::Plan(crate::cli::PlanCommand::Review(args)) => crate::planreview::review(&args),
        Verb::Plan(crate::cli::PlanCommand::Outputs(args)) => {
            println!("{}", plan_outputs(&args)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Plan(crate::cli::PlanCommand::WritebackKeys(args)) => {
            print!(
                "{}",
                render_writeback_keys(&crate::writeback::writeback_keys(), args.json)?
            );
            Ok(EXIT_SUCCESS)
        }
        Verb::Boundary(crate::cli::BoundaryCommand::Guidance(args)) => {
            println!("{}", crate::boundary::render_guidance(args.json)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Boundary(crate::cli::BoundaryCommand::ValidateEnvelope(args)) => {
            let paths = resolve(&args.run)?;
            if args.fingerprint {
                println!("{}", crate::boundary::fingerprint(&paths)?);
                return Ok(EXIT_SUCCESS);
            }
            let mut stdin = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut stdin).map_err(|error| {
                Error::Invalid(format!(
                    "the envelope could not be read from stdin: {error}"
                ))
            })?;
            let judged = crate::boundary::validate_envelope(&paths, &stdin)?;
            if let Some(reason) = judged.reason() {
                eprintln!("{reason}");
            }
            // A pass prints the document back unchanged: under the bus's hook
            // protocol, which is the only one `onemessagebus` 0.11 names a command
            // under, that is a keep, where printing nothing would drop it.
            if judged == crate::boundary::Judged::Pass {
                print!("{stdin}");
            }
            Ok(judged.exit_code())
        }
        Verb::Template(command) => {
            println!("{}", template(command)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Adopt(args) => adopt(&args),
        Verb::Channel(crate::cli::ChannelCommand::NoEngineVerb) => Err(Error::Invalid(
            "the channel exposes no engine-owned verb".to_owned(),
        )),
        Verb::Channel(crate::cli::ChannelCommand::Queue(args)) => {
            let paths = match (&args.run, &args.flow) {
                (_, Some(flow)) => crate::flow::Flow::open(&ledger::runs_root(), flow)?.paths,
                (Some(run), None) => resolve(run)?,
                // The parser's required group is what makes this unreachable.
                (None, None) => return Err(named_neither()),
            };
            let queue = verbs::channel(&paths)?;
            println!("{}", verbs::render_channel(&queue)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::DriveRun(args) => drive_run_verb(&args),
        Verb::HoldersOf(args) => crate::concurrency::print_holders(&args.repo),
        Verb::FinishHumanItems(args) => crate::human_items::finishing::run(&args),
        Verb::FetchReviewComments(args) => {
            crate::review_fetch::fetch(&resolve(&args.run)?)?;
            Ok(EXIT_SUCCESS)
        }
        Verb::Next(args) => {
            let next = match (&args.run, &args.flow) {
                (_, Some(flow)) => {
                    let root = ledger::runs_root();
                    let flow = crate::flow::Flow::open(&root, flow)?;
                    crate::flow::next(&root, &flow, &flow_filter(args.filter.as_deref())?)?
                }
                (Some(run), None) => {
                    let paths = resolve(run)?;
                    let filter = read_filter(&paths, args.filter.as_deref(), args.all)?;
                    verbs::next(&paths, &filter)?
                }
                (None, None) => return Err(named_neither()),
            };
            println!("{}", verbs::render_next(&next));
            Ok(EXIT_SUCCESS)
        }
        Verb::Review(args) => {
            let timeout = reply_timeout_seconds();
            let receipt = verbs::review(
                &resolve(&args.run)?,
                &sys::launching_session(),
                Duration::from_secs(timeout),
            )?;
            let rendered = verbs::render_review(&receipt, args.json)?;
            if !args.json && receipt.exit_code() != EXIT_SUCCESS {
                eprintln!("{rendered}");
            } else {
                println!("{rendered}");
            }
            Ok(receipt.exit_code())
        }
        Verb::Readjust(args) => {
            let timeout = reply_timeout_seconds();
            let receipt = verbs::readjust(
                &resolve(&args.run)?,
                &sys::launching_session(),
                Duration::from_secs(timeout),
            )?;
            let rendered = verbs::render_readjust(&receipt, args.json)?;
            if !args.json && receipt.exit_code() != EXIT_SUCCESS {
                eprintln!("{rendered}");
            } else {
                println!("{rendered}");
            }
            Ok(receipt.exit_code())
        }
        Verb::Relay(args) => crate::sealed::relay::run(&args.spool, &args.command),
        Verb::Reply(args) => {
            let sealed = crate::sealed::send::ambient();
            let flow_refused = || {
                Error::Refused("a process in a domain replies to a run, never a flow".to_owned())
            };
            if sealed.is_some() && args.flow.is_some() {
                return Err(flow_refused());
            }
            // A dispatched process replies only to its own dispatch's run; a cleared
            // manager, dispatched by nothing, steers whichever run it names.
            if let (Some(_), Some(run)) = (&sealed, &args.run) {
                crate::sealed::send::dispatch_run_only(run)?;
            }
            let (target, file) =
                target_and_file(args.run.as_ref(), args.file.as_ref(), args.flow.as_deref())?;
            let text = reply_text(file.as_ref())?;
            // A process in a domain sends only what its `reply` export passed, and what
            // is queued is the envelope that export was given, never its bytes again.
            if let Some(domain) = sealed {
                let Target::Run(paths) = target else {
                    return Err(flow_refused());
                };
                let text = match args.provenance {
                    Some(provenance) => verbs::stated_as(&text, provenance)?,
                    None => text,
                };
                let envelope = verbs::parse_reply(&text)?;
                crate::sealed::send::screen_reply(
                    &domain,
                    &crate::sealed::ReplyExport::Envelope {
                        envelope: envelope.clone(),
                    },
                    Some(&paths),
                )?;
                return said(&verbs::reply_parsed(
                    &paths,
                    args.correlation.as_ref(),
                    &envelope,
                )?);
            }
            let receipt = match (target, args.provenance) {
                (Target::Run(paths), None) => {
                    verbs::reply(&paths, args.correlation.as_ref(), &text)?
                }
                (Target::Run(paths), Some(provenance)) => {
                    verbs::reply_as(&paths, args.correlation.as_ref(), &text, provenance)?
                }
                (Target::Flow(flow), provenance) => {
                    let text = match provenance {
                        Some(provenance) => verbs::stated_as(&text, provenance)?,
                        None => text,
                    };
                    crate::flow::reply(&flow, args.correlation.as_ref(), &text)?
                }
            };
            said(&receipt)
        }
        Verb::DeclineRuling(args) => {
            let reason = match (&args.reason, &args.file) {
                (Some(_), Some(path)) => {
                    return Err(Error::Invalid(format!(
                        "a decline's reason is `--reason` or a file, never both: \
                         `--reason` was given beside the file {}",
                        path.display()
                    )))
                }
                (Some(reason), None) => reason.clone(),
                (None, Some(path)) => std::fs::read_to_string(path).map_err(|e| Error::Ledger {
                    path: path.clone(),
                    source: e,
                })?,
                (None, None) => {
                    let mut buffer = String::new();
                    std::io::stdin()
                        .read_to_string_compat(&mut buffer)
                        .map_err(|e| {
                            Error::Refused(format!("cannot read the reason from stdin: {e}"))
                        })?;
                    buffer
                }
            };
            let paths = resolve(&args.run)?;
            // A sealed process's reason, and the ruling it names, leave only as a
            // passed `proposal`.
            if let Some(domain) = crate::sealed::send::ambient() {
                let content = crate::sealed::ProposalExport {
                    title: Some(args.ruling.clone()),
                    text: reason.clone(),
                };
                if let crate::sealed::send::Screened::Held { said, .. } =
                    crate::sealed::send::screen(
                        &domain,
                        crate::sealed::export::Kind::Proposal,
                        &content,
                        &paths,
                        &crate::sealed::send::node()?,
                    )?
                {
                    println!("{said}");
                    return Ok(EXIT_SUCCESS);
                }
            }
            let surfaced = verbs::decline_ruling(&paths, &args.ruling, &reason)?;
            println!("{}", verbs::render_surfaced(&surfaced));
            Ok(EXIT_SUCCESS)
        }
        Verb::Surface(args) => {
            let (target, file) =
                target_and_file(args.run.as_ref(), args.file.as_ref(), args.flow.as_deref())?;
            // Read the body before anything is queued, so an unreadable file or
            // an empty stdin refuses the command rather than queuing a surface
            // with nothing in it.
            let message = surface_message(args.message.as_ref(), file.as_ref())?;
            // A sealed process raises only the engine's own kinds, and only a passed
            // `proposal`.
            if let Some(domain) = crate::sealed::send::ambient() {
                if !crate::sealed::send::engine_kind(args.kind.as_str()) {
                    return Err(crate::sealed::send::refuse_kind());
                }
                let Target::Run(paths) = &target else {
                    return Err(Error::Invalid(
                        "a sealed process surfaces only to its own run".to_owned(),
                    ));
                };
                let content = crate::sealed::ProposalExport {
                    title: None,
                    text: message.clone(),
                };
                if let crate::sealed::send::Screened::Held { said, .. } =
                    crate::sealed::send::screen(
                        &domain,
                        crate::sealed::export::Kind::Proposal,
                        &content,
                        paths,
                        &crate::sealed::send::node()?,
                    )?
                {
                    println!("{said}");
                    return Ok(EXIT_SUCCESS);
                }
            }
            let surfaced = match target {
                Target::Run(paths) => verbs::surface(&paths, args.kind, message)?,
                Target::Flow(flow) => crate::flow::surface(&flow, args.kind, message)?,
            };
            println!("{}", verbs::render_surfaced(&surfaced));
            Ok(EXIT_SUCCESS)
        }
        Verb::Attest(args) => said(&verbs::attest(&resolve(&args.run)?, &args.reference)?),
        Verb::Hook(crate::cli::HookCommand::Migrate(args)) => {
            let migration = verbs::migrate_hook(
                &resolve(&args.run)?,
                args.hook,
                &args.to,
                &args.reason,
                Duration::from_secs(reply_timeout_seconds()),
            )?;
            println!("{}", verbs::render_migrated_hook(&migration)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Stop(args) => {
            let paths = resolve(&args.run)?;
            let stopped = verbs::stop(
                &paths,
                verbs::StopRequest {
                    session: &sys::launching_session(),
                    force: args.force,
                },
            )?;
            if let Some(refusal) = stopped.refusal() {
                return Err(Error::Refused(refusal));
            }
            println!("{}", verbs::render_stopped(&stopped));
            Ok(stopped.exit_code())
        }
        Verb::Shutdown(args) => {
            let shutdown = verbs::shutdown(
                &ledger::runs_root(),
                verbs::ShutdownRequest {
                    scope: match (args.run, args.mine) {
                        (Some(run), _) => verbs::ShutdownScope::Run(run),
                        (None, true) => verbs::ShutdownScope::Mine,
                        // `--host`, which the parser's required group is what
                        // makes the only remaining answer.
                        (None, false) => verbs::ShutdownScope::Host,
                    },
                    session: sys::launching_session(),
                    grace: std::time::Duration::from_secs(args.grace),
                    force: args.force,
                },
            )?;
            print!("{}", verbs::render_shutdown(&shutdown));
            Ok(shutdown.exit_code())
        }
        Verb::Runs(args) => {
            let session = sys::launching_session();
            let projects = verbs::runs(&ledger::runs_root(), &session, args.mine);
            let grouping = if args.flat {
                verbs::Grouping::Flat
            } else {
                verbs::Grouping::Grouped
            };
            print!("{}", verbs::render_runs(&projects, grouping, &session));
            Ok(EXIT_SUCCESS)
        }
        Verb::Status(args) => {
            // `--json` requires a run, which the parser enforces. Its reading is the
            // run's state and nothing of its store, so it is read from the run's
            // checkpoint and what was appended past it rather than from its history.
            if let (true, Some(run)) = (args.json, args.run.as_deref()) {
                let view = RunView::open_current(&verbs::resolved(&ledger::runs_root(), run)?)?;
                let reading =
                    serde_json::to_string(&crate::views::reading(&view)).map_err(|e| {
                        Error::Invalid(format!("the run's reading could not be rendered: {e}"))
                    })?;
                println!("{reading}");
                return Ok(EXIT_SUCCESS);
            }
            let status = {
                let _read = crate::hostphases::phase("read");
                verbs::status(&ledger::runs_root(), args.run.as_deref())?
            };
            let text = {
                let _render = crate::hostphases::phase("render");
                if args.providers {
                    status.render_with_providers()
                } else {
                    verbs::render_status(&status)
                }
            };
            print!("{text}");
            crate::hostphases::flush();
            Ok(EXIT_SUCCESS)
        }
        Verb::Host(args) => {
            let host = verbs::host(&ledger::runs_root());
            {
                let _render = crate::hostphases::phase("render");
                let document = if args.json {
                    let reading = serde_json::to_string(&host.reading).map_err(|e| {
                        Error::Invalid(format!("the host's reading could not be rendered: {e}"))
                    })?;
                    format!("{reading}\n")
                } else {
                    verbs::render_host(&host)
                };
                // A reader that closed the pipe early gets the CLI's error exit, not a panic.
                let mut out = std::io::stdout();
                out.write_all(document.as_bytes())
                    .and_then(|()| out.flush())
                    .map_err(|e| {
                        Error::Invalid(format!("`host` could not write to standard output: {e}"))
                    })?;
            }
            crate::hostphases::flush();
            Ok(EXIT_SUCCESS)
        }
        Verb::Monitor(args) => {
            let run = match (&args.read.run, &args.read.flow) {
                (_, Some(flow)) => {
                    let root = ledger::runs_root();
                    let flow = crate::flow::Flow::open(&root, flow)?;
                    let rendered = crate::flowwatch::monitor(
                        &root,
                        &flow,
                        &flow_filter(args.read.filter.as_deref())?,
                        args.cursor.as_deref(),
                    )?;
                    let mut out = std::io::stdout();
                    // llmlint: ignore[cli_output_contract] `monitor --flow` has no machine form, as `monitor`'s own arm below says: one line-oriented document whose last line is the resume cursor.
                    writeln!(out, "{rendered}")
                        .and_then(|()| out.flush())
                        .map_err(|e| {
                            Error::Invalid(format!(
                                "`monitor` could not write to standard output: {e}"
                            ))
                        })?;
                    return Ok(EXIT_SUCCESS);
                }
                (Some(run), None) => run,
                (None, None) => return Err(named_neither()),
            };
            let paths = resolve(run)?;
            let filter = read_filter(&paths, args.read.filter.as_deref(), args.read.all)?;
            let monitored = verbs::monitor(&paths, &filter, args.cursor.as_deref())?;
            // One write of the whole document, and a failed one refused rather than
            // panicked on: a caller that closed the pipe early is not this run's failure,
            // and it is the end of what this pass can report.
            let mut out = std::io::stdout();
            // llmlint: ignore-block[cli_output_contract] `monitor` has no machine form: its stdout is one line-oriented document, and the resume line's place in it, last and after the trailer, is the contract its consumer reads back. The NDJSON form is `watch`'s, on its own descriptor.
            writeln!(out, "{}", verbs::render_monitor(&monitored))
                .and_then(|()| out.flush())
                .map_err(|e| {
                    Error::Invalid(format!("`monitor` could not write to standard output: {e}"))
                })?;
            // llmlint: ignore-end[cli_output_contract]
            Ok(EXIT_SUCCESS)
        }
        Verb::Watch(args) => {
            // Both refusals are made before anything blocks: a run that is not
            // there, and a profile this run does not have. A watch that waited
            // out its whole timeout to report a mistyped profile name would be
            // worse than the shell loop it replaces. A wake budget the
            // environment names and cannot be read is refused first: it is what
            // `--timeout` defaults to, and a watch cannot say which wait it was
            // given.
            crate::cli::wake_budget_from_environment().map_err(Error::Invalid)?;
            let run = match (&args.read.run, &args.read.flow) {
                (_, Some(flow)) => return watch_flow(flow, &args),
                (Some(run), None) => run,
                (None, None) => return Err(named_neither()),
            };
            let paths = resolve(run)?;
            let filter = read_filter(&paths, args.read.filter.as_deref(), args.read.all)?;
            let request = verbs::WatchRequest {
                filter,
                timeout: args.timeout,
                tick: Duration::from_secs(args.tick_interval),
                cursor: args.cursor.clone(),
                until: args.until.clone(),
            };
            // Opened before the wait, so a log that cannot be written is refused
            // rather than discovered on the first line there is to say.
            let mut log = match &args.log {
                Some(path) => Some((crate::watch::open_log(path)?, path.display().to_string())),
                None => None,
            };
            let outcome = verbs::watch(&paths, &request, &mut |frame| {
                let lines = verbs::render_watch_frame(&frame)?;
                match &mut log {
                    Some((file, called)) => crate::watch::say_to(&lines, file, called),
                    None => crate::watch::say(&lines),
                }
            })?;
            Ok(outcome.exit_code())
        }
        Verb::Unwatched(args) => {
            let session = crate::unwatched::session(&args)?;
            if let Some(flow) = &args.acknowledge_flow {
                let acknowledged = crate::unwatched::acknowledge_flow(
                    &ledger::runs_root(),
                    flow,
                    &session,
                    args.reason.as_deref().unwrap_or_default(),
                )?;
                print!("{}", acknowledged.line());
                return Ok(EXIT_SUCCESS);
            }
            if let Some(run) = &args.acknowledge {
                let acknowledged = verbs::Acknowledgement::record(
                    &ledger::runs_root(),
                    run,
                    &session,
                    args.reason.as_deref().unwrap_or_default(),
                )?;
                print!("{}", acknowledged.line());
                return Ok(EXIT_SUCCESS);
            }
            let budget = verbs::WakeBudget::resolved(args.wake_budget)?;
            let unwatched = verbs::Unwatched::within(&ledger::runs_root(), &session, budget)?;
            // llmlint: ignore-block[cli_output_contract] both streams are written here rather than
            // returned as one rendering, because the split *is* this verb's answer: the reported
            // runs are what a hook acts on and go on standard output, and everything unresolved is
            // named on standard error where it changes no exit status. A verb whose answer is two
            // streams cannot hand one string to a caller that prints it.
            eprint!("{}", unwatched.standard_error().concat());
            print!("{}", verbs::render_unwatched(&unwatched));
            // llmlint: ignore-end[cli_output_contract]
            Ok(unwatched.exit_code())
        }
        // llmlint: ignore-block[cli_output_contract] exit 0 on every ending, `warn` and an
        // unreadable input included, is this verb's contract (entry 85 and the task that
        // specified it): a harness reads a stop hook's non-zero status as the hook failing,
        // so a status would turn the guard's own failure into what refuses or garbles the
        // stop. The failure is reported instead, in the `warn` object on standard output.
        Verb::StopGuard(args) => {
            // `stopguard::asked` says why an input naming no session is silent
            // rather than filled from the environment.
            let Some(asked) = crate::stopguard::asked(&args) else {
                print!("{}", crate::stopguard::Verdict::None.render(args.format));
                return Ok(EXIT_SUCCESS);
            };
            // Read here, as every arm reads its environment. A graph that is not a
            // readable file, or a state root nothing names, is carried in as the
            // reason the decision cannot be made — which blocks, as an unanswered
            // decision does — because this verb exits `0` on every ending.
            let unpublishing = args.unpublished.then(|| {
                let graph = args
                    .unpublished_pr_author_graph
                    .as_deref()
                    .map(verbs::unpublished_pr_author_graph)
                    .transpose()
                    .map_err(|error| error.to_string())?;
                let acknowledgements = match &args.unpublished_acknowledgements {
                    Some(directory) => directory.clone(),
                    None => verbs::default_unpublished_acknowledgements()
                        .map_err(|error| error.to_string())?,
                };
                Ok(crate::stopguard::Unpublishing {
                    acknowledgements,
                    graph,
                })
            });
            let (verdict, unresolved) = crate::stopguard::guard(
                &ledger::runs_root(),
                &asked,
                verbs::WakeBudget::resolved(args.wake_budget).map_err(|error| error.to_string()),
                &args.sources,
                std::time::Duration::from_secs(args.source_timeout),
                unpublishing.as_ref(),
            );
            // Standard error carries what the ordinary `unwatched` writes there for
            // the same question, and nothing else: the verdict is the whole of
            // standard output, because that stream is the decision.
            eprint!("{}", unresolved.concat());
            print!("{}", verdict.render(args.format));
            crate::hostphases::flush();
            Ok(EXIT_SUCCESS)
        }
        // llmlint: ignore-end[cli_output_contract]
        Verb::Unpublished(args) => {
            // The environment is read here and passed in: the manager session the
            // listing defaults to, and the state root the acknowledgements default under.
            let graph = args
                .pr_author_graph
                .as_deref()
                .map(verbs::unpublished_pr_author_graph)
                .transpose()?;
            let acknowledgements = match &args.acknowledgements {
                Some(directory) => directory.clone(),
                None => verbs::default_unpublished_acknowledgements()?,
            };
            let environment = std::env::var(sys::LAUNCHER_SESSION_ENV)
                .ok()
                .filter(|session| !session.trim().is_empty());
            // llmlint: ignore-block[cli_output_contract] the unresolved lines are named on
            // standard error where they change no exit status, as `unwatched`'s are: the
            // listing on standard output is what a caller reads, and the verdict is its status.
            if let Some(branch) = &args.acknowledge {
                let session = args.session.clone().or(environment).unwrap_or_default();
                let acknowledged = verbs::acknowledge_unpublished(
                    &verbs::AcknowledgeRequest {
                        branch: branch.clone(),
                        reason: args.reason.clone().unwrap_or_default(),
                        repo: args.repo.clone(),
                        session,
                        acknowledgements,
                    },
                    graph,
                )?;
                {
                    let _render = crate::hostphases::phase("render");
                    eprint!(
                        "{}",
                        acknowledged
                            .listing
                            .unresolved
                            .iter()
                            .map(|line| format!("unpublished: {line}\n"))
                            .collect::<String>()
                    );
                    print!("{}", verbs::render_unpublished_acknowledged(&acknowledged));
                }
                crate::hostphases::flush();
                return Ok(acknowledged.listing.exit_code());
            }
            if let Some(project) = &args.project {
                let discarded = verbs::discard_unpublished(&verbs::DiscardRequest {
                    project: project.clone(),
                    labels: crate::labels::parse(&args.labels)?,
                    dry_run: args.dry_run,
                    runs_root: ledger::runs_root(),
                    acknowledgements,
                })?;
                eprint!(
                    "{}",
                    discarded
                        .unresolved
                        .iter()
                        .map(|line| format!("unpublished: {line}\n"))
                        .collect::<String>()
                );
                print!("{}", discarded.render());
                crate::hostphases::flush();
                return Ok(discarded.exit_code());
            }
            let (target, acknowledging) = if args.host {
                (verbs::UnpublishedTarget::Host, environment)
            } else if !args.token.is_empty() {
                (
                    verbs::UnpublishedTarget::Tokens {
                        tokens: args.token.clone(),
                    },
                    environment,
                )
            } else {
                let session = args.session.clone().or(environment).unwrap_or_default();
                (
                    verbs::UnpublishedTarget::Session {
                        session: session.clone(),
                    },
                    Some(session),
                )
            };
            let listing = verbs::unpublished(&verbs::UnpublishedRequest {
                target,
                acknowledging,
                acknowledgements,
                disk: args.disk,
                pr_author_graph: graph,
            })?;
            {
                let _render = crate::hostphases::phase("render");
                match args.format {
                    crate::cli::UnpublishedFormat::Json => println!("{}", listing.json()),
                    crate::cli::UnpublishedFormat::Text => {
                        eprint!(
                            "{}",
                            listing
                                .unresolved
                                .iter()
                                .map(|line| format!("unpublished: {line}\n"))
                                .collect::<String>()
                        );
                        print!("{}", verbs::render_unpublished(&listing));
                    }
                }
            }
            crate::hostphases::flush();
            // llmlint: ignore-end[cli_output_contract]
            Ok(listing.exit_code())
        }
        Verb::Ask(args) => {
            // Everything read from the environment is read here, and every
            // refusal is made before anything is raised: the question, the run,
            // the asker and what the question is about are each checked, and a
            // run that is not there or whose launch record cannot be read is
            // refused with nothing on its channel.
            let question = crate::ask::question(&args)?;
            // A run named through `ONEPIPELINE_RUN_ID` wins; with none, the flow
            // this process was started in is asked on, and with neither the
            // run's refusal stands.
            let on = match (crate::ask::named_run(), crate::flow::inherited()) {
                (Some(run), _) => crate::ask::On::Run(resolve(run.as_str())?),
                (None, Some(flow)) => crate::ask::On::Flow(Box::new(crate::flow::Flow::open(
                    &ledger::runs_root(),
                    flow.as_str(),
                )?)),
                (None, None) => return Err(crate::ask::no_run()),
            };
            // A sealed process's question is asked as its dispatch, never as a word
            // its environment was handed, and leaves only as a passed `question`.
            let sealed = crate::sealed::send::ambient();
            // Only a run's ask is screened, so a sealed process asks on nothing else.
            if sealed.is_some() && !matches!(on, crate::ask::On::Run(_)) {
                return Err(Error::Refused(
                    "a sealed process asks only on its own dispatch's run, never on a flow"
                        .to_owned(),
                ));
            }
            let asker = match &sealed {
                Some(_) => crate::sealed::send::asker()?,
                None => crate::ask::asker()?,
            };
            if let (Some(domain), crate::ask::On::Run(paths)) = (&sealed, &on) {
                let content = crate::sealed::QuestionExport {
                    text: question.as_str().to_owned(),
                    about: args.about.clone(),
                };
                if let crate::sealed::send::Screened::Held { item, said } =
                    crate::sealed::send::screen(
                        domain,
                        crate::sealed::export::Kind::Question,
                        &content,
                        paths,
                        &crate::sealed::send::node()?,
                    )?
                {
                    eprintln!("onepipeline: the question is {said}");
                    let answer = crate::human_items::runtime::await_answer(
                        paths,
                        &item,
                        Duration::from_secs(args.timeout.map_or(3600, std::num::NonZeroU64::get)),
                    )?;
                    println!("{answer}");
                    return Ok(EXIT_SUCCESS);
                }
            }
            let about = crate::ask::about(
                &args,
                std::env::var(crate::dispatchenv::NODE_ID_ENV)
                    .ok()
                    .as_deref(),
            )?;
            let raised = crate::ask::Question::raise_on(
                &on,
                crate::ask::Request {
                    message: question,
                    asker,
                    about,
                    timeout: args.timeout,
                },
            )?;
            let window = raised.window();
            // Named before the wait, so a caller ended mid-wait still holds the
            // token a manager answers by.
            if let Some(correlation) = raised.correlation() {
                eprintln!("correlation: {correlation}");
                // And the window it resolved to, so a caller can tell which of
                // the flag, the launch record and the bus's default it waits.
                eprintln!("waiting up to {} seconds for the reply", window.as_secs());
            }
            let asked = raised.answer();
            // A run's answer is a ruling, so it says whose, as every ruling a
            // dispatch reads does; a flow's names no run to decline it on.
            let asked = match &on {
                crate::ask::On::Run(_) => asked.attributed(),
                crate::ask::On::Flow(_) => asked,
            };
            // llmlint: ignore-block[cli_output_contract] the bus's one-line answer is the
            // whole of standard output, by contract, and the advice beside it goes on standard
            // error where it changes nothing an asker parses.
            println!("{}", asked.render());
            if let Some(advice) = asked.advice(&on.reply_to(), window) {
                eprintln!("onepipeline: {advice}");
            }
            // llmlint: ignore-end[cli_output_contract]
            Ok(asked.exit_code())
        }
        Verb::Flow(crate::cli::FlowCommand::Run(args)) => {
            crate::flow::run(&ledger::runs_root(), &args)
        }
        Verb::PublishBranch(args) => crate::land::land(crate::land::Verb::PublishBranch, args.args),
        Verb::RepoRecover(args) => crate::land::land(crate::land::Verb::Recover, args.args),
        Verb::Integrate(args) => crate::land::land(crate::land::Verb::Integrate, args.args),
        Verb::Results(args) => results_verb(&args),
        Verb::Supersessions(args) => {
            // The binary's alone until the contract names it: see
            // `docs/contract-divergences.md` entry 92.
            let mode = if args.record {
                crate::supersession::Mode::Record
            } else {
                crate::supersession::Mode::Answer
            };
            let answered = crate::supersession::supersessions(&resolve(&args.run)?, mode)?;
            if args.json {
                println!("{}", crate::supersession::render_json(&answered));
            } else {
                print!("{}", crate::supersession::render(&answered));
            }
            eprint!("{}", crate::supersession::render_refusals(&answered));
            Ok(answered.exit_code())
        }
        // Every run's goal is on its bounded documents, so the listing folds nothing; one
        // named run is the detail read it has always been.
        Verb::Goals(args) if args.run.is_none() => {
            print!("{}", views::goals_listed(&ledger::runs_root()));
            Ok(EXIT_SUCCESS)
        }
        Verb::Goals(args) => {
            print!(
                "{}",
                verbs::render_goals(&verbs::goals(&ledger::runs_root(), args.run.as_deref())?)
            );
            Ok(EXIT_SUCCESS)
        }
        Verb::Transcript(args) if args.launching_session => {
            print!("{}", views::launching_session(&resolve(&args.run)?)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Transcript(args) => {
            let transcript = verbs::transcript(&resolve(&args.run)?, args.node.as_deref())?;
            print!("{}", verbs::render_transcript(&transcript));
            Ok(EXIT_SUCCESS)
        }
        Verb::Agents(args) => {
            let agents = match (&args.run, &args.project) {
                (Some(run), _) => verbs::agents(
                    &resolve(run)?,
                    match args.node.as_deref() {
                        Some(node) => verbs::AgentScope::Node(node),
                        None => verbs::AgentScope::Run,
                    },
                )?,
                (None, Some(project)) => verbs::project_agents(&ledger::runs_root(), project)?,
                // The parser requires one of the two, so this is a `Cli` a
                // consumer built by hand rather than parsed.
                (None, None) => {
                    return Err(Error::Invalid(
                        "`agents` takes a run id or `--project PROJECT`".into(),
                    ))
                }
            };
            print!("{}", verbs::render_agents(&agents));
            Ok(EXIT_SUCCESS)
        }
        Verb::Telemetry(TelemetryArgs {
            run: Some(run),
            changes: true,
            json,
            ..
        }) => {
            let changes = verbs::change_telemetry(&ledger::runs_root(), &run)?;
            print!("{}", verbs::render_change_telemetry(&changes, json)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Telemetry(args) => {
            let measured = verbs::telemetry(&ledger::runs_root(), args.run.as_deref())?;
            print!("{}", verbs::render_telemetry(&measured, args.breakdown)?);
            Ok(EXIT_SUCCESS)
        }
        Verb::Drive(args) => agentgraph::drive(&args),
    }
    // llmlint: ignore-end[no_panics_on_recoverable_errors]
}

/// `results`: one run's outcomes, as text or as the versioned document.
// llmlint: ignore-block[no_panics_on_recoverable_errors] written the way every arm of
// `dispatch_verb` writes its answer, for the reason the block over that match gives.
fn results_verb(args: &crate::cli::ResultsArgs) -> Result<i32> {
    let paths = resolve(&args.run)?;
    if args.json {
        // The document is rendered from the run's state alone.
        let results = {
            let _read = crate::hostphases::phase("read");
            crate::verbs::Results {
                view: RunView::open_current(&paths)?,
            }
        };
        let _render = crate::hostphases::phase("render");
        println!("{}", crate::verbs::render_results_json(&results)?);
    } else {
        let (view, own_records) = {
            let _read = crate::hostphases::phase("read");
            views::results_read(&paths)?
        };
        let _render = crate::hostphases::phase("render");
        print!("{}", views::results_over(&view, &own_records));
    }
    crate::hostphases::flush();
    Ok(EXIT_SUCCESS)
}
// llmlint: ignore-end[no_panics_on_recoverable_errors]

/// `drive-run`: drive the named run on this process, or adopt it.
fn drive_run_verb(args: &crate::cli::DriveRunArgs) -> Result<i32> {
    crate::verbs::drive_run(
        &resolve(&args.run)?,
        if args.adopt {
            Retained::Adopting
        } else {
            Retained::Driving
        },
    )
}

/// `adopt`: take a run over, attached or by a detached driver.
// llmlint: ignore-block[no_panics_on_recoverable_errors] written the way every arm of
// `dispatch` writes, for the reason stated there: the exit codes are spent, and a closed
// pipe as an outcome of its own is the contract owner's decision.
fn adopt(args: &crate::cli::AdoptArgs) -> Result<i32> {
    use crate::verbs;
    let paths = resolve(&args.run)?;
    let how = if args.detach {
        // Before the driver exists, and only on this path: a detaching
        // launcher is about to exit, and the driver it is about to
        // start must not hold this process's streams open behind it.
        // See [`sys::disown_standard_handles`] for what inherits what.
        sys::disown_standard_handles();
        verbs::Adopt::Detached(retain_this_executable(&paths, Retained::Adopting)?)
    } else {
        verbs::Adopt::Attached
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] an attached adoption now says
    // its settlement once the call returns, which is after the run-end hook rather
    // than before it; the line and the code are unchanged, and `tests/parity.rs`
    // holds them to the SDK's. That the line is printed and the hook fired on one
    // attached adoption is driven end to end by `run_end_hooks::*` — every journey
    // there that runs `adopt` attached asserts `"settlement":"complete"` on stdout
    // beside the hook's own record — and the order of the two is not a fact stdout
    // carries. Entry 81 of `docs/contract-divergences.md` records the change.
    let adopted = verbs::adopt_with_writeback_item_budget(&paths, how, args.writeback_item_budget)?;
    println!("{}", verbs::render_adopted(&adopted));
    Ok(adopted.exit_code())
    // llmlint: ignore-end[changed_behavior_has_e2e]
}
// llmlint: ignore-end[no_panics_on_recoverable_errors]

/// Print a receipt and what rides beside it, and answer the status it carries.
///
/// The receipt on standard output, as entry 64 states it; the advice — what a
/// queued envelope is waiting for, and a landing settled with no release stated
/// for it — beside it on standard error, where it changes nothing a script parses.
// llmlint: ignore-block[no_panics_on_recoverable_errors] written the way every arm of
// `dispatch` writes, for the reason stated there: the exit codes are spent, and a closed
// pipe as an outcome of its own is the contract owner's decision.
fn said(receipt: &crate::verbs::Receipt) -> Result<i32> {
    println!("{}", crate::verbs::render_receipt(receipt)?);
    for advice in &receipt.advice {
        eprintln!("{advice}");
    }
    Ok(receipt.exit_code())
}
// llmlint: ignore-end[no_panics_on_recoverable_errors]

/// What a verb that takes a run or `--flow` was pointed at.
enum Target {
    /// A run under the runs root.
    Run(RunPaths),
    /// A flow under the runs root, boxed for [`crate::ask::On::Flow`]'s reason.
    Flow(Box<crate::flow::Flow>),
}

/// The run or flow a `reply` or a `surface` names, and the file it reads.
///
/// `--flow` takes the place of the run, so with it the one positional the
/// parser read as the run is the file.
fn target_and_file(
    run: Option<&String>,
    file: Option<&PathBuf>,
    flow: Option<&str>,
) -> Result<(Target, Option<PathBuf>)> {
    match flow {
        None => {
            let run = run.ok_or_else(named_neither)?;
            Ok((Target::Run(resolve(run)?), file.cloned()))
        }
        Some(id) => {
            if run.is_some() && file.is_some() {
                return Err(Error::Invalid(
                    "`--flow` takes the place of the run, so the one positional it takes is the \
                     file; two were given"
                        .to_owned(),
                ));
            }
            let file = file.cloned().or_else(|| run.map(PathBuf::from));
            Ok((
                Target::Flow(Box::new(crate::flow::Flow::open(&ledger::runs_root(), id)?)),
                file,
            ))
        }
    }
}

/// The refusal for a command naming neither a run nor `--flow`, which the
/// parser's required group already makes.
fn named_neither() -> Error {
    Error::Invalid("name a run, or a flow with `--flow <ID>`".to_owned())
}

/// `watch --flow`: the flow, the wait and the log resolved exactly as a run's
/// watch resolves its own, and the status the flow watch answers.
fn watch_flow(flow: &str, args: &crate::cli::WatchArgs) -> Result<i32> {
    let root = ledger::runs_root();
    let flow = crate::flow::Flow::open(&root, flow)?;
    let request = crate::flowwatch::Request {
        timeout: args.timeout,
        tick: Duration::from_secs(args.tick_interval),
        cursor: args.cursor.clone(),
        until: args.until.clone(),
        filter: flow_filter(args.read.filter.as_deref())?,
    };
    let mut log = match &args.log {
        Some(path) => Some((crate::watch::open_log(path)?, path.display().to_string())),
        None => None,
    };
    crate::flowwatch::watch(&root, &flow, &request, &mut |lines| match &mut log {
        Some((file, called)) => crate::watch::say_to(lines, file, called),
        None => crate::watch::say(lines),
    })
}

/// The envelope's text: the named file, or stdin.
fn reply_text(file: Option<&PathBuf>) -> Result<String> {
    match file {
        Some(path) => std::fs::read_to_string(path).map_err(|e| Error::Ledger {
            path: path.clone(),
            source: e,
        }),
        None => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string_compat(&mut buffer)
                .map_err(|e| Error::Refused(format!("cannot read the reply from stdin: {e}")))?;
            Ok(buffer)
        }
    }
}

/// The paths for a run that exists under the runs root this process reads, or
/// a refusal naming the root searched.
fn resolve(run: &str) -> Result<RunPaths> {
    let paths = crate::verbs::resolved(&ledger::runs_root(), run)?;
    crate::usage::acting_for_run(&paths.run);
    Ok(paths)
}

fn launch_dir() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Invalid(format!("cannot read the launch directory: {error}")))
}

/// The directory a launch replays, or this process's own when the record
/// predates the field.
///
/// A record written before `dir` existed carries none, and the reading a
/// driver gave such a run was its own working directory — so that is what it
/// keeps getting, rather than a directory this build invented for it.
///
/// A recorded one is **external input**: the launch record is a file on disk
/// that this process re-reads, and this field is the directory every member of
/// the run works in. Both refusals below are the invariant the field is
/// documented to hold, checked where it is read rather than assumed: a relative
/// value would resolve against whichever process spawns the graph — the exact
/// ambiguity the field exists to remove — and one that is not a directory fails
/// each member separately, deep inside the sibling, with nothing naming the
/// record it came from.
fn recorded_dir(record: &LaunchRecord) -> Result<PathBuf> {
    if record.dir.as_os_str().is_empty() {
        return launch_dir();
    }
    if !record.dir.is_absolute() {
        return Err(Error::Invalid(format!(
            "run '{}' records the relative working directory '{}'; a run's directory has to be \
             absolute, because the process that resolves it is not the one that launched it",
            record.run_id,
            record.dir.display()
        )));
    }
    if !record.dir.is_dir() {
        return Err(Error::Invalid(format!(
            "run '{}' records the working directory '{}', which is not a directory on {}",
            record.run_id,
            record.dir.display(),
            sys::hostname()
        )));
    }
    Ok(record.dir.clone())
}

/// Resolve a relative filesystem graph reference at the launch boundary,
/// before any session worktree exists. URLs and absolute paths retain their
/// established oneagentgraph validation semantics and exact spelling.
// llmlint: ignore-block[invalid_states_unrepresentable] the resolved graph stays a
// string from this source through LaunchRecord because that durable internal schema and
// oneagentgraph's transparent ConfigRef are already string-valued. A second newtype would
// duplicate the sibling type without adding an invariant: relative references are made
// absolute here, and the nonempty launch-record invariant is checked before every run.
pub(crate) fn resolve_graph(reference: &str, base: &Path) -> Result<String> {
    // Refused before anything is joined or opened, because a blank reference
    // resolves to `base` itself — the launch directory — and what happens next
    // is whatever the host's file API answers for opening a directory, which is
    // read on Linux and refused on Windows. A launch that starts on one platform
    // and not another is not a launch anybody wrote. What names no graph at all
    // is the `None` its caller holds; a reference that is *there* and holds
    // nothing names one that cannot be found, and says so the same way
    // everywhere.
    if reference.trim().is_empty() {
        return Err(Error::Invalid(
            "graph reference is blank: name a path, an `https://` URL, or no graph at all"
                .to_string(),
        ));
    }
    // llmlint: ignore-block[boundary_inputs_validated] absolute paths and URLs are
    // oneagentgraph's existing input boundary: it reads/fetches them and returns its own
    // config refusal. This boundary resolves only relative paths because onepipeline is
    // the sole owner of their launch-directory base; validating absolute references here
    // would change the documented and e2e-guarded sibling-error contract.
    if reference.starts_with("https://") || Path::new(reference).is_absolute() {
        return Ok(reference.to_string());
    }
    // llmlint: ignore-end[boundary_inputs_validated]
    let resolved = base.join(reference);
    std::fs::File::open(&resolved).map_err(|error| {
        Error::Invalid(format!(
            "cannot read graph '{}' resolved against launch directory '{}': {error}",
            reference,
            base.display()
        ))
    })?;
    Ok(resolved.to_string_lossy().into_owned())
}
// llmlint: ignore-end[invalid_states_unrepresentable]

pub(crate) fn resolve_plan_graphs(plan: &mut Plan, base: &Path) -> Result<()> {
    for node in &mut plan.tasks {
        resolve_node_graphs(node, base)?;
    }
    Ok(())
}

pub(crate) fn resolve_node_graphs(node: &mut Node, base: &Path) -> Result<()> {
    if let Some(reference) = &mut node.agent_graph {
        reference.0 = resolve_graph(&reference.0, base)?;
    }
    if let Some(steps) = &mut node.steps {
        for step in steps {
            if let Some(reference) = &mut step.agent_graph {
                reference.0 = resolve_graph(&reference.0, base)?;
            }
        }
    }
    Ok(())
}

/// Every string value of the plan's nodes that the launch's resolution rewrote — a relative
/// graph reference made absolute against the launch directory — by node id and the JSON pointer
/// into the node's plan form, with the spelling the plan authored.
///
/// Read off the difference between the plan before [`resolve_plan_graphs`] and after it, rather
/// than off a list of the keys it resolves, so a key the resolution comes to rewrite is kept as
/// authored with nothing more said here. The write-back puts each authored spelling back on the
/// task wherever the run still holds the resolved one, so a launch leaves a task's content
/// digest as the plan wrote it.
pub(crate) fn authored_values(authored: &Plan, resolved: &Plan) -> Result<ledger::Authored> {
    fn walk(
        at: &str,
        authored: &serde_json::Value,
        resolved: &serde_json::Value,
        found: &mut std::collections::BTreeMap<String, ledger::AuthoredValue>,
    ) {
        use serde_json::Value;
        match (authored, resolved) {
            (Value::String(authored), Value::String(resolved)) if authored != resolved => {
                found.insert(
                    at.to_owned(),
                    ledger::AuthoredValue {
                        authored: authored.clone(),
                        resolved: resolved.clone(),
                    },
                );
            }
            (Value::Object(authored), Value::Object(resolved)) => {
                for (key, value) in authored {
                    if let Some(now) = resolved.get(key) {
                        let key = key.replace('~', "~0").replace('/', "~1");
                        walk(&format!("{at}/{key}"), value, now, found);
                    }
                }
            }
            (Value::Array(authored), Value::Array(resolved)) => {
                for (index, (value, now)) in authored.iter().zip(resolved).enumerate() {
                    walk(&format!("{at}/{index}"), value, now, found);
                }
            }
            _ => {}
        }
    }
    let mut all = ledger::Authored::new();
    for node in &resolved.tasks {
        let Some(before) = authored.tasks.iter().find(|before| before.id == node.id) else {
            continue;
        };
        let as_json = |node: &Node| {
            serde_json::to_value(node)
                .map_err(|why| Error::Invalid(format!("node '{}': {why}", node.id)))
        };
        let mut found = std::collections::BTreeMap::new();
        walk("", &as_json(before)?, &as_json(node)?, &mut found);
        if !found.is_empty() {
            all.insert(node.id.clone(), found);
        }
    }
    Ok(all)
}

/// What a launch found where a project's claim goes.
enum Found {
    /// No claim: nobody drives the project.
    Nothing,
    /// A claim, naming the run that drives it — or, released, the run that last did.
    Claim(crate::payload::DriverClaim),
}

impl Found {
    /// The claim found, where one was.
    fn claim(&self) -> Option<crate::payload::DriverClaim> {
        match self {
            Self::Claim(claim) => Some(claim.clone()),
            Self::Nothing => None,
        }
    }

    /// Whether a driver may still stand behind what was found: a claim that is not one may
    /// be standing over a driver too, and a takeover waits on it as on any other.
    fn may_stand_over_a_driver(&self) -> bool {
        match self {
            Self::Nothing => false,
            // A released record's driver has let the project go: nothing stands behind it.
            Self::Claim(claim) => !claim.is_released(),
        }
    }
}

/// Whether the driver `claim` names provably can no longer act, by this host's own records:
/// a run of this host, under this runs root, that nothing drives — its ownership lock taken
/// and let go again here. Anything else is a driver only its acknowledgement, or the
/// takeover's wait passing with no publication of its under way, can say has let go.
fn gone_from_this_host(root: &Path, claim: Option<&crate::payload::DriverClaim>) -> Result<bool> {
    let Some(claim) =
        claim.filter(|claim| claim.host == sys::hostname() && ledger::is_valid_run_id(&claim.run))
    else {
        return Ok(false);
    };
    // A store not declared private names the run by its public id.
    let Some(run) = crate::publicid::run_named(root, &claim.run) else {
        return Ok(false);
    };
    let paths = RunPaths::under(root, &run);
    Ok(match engine::take_if_undriven(&paths)? {
        Some(lock) => {
            lock.release();
            true
        }
        None => false,
    })
}

/// Mint a run id from the plan's name or the project's, made unique.
///
/// The plan's own name first, which a project states as `onepipeline.name` or
/// leaves to its own title; the native half of the qualified id otherwise, which
/// is what a person launching it typed. A candidate already under `root`, or one
/// `taken` refuses, is skipped for the next.
fn mint_run_id(
    plan: &Plan,
    native: &str,
    root: &Path,
    mut taken: impl FnMut(&str) -> bool,
) -> String {
    let base = plan
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| native.to_string());
    let base: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    // The host's human-item store sits beside the runs, so no run takes its name.
    let reserved = |id: &str| Some(id) == crate::human_items::JOURNAL_PATH.split('/').next();
    let mut free = |id: &str| !root.join(id).exists() && !taken(id);
    if !reserved(&base) && free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|candidate| free(candidate))
        .unwrap_or(base)
}

/// Mint this launch's run id and decide its public id by `decide`, where `displaced` is what
/// the claim of a driver on this host that the launch takes over names it by.
///
/// That driver may be under another runs root, which the run id's uniqueness cannot see, and
/// it tells a takeover from its own claim by run and host alone — so a candidate that it, or
/// the public id decided for it, would repeat is skipped as an existing run is: the claim
/// this launch writes then names a run other than the one it displaces, which that driver
/// acknowledges rather than reading as its own. With no such claim, both are as they were.
fn mint_over(
    plan: &Plan,
    native: &str,
    root: &Path,
    displaced: Option<&str>,
    mut decide: impl FnMut(&str) -> crate::publicid::Decided,
) -> (String, crate::publicid::Decided) {
    let mut decided = None;
    let run = mint_run_id(plan, native, root, |candidate| {
        let Some(displaced) = displaced else {
            return false;
        };
        let public = decide(candidate);
        let repeats = candidate == displaced || public.id.as_str() == displaced;
        decided = Some((candidate.to_owned(), public));
        repeats
    });
    // llmlint: ignore-block[changed_behavior_has_e2e] the public id kept is the one the skip
    // was decided over, never asked afresh, so a check answering differently the second time
    // cannot bring the two names back together. No journey through the binary can make the
    // linked check change its answer between two calls inside one launch;
    // `driver::tests::a_takeovers_public_id_is_the_one_its_run_was_minted_over` drives this
    // with a check that does, and both `a_same_host_takeover_from_a_second_runs_root_*`
    // journeys in `tests/e2e/continuation.rs` drive the minting it keeps.
    let public = match decided {
        Some((candidate, public)) if candidate == run => public,
        // Its public id, decided where the id is minted and before anything records the
        // run: a check that cannot answer gives the hashed form, which names nothing.
        _ => decide(&run),
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    (run, public)
}

/// The `filters:` block one launch declared, read and checked at its boundary.
///
/// The launch config is the base and each flag overrides the part of it that it
/// names — the two source filters wholesale, and a profile by name, so a
/// config holding a team's five profiles beside a plan can have one of them
/// replaced for one launch without restating the other four. A launch naming no
/// config is the same code path with an empty base, which is what makes the two
/// surfaces the same block rather than two blocks that have to agree.
///
/// Every spec is read where the operator wrote it and refused there, with the
/// offending matcher named — the two source filters because a launch cannot
/// honour a spec its sources will not take, and the profiles because a profile
/// only refused at read time would be refused to a planner who did not write it,
/// long after the launch that did.
fn declared_filters(
    config: crate::filter::Filters,
    args: &StartArgs,
) -> Result<crate::filter::Filters> {
    let mut filters = config;
    for declaration in &args.filter_profiles {
        let (name, spec) = declaration.split_once('=').ok_or_else(|| {
            Error::Invalid(format!(
                "--filter-profile takes NAME=SPEC; '{declaration}' names no profile"
            ))
        })?;
        if name.trim().is_empty() {
            return Err(Error::Invalid(format!(
                "--filter-profile takes NAME=SPEC; '{declaration}' has an empty name"
            )));
        }
        filters
            .profiles
            .insert(name.to_string(), EventFilter::read(spec)?);
    }
    if let Some(spec) = args.filter_agentgraph.as_deref() {
        filters.agentgraph = Some(EventFilter::read(spec)?);
    }
    if let Some(spec) = args.filter_vcs.as_deref() {
        filters.vcs = Some(EventFilter::read(spec)?);
    }
    Ok(filters)
}

/// The filter a read verb shapes its event view with.
///
/// `--all` is no filter at all, `--filter` is a profile this run has or a spec
/// spelled inline, and naming neither is the shipped default profile — which is
/// what makes `next` and `monitor` the planner's view unless a reader says
/// otherwise.
///
/// A name is tried as a profile *first*: a profile name and a filter spec cannot
/// be confused for one another — a spec is a mapping and starts with `{`, and a
/// profile name is a bare word — so the only ambiguity would be a file on disk
/// named `planner`, and a run's own vocabulary is what a reader of that run
/// means.
///
/// Off the run's **launch record** alone — the profiles a run has are declared
/// there — so resolving a reader's flags costs one small file and never the fold
/// the verb it is parsed for is about to make.
fn read_filter(paths: &RunPaths, named: Option<&str>, all: bool) -> Result<EventFilter> {
    if all {
        return Ok(EventFilter::default());
    }
    let named = named.unwrap_or(filter::DEFAULT_PROFILE);
    if named.trim_start().starts_with('{') {
        return Ok(EventFilter::read(named)?);
    }
    let launch: LaunchRecord = ledger::read_json(&paths.launch())?;
    match launch.filters.profile(named) {
        Ok(filter) => Ok(filter),
        // A spec named as a path is still a spec: the profile lookup is what
        // failed, and this is the second reading rather than a fallback that
        // hides it — a name that is neither a profile nor a readable file is
        // answered with the profile refusal, which names the ones this run has.
        Err(unknown) => match Path::new(named).is_file() {
            true => Ok(EventFilter::read(named)?),
            false => Err(unknown),
        },
    }
}

/// The profile a flow's landing events are read through: a flow is launched
/// with no launch configuration, so a name is one of the shipped profiles —
/// `planner` where none is named — and anything else a spec, inline or a file.
fn flow_filter(named: Option<&str>) -> Result<EventFilter> {
    let named = named.unwrap_or(filter::DEFAULT_PROFILE);
    if named.trim_start().starts_with('{') {
        return Ok(EventFilter::read(named)?);
    }
    match filter::Filters::default().profile(named) {
        Ok(filter) => Ok(filter),
        Err(unknown) => match Path::new(named).is_file() {
            true => Ok(EventFilter::read(named)?),
            false => Err(unknown),
        },
    }
}

/// One override list's whole value, from the first rung that names one: any
/// flag, then the JSON-array environment variable, then the launch config. Rungs
/// never merge, so an empty environment array clears what the config named.
fn resolved_sets(flags: &[String], variable: &str, configured: &[String]) -> Result<Vec<String>> {
    if !flags.is_empty() {
        return Ok(flags.to_vec());
    }
    match std::env::var(variable) {
        Ok(value) => serde_json::from_str::<Vec<String>>(&value).map_err(|why| {
            Error::Invalid(format!("{variable} must be a JSON array of strings: {why}"))
        }),
        Err(std::env::VarError::NotPresent) => Ok(configured.to_vec()),
        Err(why) => Err(Error::Invalid(format!("{variable}: {why}"))),
    }
}

/// `onepipeline template`: argument parsing over the `template` verbs.
///
/// What the binary reads from its environment — the working directory, the host root's
/// variable, a rendering on standard input — is read here and passed in, and what it
/// answers is the rendering `dispatch` prints; a refusal is the error.
fn template(command: crate::cli::TemplateCommand) -> Result<String> {
    use crate::cli::TemplateCommand;
    use crate::verbs;
    let working_dir = launch_dir()?;
    let options = |search: crate::cli::TemplateSearchArgs,
                   template: Option<PathBuf>|
     -> Result<crate::templates::TemplateOptions> {
        Ok(crate::templates::TemplateOptions {
            template_root: crate::templates::resolve_root(
                search.template_root.as_deref(),
                None,
                &working_dir,
                &working_dir,
            )?,
            repo: search.repo,
            repositories: search.repositories,
            template,
            working_dir: working_dir.clone(),
        })
    };
    match command {
        TemplateCommand::List(args) => {
            let listed = verbs::template_list(&options(args.search, None)?)?;
            verbs::render_template_list(&listed, args.json)
        }
        TemplateCommand::Resolve(args) => {
            let resolved =
                verbs::template_resolve(&args.name, &options(args.search, args.template)?)?;
            verbs::render_template_resolved(&resolved, args.json)
        }
        TemplateCommand::Check(args) => {
            let check = match (args.rendering, args.item) {
                (Some(rendering), _) => {
                    crate::templates::TemplateCheck::Rendering(read_rendering(&rendering)?)
                }
                (None, Some(item)) => crate::templates::TemplateCheck::Item(item),
                (None, None) => crate::templates::TemplateCheck::Template,
            };
            let checked =
                verbs::template_check(&args.name, &options(args.search, args.template)?, &check)?;
            Ok(verbs::render_template_checked(&checked))
        }
    }
}

/// `plan outputs`: the listing, as one JSON object or a line per output.
fn plan_outputs(args: &crate::cli::PlanOutputsArgs) -> Result<String> {
    let working_dir = launch_dir()?;
    let options = crate::templates::TemplateOptions {
        template_root: crate::templates::resolve_root(
            args.template_root.as_deref(),
            None,
            &working_dir,
            &working_dir,
        )?,
        working_dir,
        ..crate::templates::TemplateOptions::default()
    };
    let listed = match &args.bar {
        Some(bar) => {
            let kinds: Vec<&str> = args.kind.iter().map(String::as_str).collect();
            crate::verbs::plan_outputs_under(&args.project, &options, &kinds, bar)?
        }
        None => crate::verbs::plan_outputs(&args.project, &options)?,
    };
    if args.json {
        return serde_json::to_string(&listed)
            .map_err(|error| Error::Invalid(format!("the listing does not serialise: {error}")));
    }
    Ok(crate::planoutputs::render(&listed))
}

/// A rendering `template check --rendering` names: a file, or standard input for `-`.
fn read_rendering(named: &str) -> Result<String> {
    if named == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map_err(|error| {
            Error::Invalid(format!(
                "--rendering -: standard input cannot be read: {error}"
            ))
        })?;
        return Ok(text);
    }
    std::fs::read_to_string(named)
        .map_err(|error| Error::Invalid(format!("--rendering {named} cannot be read: {error}")))
}

/// What `plan writeback-keys` prints: one JSON object and a newline, or one `<scope> <key>`
/// line per key, `task` first.
fn render_writeback_keys(keys: &crate::writeback::WritebackKeys, json: bool) -> Result<String> {
    if json {
        let document = serde_json::to_string(keys)
            .map_err(|error| Error::Invalid(format!("the write-back's keys: {error}")))?;
        return Ok(format!("{document}\n"));
    }
    Ok(keys
        .task
        .iter()
        .map(|key| ("task", key))
        .chain(keys.project.iter().map(|key| ("project", key)))
        .map(|(scope, key)| format!("{scope} {key}\n"))
        .collect())
}

/// `onepipeline start`.
fn start(args: &StartArgs) -> Result<i32> {
    let labels = crate::labels::parse(&args.labels)?;
    let group = crate::labels::group(args.group.as_deref())?;
    // The store first: a plan that cannot be read is a launch that never starts,
    // and a store this build cannot read a project out of is named here rather
    // than by a node that fails on its first dispatch. Nothing is dispatched and
    // no run root is created before this.
    let store = crate::taskgraph::Store::discovered()?;
    // Parsed once, here: a bare id names nothing a store can answer for, and
    // this is where a person typed it.
    let project: crate::taskgraph::QualifiedId = args.project.parse()?;
    // Read whole, keeping each task as the store answered it beside the plan: the rendered-only
    // check below reads each task's own record, and the write-back's landed baseline is seeded
    // from this one read, so its first projection reads nothing the launch has just read.
    let mut read = store.read_plan(&project).map_err(Error::from)?;
    crate::continuation::publishing_of(project.as_str(), &read.project_metadata)?;
    let mut project_origin = store.origin_of(&project, &read.project_metadata)?;
    // The plan's own rules are held below, beside every other defect the preflight finds,
    // so a launch is refused once with all of them rather than with the first.
    // Who drives the project, off that same read: a read that failed has already refused
    // the launch above, so a claim is never defaulted to none.
    // A claim that is not one refuses the launch, unless the launch takes the project over:
    // otherwise a project whose claim a stranger mangled could never be launched again.
    let found = match crate::continuation::claim_of(project.as_str(), &read.project_metadata)? {
        Some(claim) => Found::Claim(claim),
        None => Found::Nothing,
    };
    let claim = found.claim();
    // The nodes this launch dispatches again although they settled `done`, held before
    // anything is minted to being nodes it can redo on the branches they settled on.
    let redo: std::collections::BTreeSet<String> = args.redo.iter().cloned().collect();
    crate::continuation::refuse_redo_beside_fresh(&redo, args.fresh)?;
    let launch_dir = launch_dir()?;
    // The launch config is read once, here, and both halves of what it declares
    // are taken off that one strict reading: a second, later read would be a
    // second chance for a document this build refuses to reach a run.
    let declared = match &args.launch_config {
        Some(path) => crate::filter::LaunchConfig::load(path)?,
        None => crate::filter::LaunchConfig::default(),
    };
    // Whether a `done` node whose task changed is continued: the flag, or the config's key.
    let keep_changed = args.keep_changed || declared.keep_changed == Some(true);
    if keep_changed && args.fresh {
        return Err(Error::Refused(
            "--keep-changed refused: --fresh already dispatches every node again on a branch \
             of its own, so there is no settled work for it to keep; launch without --fresh to \
             continue changed nodes"
                .to_owned(),
        ));
    }
    let redoing = crate::continuation::Redoing {
        keep_changed,
        held: &crate::continuation::branch_held,
        earlier: &crate::continuation::earlier_of,
    };
    // What the project's last driver left on it, which a launch continues rather than runs
    // again — unless it is told `--fresh`.
    let mut continuation = if args.fresh {
        crate::continuation::Continuation::default()
    } else {
        crate::continuation::continuation_of(
            project.as_str(),
            &read,
            claim.as_ref(),
            &redo,
            &redoing,
        )?
    };
    let node_sets = resolved_sets(
        &args.node_sets,
        "ONEPIPELINE_NODE_SETS",
        &declared.node_sets,
    )?;
    let dag_sets = resolved_sets(&args.dag_sets, "ONEPIPELINE_DAG_SETS", &declared.dag_sets)?;
    for entry in node_sets.iter().chain(&dag_sets) {
        oneagentgraph::run::parse_set(entry)
            .map_err(|why| Error::Invalid(format!("invalid graph override {entry:?}: {why}")))?;
    }
    // Resolved only when one was named: `off` is the shipped default, and a
    // launch that names no observer resolves nothing and launches nothing.
    let graph_ref: Option<String> = match args.dag_graph.as_str() {
        DAG_GRAPH_OFF => None,
        reference => Some(resolve_graph(reference, &launch_dir)?),
    };
    // Only a launch that overrides the graph is checked here: an unusable graph
    // with no override is the observer's to report when it supervises, and the
    // run it watches goes on.
    if let Some(graph) = graph_ref.as_deref().filter(|_| !dag_sets.is_empty()) {
        graph::validate_graph_sets(graph, &dag_sets, "dag-scope")?;
    }
    // The same, for the graph a change request's body is drafted by: naming none
    // is the shipped default, and the flag overrides the config that names one.
    // Resolved against the launch directory like every other reference, so the
    // record carries what a driver started from anywhere else replays.
    //
    // A rung that is *there* and blank names no graph, exactly as the node
    // validator's three rungs below read a blank one: the flag still overrides
    // the config it names, and what it overrides it to is "this launch drafts
    // nothing" rather than the config underneath. `LaunchConfig::load` keeps a
    // blank `pr_author_graph` rather than refusing it — the key has shipped
    // since schema 2 and a document already on disk may carry one — so the
    // blank arrives here, and here is where it means the same thing as the
    // document that omits the key: nothing to resolve, and nothing read off a
    // disk to decide it, because what a filesystem answers for an empty path is
    // a property of the platform rather than of the launch.
    // llmlint: ignore-block[invalid_states_unrepresentable] a resolved reference stays the
    // `String` `resolve_graph` answers with, from here into `LaunchRecord` and back out of
    // it, for the reason that function's own suppression gives: the durable record and
    // oneagentgraph's transparent `ConfigRef` are both string-valued, and a newtype here
    // would duplicate the sibling's type without adding an invariant. It sits beside
    // `graph_ref` above and is carried exactly as that one is.
    let pr_author_graph_ref: Option<String> = match args
        .pr_author_graph
        .as_deref()
        .or(declared.pr_author_graph.as_deref())
        .filter(|reference| !reference.trim().is_empty())
    {
        Some(reference) => Some(resolve_graph(reference, &launch_dir)?),
        None => None,
    }; // llmlint: ignore-end[invalid_states_unrepresentable]
       // The reply drafter's graph, read on exactly the drafting graph's terms: the flag over
       // the config, a blank rung naming none, and the reference resolved against the launch
       // directory so a driver started anywhere else replays what this launch named.
       // llmlint: ignore-block[invalid_states_unrepresentable] the `String` `LaunchRecord`'s schema declares, for the reason `pr_author_graph_ref` above gives.
    let review_reply_graph_ref: Option<String> = match args
        .review_reply_graph
        .as_deref()
        .or(declared.review_reply_graph.as_deref())
        .filter(|reference| !reference.trim().is_empty())
    {
        Some(reference) => Some(resolve_graph(reference, &launch_dir)?),
        None => None,
    }; // llmlint: ignore-end[invalid_states_unrepresentable]

    // llmlint: ignore-block[invalid_states_unrepresentable] the resolved command stays the
    // `String` `LaunchRecord`'s schema declares, exactly as `pr_author_graph_ref` above
    // does. The one invariant a newtype could carry — non-blank — is the `filter` below;
    // that the command *runs* is establishable only by running it, which
    // `edits::offer_to_validator` does, failing closed.
    //
    // The **presence** of a rung decides which one answers, so a flag or a variable that
    // is there and blank means this launch names none rather than falling through to the
    // rung under it. A blank config key never reaches here: `LaunchConfig::load` refuses
    // one by name. Not resolved against the launch directory — a command the host names
    // may as legitimately be a name on `PATH` as a path.
    let named = match args.node_validator.clone() {
        // The flag wins outright, so a variable this build cannot read is never
        // consulted by a launch that was not going to use it.
        flag @ Some(_) => flag,
        None => match engine::configured_node_validator()? {
            variable @ Some(_) => variable,
            None => declared.node_validator.clone(),
        },
    };
    let node_validator: Option<String> = named
        .map(|command| command.trim().to_string())
        .filter(|command| !command.is_empty());

    // The envelope reviewer, resolved by the same three rungs and for the same
    // reasons, so a launch names both hooks the one way. It is a second hook
    // rather than a mode of the first: the validator judges one node on its own,
    // and this one judges a whole envelope against the plan and the goal.
    let asked = match args.envelope_reviewer.clone() {
        flag @ Some(_) => flag,
        None => match engine::configured_envelope_reviewer()? {
            variable @ Some(_) => variable,
            None => declared.envelope_reviewer.clone(),
        },
    };
    let envelope_reviewer: Option<String> = asked
        .map(|command| command.trim().to_string())
        .filter(|command| !command.is_empty());
    // llmlint: ignore-end[invalid_states_unrepresentable]

    // The bar the reviewer judges against, by the reviewer's own three rungs and
    // for its reasons.
    // llmlint: ignore-block[invalid_states_unrepresentable] the resolved command stays the `String` `LaunchRecord`'s schema declares, exactly as the reviewer's own does above.
    let barred = match args.envelope_reviewer_bar.clone() {
        flag @ Some(_) => flag,
        None => match engine::configured_envelope_reviewer_bar()? {
            variable @ Some(_) => variable,
            None => declared.envelope_reviewer_bar.clone(),
        },
    };
    let envelope_reviewer_bar: Option<String> = barred
        .map(|command| command.trim().to_string())
        .filter(|command| !command.is_empty());
    // llmlint: ignore-end[invalid_states_unrepresentable]

    // The bus configuration, by two rungs, read and checked here — before the
    // run directory exists, so a configuration this run could not be kept under
    // mints nothing. Resolved against the launch directory, as a graph is.
    let bus_config = match args.bus_config.clone().or_else(|| {
        declared
            .bus_config
            .as_deref()
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
    }) {
        Some(path) => Some(crate::channel::launch_bus_config(&launch_dir.join(path))?.into()),
        None => None,
    };

    // The pool-maintenance schedule, by two rungs on the hooks' terms: the flag
    // beats the config even when blank, and a blank rung names none. Read and
    // checked here — before the run directory exists, so a schedule this run
    // could not keep mints nothing — and resolved against the launch directory,
    // as the bus configuration is.
    let maintenance_config = match crate::hooks::named(
        args.maintenance_config.as_deref(),
        declared.maintenance_config.as_deref(),
    ) {
        Some(path) => Some(crate::maintenance::MaintenanceConfig::load(
            if args.maintenance_config.is_some() {
                crate::maintenance::FLAG
            } else {
                crate::maintenance::KEY
            },
            &launch_dir.join(path),
        )?),
        None => None,
    };

    // The branch-name template, by its four layers: the flag, the environment,
    // the launch config, and the shipped default. Parsed here — before the run
    // directory exists, so a template that could not name a branch mints
    // nothing — and retained whole, so every driver that adopts the run names
    // branches as this launch did.
    let branch_template = crate::branchname::resolve(
        args.branch_template.as_deref(),
        declared.branch_template.as_deref(),
        args.launch_config.as_deref(),
    )?;

    // The host's template root and the rendered-only check (contract C4 and C7),
    // each by its three rungs: the flag, the environment, the launch config. The
    // root is read here — a registration it holds that does not parse refuses the
    // launch — and, where the check is on, every agent node is held to being the
    // rendering its provenance records before the run directory exists.
    let templates = crate::templates::Launch {
        root: crate::templates::resolve_root(
            args.template_root.as_deref(),
            declared.template_root.as_deref(),
            &launch_dir,
            &launch_dir,
        )?,
        require_rendered: crate::templates::resolve_require_rendered(
            args.require_rendered,
            declared.require_rendered,
        )?,
    };
    // The checks this launch registered — the config's, then each `--check` — offered the
    // loaded plan exactly as `plan check --check` offers it. `adopt` runs none.
    let mut registered: Vec<crate::plancheck::Registered> = declared
        .checks
        .iter()
        .map(crate::plancheck::Registered::argv)
        .collect();
    for path in &args.checks {
        registered.push(crate::plancheck::Registered::path(path)?);
    }
    // Everything the launch is refused for, evaluated together before any run exists:
    // the plan's own rules, the shape of its claims to the user's words — verified once,
    // where it was planned, and sealed by its review, so no session history is read here —
    // its templates (only what this launch can dispatch: a node the continuation carries
    // on as settled is never dispatched again, so a template that moved on since it settled
    // refuses nothing), its repositories and execution checkouts on this host, whether
    // each release adoption can ever complete, and every registered check. A refusal
    // raises each item a check supplied, once per dedup key, and mints nothing.
    let inherited = continuation.inherited();
    let preflight = crate::plancheck::preflight(&crate::plancheck::Inputs {
        read: &read,
        project: &project,
        templates: &templates,
        launch_dir: &launch_dir,
        inherited: &inherited,
        checks: &registered,
        user_words: crate::user_words::Claims::Shaped,
        verb: crate::plancheck::Verb::Start,
        required_checks: None,
        listed: None,
    })?;
    preflight.notify();
    if !preflight.accepted() {
        return Err(crate::plancheck::refuse_start(
            &preflight,
            &args.project,
            &ledger::runs_root(),
            &launch_dir,
        ));
    }

    // The write-back's per-item budget, by the same three rungs. Every rung is *read*
    // rather than merely present: zero is no budget at all, and each rung refuses it by
    // its own spelling rather than falling through to the one below.
    let writeback_item_budget: NonZeroU64 = match args.writeback_item_budget {
        Some(seconds) => NonZeroU64::new(seconds).ok_or_else(|| {
            Error::Invalid(crate::writeback::refused_zero_budget(
                "--writeback-item-budget",
            ))
        })?,
        None => match engine::configured_writeback_item_budget()? {
            Some(seconds) => seconds,
            None => declared
                .writeback_item_budget
                .unwrap_or_else(crate::cli::default_writeback_item_budget),
        },
    };

    // The run-end hooks and their timeout, by two rungs: the flag, then the launch
    // config. A hook rung that is there and blank is this launch naming none, as a
    // blank drafting graph is. A timeout of zero never reaches here: the flag's parser
    // and the config's reader each refuse one by its own spelling, before the run
    // directory exists, so a launch that could not be honoured mints nothing.
    let success_hook = crate::hooks::named(
        args.success_hook.as_deref(),
        declared.success_hook.as_deref(),
    );
    let failure_hook = crate::hooks::named(
        args.failure_hook.as_deref(),
        declared.failure_hook.as_deref(),
    );
    let hook_timeout: NonZeroU64 = args
        .hook_timeout
        .or(declared.hook_timeout)
        .unwrap_or(crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS);
    // The dispatch-env hook and its timeout, by the same two rungs and on the
    // same terms: a blank rung names none, and a zero timeout was refused by the
    // spelling that carried it before reaching here.
    let dispatch_env_hook = crate::hooks::named(
        args.dispatch_env_hook.as_deref(),
        declared.dispatch_env_hook.as_deref(),
    );
    let dispatch_env_hook_timeout: NonZeroU64 = args
        .dispatch_env_hook_timeout
        .or(declared.dispatch_env_hook_timeout)
        .unwrap_or(crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS);
    // The plan-edit hook, by two rungs: the flag names one executable at the default
    // timeout and replaces the config's hook entirely. Made absolute against the launch
    // directory, so every driver that adopts the run — from wherever it was started —
    // offers edits to the executable this launch named. The config's argv is kept as the
    // document wrote it, and is run from the launch directory.
    let plan_edit_hook = match &args.plan_edit_hook {
        Some(path) => Some(crate::filter::PlanEditHook::new(
            vec![launch_dir.join(path).display().to_string()],
            crate::filter::DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS,
        )?),
        None => declared.plan_edit_hook.clone(),
    };
    let node_graph_ref = resolve_graph(&engine::configured_node_graph(), &launch_dir)?;
    let launched = |read: &crate::taskgraph::Read,
                    continuation: &crate::continuation::Continuation|
     -> Result<(Plan, ledger::Authored)> {
        let mut plan = read.plan.clone();
        // A node that left a branch is pinned to it, as an adoption pins an abandoned
        // dispatch: its next dispatch continues that branch, and its publication adopts the
        // change request already open from it rather than opening a second.
        for (id, branch) in &continuation.pinned {
            if let Some(node) = plan.tasks.iter_mut().find(|node| &node.id == id) {
                node.branch = Some(branch.as_str().to_owned());
            }
        }
        let as_authored = plan.clone();
        resolve_plan_graphs(&mut plan, &launch_dir)?;
        for node in &plan.tasks {
            graph::validate_dispatch_sets(node, &node_graph_ref, &node_sets)?;
            crate::sealed::node_domain(node, &node_graph_ref, &node_sets)?;
        }
        let authored = authored_values(&as_authored, &plan)?;
        Ok((plan, authored))
    };
    let (mut plan, mut authored) = launched(&read, &continuation)?;
    // Before the run directory exists. A spec that could not be honoured is the
    // exit 2 it is, rather than a launch that has already minted a run and cut
    // sessions for it before a source refuses the filter it was handed.
    let filters = declared_filters(declared.filters, args)?;

    // The project's own state last, once everything this invocation states has been read and
    // checked, and still before anything is minted: any claim refuses a launch that does not
    // take the project over, and `--fresh` is refused while running afresh would open a
    // second change request beside one nothing has landed.
    crate::continuation::admit(claim.as_ref(), args.take_over)?;
    // What a run keeps on its own host — the questions it asked and the answers it was given,
    // and the follow-up drafts it relayed — is not on the store, so a takeover starts without
    // it: said once, naming where it stayed.
    if let Some(previous) = claim
        .as_ref()
        .filter(|previous| args.take_over && !previous.is_released())
    {
        eprintln!(
            "onepipeline: --take-over continues {} from run '{}' on host '{}': that run's \
             questions, answers and follow-up drafts stay on host '{}' and were not carried over",
            project.as_str(),
            previous.run,
            previous.host,
            previous.host
        );
    }
    let root = ledger::runs_root();
    // A takeover of a driver of this host's must not mint the name that driver's claim holds,
    // whichever runs root it drives from.
    let displaced = claim
        .as_ref()
        .filter(|claim| args.take_over && claim.host == sys::hostname())
        .map(|claim| claim.run.as_str());
    let (run, public) = mint_over(&plan, project.native(), &root, displaced, |run| {
        crate::publicid::decide(run, plan.name.as_deref())
    });
    // A takeover of a driver that may still be acting starts nothing until that driver has
    // let go: its claim is written now, and the project is read again — what this launch
    // continues, and what its write-back starts from — once the displaced driver has
    // acknowledged it or can no longer act. A driver of this host whose run nothing drives
    // has let go already, which this host's own records prove.
    if args.take_over
        && found.may_stand_over_a_driver()
        && !gone_from_this_host(&root, claim.as_ref())?
    {
        // Named on the store as every write-back of the run names it there.
        let mine = crate::payload::DriverClaim {
            run: if store.source_declared_private(project.source()) {
                run.clone()
            } else {
                public.id.as_str().to_owned()
            },
            host: sys::hostname(),
            session: crate::vcs::usable(&sys::launching_session()),
            pid: sys::pid(),
            claimed_at: sys::now_rfc3339(),
            lease: Some(crate::continuation::lease_terms()),
            record: None,
            acknowledged: None,
        }
        .held();
        crate::continuation::hand_over(
            &store,
            &project,
            &mine,
            claim.as_ref(),
            &crate::boundary::of_run(&plan).scope,
        )?;
        read = store.read_plan(&project).map_err(Error::from)?;
        project_origin = store.origin_of(&project, &read.project_metadata)?;
        graph::validate(&read.plan)?;
        if !args.fresh {
            continuation = crate::continuation::continuation_of(
                project.as_str(),
                &read,
                claim.as_ref(),
                &redo,
                &redoing,
            )?;
        }
        // Against the continuation of this read, which may settle what the last one did not.
        crate::templates::check_plan(&templates, &read, &launch_dir, &continuation.inherited())?;
        (plan, authored) = launched(&read, &continuation)?;
    }
    if !args.fresh {
        crate::continuation::reconcile_origin(
            &mut continuation,
            &read,
            claim.as_ref(),
            args.take_over,
        )?;
        (plan, authored) = launched(&read, &continuation)?;
    }
    if args.fresh {
        crate::continuation::refuse_fresh_over_unlanded(project.as_str(), &read)?;
    }
    let source_holds = crate::unanswered::launched(&plan, &read.unanswered);
    if let Some(notice) = crate::unanswered::notice(&source_holds) {
        eprintln!("{notice}");
    }
    let holdings = concurrency::holders(&plan)?;
    let holders = &holdings.holders;
    // Every stale holder the sibling still has anybody to answer for. Since
    // `onevcs` 0.17.1 a record whose owner process has gone, whose run root
    // nothing is working inside, and whose branch carries nothing unpublished is
    // left out of the enumeration above rather than handed over, so what is left
    // here is the one an operator can act on: a session somebody is still working
    // in whose launcher died. Reported and proceeded past — refusing is the live
    // holder's business, below.
    for holder in holders
        .iter()
        .filter(|holder| holder.state == State::Open && holder.liveness == Liveness::Stale)
    {
        eprintln!(
            "onepipeline: stale repository holder: identity '{}' session '{}' owner_pid {}; proceeding",
            holder.identity, holder.token.0, holder.owner_pid
        );
    }
    let live: Vec<_> = holders
        .iter()
        .filter(|holder| holder.state == State::Open && holder.liveness == Liveness::Live)
        .collect();
    // A live holder every landing plan node on its identity waits for, through a
    // cross-DAG edge to that holder's own node, is not concurrent with this
    // launch; neither is one that lands nothing, nor one on an identity where the
    // plan lands nothing. Every other one is, and refuses unless acknowledged.
    let classified = concurrency::classify(&plan, &holdings.identities, &live);
    // What the flag acknowledges: the holders the interlock judged, never one out
    // of its scope, which nothing needed acknowledging.
    let live: Vec<_> = live
        .into_iter()
        .filter(|holder| classified.in_scope(holder))
        .collect();
    if !classified.conflicts.is_empty() && !args.acknowledge_concurrent {
        return Err(Error::Refused(concurrency::refusal(
            &run,
            &classified.conflicts,
        )));
    }
    if !classified.deferred.is_empty() {
        let deferred = classified
            .deferred
            .iter()
            .map(|deferred| {
                format!(
                    "identity '{}' run '{}' node '{}' via `{}`",
                    deferred.holder.identity, deferred.run, deferred.node, deferred.dependency
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!(
            "onepipeline: launch '{run}' depends on live holder(s), so waits for them rather than racing them: {deferred}"
        );
    }
    if !live.is_empty() && args.acknowledge_concurrent {
        let shared = live
            .iter()
            .map(|holder| {
                format!(
                    "'{}' with session '{}' (owner_pid {})",
                    holder.identity, holder.token.0, holder.owner_pid
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!(
            "onepipeline: --acknowledge-concurrent: launch '{run}' is proceeding alongside live run(s): {shared}"
        );
    }
    let paths = RunPaths::under(&root, &run);
    paths.create()?;
    // The store operations the launch's read asked for, and every one after, are this run's.
    crate::storeops::attach(&paths.dir);
    ledger::write_json(&paths.plan(), &plan)?;
    // The flow this launch is a member of, recorded in the flow before the run's
    // own record names it, so no record names a flow that cannot see the run.
    let flow = crate::flow::join(&root, &run, &sys::launching_session());
    // Before anything could project: the first projection carries the difference from this.
    crate::writeback::seed_landed(&paths.dir, &project, &read);

    let labels = crate::labels::raw(&labels);
    let mut record = LaunchRecord {
        schema_version: ledger::launch_version_for(&labels),
        run_id: run.clone(),
        project: args.project.clone(),
        labels,
        group: group.map(|group| group.as_str().to_owned()),
        project_origin,
        launched_by: launching_run(&root, &run),
        // Absolute, once, here: this is the only process that knows where the
        // operator launched from, and every later driver — including the one a
        // fresh `adopt` starts from some other directory — replays this value
        // rather than reading its own.
        dir: launch_dir.clone(),
        graph: graph_ref.clone().unwrap_or_default(),
        // Replaced below by the graph run's own id, which does not exist until
        // the launch below has produced it.
        graph_run: String::new(),
        observer_runs: Vec::new(),
        observer_ending: String::new(),
        node_graph: node_graph_ref,
        pr_author_graph: pr_author_graph_ref.unwrap_or_default(),
        review_reply_graph: review_reply_graph_ref.unwrap_or_default(),
        node_validator: node_validator.unwrap_or_default(),
        envelope_reviewer: envelope_reviewer.unwrap_or_default(),
        envelope_reviewer_bar: envelope_reviewer_bar.unwrap_or_default(),
        launcher: sys::launcher(),
        session: sys::launching_session(),
        // Claimed by this process immediately below, through the one writer of
        // all three: which process, on which host, and the stamp that says the
        // pid is still that process. Replaced again by the graph process's own
        // claim — what drives the run is that process, not this one: `--detach`
        // returns immediately, so a record naming this pid would read as a dead
        // driver the moment it did. Until that process exists, this one is what
        // is driving the run, and the record has to say so — see
        // `launch_graph`'s ordering.
        pid: 0,
        host: String::new(),
        started: String::new(),
        started_at: sys::now_rfc3339(),
        // Retired: nothing paced by it, and a new launch records none.
        heartbeat_interval: 0,
        writeback_item_budget: writeback_item_budget.get(),
        // The timeout only beside a hook it bounds, so a launch naming none
        // writes the record it always wrote.
        hook_timeout: if success_hook.is_some() || failure_hook.is_some() {
            hook_timeout.get()
        } else {
            0
        },
        success_hook: success_hook.unwrap_or_default(),
        failure_hook: failure_hook.unwrap_or_default(),
        // Beside the hook it bounds, for the run-end timeout's reason.
        dispatch_env_hook_timeout: if dispatch_env_hook.is_some() {
            dispatch_env_hook_timeout.get()
        } else {
            0
        },
        dispatch_env_hook: dispatch_env_hook.unwrap_or_default(),
        dag_sets,
        node_sets,
        adoptions: 0,
        filters,
        bus_config,
        maintenance_config,
        branch_template: branch_template
            .as_ref()
            .map(|template| template.as_str().to_owned())
            .unwrap_or_default(),
        // llmlint: ignore-block[changed_behavior_has_e2e] both are read by plan load alone,
        // and a plan is read from the store only here and by `plan check`: `adopt` resumes
        // from the journal and re-reads no plan, so replaying them *is* the record keeping
        // the launch's values against the adopting shell's own. The `adopt` step of
        // `templates::the_host_root_is_the_flag_then_the_variable_then_the_schema_12_key_and_adopt_keeps_it`
        // holds exactly that, with the adopter's environment naming another root and `false`.
        template_root: templates
            .root
            .as_ref()
            .map(|root| root.display().to_string())
            .unwrap_or_default(),
        require_rendered: templates.require_rendered,
        // llmlint: ignore-end[changed_behavior_has_e2e]
        plan_edit_hook,
        oneharness_sessions: Some(sessions_file(&paths)?),
        flow: flow.map(|id| id.as_str().to_owned()).unwrap_or_default(),
        public_id: public.id.into_string(),
        name_withheld: public.plan_name == crate::publicid::PlanName::Withheld,
        redo: redo.into_iter().collect(),
        keep_changed,
        writeback: declared.writeback.clone(),
        redone: continuation.redone.clone(),
        task_digests: crate::taskgraph::task_digests(&read),
        authored,
        inputs: continuation.inputs.clone(),
        engine_bodies: crate::taskgraph::engine_bodies(&read),
        restacked: continuation.restacked.clone(),
        withdrawn: Vec::new(),
        restored: continuation.restored.clone(),
        resume_compact_above_tokens: declared.resume_compact_above_tokens,
        carried: continuation.carried.clone(),
    };
    record.driven_by_this_process();
    // The record is durable *before* anything that reads it exists. The engine
    // loop opens the launch record for the node graph it dispatches under, and
    // a detached driver is a separate process that would otherwise die on a file
    // nobody had written yet — leaving a run stuck at `run-started` with nothing
    // driving it. Before the journal's first append too: every append rewrites
    // the run's summary document from this record, and a summary written before
    // it exists attributes the run to nobody until something appends again — a
    // detached run holding a human node read `[unknown]` to the session that
    // launched it. It is written again below, once the pids and the observer's
    // graph run are known.
    ledger::write_json(&paths.launch(), &record)?;
    crate::usage::driving(&record);
    // Where the plan reaches, off this same read: what a human task of the run is filed with,
    // so projecting one reads the plan no more.
    crate::human_items::projection::keep_reach(
        &paths,
        &project,
        &crate::taskgraph::PlanReach::of_read(&read),
    );

    let mut open = Journal::open(&paths);
    if !live.is_empty() && args.acknowledge_concurrent {
        open.emit(
            journal::PipelineKind::ConcurrentAcknowledged,
            journal::labels(&run, None),
            journal::payload(&[
                (
                    "shared_identities",
                    json!(live
                        .iter()
                        .map(|holder| holder.identity.to_string())
                        .collect::<Vec<_>>()),
                ),
                (
                    "runs",
                    json!({
                        "launching": run,
                        "holding_sessions": live
                            .iter()
                            .map(|holder| holder.token.0.clone())
                            .collect::<Vec<_>>(),
                    }),
                ),
                (
                    "holders",
                    json!(live
                        .iter()
                        .map(|holder| {
                            let mut entry = json!({
                                "session": holder.token.0.clone(),
                                "owner_pid": holder.owner_pid,
                                "identity": holder.identity,
                            });
                            if let Some((holding_run, holding_node)) =
                                concurrency::attribution(holder)
                            {
                                entry["run"] = json!(holding_run);
                                entry["node"] = json!(holding_node);
                            }
                            if let Some(dependency) = classified.dependency_of(holder) {
                                entry["dependency"] = json!(dependency);
                            }
                            entry
                        })
                        .collect::<Vec<_>>()),
                ),
            ]),
        )?;
    }
    if !classified.deferred.is_empty() {
        open.emit(
            journal::PipelineKind::ConcurrentDeferred,
            journal::labels(&run, None),
            journal::payload(&[
                ("launching", json!(run)),
                (
                    "holders",
                    json!(classified
                        .deferred
                        .iter()
                        .map(|deferred| json!({
                            "identity": deferred.holder.identity,
                            "session": deferred.holder.token.0,
                            "owner_pid": deferred.holder.owner_pid,
                            "run": deferred.run,
                            "node": deferred.node,
                            "dependency": deferred.dependency,
                            "dependents": deferred.dependents,
                        }))
                        .collect::<Vec<_>>()),
                ),
            ]),
        )?;
    }
    open.emit(
        journal::PipelineKind::RunStarted,
        journal::labels(&run, None),
        journal::payload(&[
            ("plan", json!(plan)),
            ("graph", json!(graph_ref)),
            // Stated on the run's own first record, so a reader never has to
            // infer which directory a run's members worked in from the process
            // that happened to launch them.
            ("dir", json!(launch_dir)),
            (journal::OWED_UNTIL_CLOSED, json!(true)),
        ]),
    )?;
    // Each node the read could not ask a private source about is held from the run's first
    // records, before anything could dispatch it: the driver takes the holds up from here,
    // because no driver repeats this read, and lifts each once a read of its edges asks
    // every source.
    for (node, hold) in &source_holds {
        open.emit(
            journal::PipelineKind::NodeHeld,
            journal::labels(&run, Some(node)),
            journal::payload(&[("reasons", json!([hold.payload()]))]),
        )?;
    }
    // The claim this launch passed, before anything this run does: the run it names stops
    // at its next check, and this driver's own check reads past it until its first
    // projection replaces it.
    if let Some(previous) = claim.filter(|_| args.take_over) {
        open.emit(
            journal::PipelineKind::DriverTakenOver,
            journal::labels(&run, None),
            journal::object(&crate::payload::DriverTakenOver {
                previous,
                restarting: continuation.restarting.clone(),
            })?,
        )?;
    }
    // Each lineage the store holds `done`, settled before the loop's first pass reads the
    // graph: the fold restores its branch, change request, base, head, landing and stack,
    // which is what placement and a restack read, and nothing is dispatched for it.
    for (node, settlement) in &continuation.settled {
        open.emit(
            journal::PipelineKind::NodeSettled,
            journal::labels(&run, Some(node)),
            settlement.payload(),
        )?;
    }
    for kept in &continuation.keeping {
        eprintln!("{}", kept.said(&format!("launch '{run}'")));
        engine::raise(&paths, &mut open, kept.surface())?;
    }
    // Each withdrawn node's open draft closed, and its branch deleted, before the first
    // dispatch: see `crate::withdrawals`.
    if !continuation.withdrawing.is_empty() {
        let named = if store.source_declared_private(project.source()) {
            run.clone()
        } else {
            record.public_id.clone()
        };
        let scope = crate::boundary::of_run(&plan).scope;
        for withdrawing in &continuation.withdrawing {
            match crate::withdrawals::close_one(project.as_str(), &named, withdrawing, &|request| {
                onevcs::close_change(&onevcs::Providers::real(), request)
            }) {
                crate::withdrawals::Closing::Landed(entry) => {
                    eprintln!("{}", crate::withdrawals::said(&run, &entry));
                    record.withdrawn.push(entry);
                }
                crate::withdrawals::Closing::Closed {
                    entry,
                    record: kept,
                } => {
                    eprintln!("{}", crate::withdrawals::said(&run, &entry));
                    {
                        let written = crate::withdrawals::record_on_task(
                            &store,
                            &withdrawing.task,
                            &kept,
                            &scope,
                        );
                        // llmlint: ignore[changed_behavior_has_e2e] the store refusing one metadata write it took a moment before needs the board to fail between two calls; the close stands either way, and the next launch's close of an already closed change request records it then.
                        if let Err(why) = written {
                            eprintln!(
                                "onepipeline: launch '{run}' closed the change request of \
                                 withdrawn node '{}' but could not record that on its task: \
                                 {why}; the next launch records it",
                                withdrawing.node
                            );
                        }
                    }
                    record.withdrawn.push(entry);
                }
                crate::withdrawals::Closing::Refused {
                    node,
                    change_url,
                    why,
                } => {
                    eprintln!(
                        "onepipeline: launch '{run}' could not close the change request \
                         {change_url} of withdrawn node '{node}': {why}; the next launch tries \
                         again"
                    );
                    engine::raise(
                        &paths,
                        &mut open,
                        crate::withdrawals::refused_surface(&node, change_url.as_str(), &why),
                    )?;
                }
            }
        }
        ledger::write_json(&paths.launch(), &record)?;
    }
    for redone in &continuation.redone {
        if redone.follow_on {
            eprintln!(
                "onepipeline: launch '{run}' redoes node '{}' as a follow-on change, because \
                 its task changed after its change landed",
                redone.node
            );
        } else {
            eprintln!(
                "onepipeline: launch '{run}' redoes node '{}', {}",
                redone.node,
                redone_because(&redone.reason)
            );
        }
    }
    for restacked in &continuation.restacked {
        eprintln!(
            "onepipeline: launch '{run}' restacks node '{}' onto redone node '{}'",
            restacked.node, restacked.of
        );
    }
    for restored in &continuation.restored {
        eprintln!(
            "onepipeline: launch '{run}' runs restored node '{}' as new work; its withdrawn \
             change request stays closed",
            restored.node
        );
    }
    for kept in &continuation.kept {
        eprintln!(
            "onepipeline: launch '{run}' leaves node '{}' settled rather than redoing it {}: {}",
            kept.node,
            redone_because(&kept.reason),
            kept.because.said()
        );
    }
    if !continuation.settled.is_empty() || !continuation.pinned.is_empty() {
        eprintln!(
            "onepipeline: launch '{run}' continues {} from the store{}",
            plural(continuation.settled.len(), "settled node"),
            if continuation.pinned.is_empty() {
                String::new()
            } else {
                format!(
                    " and pins {} to the branch it left: {}",
                    plural(continuation.pinned.len(), "node"),
                    continuation
                        .pinned
                        .iter()
                        .map(|(node, branch)| format!("'{node}' on {}", branch.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        );
    }

    if args.detach {
        // Before the driver exists, and only on this path: a detaching launcher
        // is about to exit, and the driver it is about to start must not hold
        // this process's streams open behind it. See
        // [`sys::disown_standard_handles`] for what inherits what.
        sys::disown_standard_handles();
    }

    if args.detach {
        // A retained process, because the loop that drives a run cannot outlive
        // a launcher that is about to return. It is *this* build at its own
        // hidden verb, so the run is driven by the same engine an attached
        // launch would have run in-process — and it launches the observer
        // itself, so `stop` reaches that graph through the driver's own process
        // tree rather than leaving an agent running beside a stopped run.
        let mut driver =
            retain_driver(&paths, &retain_this_executable(&paths, Retained::Driving)?)?;
        let pid = driver.id();
        // The driver records its own pid and its observer's graph run, so there
        // is one writer of those fields and no race between this process and the
        // one it just started. Waiting for it also means a launch that could not
        // start a driver says so, rather than printing a pid for a process that
        // is already gone.
        confirm_driving(&paths, &mut driver)?;
        // llmlint: ignore[no_panics_on_recoverable_errors] written the way every arm of `dispatch` writes, for the reason stated there: the exit codes are spent, and a closed pipe as an outcome of its own is the contract owner's decision.
        println!("{}", announce_launch(&run, pid));
        return Ok(EXIT_SUCCESS);
    }

    let goal = plan.goal.as_ref().map(|goal| goal.text.clone());
    // The observer, if the launch named one. It watches and reports; the loop
    // below is what drives the run either way, so a graph that refuses to start
    // fails the launch rather than leaving a run nothing executes.
    // The lock before anything is launched: this process is about to be the
    // run's single writer, and a launch that started an observer and then lost
    // that race would leave a graph watching a run it does not drive.
    let lock = engine::claim(&paths)?;
    let output = agentgraph::GraphOutput::Relayed;
    let mut observer = observe(&paths, &mut record, goal.as_deref(), output)?;
    ledger::write_json(&paths.launch(), &record)?;
    let mut watch = ObserverWatch::of(&paths, record, goal, output);
    let settlement = attach(
        &paths,
        observer.as_mut(),
        &mut watch,
        lock,
        &mut |settlement, gave_up_on| {
            // llmlint: ignore[no_panics_on_recoverable_errors] written the way every arm of `dispatch` writes, for the reason stated there: the exit codes are spent, and a closed pipe as an outcome of its own is the contract owner's decision.
            println!("{}", settlement.line_giving_up(&run, gave_up_on));
        },
    )?;
    // Returned on a decision, as it always has: the run is handed to a retained driver that
    // waits on it, so answering the question or attesting the action continues the run with
    // nobody adopting it.
    if settlement == Settlement::AwaitingPlanner {
        hand_off_to_a_waiting_driver(&paths);
    }
    Ok(settlement.exit_code())
}

/// Hand a run an attached launch or adoption let go of on a decision to the detached driver
/// `--detach` would have retained, which — as every retained driver does — waits on that decision
/// rather than letting go of the run: it relaunches the observer graph the launch declared, and
/// drives the run on once a reply or an attestation reaches its channel.
///
/// Best effort, after the attached line is printed: a hand-off that fails leaves the run as an
/// attached launch always has, said on stderr with the adoption that continues it, and changes
/// neither the line nor the status.
fn hand_off_to_a_waiting_driver(paths: &RunPaths) {
    // Retained directly, not through `adopt --detach`'s checks: the driver it would displace is
    // this process, which has just let go of the run and holds nothing, and reads as live only
    // because it has not exited yet.
    let handed = (|| -> Result<u32> {
        sys::disown_standard_handles();
        let mut driver = retain_driver(paths, &retain_this_executable(paths, Retained::Adopting)?)?;
        let pid = driver.id();
        confirm_driving(paths, &mut driver)?;
        Ok(pid)
    })();
    match handed {
        Ok(pid) => eprintln!(
            "onepipeline: run '{}' waits on its decision in driver {pid}, which continues it once \
             a reply or an attestation reaches its channel",
            paths.run
        ),
        // llmlint: ignore[changed_behavior_has_e2e] a retained driver this executable cannot spawn, or one that dies before it claims the run, needs the host to refuse a process or kill one mid-start — no journey arranges either through the CLI; the line it prints is advice beside an unchanged line and status, which the attached journeys hold.
        Err(why) => eprintln!(
            "onepipeline: run '{}' could not be handed to a driver that waits on its decision \
             ({why}); `onepipeline adopt {}` continues it once the decision is made",
            paths.run, paths.run
        ),
    }
}

/// Why a launch redid a node, as its stderr line says it.
fn redone_because(reason: &crate::ledger::RedoReason) -> String {
    match reason {
        crate::ledger::RedoReason::Named => "as --redo named it".to_owned(),
        crate::ledger::RedoReason::Changed => "as its task changed since it settled".to_owned(),
        crate::ledger::RedoReason::Dependent { of } => {
            format!("as a done dependent of redone node '{of}'")
        }
    }
}

fn plural(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        _ => format!("{count} {what}s"),
    }
}

/// Launch the run's observer graph, when it was launched with one.
///
/// Records the graph run it minted, which is what a later `next` addresses the
/// check-in clocks by. `output` is the caller's promise about itself: an attaching
/// launcher stays and relays what the observer says into the merged store, and
/// a retained driver hands it the run's own driver log instead.
fn observe(
    paths: &RunPaths,
    record: &mut LaunchRecord,
    goal: Option<&str>,
    output: agentgraph::GraphOutput<'_>,
) -> Result<Option<agentgraph::GraphRun>> {
    if record.observer_graph().is_none() {
        return Ok(None);
    }
    let launched = launch_graph(paths, record, goal, output)?;
    // Test ordering only: the observer can already have started a judge while
    // its identity has not yet been persisted in the driver's launch record.
    if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_OBSERVER_UNRECORDED_GATE") {
        eprintln!("onepipeline: {error}");
    }
    record.watched_by(
        launched
            .run_id()
            .map(ToString::to_string)
            .unwrap_or_default(),
    );
    Ok(Some(launched))
}

/// The test failpoint a detached launch meets before its first reading of the
/// launch record.
const HANDOVER_UNREAD_GATE_ENV: &str = "ONEPIPELINE_TEST_HANDOVER_UNREAD_GATE";

/// The test failpoint a detached launch meets once its first reading found no
/// claim, before it asks whether the driver has exited.
const HANDOVER_READ_GATE_ENV: &str = "ONEPIPELINE_TEST_HANDOVER_READ_GATE";

/// Wait for a retained driver to claim the run, or report that it never did.
///
/// A detached launch is the one caller that never waits for what it started, so
/// a driver that died on its way up — an observer graph that refused, a ledger it
/// could not read — would otherwise be reported as a running one: an exit 0 and a
/// pid for a process that is already gone. The driver's own words come back with
/// the refusal, because they are in a file the launcher is about to walk away
/// from and nothing else will ever read them out loud.
fn confirm_driving(paths: &RunPaths, driver: &mut std::process::Child) -> Result<()> {
    let pid = driver.id();
    // The driver's own start stamp, read through the child itself: its pid while
    // it is unreaped, which therefore cannot have been handed on, and its handle
    // on Windows, which answers by pid for no process that has exited — and a
    // driver that refused at once has. A pid alone is not the claim: the record
    // this driver is taking over names the driver it displaces, and a host that
    // hands a freed pid on within moments — Windows does — can give that very
    // pid to this child, so the record would read as claimed before the child
    // had done anything. Where the child's start cannot be read, only a record
    // carrying no start either — what a host that stamps nothing has its driver
    // write — is decided by the pid: one carrying a start is some process's, and
    // nothing here can say it is this one's.
    let stamp = sys::child_start_token(driver);
    // llmlint: ignore-block[changed_behavior_has_e2e] no journey through the binary
    // reaches an unreadable start here: every launch reads it off a child it has not
    // reaped, which Linux and macOS answer by pid and Windows through the child's
    // handle. A reaped child is the one way Linux and macOS leave it unreadable, and
    // `a_retained_driver_whose_start_cannot_be_read_is_not_confirmed_by_another_start`
    // drives this wait over exactly that.
    let claimed = || {
        ledger::read_json_opt::<LaunchRecord>(&paths.launch()).is_some_and(|record| {
            record.pid == pid
                && stamp.as_ref().map_or(record.started.is_empty(), |stamp| {
                    stamp.matches(&record.started)
                })
        })
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // Test failpoints only, and nothing at all where their variables are unset:
    // a journey holds this process before its first reading, or between that
    // reading and its first look at whether the driver has exited, so what the
    // driver does is placed on a chosen side of each.
    let _ = crate::ordering::meet(HANDOVER_UNREAD_GATE_ENV);
    let mut first = true;
    let deadline = Instant::now() + DRIVER_HANDOVER;
    while Instant::now() < deadline {
        if claimed() {
            return Ok(());
        }
        if std::mem::take(&mut first) {
            let _ = crate::ordering::meet(HANDOVER_READ_GATE_ENV);
        }
        // `try_wait` rather than a pid probe, and reaping is the point: a child
        // nobody waits on stays a zombie, and a zombie answers a liveness probe
        // as alive — so a driver that died on its way up would be waited out to
        // the whole backstop instead of reported at once.
        if matches!(driver.try_wait(), Ok(Some(_)) | Err(_)) {
            // Read once more, now that it can write nothing else: a driver that
            // claimed the run between the read above and its exit — one that
            // settled at once — did claim it, and is not a driver that died on
            // its way up.
            if claimed() {
                return Ok(());
            }
            break;
        }
        std::thread::sleep(ATTACH_POLL);
    }
    Err(Error::Refused(format!(
        "the driver retained for run '{}' did not claim it: {}",
        paths.run,
        driver_said(paths)
    )))
}

/// What a retained driver wrote before it gave up, bounded to what a refusal can
/// carry.
fn driver_said(paths: &RunPaths) -> String {
    let log = paths.driver_log();
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    let tail: String = said
        .lines()
        .rev()
        .take(DRIVER_LOG_LINES)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("; ");
    if tail.trim().is_empty() {
        return format!("it said nothing; its output is in {}", log.display());
    }
    format!("{tail} (its whole output is in {})", log.display())
}

/// What a detached launch prints once its driver has the run: the run it left
/// behind, the process now driving it, and the two verbs that reach it.
///
/// One shape for both detaching verbs — a launch and an adoption leave the same
/// thing behind, so an operator reads the same record either way, and
/// `--detach` means on `adopt` exactly what it means on `start`.
pub(crate) fn announce_launch(run: &str, pid: u32) -> String {
    json!({
        "run_id": run,
        "pid": pid,
        "commands": {
            "next": format!("onepipeline next {run}"),
            "monitor": format!("onepipeline monitor {run}"),
        },
    })
    .to_string()
}

/// What a retained driver is being started to do.
///
/// The run it is handed is either one nothing has driven yet or one it is taking
/// over, and the difference is a whole sequence — the adoption's counter, the
/// dead driver's record moved aside, and the journal entry — that belongs under
/// the ownership lock. Only the retained process holds that lock, so only it can
/// do it: a launcher that adopted on its behalf would be writing on behalf of a
/// driver that does not exist yet.
///
/// Published as `verbs::Retained`, because [`verbs::drive_run`] is the public
/// body of the hidden verb and this is what it is told.
///
/// [`verbs::drive_run`]: crate::verbs::drive_run
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retained {
    /// `start --detach`: the run has never been driven.
    Driving,
    /// `adopt --detach`: the run is being taken over from the driver that had
    /// it.
    Adopting,
}

/// This executable at [`engine::DRIVE_VERB`], as the program a detached launch
/// or adoption retains.
///
/// What the binary retains is *itself*: the run is then driven by the same
/// engine an attached launch would have run in-process. An embedding program
/// carrying a hidden driver verb of its own names that instead.
pub(crate) fn retain_this_executable(
    paths: &RunPaths,
    retained: Retained,
) -> Result<crate::verbs::Retain> {
    let program = std::env::current_exe().map_err(|e| {
        Error::Invalid(format!(
            "cannot find this executable to retain a driver: {e}"
        ))
    })?;
    let mut args = vec![engine::DRIVE_VERB.to_owned(), paths.run.clone()];
    if retained == Retained::Adopting {
        args.push(format!("--{ADOPT_FLAG}"));
    }
    Ok(crate::verbs::Retain { program, args })
}

/// Start the retained driver a detached launch leaves behind.
///
/// `retain`'s program and arguments, exactly as stated — nothing is appended —
/// with its output in the run's own driver log: the process that returns from a
/// detaching verb must not be holding the pipe a driver writes to. And in a
/// process group of its own, so it outlives the process that started it and the
/// `SIGINT` that process's terminal sends: see [`sys::in_own_process_group`].
pub(crate) fn retain_driver(
    paths: &RunPaths,
    retain: &crate::verbs::Retain,
) -> Result<std::process::Child> {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.driver_log())
        .map_err(|source| Error::Ledger {
            path: paths.driver_log(),
            source,
        })?;
    let errors = log.try_clone().map_err(|source| Error::Ledger {
        path: paths.driver_log(),
        source,
    })?;
    let mut command = std::process::Command::new(&retain.program);
    command.args(&retain.args);
    sys::in_own_process_group(&mut command);
    command
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(errors)
        .spawn()
        .map_err(|e| Error::Invalid(format!("cannot retain a driver for '{}': {e}", paths.run)))
}

/// `onepipeline drive-run` — the retained driver of a detached launch.
///
/// Hidden, and the same loop an attached launch runs in-process: what differs is
/// only which process it runs in. It claims the run in the launch record — one
/// writer of that field, so the launcher never races it — and launches the
/// observer itself, so a `stop` that reaps this process's tree reaps the
/// observer with it.
///
/// `--adopt` says the run is one it is **taking over**, and the adoption is
/// recorded here for the same reason the pid is: this is the process that holds
/// the lock, and the counter, the dead driver's record moved aside, and the
/// journal entry are all things an adoption does under it. The record itself is
/// written once, below, with the observer up and this process's pid on it —
/// so a detaching launcher's wait ends on a driver that is running, and no
/// reader ever sees the run naming a process that is not driving it.
pub(crate) fn drive_run(paths: &RunPaths, retained: Retained) -> Result<i32> {
    let paths = paths.clone();
    // The lock before the claim: a driver that wrote its pid into the record and
    // then lost the race for the lock would leave the run naming a process that
    // is gone, and every reader would call it undriven while the driver that
    // won was still working.
    let lock = engine::claim(&paths)?;
    let mut record: LaunchRecord = ledger::read_json(&paths.launch())?;
    // Before an adoption takes the run over: the session its launch recorded owns it.
    crate::usage::driving(&record);
    // The run's state, for its goal and its adoption: nothing of its store.
    let view = RunView::open_current(&paths)?;
    let log = paths.driver_log();
    if retained == Retained::Adopting {
        take_the_run_over(&paths, &mut record)?;
        report_and_journal_adoption(&paths, &record, &view)?;
    }
    let goal = view
        .state
        .plan
        .as_ref()
        .and_then(|plan| plan.goal.as_ref())
        .map(|goal| goal.text.clone());
    let output = agentgraph::GraphOutput::Logged(&log);
    let mut observer = observe(&paths, &mut record, goal.as_deref(), output)?;
    record.driven_by_this_process();
    ledger::write_json(&paths.launch(), &record)?;
    // Test failpoint only, and nothing at all where its variable is unset: a
    // journey holds this driver with its claim written and nothing appended
    // since, so the run's summary still names the process that launched it.
    if let Err(error) = crate::ordering::meet(DRIVER_CLAIMED_GATE_ENV) {
        eprintln!("onepipeline: {error}");
    }

    // Scoped, so the watch is joined before this returns rather than left holding
    // the observer of a driver that has finished with it.
    let settled = {
        let driving = AtomicBool::new(true);
        let watched = observer.as_mut();
        // The record as it stands *now*, with this process's own claim on it:
        // the watch is the only writer of it from here, so a restart records the
        // graph it started beside the driver that started it.
        let mut watch = ObserverWatch::of(&paths, record, goal, output);
        std::thread::scope(|scope| {
            let letting_go = watch.letting_go();
            scope.spawn(|| keep_the_run_watched(watched, &mut watch, &driving));
            let settled =
                engine::drive_holding(&paths, lock, &letting_go, engine::OnDecision::Wait);
            // The departing driver's window, held open where a journey asks: the
            // run is let go of and this watch is still polling beside it.
            if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_LET_GO_GATE") {
                eprintln!("onepipeline: {error}");
            }
            driving.store(false, Ordering::Release);
            settled
        })?
    };
    if let Some(run) = observer.as_mut() {
        observer_let_go(&paths.run, run);
    }
    // The run's end is judged by the driver that let go of it, with the lock
    // already released — a detached one exactly as an attached one.
    if settled.departure == engine::Departure::Released {
        crate::hooks::at_let_go(&paths, crate::hooks::Relay::Quiet);
    }
    Ok(settled.state.exit_code())
}

/// End the observer of a run its driver is letting go of, and every process it
/// started, before the driver exits. A graph that has not also recorded its own
/// ending within [`TEARDOWN_PATIENCE`] is said on the driver's stderr, since a
/// reader of that record will find it unfinished.
fn observer_let_go(run: &str, observer: &mut agentgraph::GraphRun) {
    if !observer.stop(TEARDOWN_PATIENCE) {
        eprintln!(
            "onepipeline: the observer graph for '{run}' had not recorded its ending {} \
             seconds after its run's driver let go of it; the processes it started are ended",
            TEARDOWN_PATIENCE.as_secs()
        );
    }
}

/// Keep the run watched, and reap the graph that stopped watching it.
///
/// The reaping is load-bearing on its own: unreaped, a dead observer is a zombie
/// for the life of this driver, and a zombie answers a liveness probe as the
/// live process it is not — so the `owner.lock` the views read the observer's
/// verdict off would go on naming a graph nothing is running.
///
/// What it does *next* is start another one. A run whose observer has gone
/// executes with nothing comparing what it is doing against what it was asked to
/// do, while every view goes on reporting a driver hard at work — and the only
/// remedy an operator had was to `adopt`, which ends every dispatch running
/// beside it. So the driver that noticed is the one that fixes it.
///
/// Bounded by [`ObserverWatch`], and it stops at the first restart that will not
/// start: a relaunch loop against a graph that cannot run is worse than no
/// relaunch, because it spends a whole agent-graph launch per turn of this loop
/// and reports nothing for any of them.
fn keep_the_run_watched(
    observer: Option<&mut agentgraph::GraphRun>,
    watch: &mut ObserverWatch<'_>,
    driving: &AtomicBool,
) {
    let Some(observer) = observer else {
        return;
    };
    // A retained driver's observer logs rather than relays, so what it says
    // reaches no reader but this one. Its log is read here for the one thing a
    // supervisor has to be told out of it — a member whose identity chain
    // stopped — which for a scheduled member that dies every interval on one identity
    // is otherwise a payload repeated in a file nobody opens. A raise the ledger
    // refuses is said on this driver's own log rather than ending the watch:
    // the run is still being driven, and an unwatched run is the worse failure.
    let mut journal = Journal::open(watch.paths);
    // Keyed by stream inside, so a replacement observer's chains are its own.
    let mut chains = engine::ChainRecords::default();
    while driving.load(Ordering::Acquire) {
        for envelope in observer.logged_envelopes() {
            if let Err(error) =
                report_a_stopped_chain(watch.paths, &mut journal, &mut chains, &envelope)
            {
                eprintln!(
                    "onepipeline: cannot raise a finding about the observer of '{}': {error}",
                    watch.paths.run
                );
            }
        }
        if observer.has_exited() && matches!(watch.stopped(observer), Stopped::Over) {
            return;
        }
        std::thread::sleep(ATTACH_POLL);
    }
}

/// Raise the finding an observer envelope warrants, if it warrants one.
///
/// The observer's members belong to no node, so what is raised names the run's
/// observer graph and holds no workstream. Every other envelope folds into the
/// chain records and raises nothing.
fn report_a_stopped_chain(
    paths: &RunPaths,
    journal: &mut Journal,
    chains: &mut engine::ChainRecords,
    envelope: &crate::event::Envelope,
) -> Result<()> {
    chains.read(envelope);
    if let Some(stopped) = chains.stopped_by(envelope, None) {
        engine::raise(paths, journal, engine::chain_stopped_finding(&stopped))?;
    }
    Ok(())
}

/// What the driver says on its own log when the graph watching the run stops.
///
/// One sentence for both driving paths, because an operator reading a detached
/// run's log and one watching an attached launch are reading the same event.
fn observer_stopped_watching(run: &str) {
    eprintln!(
        "onepipeline: the observer graph for '{run}' has stopped watching; \
         the run is still being driven"
    );
}

/// How many times one driver starts a run's observer graph again after it has
/// stopped watching.
///
/// A bound on **spending**, not a retry schedule: every restart is a whole
/// agent-graph launch, and a graph that starts and stops at once would otherwise
/// be relaunched for as long as the run is driven. Eight covers the failure this
/// exists for over a day-long run — an observer whose conversation runs out of
/// turns, which recurs on the scale of hours — while an observer that cannot
/// stay up spends the whole budget in seconds and then stops. What the bound did
/// is written to the launch record either way, so a run nothing is going to
/// watch again reads as unwatched rather than as one being quietly retried.
const DEFAULT_OBSERVER_RESTARTS: u32 = 8;

/// The environment variable that moves that bound.
const OBSERVER_RESTARTS_ENV: &str = "ONEPIPELINE_OBSERVER_RESTARTS";

/// The bound this driver restarts under.
///
/// `0` is a **value** here rather than an unusable one, which is why it is not
/// filtered away as the other bounds in this crate filter theirs: it says never
/// restart, which is exactly what every run did before this existed and is the
/// off switch for an operator who would rather be told and intervene. Only an
/// absent or unreadable value falls back to the default.
fn observer_restart_limit() -> u32 {
    std::env::var(OBSERVER_RESTARTS_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(DEFAULT_OBSERVER_RESTARTS)
}

/// What starts another observer for a run being driven, and what stops it doing
/// so.
///
/// Held by the driver rather than by the graph, because a replacement is a
/// *launch* — the graph reference, the directory, the overrides and the source
/// filter the run was launched with — and the launch record is where all of that
/// is. It carries the record because this process is that record's single
/// writer: a restart moves the graph run a later `next` addresses the check-in
/// clocks by, and a reader that went on addressing the graph that died would
/// restart a clock nothing is running.
///
/// Single writer only **while this driver holds the run**. The watch runs beside
/// the loop rather than inside it, so a restart can still be under way when the
/// loop lets go — and the record it would then write is this driver's, put back
/// over whatever the run's next holder, or an operator readying the run for one,
/// wrote since. See [`ObserverWatch::letting_go`].
struct ObserverWatch<'a> {
    paths: &'a RunPaths,
    /// The run's launch record, as this driver holds it.
    record: LaunchRecord,
    /// Whether this driver still holds the run, behind the one lock both a write
    /// of the record and the loop letting go take — so a write is either over
    /// before the loop lets go, or never made.
    holding: Arc<Mutex<bool>>,
    /// The plan's goal, which is the only thing besides the run id that reaches
    /// the observer's task.
    goal: Option<String>,
    /// Where a replacement's envelopes go — the promise the driver that opened
    /// this watch made about itself. See [`launch_graph`].
    output: agentgraph::GraphOutput<'a>,
    /// The bound, and how much of it has been spent.
    limit: u32,
    restarted: u32,
    /// Whether this driver has said that an observer stopped as it let go, so a
    /// watch polling through the release says it once.
    said_let_go: bool,
    /// What this driver last said about a restart lock it could not take — a
    /// stop holding it, or why it could not be taken — so a watch polling
    /// through either says each once.
    said_held: Option<String>,
}

/// Whether a watch may restart an observer now, as the run's restart lock says.
enum RestartHold {
    /// It may: the lock, held until the restart is recorded.
    Free(std::fs::File),
    /// It may not: a `stop` of the run holds the lock.
    Stopping,
    /// It may not: the lock could not be opened or taken, so nothing says a
    /// stop is not under way.
    Unreadable(std::io::Error),
}

/// What a watch did about an observer that stopped watching the run.
enum Stopped {
    /// Another is watching it now.
    Restarted,
    /// None, because the loop is letting go of the run and the record is no
    /// longer this driver's to move.
    LettingGo,
    /// None yet, because the run's restart lock is not this watch's to take: a
    /// `stop` holds it, and ends this driver, or it cannot be taken at all, and
    /// nothing says a stop is not under way. An observer started either way
    /// could be one a stop had already looked past. Asked again at the next
    /// look, so a stop that refused and let go — or a lock that can be taken
    /// again — leaves the run watched again.
    Held,
    /// None, and nothing this driver runs will start another.
    Over,
}

impl<'a> ObserverWatch<'a> {
    /// The watch a driver opens over the observer it has just launched.
    fn of(
        paths: &'a RunPaths,
        record: LaunchRecord,
        goal: Option<String>,
        output: agentgraph::GraphOutput<'a>,
    ) -> Self {
        // Made now, while the run's directory is surely writable, so a restart
        // has a lock to take after it no longer is. One that cannot be made is
        // said now and again by the first restart it holds back.
        if let Err(error) = observer_restart_lock(paths) {
            eprintln!(
                "onepipeline: run '{}': {OBSERVER_RESTART_LOCK_FILE} cannot be made ({error}); \
                 no observer is restarted until it can",
                paths.run
            );
        }
        Self {
            paths,
            record,
            holding: Arc::new(Mutex::new(true)),
            goal,
            output,
            limit: observer_restart_limit(),
            restarted: 0,
            said_let_go: false,
            said_held: None,
        }
    }

    /// Answer an observer that has stopped watching the run.
    ///
    /// A restart writes the record, so one is asked for only while this driver
    /// holds the run; [`Self::restart`] says what becomes of one the loop lets go
    /// of while it is under way.
    fn stopped(&mut self, observer: &mut agentgraph::GraphRun) -> Stopped {
        // Test failpoint only, and nothing at all where its variable is unset: a
        // journey holds the first observer this watch sees stop here, so where
        // its restart lands against a `stop` is the journey's order.
        static MET: AtomicBool = AtomicBool::new(false);
        if !MET.swap(true, Ordering::SeqCst) {
            let _ = crate::ordering::meet(OBSERVER_SETTLED_GATE_ENV);
        }
        if !self.holds() {
            // Still said as a stop, because it is one: a run that settles before
            // its watch next looks — an observer refused at once does — has its
            // observer stop inside this window, and its reader is owed the stop.
            if !self.said_let_go {
                self.said_let_go = true;
                eprintln!(
                    "onepipeline: the observer graph for '{}' has stopped watching as this \
                     driver let go of the run; its next driver starts its own",
                    self.paths.run
                );
            }
            return Stopped::LettingGo;
        }
        // Held across the restart, record write included, so a stop that takes
        // it next reads the graph run this restart recorded and ends that one.
        let _restarts = match self.restart_hold() {
            RestartHold::Free(file) => {
                self.said_held = None;
                file
            }
            RestartHold::Stopping => {
                self.say_held(format!(
                    "the observer graph for '{}' has stopped watching while the run is being \
                     stopped; no other is started",
                    self.paths.run
                ));
                return Stopped::Held;
            }
            RestartHold::Unreadable(error) => {
                self.say_held(format!(
                    "the observer graph for '{}' has stopped watching and no other is started: \
                     {} cannot be taken ({error}), so nothing says a stop is not under way; \
                     it is asked again while the run is driven",
                    self.paths.run,
                    self.paths.dir.join(OBSERVER_RESTART_LOCK_FILE).display()
                ));
                return Stopped::Held;
            }
        };
        observer_stopped_watching(&self.paths.run);
        match self.restart(observer) {
            Some(()) => Stopped::Restarted,
            None => Stopped::Over,
        }
    }

    /// Take the run's restart lock for one restart — see
    /// [`hold_observer_restarts`].
    fn restart_hold(&self) -> RestartHold {
        let file = match observer_restart_lock(self.paths) {
            Ok(file) => file,
            Err(error) => return RestartHold::Unreadable(error),
        };
        match file.try_lock() {
            Ok(()) => RestartHold::Free(file),
            Err(std::fs::TryLockError::WouldBlock) => RestartHold::Stopping,
            Err(std::fs::TryLockError::Error(error)) => RestartHold::Unreadable(error),
        }
    }

    /// Say why no observer was restarted, once for as long as the reason holds.
    fn say_held(&mut self, why: String) {
        if self.said_held.as_deref() != Some(why.as_str()) {
            eprintln!("onepipeline: {why}");
            self.said_held = Some(why);
        }
    }

    /// What the loop calls the moment it starts letting go of the run — see
    /// [`engine::drive_holding`] — after which this watch writes nothing more.
    ///
    /// It waits out a write already under way, so that write lands while the run
    /// is still this driver's, before anything says the run is let go of.
    fn letting_go(&self) -> impl Fn() + Send + Sync + 'static {
        let holding = Arc::clone(&self.holding);
        move || *holding.lock().unwrap_or_else(PoisonError::into_inner) = false
    }

    /// Whether the run is still this driver's to write.
    fn holds(&self) -> bool {
        *self.holding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start another observer in place of the one that has stopped.
    ///
    /// `Some` where the run is being watched again — the handle is replaced in
    /// place, so a caller that relays what an observer says wires itself to the
    /// graph now in it. `None` where nothing will start another, and the launch
    /// record then says why, unless restarting was switched off in the first
    /// place.
    fn restart(&mut self, observer: &mut agentgraph::GraphRun) -> Option<()> {
        // Restarting switched off, which is a run's operator saying they would
        // rather be told and intervene. Nothing is recorded for it: the record
        // says why *a driver that restarts observers* stopped, and a driver that
        // was never going to restart has nothing to say beyond the sentence it
        // has already put on its log — leaving the verdict to the liveness probe
        // every build before this answered with.
        if self.limit == 0 {
            return None;
        }
        // A driver that has let go of the run has nothing to keep watched, and no
        // claim to record one under.
        if !self.holds() {
            return None;
        }
        if self.restarted >= self.limit {
            return self.gave_out(format!(
                "this driver's bound of {} restart(s) is spent; take the run over to start \
                 another: onepipeline adopt {}",
                self.limit, self.paths.run
            ));
        }
        let started =
            match launch_graph(self.paths, &self.record, self.goal.as_deref(), self.output) {
                Ok(started) => started,
                // The launcher already refuses a graph that would not start, so this
                // is that refusal rather than a guess: one attempt, reported, and no
                // more. Retrying a graph that cannot run buys nothing and hides the
                // reason under the next attempt's.
                Err(error) => return self.gave_out(format!("it would not start again: {error}")),
            };
        self.restarted += 1;
        self.record.watched_by(
            started
                .run_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
        );
        // Let go of while the graph was starting: it watches a run this driver
        // no longer drives, and nothing names it, so it is ended here.
        if !self.write_down() {
            started.cancel();
            return None;
        }
        eprintln!(
            "onepipeline: started another observer graph for '{}' ({} of {} restart(s))",
            self.paths.run, self.restarted, self.limit
        );
        *observer = started;
        Some(())
    }

    /// Record that nothing is starting this run's observer again, and why.
    ///
    /// Always `None`, so the one call site reads as the answer it is: this watch
    /// is over, and the reason is now on the record every view reads.
    fn gave_out(&mut self, reason: String) -> Option<()> {
        eprintln!(
            "onepipeline: no observer graph is watching '{}': {reason}",
            self.paths.run
        );
        self.record.observer_ending = reason;
        let _ = self.write_down();
        None
    }

    /// Put what this watch has just recorded onto the run.
    ///
    /// Best effort, and the same answer either way: a record this driver could
    /// not write leaves a later `next` addressing the clocks of a graph that
    /// is gone, or a view reading a watch that is over as one still going. Both
    /// are worth saying out loud on the driver's own log, and neither is worth
    /// ending a working observer over.
    ///
    /// Nothing at all once the driver has let go of the run: the record is no
    /// longer this process's to write, and `false` says so. The lock is held
    /// across the write, which is what holds the loop's letting go until it is
    /// on disk.
    #[must_use]
    fn write_down(&self) -> bool {
        let holding = self.holding.lock().unwrap_or_else(PoisonError::into_inner);
        if !*holding {
            return false;
        }
        if let Err(error) = ledger::write_json(&self.paths.launch(), &self.record) {
            eprintln!(
                "onepipeline: could not record what is watching '{}': {error}",
                self.paths.run
            );
        }
        true
    }
}

/// The run and node this process was started inside, where they are of another run under
/// `root`. Anything else the environment names is stale or foreign, and is no launcher.
fn launching_run(root: &Path, starting: &str) -> Option<ledger::LaunchedBy> {
    let run_id = crate::ask::named_run()?.as_str().to_owned();
    (run_id != starting
        && ledger::is_valid_run_id(&run_id)
        && RunPaths::under(root, &run_id).launch().is_file())
    .then(|| ledger::LaunchedBy {
        run_id,
        node_id: std::env::var(crate::dispatchenv::NODE_ID_ENV)
            .ok()
            .filter(|node| !node.trim().is_empty()),
    })
}

/// The run's pointer file, absolute, as the launch record retains it and the
/// engine names it to every launch.
///
/// Absolute here for the reason the executor makes the runs root absolute: a
/// dispatch does not run where this process was started, and the default root
/// is the relative `runs`. A resolution that fails — this process's own working
/// directory unreadable — is refused rather than recorded relative.
fn sessions_file(paths: &RunPaths) -> Result<PathBuf> {
    let file = paths.oneharness_sessions();
    std::path::absolute(&file).map_err(|source| Error::Ledger { path: file, source })
}

/// Start the dag-scope graph that **observes** the run.
///
/// `output` is the launcher's promise about itself: an attaching launcher stays
/// and relays what the observer produces, and a detaching one is about to exit,
/// so the observer is given a file instead of a pipe whose reader is going away.
///
/// The directory comes from the **record** rather than from this process, which
/// is what makes `start` and `adopt` name the same place for one run: an
/// adoption runs wherever the operator happened to be, and the run's members
/// must not move with it. See [`LaunchRecord::dir`].
///
/// `goal` is the plan's, and it is the only thing besides the run id that
/// reaches the graph's task — see [`run_description`] for why that is all of it.
fn launch_graph(
    paths: &RunPaths,
    record: &LaunchRecord,
    goal: Option<&str>,
    output: agentgraph::GraphOutput<'_>,
) -> Result<agentgraph::GraphRun> {
    let task = run_description(&paths.run, goal);
    let mut env = vec![
        (agentgraph::RUN_ID_ENV.to_string(), paths.run.clone()),
        (
            ledger::RUNS_DIR_ENV.to_string(),
            ledger::runs_root().to_string_lossy().into_owned(),
        ),
    ];
    // A driver started from another run's node inherits that node's id, which is no node of
    // this run. Blank, because a launch's pairs can set a variable and not remove one.
    if std::env::var_os(crate::dispatchenv::NODE_ID_ENV).is_some() {
        env.push((crate::dispatchenv::NODE_ID_ENV.to_string(), String::new()));
    }
    // The run's history stamp, under the observer's own scope: the observer
    // graph is a launch this run starts, so what runs under it is visible the
    // way a node's dispatch is. What it inherits is this process's own
    // environment — no hook runs before the observer — and the merge keeps
    // every key of it that is not the engine's. Exported process-wide with the
    // pairs above, and safe there for the reason the executor's are not: one
    // driver starts one observer, a restart composes the same value, and a
    // node's launch re-composes the label set from what it inherits, so the
    // observer's scope word never reaches a node's session.
    let stamp = crate::agents::Stamp {
        run: &paths.run,
        project: (!record.project.is_empty()).then_some(record.project.as_str()),
        launched: crate::agents::Launched::Observer,
    };
    env.extend(crate::agents::overlay(
        paths,
        crate::agents::inherited_labels()?.as_deref(),
        &stamp,
    )?);
    // And its GitHub usage labels, with the run's flow: exported with the rest, which is why
    // the driver's own requests carry a scope of their own (`crate::usage::DRIVER_SCOPE`).
    env.extend(crate::usage::dispatch_env(&stamp, record));
    let journal_to_follow = std::path::absolute(paths.journal())
        .map_err(|error| Error::Invalid(format!("the run's journal has no path: {error}")))?;
    let mut launched = agentgraph::GraphRun::start(&agentgraph::Launch {
        continues: None,
        graph: &record.graph,
        task: &task,
        dir: &recorded_dir(record)?,
        labels: &journal::labels(&paths.run, None),
        env: &env,
        // Every pair is the run's, and one driver drives one run, so one
        // process-wide copy is this launch's own answer as well as everyone
        // else's — which is what lets the observer stay in the driver.
        environment: agentgraph::Environment::Shared,
        sets: &record.dag_sets,
        // The observer graph is an `oneagentgraph` launch this run starts, so
        // the run's own say over that source reaches it like any other: the
        // launch is what does not relay, rather than this process reading the
        // firehose and dropping most of it.
        filter: record.filters.agentgraph.as_ref(),
        // The run's own journal, at every launch, restart and adoption: what lets
        // a clock's own `reset_on` restart on this engine's records with no signal
        // from here. Absolute because the graph may run from another directory
        // than the one `ONEPIPELINE_RUNS_DIR` was named relative to.
        follow_events: Some(&journal_to_follow),
        output,
        // Nothing here waits for the terminal envelope: a launcher is the one
        // caller that never waits for what it started, and what a driver asks
        // afterwards is whether the graph is gone — off the process it retained,
        // and off the record `views::observer_liveness` reads. So this launch
        // owes both of those the ending in its record before either may say it
        // has stopped watching.
        ending: agentgraph::Ending::Recorded,
    })?;
    // A launcher is the one caller that never waits for what it started, so a
    // graph that refused this launch would otherwise be reported as a running
    // observer — an exit 0 and a pid for a process that is already gone.
    launched.confirm_started()?;
    Ok(launched)
}

/// What the run is, for the one `--task` the observer graph is launched with.
///
/// **Role-neutral on purpose:** `oneagentgraph` hands this to every member of
/// the graph carrying none of its own, so a role stated here is stated to
/// members whose job is not the driver's — and the shipped example's scheduled
/// member once acted on one. Which member drives is the consuming graph's to
/// say, in that member's persona or in its own `task` composed from `{task}`,
/// which expands to this text from graph schema
/// [`FIRST_TASK_TOKEN_VERSION`](oneagentgraph::config::FIRST_TASK_TOKEN_VERSION)
/// onwards.
fn run_description(run: &str, goal: Option<&str>) -> String {
    // A goal that is here has words in it: [`graph::validate`] refuses one whose
    // text is blank, so the only case to answer for is a plan that stated none.
    let goal = goal.unwrap_or(crate::plan::NO_GOAL);
    format!("onepipeline run `{run}`.\n\nGoal: {goal}")
}

/// How an attach ended.
///
/// **Settled** is a property of the run: it is no longer advancing on its own,
/// so the next move is the planner's. Deliberately neither "the graph finished"
/// — the loop returns while independent branches may still have been dispatched
/// — nor "the observer exited", which says nothing about the run at all.
///
/// Published as `verbs::Settlement`: it is what an attached adoption answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    /// The graph completed successfully.
    Complete,
    /// A **blocking** decision point is outstanding and nothing else can move:
    /// the run will not advance until a reply or an attestation clears it.
    AwaitingPlanner,
    /// Nothing is driving the run.
    Unattended,
}

impl Settlement {
    /// The word the settlement line spells.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::AwaitingPlanner => "awaiting-planner",
            Self::Unattended => "unattended",
        }
    }

    /// The status an attached launch or adoption exits with.
    pub fn exit_code(self) -> i32 {
        match self {
            // Exits non-zero because it is the state a planner must intervene
            // in, and because a launch that parked reads exactly like one that
            // is merely quiet to anyone who is not watching the stream.
            Self::Unattended => EXIT_NOTHING_DRIVING,
            _ => EXIT_SUCCESS,
        }
    }

    /// The line an attached launch or adoption prints once the run has settled.
    pub(crate) fn line(self, run: &str) -> String {
        self.line_giving_up(run, &[])
    }

    /// That line, naming every cross-run dependency the driver let go of the run
    /// without — `gave_up_on`, as its `driver-exited` carries it — and omitting the
    /// key where there is none, so the line is otherwise exactly what it was.
    pub(crate) fn line_giving_up(
        self,
        run: &str,
        gave_up_on: &[crate::payload::GaveUpOn],
    ) -> String {
        let mut line = json!({"run_id": run, "settlement": self.as_str()});
        if !gave_up_on.is_empty() {
            line["gave_up_on"] = json!(gave_up_on);
        }
        line.to_string()
    }
}

/// Relay one observer graph's envelopes to the attach loop.
///
/// One relay per graph run, because a `GraphRun` hands its stream over once:
/// the observer an attach opens with and every replacement started after it each
/// get their own, all feeding the one channel the loop drains — so the merged
/// store holds what *this run's* observer said rather than what its first one
/// said.
///
fn relay_observer(
    paths: &RunPaths,
    run: &mut agentgraph::GraphRun,
    tx: std::sync::mpsc::Sender<crate::event::Envelope>,
) -> Result<()> {
    let events = run.events();
    std::thread::Builder::new()
        .name(format!("attach-{}", paths.run))
        .spawn(move || {
            for envelope in events.flatten() {
                if tx.send(envelope).is_err() {
                    return;
                }
            }
        })
        .map(|_| ())
        .map_err(|e| Error::Invalid(format!("cannot start the attach relay: {e}")))
}

/// Put one envelope the observer emitted in the run's journal — all but a
/// heartbeat, which no reader asks of the journal any more: an observer member's
/// beat is not a dispatch member's, and `liveness.json` keeps only those (see
/// [`crate::heartbeat`]).
fn relay_observed(
    paths: &RunPaths,
    journal: &mut Journal,
    envelope: &crate::event::Envelope,
) -> Result<()> {
    if crate::heartbeat::is_heartbeat(envelope) {
        crate::heartbeat::beat(paths, envelope);
        return Ok(());
    }
    journal.relay(envelope)
}

/// Run the engine loop in this process and stream the run until it settles.
///
/// The loop runs on a thread of its own so this one can render. Reading it
/// inline would make the attach silent for the whole run, which is the opposite
/// of the streaming contract: surfaces and events reach the operator as they
/// occur.
///
/// The loop is what decides when to stop. It waits out every decision point that
/// still has work running beside it — an `attest` or a `reply` arriving then
/// resumes the paused subtree inside the running loop, with no external driver
/// action — and returns when the graph is terminal or when nothing at all can
/// move without the channel. Only then does this return.
///
/// `said` is told the settlement the moment it is decided and before any run-end
/// hook fires, which is when an attached launch prints it: nothing a hook does —
/// however it ends, and whatever it launches — can change the settlement, and a
/// caller reading it should not wait out the hook to learn it.
fn attach(
    paths: &RunPaths,
    observer: Option<&mut agentgraph::GraphRun>,
    watch: &mut ObserverWatch<'_>,
    lock: ledger::OwnershipLock,
    said: &mut dyn FnMut(Settlement, &[crate::payload::GaveUpOn]),
) -> Result<Settlement> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watched = observer;
    // The sender is kept as well as given away, because a restart needs one for
    // the observer it starts: what an attach relays into the merged store is
    // whichever graph is watching now, not the one this launch happened to open
    // with. It is released the moment nothing will start another, so the drain
    // below still ends on the relay closing rather than on its whole grace.
    let mut relay = Some(tx.clone());
    match watched.as_deref_mut() {
        Some(run) => relay_observer(paths, run, tx)?,
        // No observer to hand it to, so it goes now: held here, it would be a
        // writing handle the drain waits its whole grace for.
        None => drop(tx),
    }
    // The run's fold, kept current from what its journal appends, and the byte the
    // stream has printed up to: each record is read once, as it arrives, and the
    // history in front of the run's checkpoint — folded already, and on a long run
    // most of the store — is never read for a line. A record relayed late is printed
    // when it arrives, rather than among lines already printed.
    let mut projected =
        crate::checkpoint::Projected::open_with(paths, crate::checkpoint::Persist::No);
    let mut printed_to = projected.covered_bytes();
    let mut headed = false;
    // How long the journal was when the run was last read, so it is read again
    // only once it has grown.
    let mut read_at: Option<u64> = None;
    let mut observer_gone = false;
    let mut journal = Journal::open(paths);
    // What the observer's stream says about its members' identity chains, for
    // the one death that is raised rather than only relayed. See
    // [`report_a_stopped_chain`].
    let mut chains = engine::ChainRecords::default();
    // Held for the whole stream, on the thread that renders it: see
    // [`views::StreamReads`] for what it carries and when it lets go.
    let carried = views::StreamReads::begin(&paths.run);

    let driving = paths.clone();
    let letting_go = watch.letting_go();
    let engine = std::thread::Builder::new()
        .name(format!("engine-{}", paths.run))
        .spawn(move || {
            // One span for the whole loop, so a profile's engine thread accounts for
            // its wall: what no span inside it names is this span's own time.
            let driven = crate::spans::within("engine:drive", || {
                engine::drive_holding(&driving, lock, &letting_go, engine::OnDecision::LetGo)
            });
            // The same window as a detached driver's, held where a journey asks:
            // the run is let go of and the loop below is still watching it.
            if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_LET_GO_GATE") {
                eprintln!("onepipeline: {error}");
            }
            driven
        })
        .map_err(|e| Error::Invalid(format!("cannot start the engine loop: {e}")))?;

    loop {
        // Everything the observer emits joins the merged store, so an attach and
        // a later replay see the same stream.
        while let Ok(envelope) = rx.try_recv() {
            relay_observed(paths, &mut journal, &envelope)?;
            report_a_stopped_chain(paths, &mut journal, &mut chains, &envelope)?;
        }

        // Asked *before* the state is read, so the two cannot disagree in the
        // one direction that matters: the state is then at least as new as the
        // proof that the loop has stopped, and a run its own loop finished
        // settles as the `complete` it is rather than as an `unattended` this
        // loop merely looked at too early.
        // Reaped rather than merely probed: an observer nobody waits on stays a
        // zombie, and a zombie answers a liveness probe as alive. Said each time
        // one goes, so a graph that stopped watching a live run is visible to
        // the operator reading the stream — and then another is started, because
        // an attached run is being driven exactly as a detached one is and an
        // unwatched run is the same failure either way.
        if let Some(run) = watched.as_deref_mut() {
            if run.has_exited() && !observer_gone {
                match watch.stopped(run) {
                    // Whatever the replacement says is still the run's, so it is
                    // relayed like its predecessor's. The sender is here to be
                    // cloned: it is released only once the loop has finished, and
                    // a finished loop starts no observer to relay.
                    Stopped::Restarted => {
                        if let Some(tx) = relay.as_ref() {
                            relay_observer(paths, run, tx.clone())?;
                        }
                    }
                    Stopped::LettingGo | Stopped::Held => {}
                    Stopped::Over => observer_gone = true,
                }
            }
        }

        let concluded = engine.is_finished();
        if concluded {
            // Nothing will start another observer for a run whose loop has
            // finished, so the sender kept for one is released here: the drain
            // below is waiting for every writing handle to close, and one held
            // for a relaunch that will never happen is one that never closes.
            relay = None;
            // Test failpoint only, and nothing at all where its variable is
            // unset: a journey holds the loop here, with the engine finished and
            // the observer not yet seen to stop, to let the observer end in the
            // window the check at the top of this loop has already passed.
            if let Err(error) = crate::ordering::meet(ATTACH_CONCLUDED_GATE_ENV) {
                eprintln!("onepipeline: {error}");
            }
            // The observer's last envelopes are still in flight between the
            // relay thread and this one. Collecting them before the settlement
            // is what makes the merged store the whole of what it said.
            let deadline = std::time::Instant::now() + DRAIN_GRACE;
            let mut stream_ended = false;
            while std::time::Instant::now() < deadline {
                match rx.recv_timeout(ATTACH_POLL) {
                    Ok(envelope) => {
                        relay_observed(paths, &mut journal, &envelope)?;
                        report_a_stopped_chain(paths, &mut journal, &mut chains, &envelope)?;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        stream_ended = true;
                        break;
                    }
                }
            }
            // An observer that stopped on its own as the loop finished — one
            // refused at once, on a run that settles in less time than the
            // refusal takes — stopped after the check above last looked, and its
            // reader is owed that stop as much as one the check saw. A stream
            // that has ended is a graph that is ending, so its exit is waited
            // for within what is left of the grace: a process closes its output
            // before it can be reaped. Asked only of a driver that has let go,
            // so nothing is restarted for a run whose loop has finished.
            if let Some(run) = watched.as_deref_mut() {
                if !observer_gone && !watch.holds() {
                    while stream_ended && !run.has_exited() && std::time::Instant::now() < deadline
                    {
                        std::thread::sleep(ATTACH_POLL);
                    }
                    if run.has_exited() {
                        let _ = watch.stopped(run);
                    }
                }
            }
        }

        // Read only when there is something new in it. Every line this prints is
        // a record of the journal, so a journal that has not grown has nothing to
        // print — and reading the run folds its store past the checkpoint, which
        // every twentieth of a second for the whole of a run is a cost that grows
        // with how long the run takes rather than with what it records. On a
        // loaded host that was most of what the driving process folded. A loop
        // that has concluded is read regardless: its settlement is read off it.
        let length = std::fs::metadata(paths.journal()).map_or(0, |about| about.len());
        if !concluded && read_at == Some(length) {
            std::thread::sleep(ATTACH_POLL);
            continue;
        }
        read_at = Some(length);
        projected.refresh(paths);
        let appended = journal::finished_records_from(&paths.journal(), printed_to);
        printed_to += appended.iter().map(|(_, bytes)| bytes).sum::<u64>();
        let mut arrived: Vec<crate::event::Envelope> = appended
            .into_iter()
            .filter_map(|(event, _)| event)
            .collect();
        journal::merge_order(&mut arrived);
        let view = RunView::of_state(paths, (*projected).clone())?;
        // The stream is progress for a person; the settlement below is the one
        // record a caller parses. Keeping them on separate descriptors is what
        // lets a script read `stdout` as JSON while a terminal still follows
        // the run.
        // Unfiltered: an attached launch is streaming its own run's progress to
        // the person who started it, and a profile is what a *reader* of a run
        // chooses. There is nobody else here to have chosen one.
        let unfiltered = EventFilter::default();
        let fresh: Vec<_> = arrived
            .iter()
            .filter(|event| unfiltered.matches(event))
            .collect();
        // See `StreamReads::before_render` for what the render about to be made of
        // these records carries from the last one.
        carried.before_render(&paths.run, &fresh, concluded);
        if !fresh.is_empty() || !headed {
            let rendered = views::monitor_shown(&view, fresh);
            for line in rendered.lines().skip(usize::from(headed)) {
                eprintln!("{line}");
            }
            headed = true;
        }

        if concluded {
            // The observer has nothing left to observe — stopped **before** the
            // loop's own verdict is unwrapped, because that verdict may be a
            // refusal, and a launch that returned one having left a graph
            // running would leave an agent working on a run nobody is driving.
            // Waited for, because this process is about to exit and the graph's
            // reaper is one of its threads: see [`agentgraph::GraphRun::stop`].
            if let Some(run) = watched.as_deref_mut() {
                observer_let_go(&paths.run, run);
            }
            // Whatever the loop reported is this launch's failure to report: a
            // lock it could not take, a ledger it could not read.
            let driven = engine.join().map_err(|_| {
                Error::Invalid(format!("the engine loop for '{}' panicked", paths.run))
            })??;
            // The authoritative final summary write, with the engine joined above
            // and the observer relay drained before it — so every appender has made
            // its last append. See [`crate::summary::seal`].
            // llmlint: ignore[changed_behavior_has_e2e] what the seal writes is held by
            // `summary::tests::the_seal_leaves_a_document_current_for_the_journal_as_it_stands`,
            // which fails without it; that no offline closeout leaves a document for it to
            // repair is what twenty-three driven settlements across the measured shape
            // showed, so no journey can fail on this call — it covers the write-ordering race
            // between two maintainers over one journal, which nothing can stage on purpose.
            crate::summary::seal(paths);
            let settlement = driven.settlement;
            said(settlement, &driven.gave_up_on);
            // After the settlement is decided and said, so nothing a hook does —
            // however it ends, and whatever it launches — can change either.
            if driven.departure == engine::Departure::Released {
                crate::hooks::at_let_go(paths, crate::hooks::Relay::Stderr);
            }
            return Ok(settlement);
        }
        std::thread::sleep(ATTACH_POLL);
    }
}

/// How a run that has stopped advancing settled.
///
/// Re-derived from the graph and the channel rather than from any round state:
/// what makes a run `awaiting-planner` is an outstanding **decision point** —
/// a ready human action, or a blocking surface nobody has answered.
///
/// Asked by the driver itself, of the state it holds, as it lets go: the word an
/// attached launch prints and the word its `driver-exited` record carries are
/// this one answer.
pub(crate) fn settled(state: &crate::projection::RunState, paths: &RunPaths) -> Settlement {
    let statuses = state.statuses();
    if !statuses.is_empty() && graph::state_of(&statuses) == GraphState::Complete {
        return Settlement::Complete;
    }
    // A *non-blocking* surface is deliberately not `awaiting-planner`: it is a
    // report, and it holds nothing back.
    if views::decision_outstanding(state, paths) {
        return Settlement::AwaitingPlanner;
    }
    Settlement::Unattended
}

/// `onepipeline adopt --detach`: validate, displace the undriven driver, and hand
/// the run to the program `retain` names.
///
/// An explicit budget is persisted under the ownership lock before spawning.
/// The process that will drive the run then takes the lock, bumps the adoption,
/// and names itself — one writer of each. Until that driver claims it, the run
/// remains undriven and adoptable again. A launcher that claimed on the driver's behalf would
/// instead be publishing its own pid for a run it is about to walk away from.
///
/// Answers the retained driver's pid once it has claimed the run.
pub(crate) fn adopt_detached(
    paths: &RunPaths,
    retain: &crate::verbs::Retain,
    budget: Option<u64>,
) -> Result<u32> {
    validate_and_displace_for_adoption(paths)?;
    if let Some(budget) = budget {
        let _lock = engine::claim(paths)?;
        let mut record: LaunchRecord = ledger::read_json(&paths.launch())?;
        record.writeback_item_budget = budget;
        ledger::write_json(&paths.launch(), &record)?;
    }
    let mut driver = retain_driver(paths, retain)?;
    let pid = driver.id();
    confirm_driving(paths, &mut driver)?;
    Ok(pid)
}

/// `onepipeline adopt`: validate, displace the undriven driver, and drive the run
/// in this process until it settles.
///
/// Adoption keeps the run id, journal, and ledger. An explicit budget replaces
/// the recorded allowance before this driver projects anything. `said` is told
/// the settlement as [`attach`] says it.
pub(crate) fn adopt_attached(
    paths: &RunPaths,
    budget: Option<u64>,
    said: &mut dyn FnMut(Settlement, &[crate::payload::GaveUpOn]),
) -> Result<Settlement> {
    let (mut record, view) = validate_and_displace_for_adoption(paths)?;

    // And the lock decides, before anything is written: an adoption that
    // recorded itself and *then* lost the race would leave the record naming
    // this process while the driver that won carried on.
    let lock = engine::claim(paths)?;

    if let Some(budget) = budget {
        record.writeback_item_budget = budget;
    }
    take_the_run_over(paths, &mut record)?;
    ledger::write_json(&paths.launch(), &record)?;
    report_and_journal_adoption(paths, &record, &view)?;

    // Relayed: an adoption attaches, so this process stays to read it. The goal
    // comes off the run's own projected plan rather than off the project the
    // launch named: a run whose graph the planner has edited since is still the
    // run this driver is adopting, and that project may have moved on or gone.
    //
    // The observer only, and only when the run was launched with one: what
    // adoption is *for* is the loop below, which this process runs itself. A
    // fresh observer is a fresh graph run with an id of its own, and the
    // clocks are addressed by that id — so [`observe`] is what records it,
    // exactly as it does for a launch, and the run names what is watching it now
    // rather than the graph that died.
    let goal = view
        .state
        .plan
        .as_ref()
        .and_then(|plan| plan.goal.as_ref())
        .map(|goal| goal.text.clone());
    let output = agentgraph::GraphOutput::Relayed;
    let mut observer = observe(paths, &mut record, goal.as_deref(), output)?;
    ledger::write_json(&paths.launch(), &record)?;
    let mut watch = ObserverWatch::of(paths, record, goal, output);
    // An adoption resumes the graph exactly where the journal left it, including
    // mid-decision: the fold reconstructs the outstanding decision points from
    // the settlements that produced them, so a subtree that was paused stays
    // paused and is released by the same `attest` it always was.
    let settlement = attach(paths, observer.as_mut(), &mut watch, lock, said)?;
    // Returned on a decision, as an attached launch returns: the run is handed to a retained
    // driver that waits on it.
    if settlement == Settlement::AwaitingPlanner {
        hand_off_to_a_waiting_driver(paths);
    }
    Ok(settlement)
}

/// The checks every adoption makes before anything is written, and the parked
/// driver it ends.
///
/// Both launch paths refuse for the same reasons and refuse **here**, in the
/// process the operator is watching: a detaching adoption that left them to the
/// driver it retains would answer "not yours" and "still being driven" through a
/// log file nobody is reading.
///
/// The view is the one the liveness verdict was read off, and it is what the
/// adoption goes on to say the dead driver abandoned — the same read, so the two
/// cannot disagree about the run they are describing.
fn validate_and_displace_for_adoption(paths: &RunPaths) -> Result<(LaunchRecord, RunView)> {
    let session = sys::launching_session();
    let record: LaunchRecord = ledger::read_json(&paths.launch())?;

    // Ownership is the same rule `stop` keeps, including `unknown` never being
    // yours.
    if !record.owned_by(&session) {
        return Err(Error::NotOwned {
            run: paths.run.clone(),
            owner: record.owner_label(&session),
        });
    }
    // The verdict and the adoption's record are read off the run's state alone, so
    // it is resumed from the checkpoint rather than read from the run's history.
    let view = RunView::open_current(paths)?;
    // A `PARKED` run is refused here with an `ACTIVE` one: its driver is alive and
    // only quiet, and taking the run over would end that live work.
    let liveness = view.liveness();
    if !liveness.is_undriven() {
        let driver = record
            .driver_pid()
            .map_or_else(String::new, |pid| format!(" by driver pid {pid}"));
        return Err(Error::Refused(format!(
            "run '{}' is still being driven{driver} ({}); end it with `onepipeline stop {}` \
             first",
            paths.run,
            liveness.as_str(),
            paths.run
        )));
    }
    // C6b over the graph this adoption would drive, before anything is written.
    // A node settled `done` is never dispatched again, so refusing the run over
    // one would strand finished work and protect nothing; every other node — a
    // failed or cancelled one included, which a retry or requeue re-dispatches
    // with its stored task — could still be dispatched, and is held to it.
    let statuses = view.state.statuses();
    for node in view.state.graph.iter() {
        if statuses.get(&node.id) != Some(&graph::NodeStatus::Done) {
            graph::check_criteria(node)?;
        }
    }
    // The loop this adoption is about to start is the run's single writer, so
    // taking the run over means the process that had it is gone. Only ever a
    // driver the verdict above already called undriven — proved over, or named by
    // a recorded stop — and never a live, quiet one, which was refused. A dead one
    // is signalled to no effect, which is the ordinary case.
    // Except a driver that let go of the run to fire its run-end hook: it holds
    // nothing, and the process it awaits that hook in is not one to end.
    if !views::let_go(
        record.recorded_host(),
        record.driver_pid(),
        view.state.let_go_by.as_ref(),
        paths,
    ) {
        displace_the_undriven_driver(&record);
    }
    Ok((record, view))
}

/// Count the adoption, claim the run for this process, and move the dead
/// driver's record aside.
///
/// Called only under the ownership lock, by the process that holds it — which
/// attached is the adopting launcher and detached is the driver it retained.
/// The copy is taken before the record is written, because what it preserves is
/// what the record said *before* this adoption: it is the first thing to read
/// after adopting, and truncating it would lose the account of the driver that
/// died.
fn take_the_run_over(paths: &RunPaths, record: &mut LaunchRecord) -> Result<()> {
    // An adoption is the deliberate decision to run this run again, and it is
    // the only thing that lifts a host shutdown's hold: until it happens the
    // run dispatches nothing, whatever survived the teardown.
    crate::shutdown::adopted(paths)?;
    record.adoptions += 1;
    record.driven_by_this_process();
    // A record an earlier build wrote names no pointer file; the dispatches
    // this adoption makes will write one, so the record says where from here.
    if record.oneharness_sessions.is_none() {
        record.oneharness_sessions = Some(sessions_file(paths)?);
    }
    let previous = paths
        .dir
        .join(format!("launch.pre-adopt-{}.json", record.adoptions));
    std::fs::copy(paths.launch(), &previous).map_err(|source| Error::Ledger {
        path: previous,
        source,
    })?;
    Ok(())
}

/// Say what the driver being replaced was in the middle of, on the run's own
/// journal and on this process's stderr.
///
/// Recorded with the adoption itself, because the fresh loop will dispatch these
/// nodes again and the session each one was working in is the only record of
/// where its commits are: named here, that branch is in the run's own account of
/// the adoption rather than only in a process that has exited.
fn report_and_journal_adoption(
    paths: &RunPaths,
    record: &LaunchRecord,
    view: &RunView,
) -> Result<()> {
    let abandoned = view.state.sessions_in_flight();
    for (node, session) in &abandoned {
        eprintln!(
            "onepipeline: '{node}' had a dispatch in flight; its work is on branch \
             '{}' in onevcs session {}, and the node is pinned there so the run \
             continues that branch rather than cutting a second one beside it",
            session.branch(),
            session.token().0
        );
    }
    let mut adopted = vec![
        ("adoption", json!(record.adoptions)),
        ("pid", json!(record.pid)),
        (journal::OWED_UNTIL_CLOSED, json!(true)),
    ];
    // Decided here, on the graph this adoption is about to drive, so the marker
    // is retired by the same record that says the run is being driven again —
    // before anything is dispatched.
    if crate::hooks::adoption_starts_epoch(&view.state, paths) {
        adopted.push((journal::ADOPTED_HOOK_EPOCH, json!(true)));
    }
    if !abandoned.is_empty() {
        adopted.push((
            journal::ADOPTED_ABANDONED,
            json!(abandoned
                .iter()
                .map(|(node, session)| json!({
                    "node": node,
                    "session": session.token().0,
                    "branch": session.branch().as_str(),
                }))
                .collect::<Vec<_>>()),
        ));
    }
    let mut journal = Journal::open(paths);
    journal.emit(
        journal::PipelineKind::DriverAdopted,
        journal::labels(&paths.run, None),
        journal::payload(&adopted),
    )?;
    raise_adoptions_that_never_complete(paths, &mut journal, &view.state)
}

/// Ask the linked onevcs whether each unsettled lifecycle node's release adoption can
/// still complete, and raise each rule that says it cannot as a non-blocking surface.
///
/// An adoption **refuses nothing**: the run is already under way, and refusing it would
/// strand every node of it because the host's configuration moved after launch. So the
/// planner is told — the node, the dependency, and onevcs's rule and reason — and the
/// run is driven exactly as before. An adoption onevcs could not answer about is a
/// notice on stderr.
fn raise_adoptions_that_never_complete(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &crate::projection::RunState,
) -> Result<()> {
    let statuses = state.statuses();
    let source = state.plan.clone().unwrap_or_else(|| Plan {
        schema_version: crate::plan::PLAN_SCHEMA_VERSION,
        goal: None,
        name: None,
        concurrency: state.graph.concurrency,
        tasks: Vec::new(),
        export_edges: Vec::new(),
    });
    let plan = state.graph.to_plan(&source);
    let asked = crate::adoptable::ask(&plan, |node| {
        // Every node the loop has not finished with for good: a held or drafted
        // completion still waits on its release, and a parked or blocked node can
        // still be released to run.
        statuses.get(&node.id).is_some_and(|status| {
            !matches!(
                status,
                graph::NodeStatus::Done
                    | graph::NodeStatus::Failed
                    | graph::NodeStatus::Skipped
                    | graph::NodeStatus::Cancelled
            )
        })
    });
    asked.report_unanswered();
    for refused in &asked.refused {
        eprintln!("onepipeline: run '{}': {}", paths.run, refused.line());
        engine::raise(
            paths,
            journal,
            crate::channel::Surface {
                domain: None,
                id: 0,
                kind: crate::channel::SurfaceKind::ADOPTION_NEVER_COMPLETES.into(),
                message: format!(
                    "node '{node}' waits on the release of its dependency '{dependency}', and \
                     onevcs says that adoption can never complete ({rule}): {reason}\n\
                     The run is driven on as it was; change the node's `{field}` (or what \
                     onevcs names above) with a `requeue` or a `retry` for it to complete.",
                    node = refused.node,
                    dependency = refused.dependency,
                    rule = refused.rule,
                    reason = refused.reason,
                    field = refused.field(),
                ),
                source: crate::channel::source::RECONCILER.into(),
                blocking: false,
                queued_at: sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: Some(refused.node.clone()),
                correlation: None,
                declined_ruling: None,
            },
        )?;
    }
    Ok(())
}

/// End a driver that holds a run nothing is driving, and wait for it to go.
///
/// The lock the engine loop takes is reclaimable only from a holder this host
/// can prove is gone, so an adoption that took its lock beside a driver a
/// recorded stop names, but which is still winding down, would lose the race.
/// The wait is bounded and answers nothing itself: whether the run may be taken
/// over is the **lock's** question, and a driver that outlasts this is answered
/// by the lock's own refusal, which names the pid still holding it.
fn displace_the_undriven_driver(record: &LaunchRecord) {
    if record.host != sys::hostname() {
        return;
    }
    // Read with the stamp, the way a stop reads it: a live pid the host has
    // since given to another process is a driver that is already gone, and the
    // signal below would land on a stranger's work. An unstamped or undescribed
    // live pid is still signalled, as it always was — the adoption's verdict
    // called it undriven, and that is the one case this displacement exists for.
    if sys::claim_on(record.pid, &record.started).is_over() {
        return;
    }
    eprintln!(
        "onepipeline: run '{}' is held by driver pid {}, which is not working; \
         ending it to adopt the run",
        record.run_id, record.pid
    );
    sys::stop(record.pid, sys::Stop::Politely);
    let deadline = Instant::now() + DRIVER_HANDOVER;
    while Instant::now() < deadline && sys::process_may_be_live(record.pid) {
        std::thread::sleep(ATTACH_POLL);
    }
}

/// `onepipeline stop`: end the run `session` is acting on, journal the stop, and
/// answer what the teardown established.
///
/// A run another session owns is refused with [`Error::NotOwned`] unless
/// `force`, and a forced stop journals the owner it overrode. Every teardown
/// that reached the run is journalled, and the answer says whether it was
/// **clean** — a run whose processes were not all reached is still running, and
/// [`verbs::Stopped::refusal`](crate::verbs::Stopped::refusal) is what the
/// binary says about that instead of a stop.
pub(crate) fn stop_run(
    paths: &RunPaths,
    session: &str,
    force: bool,
) -> Result<crate::verbs::Stopped> {
    let record: LaunchRecord = ledger::read_json(&paths.launch())?;
    let owner = record.owner_label(session);

    if !record.owned_by(session) {
        if !force {
            return Err(Error::NotOwned {
                run: paths.run.clone(),
                owner,
            });
        }
        // `--force` prints who owns it before it proceeds.
        eprintln!(
            "onepipeline: run '{}' belongs to {owner}; stopping it anyway",
            paths.run
        );
    }

    // Attempted before the record is written, so the record says what happened
    // rather than what was about to be tried — and refused before either, where
    // this build cannot establish what the run is running. Nothing is signalled
    // and no stop is recorded on that path: a run whose registry cannot be read
    // is one nobody can say is idle, and writing "stopped" over it would be the
    // same false completion this verb refuses everywhere else.
    //
    // The write-back is held still first, and stays held until the release below has read
    // what landed: a driver ended between an item landing and its baseline saying so leaves
    // that item claimed with nothing left to release it.
    let landing = crate::writeback::hold_landing(paths, &record);
    let teardown = terminate(paths, &record).map_err(|why| {
        Error::Refused(format!(
            "run '{}' was not stopped: this build cannot establish what it is running — {why}. \
             The run is untouched; nothing was signalled. Fix or remove the entry the path \
             above names and run `onepipeline stop {}` again",
            paths.run, paths.run
        ))
    })?;
    let established = established(teardown);
    let mut journal = Journal::open(paths);
    journal.emit(
        journal::PipelineKind::RunStopped,
        journal::labels(&paths.run, None),
        journal::payload(&[
            ("owner", json!(owner)),
            ("forced", json!(force)),
            (journal::STOP_TEARDOWN, json!(established)),
        ]),
    )?;
    // A stopped run's work will not run: the items holding it are retired.
    crate::human_items::runtime::run_ended(paths);
    let stopped = crate::verbs::Stopped {
        run: paths.run.clone(),
        owner,
        forced: force,
        teardown: established,
        // Deliberately neither `stopped: true` nor exit 0 for a teardown that
        // was not clean: a run whose processes were not all reached is still
        // running, and reporting that as a clean stop is the false completion
        // this refusal removes.
        clean: matches!(
            teardown,
            None | Some(sys::Teardown::Signalled) | Some(sys::Teardown::NothingToStop)
        ),
    };
    if !stopped.clean {
        return Ok(stopped);
    }
    // What the run claimed and never started is released now, because the driver the
    // signal ended took no closeout of its own. Best effort: it changes neither this
    // verb's answer nor its status.
    crate::writeback::release_stopped(paths, &record);
    drop(landing);
    // Only a clean teardown reaches here, after `run-stopped` is journaled, so a
    // hook changes neither this verb's answer nor its status.
    crate::hooks::at_stop(paths);
    Ok(stopped)
}

/// What one host's teardown established, as the journal records it.
///
/// Apart from [`stop_run`] because two verbs record one teardown — `stop`, and
/// the host shutdown, whose `host-shutdown` carries the word `run-stopped`
/// already carries. One mapping or two to drift, and a drifted one would have a
/// reader call the same outcome by two names.
pub(crate) fn established(teardown: Option<sys::Teardown>) -> journal::StopTeardown {
    match teardown {
        None => journal::StopTeardown::Elsewhere,
        Some(sys::Teardown::Signalled) => journal::StopTeardown::Signalled,
        Some(sys::Teardown::NothingToStop) => journal::StopTeardown::NothingToStop,
        Some(sys::Teardown::IdentityDeclined) => journal::StopTeardown::IdentityDeclined,
        Some(sys::Teardown::NotAttempted) => journal::StopTeardown::NotAttempted,
        Some(sys::Teardown::PartlySignalled) => journal::StopTeardown::PartlySignalled,
        // Unix-only, as the variant is: no Windows teardown establishes it.
        #[cfg(unix)]
        Some(sys::Teardown::Refused) => journal::StopTeardown::Refused,
    }
}

/// Ask everything driving this run on this host to stop, and watch it go.
///
/// Politely: a driver takes the ask first so it records its own abandonment
/// rather than vanishing. The host check is this caller's alone — a pid means
/// nothing across machines, and the ledger's records name which one each was
/// taken on.
///
/// `None` when nothing this run names is a process on this host, where nothing
/// was attempted and this host has nothing to promise either way.
///
/// A live pid no record can prove is **not** signalled and is not silently
/// dropped either: it downgrades what this promises, to `NotAttempted` where
/// nothing was signalled at all and to `PartlySignalled` where the rest of the
/// run was, so `stop` refuses rather than reporting a teardown over a process it
/// could not place. A teardown every process refused needs no downgrade — it
/// already says nothing was signalled and the run is still running — and keeps
/// its own answer. All three are what [`Aim::unproven`] exists to carry.
// llmlint: ignore-block[changed_behavior_has_e2e] every branch is driven end to end in
// `tests/e2e/driver.rs`, against real drivers and real dispatches: the proved claims and the
// stale record in `stopping_a_run_ends_the_tree_its_lock_names_when_the_record_names_a_dead_driver`,
// the reissued pid in `a_stop_never_signals_a_pid_the_host_has_given_to_another_process` and
// `a_dispatch_an_earlier_stop_ended_is_over_once_its_pid_is_reissued`, and the unprovable pid in `a_stop_that_cannot_read_the_process_table_refuses_and_leaves_the_run_retryable`,
// whose faulty `ps` is a host that will not say when anything started. What has no journey is a
// stop of two *live drivers*, and that is a state a run cannot be in: the ownership lock is a
// single-writer lock, so one run has one driver, and the pair of driver claims a stop can meet —
// the pid a stale record names beside the pid the lock stamps — is what the first of those walks
// over one listing. A root recorded as ended is one the signal was delivered to: a root that
// went before its ask is not, and what that leaves, a reissued pid declined, is the refusal
// `a_stop_that_signalled_nothing_leaves_a_reissued_pid_declined` drives for a teardown whose
// signal reached nothing. The observer restarts held across the teardown, and the observer read
// again under that hold, are driven in `tests/e2e/dispatch.rs`, by
// `a_stop_ends_an_observer_restart_asked_between_its_cancel_and_its_signal` and
// `a_stop_ends_an_observer_restart_asked_after_its_signals_listing`; a hold that cannot be taken
// is the refusal `a_stop_that_cannot_hold_its_runs_observer_restarts_refuses_and_signals_nothing`
// and `a_stop_that_outwaits_its_bound_for_a_restart_refuses_and_signals_nothing` drive.
pub(crate) fn terminate(paths: &RunPaths, record: &LaunchRecord) -> Result<Option<sys::Teardown>> {
    let mut aim = roots_to_stop(paths, record)?;
    // Held until this teardown has answered, so the driver it ends starts no
    // observer after the one below is cancelled.
    let mut _restarts = None;
    if let Aim::Here { roots, .. } = &aim {
        if !roots.is_empty() {
            // A run launched with no observer graph has none to restart, so
            // it has no hold to take either.
            if record.observer_graph().is_some() {
                _restarts = Some(hold_observer_restarts(paths)?);
            }
            // Read again under the lock: a restart that finished while it was
            // waited for recorded the graph run now watching, and that is the
            // one to cancel.
            let observer = ledger::read_json_opt::<LaunchRecord>(&paths.launch())
                .map_or_else(|| record.graph_run.clone(), |current| current.graph_run);
            // An attached observer runs on threads in its host. Let its graph
            // reap providers before signalling the host that owns those threads.
            match agentgraph::stop_observer(&observer, &paths.run, TEARDOWN_PATIENCE) {
                Ok(true) => {
                    // Cancellation can take time, and can end a root. Re-read
                    // ownership before signalling any PID that might be reused.
                    aim = roots_to_stop(paths, record)?;
                }
                Ok(false) => {}
                Err(error) => {
                    eprintln!("onepipeline: {error}; continuing process-tree teardown");
                }
            }
            // Test failpoint only, and nothing at all where its variable is unset.
            let _ = crate::ordering::meet(STOP_OBSERVER_CANCELLED_GATE_ENV);
        }
    }
    let Aim::Here {
        roots,
        unproven,
        declined,
    } = aim
    else {
        return Ok(None);
    };
    if roots.is_empty() && unproven.is_empty() && !declined.is_empty() {
        return Ok(Some(sys::Teardown::IdentityDeclined));
    }
    let pids: Vec<u32> = roots.iter().map(|root| root.pid).collect();
    let (established, delivered) =
        sys::stop_and_confirm(&pids, sys::Stop::Politely, TEARDOWN_PATIENCE);
    // Each root this teardown's own signal reached and then saw end is one this
    // run ended — so a later teardown that meets its pid reissued knows it for a
    // reissue. A root that went of its own accord before its ask, or that this
    // teardown never signalled, ended by nothing this run did, and is left to be
    // declined as it always was. Best effort: failing to write it costs a later
    // teardown only what this record adds, and is said where it happens.
    let ended: Vec<ledger::Ended> = roots
        .into_iter()
        .filter(|root| {
            delivered.contains(&root.pid)
                && sys::claim_on(root.pid, root.started.as_str()).is_over()
        })
        .flat_map(|root| {
            std::iter::once(root.claim)
                .chain(root.also)
                .map(move |claim| ledger::Ended {
                    claim,
                    started: root.started.clone(),
                })
        })
        .collect();
    if let Err(why) = ledger::record_ended(paths, &ended) {
        eprintln!(
            "onepipeline: run '{}': which processes this teardown ended could not be \
             recorded — {why}; a later teardown that meets one of their pids reissued \
             will decline it rather than read it as over",
            paths.run
        );
    }
    if unproven.is_empty() {
        return Ok(Some(established));
    }
    Ok(Some(match established {
        // Nothing was signalled and the run is exactly as it was, which is what
        // a retry rests on.
        sys::Teardown::NothingToStop | sys::Teardown::NotAttempted => sys::Teardown::NotAttempted,
        // `stop_and_confirm` never manufactures this caller-level outcome, but
        // if another platform can establish it directly it remains the most
        // precise answer after adding an unproven claim beside it.
        sys::Teardown::IdentityDeclined => sys::Teardown::IdentityDeclined,
        // Part of the run was signalled and something on this host is still
        // running that this teardown was not entitled to touch.
        sys::Teardown::Signalled | sys::Teardown::PartlySignalled => sys::Teardown::PartlySignalled,
        // Nothing was signalled either, but a retry does not rest on it: what
        // stood in the way was this user's own entitlement, which is what stands
        // in the way of the unproven pid beside it too. Left as it is rather
        // than downgraded to `NotAttempted`, whose promise — the same ask works
        // once the host answers — is the one thing that is not true here.
        #[cfg(unix)]
        sys::Teardown::Refused => sys::Teardown::Refused,
    }))
}

/// What a stop of this run may aim at on this host.
///
/// Two answers rather than a flag beside a list, because the flag's other
/// combination is not a state a run can be in: a pid this host may aim at is one
/// a record of this host's named, so "nothing here is this run's" and "here is
/// what this run is running" cannot both be true, and only one of them can carry
/// pids.
#[derive(Debug, PartialEq, Eq)]
enum Aim {
    /// Nothing this run names is a process on this host. Nothing is attempted
    /// and this host promises nothing either way — deliberately not the same
    /// answer as a run of this host's whose processes are all over, which is a
    /// teardown that looked and found nothing left to stop.
    Elsewhere,
    /// The run is this host's, as far as its records say.
    Here {
        /// The roots, in the order they are signalled: every process a claim's
        /// own stamp proves is still the one its record named.
        roots: Vec<Root>,
        /// Live pids on this host that no record could place either way. What
        /// stood in the way of proving each is said on stderr where it is met.
        ///
        /// Never signalled — that is the whole point — and never ignored either.
        /// A teardown that dropped these would report a clean stop over a
        /// process that may well be the run's own driver.
        unproven: Vec<u32>,
        /// Live pids whose readable start token disagreed with their record.
        /// They are strangers, so they are never signalled; retaining them is
        /// what distinguishes an all-declined walk from an empty one.
        declined: Vec<u32>,
    },
}

/// One process a stop aims at, and every claim whose stamp proved it.
///
/// The claims rather than one of them, because the launch record and the lock
/// usually name the same driver: a teardown that ended it has ended what both
/// named, and records it against each.
#[derive(Debug, PartialEq, Eq)]
struct Root {
    pid: u32,
    started: ledger::Stamp,
    claim: ledger::ClaimedBy,
    /// Every other claim naming it under the same stamp.
    also: Vec<ledger::ClaimedBy>,
}

/// Every process on this host a stop of this run aims at, or why this build
/// cannot say.
///
/// Three records, three questions. The **launch record** names the driver the run
/// was launched or last adopted with, which is a claim about the past: a driver
/// that died leaves its pid sitting there until something adopts the run. The
/// **ownership lock** names whatever is driving the run now. The **registry**
/// names the work itself — the one record that survives the driver that started
/// it, and the only way a stop reaches a dispatch that has outlived one.
///
/// Reading the registry is therefore the one failure that is **fatal to the
/// stop**. The other two can only add a root, so one that cannot be read costs
/// reach; a registry that cannot be read is a run nobody can say is idle, and the
/// caller refuses rather than reporting a teardown it did not make.
///
/// **Every** claim is aimed at only where its own stamp proves it, the launch
/// record included, because a pid the host has since reissued is somebody else's
/// tree — and the pid a stop is likeliest to have reissued is exactly that one:
/// it is the oldest claim a run holds, it is left behind by every driver that
/// dies, and nothing rewrites it until an adoption does.
fn roots_to_stop(paths: &RunPaths, record: &LaunchRecord) -> Result<Aim> {
    let here = sys::hostname();
    let mut on_this_host = false;
    let mut roots: Vec<Root> = Vec::new();
    let mut unproven: Vec<u32> = Vec::new();
    let mut declined: Vec<u32> = Vec::new();
    // Read once, before any claim is judged: what an earlier teardown of this
    // run ended is what tells a pid it has since reissued from a record gone
    // wrong.
    let ended = ledger::ended_by_teardown(paths);
    // Each claim in turn, and the launch record first, so a teardown asks the
    // driver to go before the work it started: the record's driver, then the
    // lock's holder, then every dispatch the run has recorded.
    let claimed = std::iter::once((
        RECORDED_DRIVER,
        ledger::ClaimedBy::LaunchRecord { pid: record.pid },
        record.pid,
        record.host.clone(),
        record.started.clone(),
    ))
    .chain(lock_held_on(paths).map(|held| {
        (
            LOCK_HOLDER,
            ledger::ClaimedBy::OwnershipLock { pid: held.pid },
            held.pid,
            held.host,
            held.started,
        )
    }))
    .chain(ledger::dispatches_of(paths)?.into_iter().map(|running| {
        (
            REGISTERED_DISPATCH,
            ledger::ClaimedBy::Dispatch {
                pid: running.pid,
                node: running.node,
                dispatched_at: running.dispatched_at,
            },
            running.pid,
            running.host,
            running.started,
        )
    }));
    for (named_by, claim, pid, host, started) in claimed {
        if host != here {
            continue;
        }
        on_this_host = true;
        if let Some(root) = roots.iter_mut().find(|root| root.pid == pid) {
            // A second record naming a process already proved: under the same
            // stamp it named the same process, and ending it ends both claims.
            if root.started.as_str() == started {
                root.also.push(claim);
            }
            continue;
        }
        if unproven.contains(&pid) {
            continue;
        }
        match (sys::claim_on(pid, &started), ledger::Stamp::of(&started)) {
            (Claim::Proved, Some(started)) => roots.push(Root {
                pid,
                started,
                claim,
                also: Vec::new(),
            }),
            (Claim::Gone, _) => {}
            // This run's own teardown signalled the process this very claim
            // named and saw it end, so the stranger on its pid now is the host's
            // reissue and nothing of this run's: the claim is over, exactly as a
            // pid nobody holds is. Another claim that only shares its stamp is
            // not that process, and is judged on its own.
            (Claim::Reissued, Some(stamp))
                if ended.contains(&ledger::Ended {
                    claim: claim.clone(),
                    started: stamp.clone(),
                }) => {}
            (Claim::Reissued, _) => {
                eprintln!(
                    "onepipeline: run '{}': the {named_by} names pid {pid}, which this host has \
                     since given to another process, so it was not signalled",
                    paths.run
                );
                declined.push(pid);
            }
            // A record with no stamp, which is also the only way a proof could
            // come back without one: nothing says the pid is still this run's.
            (Claim::Unstamped | Claim::Proved, _) => {
                left_alone(
                    &paths.run,
                    named_by,
                    pid,
                    "its record carries no start token",
                );
                unproven.push(pid);
            }
            (Claim::HostSilent, _) => {
                left_alone(
                    &paths.run,
                    named_by,
                    pid,
                    "this host will not say when it started",
                );
                unproven.push(pid);
            }
            #[cfg(target_os = "linux")]
            (Claim::Inexact, _) => {
                left_alone(
                    &paths.run,
                    named_by,
                    pid,
                    "its record's start token is in the older `ps` spelling and no longer reads \
                     the same",
                );
                unproven.push(pid);
            }
        }
    }
    if !on_this_host {
        return Ok(Aim::Elsewhere);
    }
    Ok(Aim::Here {
        roots,
        unproven,
        declined,
    })
}

/// Say out loud that a live pid was left alone, and what stood in the way of
/// placing it.
///
/// A teardown that is narrower than the one an operator asked for has to say so
/// where it happens: the refusal that follows knows only that something could
/// not be established, and this is the line that names which pid and why.
fn left_alone(run: &str, named_by: &str, pid: u32, why: &str) {
    eprintln!(
        "onepipeline: run '{run}': the {named_by} names pid {pid}, which is running on this \
         host — {why}, so nothing says it is still this run's process and it was not signalled"
    );
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// How a teardown names the record a pid came off, when it says out loud that it
/// did not aim there.
const RECORDED_DRIVER: &str = "launch record";
/// The claim being driven now.
const LOCK_HOLDER: &str = "ownership lock";
/// The claim that outlives the driver that wrote it.
const REGISTERED_DISPATCH: &str = "dispatch registry";

/// The run's ownership lock, as a record, when there is one this build can read.
///
/// A lock that is **not there** and one this build cannot read are different
/// answers and only the first is silent. Neither gives a teardown a pid it may
/// aim at — an unreadable claim names nobody — but the second means the run is
/// held by something whose record this build does not understand, and a stop
/// that swallowed that would leave an operator reading a teardown narrower than
/// they asked for with nothing saying why. Said out loud and not refused: the
/// recorded driver is still aimed at, and refusing the stop over a corrupt lock
/// would leave a live run running.
fn lock_held_on(paths: &RunPaths) -> Option<ledger::LockRecord> {
    let path = paths.lock();
    match ledger::read_json::<ledger::LockRecord>(&path) {
        Ok(held) => Some(held),
        Err(Error::Ledger { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            eprintln!(
                "onepipeline: the ownership lock of run '{}' cannot be read, so this stop aims \
                 only at the driver the launch record names: {error}",
                paths.run
            );
            None
        }
    }
}

/// The surface's text: `--message`, the named file, or stdin, in that order.
///
/// Trimmed at its ends as `reply` trims the envelope it reads, so `echo` and a
/// heredoc do not queue a trailing newline; nothing inside it is touched.
fn surface_message(message: Option<&String>, file: Option<&PathBuf>) -> Result<String> {
    if message.is_some() && file.is_some() {
        return Err(Error::Invalid(
            "a surface's text is `--message` or a file, never both".to_owned(),
        ));
    }
    let (body, whence) = match (message, file) {
        (Some(message), _) => (message.clone(), "`--message`"),
        (None, Some(path)) => (
            std::fs::read_to_string(path).map_err(|e| Error::Ledger {
                path: path.clone(),
                source: e,
            })?,
            "the file",
        ),
        (None, None) => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string_compat(&mut buffer)
                .map_err(|e| Error::Refused(format!("cannot read the message from stdin: {e}")))?;
            (buffer, "stdin")
        }
    };
    let body = body.trim();
    if body.is_empty() {
        return Err(Error::Refused(format!(
            "a surface carries what it has to say and {whence} carried nothing; \
             give the message on stdin, as a file argument, or with `--message TEXT`"
        )));
    }
    Ok(body.to_string())
}

/// What one submitted envelope became.
///
/// An answer rather than an exit code, because two callers read it: `reply`
/// prints the state it names and returns the code that goes with it, and
/// [`crate::note::deliver`] reads what the delivery answered out of it.
///
/// **Applied is two variants and not one with an `Option`**, because which
/// process applied the commands decides what is in hand: the process that
/// compiled them has what they became, and the one that handed them to the run's
/// reconciler never sees it. Both have the envelope's id in the run's command
/// record. A single variant carrying the operations as an option would spell two
/// more states — a local apply with nothing compiled, a reconciled one carrying
/// operations — that no path can reach and every reader would still have to
/// answer for.
pub(crate) enum Submitted {
    /// Hooks dropped the whole envelope: nothing was queued, applied or delivered.
    Dropped,
    /// A commandless verdict, queued for whichever reader the run owes one.
    Answered {
        /// The reply's id in the channel.
        reply: u64,
    },
    /// Every command applied **by this process**, which took the run's ownership
    /// lock because nothing was driving it.
    AppliedHere {
        /// The envelope's id in the run's command record, where this process
        /// recorded it as it applied it.
        reply: u64,
        /// What they compiled to. In hand, so a caller needs no second read of
        /// the record to find out what it just did.
        operations: Vec<edits::Operation>,
    },
    /// Every command applied **by the run's own reconciler**, over the durable
    /// queue: the driver holding the run, or this process once that driver had
    /// gone and this one took the run over. What they became is in the run's
    /// record rather than here.
    AppliedByRun {
        /// The reply's id in the channel.
        reply: u64,
    },
    /// Accepted and durable, and not reconciled within the reply timeout. Still
    /// queued: **not** an instruction to send it again.
    Queued {
        /// The reply's id in the channel.
        reply: u64,
    },
}

/// Deliver one note through the channel's own path, and answer what the
/// conversation said.
///
/// [`crate::note::deliver`]'s whole implementation, kept here because it is the
/// submission path rather than a second one beside it: the op a planner types and
/// the call a consumer makes are validated by one check, judged by one reconciler,
/// and recorded once.
///
/// # Errors
///
/// [`Error::Refused`] for a note that was not delivered, in the conversation's own
/// words; or the reason the ask was not one this run could act on.
pub(crate) fn deliver_note_envelope(
    paths: &RunPaths,
    envelope: &Reply,
) -> Result<crate::note::Delivered> {
    let [Command::Note { id, .. }] = &envelope.commands[..] else {
        return Err(Error::Refused(
            "a note is delivered one at a time, and this envelope carries something else"
                .to_string(),
        ));
    };
    let id = id.clone();
    match submit_envelope(paths, None, envelope)? {
        // Compiled here, so what it answered is in hand.
        Submitted::AppliedHere { operations, .. } => reached_in(&operations)
            .map(crate::note::Delivered::To)
            .ok_or_else(|| {
                Error::Refused(format!(
                    "note: node '{id}': the delivery recorded no disposition"
                ))
            }),
        // Answered by the run's own reconciler as it handed the note to its
        // receiver's inbox — `queued` — so what became of it is the note's own
        // record, written once that receiver's turn answers it: waited for here,
        // for as long as a reply waits for its answer.
        Submitted::AppliedByRun { reply } => {
            let deadline = Instant::now() + Duration::from_secs(reply_timeout_seconds());
            loop {
                match note_record(paths, reply)? {
                    Some(Ok(reached)) => break Ok(crate::note::Delivered::To(reached)),
                    Some(Err(reason)) => break Err(note_refused(&id, &reason)),
                    // llmlint: ignore[changed_behavior_has_e2e] the reply timeout elapsing is
                    // read from the calling process's environment, as the `Queued` arm below
                    // says, and this call is a library call a journey cannot bound from outside.
                    None if Instant::now() >= deadline => break Ok(crate::note::Delivered::Queued),
                    None => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] this arm is the reply
        // timeout elapsing, which is read from the *calling process's*
        // environment — and this call is a library call, so a journey driving it
        // would have to mutate the test binary's own environment while its other
        // journeys run in parallel threads. The op's own timeout path is driven
        // end to end by `live_edit::edits_accepted_but_not_reconciled_in_time_are_
        // reported_queued`, through the envelope, where the bound is a
        // subprocess's to set.
        Submitted::Queued { .. } => Ok(crate::note::Delivered::Queued),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        Submitted::Answered { .. } => Err(Error::Refused(
            "a note carries a command, and this envelope was answered as a verdict".to_string(),
        )),
        // llmlint: ignore[changed_behavior_has_e2e] this arm is the note library call's answer to a dropped envelope, reached by no verb: the receipt path every journey drives is `verbs::submit`'s `Submitted::Dropped`, and the note delivery above it is held by `tests/e2e/channel.rs` as it always was.
        Submitted::Dropped => Err(Error::Refused(format!(
            "note: node '{id}': a hook dropped the envelope carrying it, so nothing was delivered"
        ))),
    }
}

/// The refusal a note's own `edit-rejected` record states, as the call's error.
///
/// That record's reason is the refusal the run wrote, already worded in full —
/// `refused: note: node '…': …` — so it is returned as it stands rather than
/// prefixed a second time; only a reason that does not name the node is given
/// the node's name.
fn note_refused(id: &str, reason: &str) -> Error {
    let reason = reason.strip_prefix("refused: ").unwrap_or(reason);
    if reason.starts_with(&format!("note: node '{id}': ")) {
        Error::Refused(reason.to_owned())
    } else {
        Error::Refused(format!("note: node '{id}': {reason}"))
    }
}

/// The disposition one compiled note recorded.
fn reached_in(operations: &[edits::Operation]) -> Option<crate::note::Reached> {
    operations.iter().find_map(|operation| match operation {
        edits::Operation::NoteDelivered { reached, .. } => Some(reached.clone()),
        _ => None,
    })
}

/// What the run recorded for the note at the head of envelope `envelope`: the
/// party or dispatch it reached, or the reason it was refused — or nothing yet,
/// while it waits in its receiver's inbox.
///
/// # Errors
///
/// [`Error::Invalid`] for a committed edit whose recorded operations are not a
/// shape this build reads. That is the run's own record being unreadable, and it
/// is **not** the same answer as no record yet: the caller would wait out its
/// whole timeout for a delivery that is sitting in the journal all along. So it
/// is said rather than folded into that.
fn note_record(
    paths: &RunPaths,
    envelope: u64,
) -> Result<Option<std::result::Result<crate::note::Reached, String>>> {
    // Off the records the projection keeps whole — every refusal naming an envelope
    // and every commit carrying a note — rather than the run's history: this is asked
    // every few milliseconds for as long as a reply waits.
    for record in crate::checkpoint::current(paths).recalled.into_iter().rev() {
        if record
            .payload
            .get("envelope")
            .and_then(serde_json::Value::as_u64)
            != Some(envelope)
        {
            continue;
        }
        if record.kind.0 == journal::PipelineKind::EditRejected.as_str()
            && record
                .payload
                .get("index")
                .and_then(serde_json::Value::as_u64)
                == Some(0)
        {
            return Ok(Some(Err(record
                .payload
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("the run refused it and recorded no reason")
                .to_owned())));
        }
        if record.kind.0 != journal::PipelineKind::EditCommitted.as_str() {
            continue;
        }
        let Some(recorded) = record.payload.get("operations") else {
            continue;
        };
        // llmlint: ignore[changed_behavior_has_e2e] an `edit-committed` of this crate's own,
        // naming this very envelope, whose operations this build cannot read is a journal
        // edited by hand — no verb, driver or death writes one — so a journey reaching it
        // would prove the fixture; it is said rather than waited out, as this read said it
        // before it was keyed on the envelope.
        let operations: Vec<edits::Operation> =
            serde_json::from_value(recorded.clone()).map_err(|why| {
                Error::Invalid(format!(
                    "run '{}': a committed edit at seq {} records operations this build does \
                     not read, so what it did with a note cannot be said: {why}",
                    paths.run, record.seq
                ))
            })?;
        if let Some(reached) = reached_in(&operations) {
            return Ok(Some(Ok(reached)));
        }
    }
    Ok(None)
}

/// Write the run's own record of a verdict: that the planner replied, and — when
/// the reply declares the run finished — the completion request that declaration
/// raises.
///
/// One function rather than two copies, because the two branches of
/// [`submit_envelope`] both give a verdict and the run's record must not depend
/// on which of them the envelope took: a ruling that arrived beside a graph edit
/// is the same ruling as one that arrived alone, and a journal that recorded only
/// the second would leave the run's own account of why it stopped waiting missing
/// for exactly the envelopes that did the most.
///
/// A verdict naming its question with a `correlation` is that question's ruling,
/// delivered to whoever asked it, and never the run asking to complete: its
/// `completion` answers the asker, so it raises no completion request however it
/// is spelled. A `complete` *command* beside it still does, on the command path.
fn journal_verdict(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    offered: &crate::channel::OfferedReply,
) -> Result<()> {
    let envelope = &offered.envelope;
    let mut journal = Journal::open(paths);
    let mut replied = vec![
        ("author", json!(envelope.author.clone())),
        ("completion", json!(envelope.completion)),
        ("reason", json!(envelope.reason)),
        ("correlation", json!(correlation)),
    ];
    if let Some(message) = &envelope.message {
        replied.push(("message", json!(journal::bounded_text(message))));
    }
    if offered.changed {
        replied.push(("hooked", json!("changed")));
    }
    journal.emit(
        journal::PipelineKind::PlannerReplied,
        journal::labels(&paths.run, None),
        engine::with_provenance(journal::payload(&replied), envelope.provenance),
    )?;
    if let (Some(reason), None) = (&envelope.reason, correlation) {
        if envelope.completion == Some(true) {
            journal.emit(
                journal::PipelineKind::CompletionRequested,
                journal::labels(&paths.run, None),
                journal::payload(&[("reason", json!(reason))]),
            )?;
        }
    }
    Ok(())
}

/// Queue and journal the verdict half of an envelope whose commands have already
/// reached the command path.
///
/// [`ChannelState::answer_offered`](crate::channel::ChannelState::answer_offered)
/// owns the routing — an envelope with no verdict half leaves the pending surface
/// and its reader untouched — and this adds the record beside it, so the half
/// that is delivered is the half that is written down.
fn deliver_verdict_half(
    paths: &RunPaths,
    channel: &ChannelState,
    correlation: Option<&onemessagebus::Correlation>,
    offered: &crate::channel::OfferedReply,
) -> Result<()> {
    let envelope = &offered.envelope;
    if !envelope.carries_verdict() {
        return Ok(());
    }
    match correlation {
        None => {
            channel.answer_offered(offered, None)?;
        }
        // The commands above have already been committed, so a reply naming a
        // reconciler finding *and* carrying the edit that finding asked for finds
        // its own question answered by the time it gets here. Binding it would be
        // refused — which is right for a verdict naming a question some earlier
        // reply answered, and wrong for this one, since it would report a failure
        // for a reply whose edit has landed. Asked of this envelope's own
        // commands, so nothing else reaches the append. The same holds for a
        // question whose node this envelope's `retry` or `drop` took out of the
        // graph, which that commit answered.
        Some(named)
            if crate::findings::answered_alongside(paths, named, &envelope.commands)
                || crate::discharge::answered_alongside(paths, named, &envelope.commands) =>
        {
            channel.answer_offered_alongside(offered, named)?;
        }
        named => {
            channel.answer_offered(offered, named)?;
        }
    }
    journal_verdict(paths, correlation, offered)
}

/// Validate a reply and queue it, or apply it, and say which happened.
///
/// The author's op allowlist is enforced here, before anything is queued: an
/// author that asks for an op it may not issue is refused with the reason, and
/// nothing durable is written on its behalf.
pub(crate) fn submit_envelope(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope: &Reply,
) -> Result<Submitted> {
    submit_offered(paths, correlation, envelope).map(|(submitted, _)| submitted)
}

/// [`submit_envelope`], answering what the hooks made of the envelope beside what
/// became of it: the receipt describes the envelope as it was queued.
pub(crate) fn submit_offered(
    paths: &RunPaths,
    correlation: Option<&onemessagebus::Correlation>,
    envelope: &Reply,
) -> Result<(Submitted, crate::channel::OfferedReply)> {
    // The run's state, launch and channel, and nothing of its store: what this asks
    // before it queues is answered by the fold, so it is read from the checkpoint
    // and what was appended past it rather than from every record the run holds.
    let view = RunView::open_current(paths)?;
    let channel = ChannelState::of_run(paths, &view.launch);
    channel.declares(&envelope.author)?;
    // The publication boundary, before anything is queued, applied or journalled: an
    // envelope arriving here never met a bus validator, so it meets the same rule.
    //
    // One question for everything the envelope needs of its repositories: what a merge into
    // those of the nodes it edits requires is asked with what the boundary asks, and is what
    // the validation below and the run's driver then decide by.
    let mut repositories = crate::boundary::Onevcs::default();
    repositories.merging(edits::merging(
        &view.state,
        &envelope.author,
        &envelope.commands,
    ));
    crate::boundary::guard_by(
        &view.state,
        &serde_json::to_value(envelope).map_err(|error| Error::Invalid(error.to_string()))?,
        &mut repositories,
    )?;

    // A correlation names the question a verdict answers, so an envelope with no
    // verdict half has nothing to bind to it — and silently dropping the flag
    // would leave its author believing a question was answered.
    if let Some(correlation) = correlation {
        if !envelope.carries_verdict() {
            return Err(Error::Refused(format!(
                "--correlation {correlation} names the question a verdict answers, and this \
                 envelope carries no verdict — no `completion`, `message` or `reason` — to \
                 answer it with; nothing was queued"
            )));
        }
    }

    // The verdict is subject to the author's allowlist exactly as an op is: a
    // reply declaring the run finished says what `complete` says, and an
    // allowlist that guarded only the ops would let it past. Asked here, of
    // **every** envelope, rather than on the commandless branch alone: an author
    // that may not declare the run complete could otherwise carry that
    // declaration through by attaching any command it *is* allowed, which is the
    // allowlist meaning one thing on its own and another beside an edit.
    //
    // Before anything is validated, queued, or applied, so the whole envelope is
    // turned away rather than half of it.
    channel.allows_completion(envelope.author.clone(), envelope.completion)?;

    // What the configuration's hooks make of it, once: from here on the envelope is
    // what they left, re-checked where a hook changed it, because a hook's author,
    // grants or text are no more trusted than the planner's.
    let mut offered = channel.offer_reply(envelope)?;
    if offered.whole_drop {
        channel.record_offer(&offered)?;
        return Ok((Submitted::Dropped, offered));
    }
    if offered.changed {
        channel.declares(&offered.envelope.author)?;
        // llmlint: ignore[changed_behavior_has_e2e] this is the same `boundary::guard` the envelope met before the hooks, held end to end by `tests/e2e/publication_boundary.rs`; a hook that rewrites an envelope into a boundary violation is that path over changed input.
        repositories.merging(edits::merging(
            &view.state,
            &offered.envelope.author,
            &offered.envelope.commands,
        ));
        crate::boundary::guard_by(
            &view.state,
            &serde_json::to_value(&offered.envelope)
                .map_err(|error| Error::Invalid(error.to_string()))?,
            &mut repositories,
        )?;
        channel.allows_completion(offered.envelope.author.clone(), offered.envelope.completion)?;
    }
    offered.required_checks = repositories.required().cloned();
    let envelope = &offered.envelope;

    if envelope.commands.is_empty() {
        // A verdict naming its question goes to that question's asker, through
        // the bus's own binding, whether the run is live or settled and whether
        // or not a driver holds it: the answer is a bus append rather than a
        // write to the run, so it takes no ownership lock. Which questions can
        // still be named is the bus's rule — one never raised here, or already
        // answered, is refused naming it, with nothing appended.
        if let Some(named) = correlation {
            channel.record_offer(&offered)?;
            let id = channel.answer_offered(&offered, Some(named))?;
            if envelope.carries_verdict() {
                journal_verdict(paths, correlation, &offered)?;
            }
            return Ok((Submitted::Answered { reply: id }, offered));
        }
        // A settled run has no reader left, now or later, so queuing a reply to
        // it would park it where nothing drains it. A surface still awaiting an
        // answer outranks that: the run asked for the reply.
        //
        // Decided from the run's **own** settled state and never from the
        // liveness verdict, which answers a different question: a driver writes
        // the result, releases the lock, and only then exits, so a settled run
        // reads as `ACTIVE` until it does — and a run driven from another host
        // reads that way for good.
        if channel.pending().is_none() && crate::views::has_settled(&view) {
            // Except the one reply a settled run is still owed: a `complete`
            // verdict closes it for the session that launched it, and that is a
            // record in the run's own journal rather than a reply anybody reads.
            // Written by this process as the run's single writer, so only where
            // nothing drives the run — a driver still closing it out will read
            // nothing more, and the refusal below says so.
            if envelope.completion == Some(true) && envelope.reason.is_some() {
                channel.record_offer(&offered)?;
                if let Some(lock) = engine::take_if_undriven(paths)? {
                    journal_verdict(paths, None, &offered)?;
                    drop(lock);
                    // A verdict with no commands, delivered to the run's own record
                    // rather than to a queue, so there is no id to name: `0`, as
                    // entry 64 states for a verdict written to the run's record.
                    return Ok((Submitted::Answered { reply: 0 }, offered));
                }
            }
            return Err(Error::Refused(format!(
                "run '{}' has settled, so nothing will ever read a reply to it; \
                 no reply was queued",
                paths.run
            )));
        }
        channel.record_offer(&offered)?;
        let id = channel.answer_offered(&offered, None)?;
        // A commandless envelope left with no verdict half delivers nothing.
        if envelope.carries_verdict() {
            journal_verdict(paths, None, &offered)?;
        }
        return Ok((Submitted::Answered { reply: id }, offered));
    }

    if envelope.version != Some(crate::channel::REPLY_ENVELOPE_VERSION) {
        return Err(Error::Refused(format!(
            "an edit envelope requires version {}",
            crate::channel::REPLY_ENVELOPE_VERSION
        )));
    }

    // What this author may ask for at all, before what this graph will accept:
    // an op outside the allowlist is refused by name and with the reason, and
    // never reaches the durable queue.
    for command in &envelope.commands {
        channel.allows(envelope.author.clone(), command)?;
    }

    // Every edit is validated against the graph projected from the journal,
    // through the reconciler's own validator, so the answer is the one the
    // reconciler would give — before anything is queued or sent.
    let mut projected = view.state.graph.clone();
    // The validator this run was launched with, off the launch record rather
    // than out of this process's environment: a `reply` typed in another shell
    // is judged by the rules the run was started under.
    let frontier = Frontier {
        node_validator: view.launch.node_validator().map(str::to_owned),
        graph_validation: Some(edits::GraphValidation {
            default_graph: oneagentgraph::config::ConfigRef(view.launch.node_graph.clone()),
            launch_node_sets: view.launch.node_sets.clone(),
            launch_dir: view.launch.dir.clone(),
        }),
        approved: crate::human_items::runtime::approved_steps(
            paths,
            &view.launch,
            &view.state.graph,
        ),
        required_checks: offered.required_checks.clone().map(std::sync::Arc::new),
        ..view.state.frontier()
    };
    // Advanced as it goes, and on a **copy**, because two of the facts an edit is
    // judged against move *within* an envelope: an observer that parks a node and
    // requeues it in one reply is undoing its own park, and a frontier held still
    // for the whole envelope would tell it the planner had made that park. The
    // copy is what keeps this a check: the applying pass below judges the same
    // commands again, and it has to start from the run's own frontier rather than
    // from one this pass has already walked forward.
    let mut checking = frontier.clone();
    for command in &envelope.commands {
        let operations =
            edits::compile(&mut projected, &checking, envelope.author.clone(), command)?;
        edits::advance(&mut checking, &operations);
    }

    // And, once every command in it has passed both, the envelope as a whole —
    // offered to the reviewer this run was launched with, before anything of it
    // is queued or committed, so a refusal turns the whole envelope away rather
    // than half of it. The graph it is handed is the one the envelope leaves
    // behind, which is what a review of the *edit* rather than of one node is
    // about, and the plan it came from is where the run's goal is stated.
    let review = edits::EnvelopeReview::of(
        view.launch.envelope_reviewer(),
        &envelope.commands,
        &projected,
        view.state.plan.as_ref(),
    )?;
    let review = match (review, view.launch.envelope_reviewer_bar()) {
        (Some(review), Some(bar)) => {
            Some(review.recording_passes(bar, &paths.dir.join(edits::VALIDATOR_PASSES))?)
        }
        (review, _) => review,
    };
    if let Some(review) = review {
        review.run()?;
    }
    channel.record_offer(&offered)?;

    // The one thing an envelope does outside the run before the run takes it: a
    // release a `settle` states is recorded in `onevcs`'s store, by the process the
    // person typed it into, and a release that library will not record turns the
    // whole envelope away rather than settling the node on evidence half of which
    // was refused. Last among the checks, because it is the only one that writes.
    crate::release::acknowledge_stated_releases(&envelope.commands)?;

    // Whether a reconciler is running is asked by *taking the run's lock*, which
    // is the same question and the only answer that cannot be raced: with a
    // driver alive the lock is held and the command goes to its durable queue,
    // and with nothing driving the run this process becomes the single writer
    // and applies the edit itself. Execution is continuous, so there is no
    // boundary at which an edit has nothing to apply to.
    //
    // The ask and the submission are **one section**, under the handover gate an
    // owner letting go of the run takes across its own last look at the queue —
    // so the answer this fork is taken on is still true when the commands land.
    // See [`engine::accept`].
    let (id, answered) = match engine::accept(paths, &channel, &offered)? {
        // Nothing is driving the run, but a driver that was claimed envelopes it
        // never answered: those were submitted ahead of this one, so this one is
        // queued behind them and the queue reconciled as the run's writer — which
        // answers theirs first — rather than applied here ahead of them.
        engine::Accepted::NothingIsDriving(lock) if !channel.claimed_unanswered().is_empty() => {
            let before = crate::hooks::standing(&crate::checkpoint::current(paths));
            let id = match channel.submit_offered(&offered) {
                Ok(id) => id,
                Err(refused) => {
                    let_go_or_leave_the_claim(paths, lock);
                    return Err(refused);
                }
            };
            let reconciled = engine::reconcile_queued(paths);
            let_go_judging(paths, lock, before);
            reconciled?;
            (id, channel.outcome_of(id))
        }
        engine::Accepted::NothingIsDriving(lock) => {
            // What the run had ended at as this process became its writer, which is
            // what its edits are judged to have carried it from once it lets go.
            let before = crate::hooks::standing(&crate::checkpoint::current(paths));
            let mut journal = Journal::open(paths);
            // Applying a `rework` readjusts first, as the loop does: a node its read
            // finds landed is refused for it, and the replacement is placed on what
            // has landed. Judged then against the record that read left.
            let readjusted;
            let (view, frontier) = if envelope
                .commands
                .iter()
                .any(|command| matches!(command, crate::channel::Command::Rework { .. }))
            {
                let mut projected = crate::checkpoint::Projected::open(paths);
                crate::readjust::run(
                    paths,
                    &mut journal,
                    &mut projected,
                    crate::payload::ReadjustTrigger::Rework,
                )?;
                readjusted = RunView::open_current(paths)?;
                let frontier = Frontier {
                    node_validator: readjusted.launch.node_validator().map(str::to_owned),
                    graph_validation: Some(edits::GraphValidation {
                        default_graph: oneagentgraph::config::ConfigRef(
                            readjusted.launch.node_graph.clone(),
                        ),
                        launch_node_sets: readjusted.launch.node_sets.clone(),
                        launch_dir: readjusted.launch.dir.clone(),
                    }),
                    approved: frontier.approved.clone(),
                    required_checks: frontier.required_checks.clone(),
                    ..readjusted.state.frontier()
                };
                (&readjusted, frontier)
            } else {
                (&view, frontier.clone())
            };
            let mut graph = view.state.graph.clone();
            let mut compiled: Vec<edits::Operation> = Vec::new();
            // This pass's own copy, walked forward as each command commits, for
            // the reason the checking pass above holds one.
            let mut frontier = frontier;
            // The same three phases the reconcile loop runs, and for the same
            // reason: which writer judged an envelope is an accident of whether
            // anything was driving the run, so an envelope is all of its commands
            // or none of them on both. **Validate every command first**, touching
            // no conversation — the checking pass above turns away every refusal
            // `edits::compile` can raise, but a note's own validation is not one
            // of those and belongs here rather than beside a delivery.
            let mut staged: Vec<engine::Staged> = Vec::with_capacity(envelope.commands.len());
            // The run as the envelope would leave it, for the plan-edit hook below: each
            // validated command folded on as the reconciler's own validation folds it.
            let mut staged_state = view.state.clone();
            // The id this envelope is recorded under once it has applied: this
            // process holds the run, so it is the next the command queue gives.
            // What its rulings are declined by, named before they are delivered.
            let recorded_as = channel.next_command_id();
            for (index, command) in envelope.commands.iter().enumerate() {
                let step = match validate_here(
                    paths,
                    &mut graph,
                    &frontier,
                    &view.state,
                    envelope.author.clone(),
                    crate::ruling::Origin::of_command(envelope.provenance, recorded_as, index),
                    command,
                ) {
                    Ok(step) => step,
                    Err(error) => {
                        engine::record_rejection(
                            paths,
                            &mut journal,
                            envelope.author.clone(),
                            command,
                            &error,
                            // Never queued, so no envelope id names it.
                            None,
                        )?;
                        lock.release();
                        return Err(error);
                    }
                };
                edits::advance(&mut frontier, &step.staged());
                // Stamped as its commit will be, so the plan-edit hook is shown each
                // ruling under the attribution the node's dispatch then reads.
                crate::projection::fold_operations(
                    &mut staged_state,
                    &engine::from_envelope(&step.staged(), recorded_as, index, envelope.provenance),
                    Some(sys::now_millis()),
                );
                staged.push(step);
            }
            // Every node the envelope introduces or changes, offered to the plan-edit hook
            // the run's launch named, with the task its next dispatch would be given — this
            // process being the run's writer, from the inputs a driver starting on the run
            // composes it from — before anything of the envelope is applied or journalled as
            // an edit. A refusal turns the whole envelope away, journalled `edit-rejected`.
            if let Err((index, error, account)) = crate::planedit::judge(
                paths,
                &view.launch,
                &envelope.commands,
                &staged_state.graph,
                &mut |node| crate::composition::of_a_fresh_driver(paths, &staged_state, node),
            ) {
                engine::record_accounted_rejection(
                    paths,
                    &mut journal,
                    envelope.author.clone(),
                    &envelope.commands[index],
                    &error,
                    &account,
                    // Never queued, so no envelope id names it.
                    None,
                )?;
                lock.release();
                return Err(error);
            }
            // Then deliver, which is the first thing here that reaches outside
            // the run. Nothing is driving it, so nothing of it is in flight — the
            // note is still asked of the member the node's last dispatch
            // reported, and the conversation's own account of how it ended is
            // what refuses it.
            let mut pending: Vec<Vec<edits::Operation>> =
                Vec::with_capacity(envelope.commands.len());
            for (command, step) in envelope.commands.iter().zip(staged) {
                let operations = match engine::commits_of(step) {
                    Ok(operations) => operations,
                    Err(error) => {
                        // The refusal is the run's record as much as the caller's
                        // answer: a note that reached nobody is exactly what a
                        // manager needs to find in the journal afterwards, and
                        // with nothing driving the run this is the only writer
                        // that can put it there.
                        engine::record_rejection(
                            paths,
                            &mut journal,
                            envelope.author.clone(),
                            command,
                            &error,
                            // Never queued, so no envelope id names it.
                            None,
                        )?;
                        lock.release();
                        return Err(error);
                    }
                };
                pending.push(operations);
            }
            // An attestation of an approval-bearing step, judged again under the item
            // store's lock and held until it is journalled: its item was read before
            // this, and a reopen that undid the approval since refuses it here rather
            // than being followed by it.
            let (hold, unapproved) = match crate::human_items::runtime::hold_approvals(
                paths,
                &graph,
                pending
                    .iter()
                    .flat_map(|operations| engine::attested(operations)),
            ) {
                Ok(held) => held,
                Err(error) => {
                    lock.release();
                    return Err(error);
                }
            };
            if let Some((command, (node, adapter))) = envelope
                .commands
                .iter()
                .zip(&pending)
                .find_map(|(command, operations)| {
                    let refused = engine::attested(operations)
                        .find_map(|node| unapproved.iter().find(|(held, _)| held == node))?;
                    Some((command, refused))
                })
            {
                drop(hold);
                let error = edits::unapproved(node, adapter);
                engine::record_rejection(
                    paths,
                    &mut journal,
                    envelope.author.clone(),
                    command,
                    &error,
                    // Never queued, so no envelope id names it.
                    None,
                )?;
                lock.release();
                return Err(error);
            }
            // Recorded in the run's command record before anything of it is
            // journalled, under the next id the queue numbers envelopes by: the
            // run's record then names it as it names every envelope, a note of it
            // is withdrawn by that name, and a driver adopting the run finds it
            // answered rather than applying it a second time.
            let reply = match engine::record_applying(paths, &channel, &offered) {
                Ok(reply) => reply,
                Err(error) => {
                    lock.release();
                    return Err(error);
                }
            };
            // Each note named by that envelope and its index, as a reconciler
            // names what it delivers.
            let pending: Vec<Vec<edits::Operation>> = pending
                .iter()
                .enumerate()
                .map(|(index, operations)| {
                    engine::from_envelope(operations, reply, index, envelope.provenance)
                })
                .collect();
            // Answered as a reconciler answers an envelope it applied, and at once:
            // every command of it has validated and delivered, so it is applied
            // whatever follows, and a record left unanswered is one the next
            // driver would judge and apply a second time.
            if let Err(error) =
                channel.answer_commands(&engine::applied_here(reply, &envelope.commands, &pending))
            {
                lock.release();
                return Err(error);
            }
            // Where a journey ends this process with the envelope answered and
            // nothing of it journalled yet.
            if let Err(error) = crate::review::failpoint("applied-here-answered") {
                lock.release();
                return Err(error);
            }
            // And only then journal, so a refusal in either phase leaves the
            // record exactly as it was.
            for (command, operations) in envelope.commands.iter().zip(&pending) {
                compiled.extend(operations.iter().cloned());
                journal.emit(
                    engine::journalled_as(operations),
                    journal::labels(&paths.run, None),
                    engine::with_provenance(
                        journal::payload(&[
                            ("author", json!(envelope.author.clone())),
                            ("command", json!(command)),
                            ("operations", json!(operations)),
                            (
                                "operation_kinds",
                                json!(engine::operation_kinds(operations)),
                            ),
                        ]),
                        envelope.provenance,
                    ),
                )?;
                engine::record_operation_facts(
                    paths,
                    &mut journal,
                    envelope.author.clone(),
                    operations,
                )?;
                // A note this withdrew is its own envelope's to answer again,
                // as it is when a driver applies the withdrawal.
                crate::withdrawal::answer_each(paths, operations, None)?;
                // The planner is told what any other author did here as well as
                // in the loop: which of the two applied an edit is an accident of
                // whether anything was driving the run, and the planner owns the
                // graph either way.
                if !envelope.author.is_planner() {
                    if let Some(raised) =
                        engine::non_planner_edit(&envelope.author.clone(), command)
                    {
                        engine::raise(paths, &mut journal, raised)?;
                    }
                }
            }
            // Journalled, so a reopen now finds the step attested — and released before
            // anything below writes to the item store itself.
            drop(hold);
            // A `settle` stating a landing is a landing with nothing driving the
            // run to see it, so what it superseded is told to `onevcs` here.
            crate::supersession::record_landed(paths, &mut journal)?;
            // Edits that ended the run — its remaining work dropped — end it here,
            // with nothing driving it to see that: the items holding its work go.
            let after = crate::checkpoint::current(paths);
            // And the run's claim on its project goes with it, since no closeout will release
            // it: a driver that ended holding it left it standing for an adoption, and a run
            // that is over has nothing left to adopt.
            if graph::state_of(&after.statuses()) != GraphState::Waiting {
                crate::human_items::runtime::run_ended(paths);
                crate::continuation::release_ended(
                    paths,
                    &view.launch,
                    &crate::boundary::of_run(&crate::boundary::plan_now(&after)).scope,
                );
            }
            // This process was the run's writer, so it lets go of it the way a
            // driver does: under the handover, and not while the queue holds
            // something another supervisor's edit put there while this one was
            // being applied.
            let mut lock = lock;
            loop {
                match let_go_of_reply(paths, lock) {
                    engine::LettingGo::Released => {
                        // Let go of as a driver lets go, so judged as one is: the
                        // ending these edits carried the run to fires its hook here,
                        // since nothing else holds the run to see it.
                        crate::hooks::after_reply(paths, before);
                        break;
                    }
                    engine::LettingGo::QueueMoved(back) => {
                        lock = back;
                        engine::reconcile_queued(paths)?;
                    }
                    // The commands were applied; what could not be done is hand
                    // the run on safely, so the claim is left standing for the
                    // next writer to reclaim rather than released into the
                    // window an edit accepted behind it would fall into.
                    engine::LettingGo::NotHandedOver(held, why) => {
                        eprintln!(
                            "onepipeline: run '{}' is being left claimed rather than \
                             released: {why}",
                            paths.run
                        );
                        held.abandon();
                        break;
                    }
                }
            }
            deliver_verdict_half(paths, &channel, correlation, &offered)?;
            return Ok((
                Submitted::AppliedHere {
                    reply,
                    operations: compiled,
                },
                offered,
            ));
        }
        engine::Accepted::Queued(id) => {
            let deadline = Instant::now() + Duration::from_secs(reply_timeout_seconds());
            let mut answered = None;
            // Set before the first look, so an answer written between the two ends the wait.
            let moves =
                crate::filewatch::Watch::on(&paths.channel_dir(), &["command-outcomes.jsonl"]);
            while Instant::now() < deadline {
                if let Some(outcome) = channel.outcome_of(id) {
                    answered = Some(outcome);
                    break;
                }
                crate::spans::within("wait:driver", || {
                    crate::filewatch::wait(moves.as_ref(), ATTACH_POLL);
                });
            }
            // The wait ran out with nothing answering, so the question this fork
            // was taken on is asked again: is anything still driving this run?
            // It is a different question now than it was — a driver that held the
            // run when these commands were accepted can have died holding it
            // since — and the answer is taken the only way it cannot be raced.
            let answered = match answered {
                Some(outcome) => Some(outcome),
                None => take_the_run_over_and_answer(paths, &channel, id)?,
            };
            (id, answered)
        }
    };
    if let Some(outcome) = answered {
        deliver_verdict_half(paths, &channel, correlation, &offered)?;
        if outcome.applied {
            return Ok((Submitted::AppliedByRun { reply: id }, offered));
        }
        return Err(Error::Refused(
            outcome
                .reason
                .unwrap_or_else(|| "the reconciler rejected the edit".into()),
        ));
    }

    // Accepted and durable, but not reconciled: they remain queued, and
    // this is not an instruction to resend. The verdict half does not
    // wait on that — it answers a question rather than the graph, and the
    // reader waiting for it is not the reader waiting for the edits — so
    // it is delivered here as it is on every other path, and only the
    // edits are reported still queued.
    deliver_verdict_half(paths, &channel, correlation, &offered)?;
    Ok((Submitted::Queued { reply: id }, offered))
}

/// Take the run over and reconcile its queue where nothing is driving it any
/// more, and answer what became of this envelope.
///
/// A driver that dies holding a run releases nothing, so the commands it never
/// claimed wait for whatever takes the run next. This process accepted the edit,
/// so it is what takes the run over.
///
/// **It never resubmits and never applies anything twice**: the envelope stays
/// the one copy of itself on the durable queue and what runs here is the
/// reconciler, behind that queue's own cursor. An envelope a writer that went
/// claimed and never answered is taken back first, and answered from what the
/// journal already holds of it where it holds anything — see
/// [`engine::reconcile_queued`] — so commands that may be half applied are not
/// applied a second time. A run something is still driving answers `None`,
/// which reports the envelope still queued, because the lock is what says so.
// llmlint: ignore-block[changed_behavior_has_e2e] the two answers this can give are
// driven end to end — applied by
// `driver::an_edit_the_dead_drivers_queue_still_holds_is_applied_by_the_reply_that_accepted_it`
// and refused by `driver::a_queued_edit_the_run_refuses_is_refused_to_the_reply_that_took_the_run_over`,
// which is also where two replies contend for the run. What is left is failure *of the
// takeover itself*: a lock this host will not create, and a reconcile that fails on the
// run's own store. Neither is a state a journey can put a run into — there is no input to
// either CLI that refuses one file to one process — and both leave the same answer the
// wait already had, which is that the edits are queued.
fn take_the_run_over_and_answer(
    paths: &RunPaths,
    channel: &ChannelState,
    id: u64,
) -> Result<Option<crate::channel::CommandOutcome>> {
    let deadline = Instant::now() + Duration::from_secs(reply_timeout_seconds());
    loop {
        match ledger::OwnershipLock::acquire(paths, ledger::REPLY_VERB) {
            Ok(lock) => {
                // Taking a lock is not instant, and whoever had it may have
                // answered this envelope while it was being taken.
                if let Some(outcome) = channel.outcome_of(id) {
                    let_go_or_leave_the_claim(paths, lock);
                    return Ok(Some(outcome));
                }
                let before = crate::hooks::standing(&crate::checkpoint::current(paths));
                let reconciled = engine::reconcile_queued(paths);
                let_go_judging(paths, lock, before);
                reconciled?;
                // Whatever the queue answered about *this* envelope, which is
                // `None` where the reconciler's cursor had already passed it.
                return Ok(channel.outcome_of(id));
            }
            // **Another reply is taking this run over at this instant**, and the
            // queue it is reconciling is the one this envelope is on: two
            // supervisors whose edits were accepted behind one driver both
            // outlive it, and whichever reaches the lock first answers for both.
            // So its answer is waited for rather than reported queued — an
            // envelope being applied as this said so is the false report this
            // whole path exists to end. Bounded by the same patience the caller
            // already set, and the wait ends early either way: a holder that
            // releases hands the lock over, and one that dies leaves a lock this
            // process reclaims.
            Err(Error::Locked { verb, .. })
                if Holder::of(&verb) == Holder::AnotherTakeover && Instant::now() < deadline =>
            {
                if let Some(outcome) = channel.outcome_of(id) {
                    return Ok(Some(outcome));
                }
                std::thread::sleep(ATTACH_POLL);
            }
            // Something is driving the run, which is the honest queued answer:
            // there is a reconciler and it has not got to this envelope.
            Err(Error::Locked { .. }) => return Ok(None),
            // And a lock this build could not read or write at all leaves the
            // same answer — the edits are queued either way — but not silently:
            // nothing established whether anything is driving this run.
            Err(unreadable) => {
                eprintln!(
                    "onepipeline: could not ask whether anything is driving run '{}', so the \
                     edits below are reported as this build last knew them: {unreadable}",
                    paths.run
                );
                return Ok(None);
            }
        }
    }
}

// llmlint: ignore-end[changed_behavior_has_e2e]

/// Let go of a run this process took over — draining anything that reached the
/// queue while it was writing — or leave the claim standing where it cannot.
///
/// A takeover is an owner like any other and leaves the run the same way: the
/// queue's last look and the release are one section, so an edit accepted after
/// it stopped claiming is accepted from a run that is free.
///
/// A drain that *fails* here does not change this process's own answer, which is
/// already decided — so it says what it is leaving behind and lets the run go
/// rather than holding a run it cannot write, which is the one state nothing
/// recovers from.
///
/// Answers whether the run was released, which is what lets a run-end hook be
/// judged after it.
// llmlint: ignore-block[changed_behavior_has_e2e] one arm here is covered and one is not.
// The handover it cannot take is driven by
// `tests::a_takeover_that_cannot_hand_the_run_on_leaves_the_claim_standing`; what is left
// is a reconcile that fails on the run's own store while this process holds it, which no
// journey can put a run into — there is no input to either CLI that makes one file
// unwritable to one process. What both guard, a queue that moved under a takeover on its
// way out, is the call
// `driver::a_queued_edit_the_run_refuses_is_refused_to_the_reply_that_took_the_run_over`
// drives with two replies contending for one run.
fn let_go_or_leave_the_claim(paths: &RunPaths, lock: ledger::OwnershipLock) -> bool {
    let mut lock = lock;
    loop {
        match let_go_of_reply(paths, lock) {
            engine::LettingGo::Released => return true,
            engine::LettingGo::QueueMoved(back) => {
                lock = back;
                if let Err(error) = engine::reconcile_queued(paths) {
                    eprintln!(
                        "onepipeline: run '{}' is being let go of with an edit still on its \
                         command queue, which this process could not apply: {error}",
                        paths.run
                    );
                    lock.release();
                    return true;
                }
            }
            engine::LettingGo::NotHandedOver(held, why) => {
                eprintln!(
                    "onepipeline: run '{}' is being left claimed rather than released: {why}",
                    paths.run
                );
                held.abandon();
                return false;
            }
        }
    }
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// [`let_go_or_leave_the_claim`] for a writer that reconciled the run's queue,
/// and then the run-end hook the ending it carried the run to owes — judged only
/// once the run is released, as a driver's is, and never by a writer that left
/// the claim standing. `before` is what the run had ended at as it took the run.
fn let_go_judging(paths: &RunPaths, lock: ledger::OwnershipLock, before: crate::hooks::Standing) {
    if let_go_or_leave_the_claim(paths, lock) {
        crate::hooks::after_reply(paths, before);
    }
}

/// The replying writer's final empty check and its scratch account precede
/// release, so an adopting driver cannot start a dispatch between them.
fn let_go_of_reply(paths: &RunPaths, lock: ledger::OwnershipLock) -> engine::LettingGo {
    engine::let_go_of_saying(paths, lock, || {
        let state = crate::checkpoint::fold_and_checkpoint(paths);
        crate::scratch::at_writer_ending(paths, &state);
    })
}

/// What is holding a run's ownership lock, as far as a waiting `reply` is
/// concerned.
///
/// The lock record's `verb` is a wire string every acquirer writes, so it is read
/// into this at the one place a decision turns on it: waiting on a holder is only
/// ever right for one of the two, and a spelling nothing writes must not fall into
/// that arm by being unequal to a literal.
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    /// Another `reply` applying what a driver that has gone did not.
    AnotherTakeover,
    /// A driver driving the run.
    ADriver,
    /// A verb this build does not know, such as a later release's. **Not** a
    /// state to act on: waiting on a holder is right for one of the three and
    /// this is not it, so an unrecognised one is answered the way a driver is,
    /// which is the answer that assumes least.
    Unrecognised,
}

impl Holder {
    fn of(verb: &str) -> Self {
        match verb {
            ledger::REPLY_VERB => Self::AnotherTakeover,
            ledger::DRIVE_VERB => Self::ADriver,
            _ => Self::Unrecognised,
        }
    }
}

/// Compile one command in the process that is applying it, delivering what only a
/// delivery can answer.
///
/// The reconciler's [`validate_command`](crate::engine) for the other side of the
/// same fork: when nothing is driving a run, `reply` becomes its single writer and
/// has to judge everything the loop would have judged — including whether the note
/// is one this run can compose and carry at all.
///
/// It offers nothing to any conversation. What a note commits is the delivery's
/// answer, and the delivery is [`engine::commits_of`], which this pass runs only
/// after every command of the envelope has come through here.
fn validate_here(
    paths: &RunPaths,
    graph: &mut crate::graph::Graph,
    frontier: &Frontier,
    state: &crate::projection::RunState,
    author: Author,
    origin: crate::ruling::Origin,
    command: &Command,
) -> Result<engine::Staged> {
    let operations = edits::compile(graph, frontier, author, command)?;
    if matches!(
        command,
        Command::Drop {
            close_change_request: true,
            ..
        }
    ) {
        return crate::withdrawals::stage_drop(paths, state, frontier, graph, operations);
    }
    // Nothing is driving the run, so no dispatch is running the node.
    if let Command::Retitle { id, .. } = command {
        return Ok(engine::staged_retitle(operations, state, id, None));
    }
    if let Command::Decline { .. } = command {
        let launch: crate::ledger::LaunchRecord = crate::ledger::read_json(&paths.launch())?;
        return crate::reply::staged_decline(paths, state, launch.review_reply_graph(), operations);
    }
    if let Command::WithdrawNote {
        envelope,
        index,
        reason,
    } = command
    {
        // Nothing is driving the run, and a driver that claimed envelopes it never
        // answered sends this one through the queue instead — so a live note with
        // no answer here is in an envelope no driver claimed, offered to nobody,
        // and a driver that judges it later skips it (`engine::seated`).
        return Ok(engine::Staged::Compiled(match crate::withdrawal::validate(
            paths, envelope, *index, reason,
        )? {
            crate::withdrawal::Validated::Carried(operations) => operations,
            crate::withdrawal::Validated::Live(operation) => vec![*operation],
        }));
    }
    let Command::Note {
        id,
        addressee,
        text,
        criterion,
        deliver,
        persist,
        delivery_timeout_seconds,
    } = command
    else {
        return Ok(engine::Staged::Compiled(operations));
    };
    engine::validate_manager_note(&engine::Offered {
        origin,
        id,
        addressee: *addressee,
        text,
        criterion: criterion.as_ref(),
        reach: crate::note::Reach::of(id, *deliver, *persist, *delivery_timeout_seconds)?,
        // Nothing is driving the run, so the frontier this was validated
        // against is the whole of what says whether the node has a dispatch
        // left to carry the note to.
        dispatchable: frontier.recorded.get(id) != Some(&crate::graph::NodeStatus::Done),
        // And nothing is in flight either, so the only conversation there can be
        // is the member the node's last dispatch reported. Resolved here rather
        // than at the delivery below, so that a node this run has no member for
        // is answered before anything is offered to anybody.
        address: engine::last_turn_address(paths, id),
    })
}

fn reply_timeout_seconds() -> u64 {
    std::env::var(crate::channel::REPLY_TIMEOUT_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(crate::channel::DEFAULT_REPLY_TIMEOUT_SECONDS)
}

/// `Stdin::read_to_string` under a name that does not collide with the trait
/// method callers would otherwise have to import.
trait ReadToStringCompat {
    fn read_to_string_compat(&self, buffer: &mut String) -> std::io::Result<usize>;
}

impl ReadToStringCompat for std::io::Stdin {
    fn read_to_string_compat(&self, buffer: &mut String) -> std::io::Result<usize> {
        use std::io::Read;
        self.lock().read_to_string(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Node, PLAN_SCHEMA_VERSION};
    use crate::views::DriverLiveness;
    use std::path::PathBuf;

    fn plan(name: Option<&str>) -> Plan {
        Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: None,
            name: name.map(str::to_string),
            concurrency: 4,
            tasks: vec![Node {
                id: "build".into(),
                persona: Some("engineer".into()),
                task: Some("## What\ndo it".into()),
                ..Node::default()
            }],
            export_edges: Vec::new(),
        }
    }

    /// A takeover that cannot hand the run on **leaves the claim standing**.
    ///
    /// Releasing it is the one thing that would let an edit be accepted by a run
    /// whose owner has gone, and this process cannot establish that nothing is
    /// about to accept one — so the claim stays, naming a process that is ending,
    /// and the next writer reclaims it exactly as it reclaims a run whose driver
    /// died. The gate is refused here the way a run store an operator has been in
    /// refuses one: where its entries belong there is something that is not a
    /// directory.
    #[test]
    fn a_takeover_that_cannot_hand_the_run_on_leaves_the_claim_standing() {
        let dir = std::env::temp_dir().join(format!("onepipeline-letgo-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("channel")).expect("a run directory");
        let paths = RunPaths {
            run: "letgo".to_owned(),
            dir: dir.clone(),
        };
        let held = ledger::OwnershipLock::acquire(&paths, ledger::REPLY_VERB)
            .expect("this process took the run over");
        std::fs::write(paths.channel("handover"), "not a directory")
            .expect("the gate's place is taken by something else");

        let_go_or_leave_the_claim(&paths, held);

        assert!(
            paths.lock().is_file(),
            "the run was released by a writer that could not hand it over, which is the \
             window an edit accepted behind it falls into"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The role prose [`run_description`] must never carry again.
    ///
    /// Listed rather than left to a reviewer, because a line of it reaching that
    /// task is an instruction to every member whose job it is not. This is where
    /// prose put back fails, rather than in a consumer.
    const ROLE_PROSE: &[&str] = &[
        "Drive",
        "drive",
        "to settlement",
        "observe",
        "Observe",
        "nothing else",
        "run state",
        "you",
        "You",
    ];

    fn assert_role_neutral(task: &str) {
        for prose in ROLE_PROSE {
            assert!(
                !task.contains(prose),
                "the launched graph's task tells a member what to do ({prose:?}): {task}"
            );
        }
    }

    #[test]
    fn the_launched_graphs_task_names_the_run_and_its_goal_and_no_role() {
        let task = run_description("tracked-release", Some("close the coverage gap"));
        assert!(
            task.contains("tracked-release"),
            "the task does not name the run: {task}"
        );
        assert!(
            task.contains("close the coverage gap"),
            "the task does not say what the run is for: {task}"
        );
        assert_role_neutral(&task);
    }

    /// A goal is optional in the schema, and the task's shape is not: a member
    /// composing `{task}` plus its own prose reads the same document either way.
    #[test]
    fn a_run_whose_plan_states_no_goal_says_so_in_the_same_shape() {
        let task = run_description("nameless", None);
        assert!(
            task.contains("nameless") && task.contains(crate::plan::NO_GOAL),
            "the task for a goalless run reads: {task}"
        );
        assert_role_neutral(&task);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onepipeline-driver-{name}-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch root");
        dir
    }

    #[test]
    fn a_run_id_comes_from_the_plans_name_and_is_made_unique() {
        let root = scratch("mint");
        let project = "plans:release";
        assert_eq!(
            mint_run_id(&plan(Some("tracked-release")), project, &root, |_| false),
            "tracked-release"
        );

        std::fs::create_dir_all(root.join("tracked-release")).expect("an existing run");
        assert_eq!(
            mint_run_id(&plan(Some("tracked-release")), project, &root, |_| false),
            "tracked-release-2"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A candidate the launch refuses — the name a displaced driver's claim holds — is
    /// skipped exactly as an existing run is, and nothing else is.
    #[test]
    fn a_run_id_skips_a_candidate_the_launch_refuses() {
        let root = scratch("mint-taken");
        let project = "plans:release";
        let refusing = |refused: &'static str| move |candidate: &str| candidate == refused;
        assert_eq!(
            mint_run_id(
                &plan(Some("tracked-release")),
                project,
                &root,
                refusing("tracked-release")
            ),
            "tracked-release-2"
        );
        std::fs::create_dir_all(root.join("tracked-release-2")).expect("an existing run");
        assert_eq!(
            mint_run_id(
                &plan(Some("tracked-release")),
                project,
                &root,
                refusing("tracked-release")
            ),
            "tracked-release-3"
        );
        assert_eq!(
            mint_run_id(
                &plan(Some("tracked-release")),
                project,
                &root,
                refusing("something-else")
            ),
            "tracked-release"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A takeover of a driver whose claim names the hashed form of `rooted` skips `rooted`
    /// where its public id is that form, and keeps the public id its minted run was decided
    /// over — even where the check, asked again, would have answered it the displaced one.
    #[test]
    fn a_takeovers_public_id_is_the_one_its_run_was_minted_over() {
        let root = scratch("mint-over");
        let displaced = crate::publicid::hashed("rooted");
        let refusing = |run: &str| crate::publicid::decide_with(run, None, |_| Ok(false));
        let (run, public) = mint_over(
            &plan(Some("rooted")),
            "plans:rooted",
            &root,
            Some(displaced.as_str()),
            refusing,
        );
        assert_eq!(run, "rooted-2");
        assert_eq!(public.id, crate::publicid::hashed("rooted-2"));

        // The check passes the first candidate and refuses every later ask: a second ask of
        // `rooted` would decide the displaced claim's own name.
        let mut asked = 0;
        let (run, public) = mint_over(
            &plan(Some("rooted")),
            "plans:rooted",
            &root,
            Some(displaced.as_str()),
            |run| {
                asked += 1;
                crate::publicid::decide_with(run, None, |_| Ok(asked == 1))
            },
        );
        assert_eq!(run, "rooted");
        assert_eq!(public.id.as_str(), "rooted");
        assert_eq!(asked, 1);

        // With no displaced claim the first candidate is kept, whatever it decides.
        let (run, public) = mint_over(&plan(Some("rooted")), "plans:rooted", &root, None, refusing);
        assert_eq!(run, "rooted");
        assert_eq!(public.id, displaced);
        std::fs::remove_dir_all(&root).ok();
    }

    /// A project states its plan's name as its own title where the reserved key
    /// says nothing, so a nameless plan is rare — but a store may hold one, and
    /// what names the run then is the project a person launched.
    #[test]
    fn a_nameless_plan_takes_its_run_id_from_the_project_it_was_launched_by() {
        let root = scratch("mint-project");
        assert_eq!(
            mint_run_id(&plan(None), "release", &root, |_| false),
            "release"
        );
        // A run id names a directory, so anything that could not be one becomes
        // a character that can.
        assert_eq!(
            mint_run_id(&plan(None), "odd name!", &root, |_| false),
            "odd-name-"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn every_settlement_carries_the_exit_code_the_contract_assigns() {
        assert_eq!(Settlement::Complete.exit_code(), EXIT_SUCCESS);
        assert_eq!(Settlement::AwaitingPlanner.exit_code(), EXIT_SUCCESS);
        assert_eq!(Settlement::Unattended.exit_code(), EXIT_NOTHING_DRIVING);
        assert_eq!(Settlement::Complete.as_str(), "complete");
        assert_eq!(Settlement::AwaitingPlanner.as_str(), "awaiting-planner");
        assert_eq!(Settlement::Unattended.as_str(), "unattended");
    }

    /// The prose that told a launched member to drive, which no member is asked
    /// to do any more.
    #[test]
    fn the_launched_graphs_task_never_asks_a_member_to_drive_the_engine() {
        let task = run_description("tracked-release", Some("close the coverage gap"));
        for verb in ["round run", "round next", "drive-run"] {
            assert!(
                !task.contains(verb),
                "the observer's task names {verb}: {task}"
            );
        }
    }

    #[test]
    fn an_undriven_run_is_the_settlement_a_planner_must_intervene_in() {
        // Assembled from the same parts the view reads, so the verdict under
        // test is the one `attach` returns rather than a restatement of it.
        assert!(DriverLiveness::DriverDead.is_undriven());
        assert!(DriverLiveness::Undriven.is_undriven());
        // A live driver gone quiet is still driving: nothing may adopt it.
        assert!(!DriverLiveness::Parked.is_undriven());
        assert!(!DriverLiveness::Driving.is_undriven());
    }

    #[test]
    fn the_reply_timeout_falls_back_when_the_environment_is_unusable() {
        assert!(reply_timeout_seconds() > 0);
    }

    /// A launch record naming a driver, as `stop` reads one: the pid, the host
    /// it means something on, and the stamp that says it is still that process.
    fn launched_by(pid: u32, host: &str, started: &str) -> LaunchRecord {
        LaunchRecord {
            schema_version: None,
            run_id: "stopped".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: String::new(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: "graphs/node-scope.yaml".into(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: "e2e".into(),
            session: "session-a".into(),
            pid,
            host: host.to_string(),
            started: started.to_string(),
            started_at: sys::now_rfc3339(),
            heartbeat_interval: 1_800,
            writeback_item_budget: 0,
            success_hook: String::new(),
            failure_hook: String::new(),
            hook_timeout: 0,
            dispatch_env_hook: String::new(),
            dispatch_env_hook_timeout: 0,
            dag_sets: Vec::new(),
            node_sets: Vec::new(),
            adoptions: 0,
            filters: crate::filter::Filters::default(),
            bus_config: Default::default(),
            maintenance_config: None,
            branch_template: String::new(),
            template_root: String::new(),
            require_rendered: false,
            plan_edit_hook: None,
            oneharness_sessions: None,
            flow: String::new(),
            envelope_reviewer_bar: Default::default(),
            public_id: String::new(),
            name_withheld: false,
            redo: Vec::new(),
            keep_changed: false,
            writeback: crate::filter::WritebackConfig::default(),
            redone: Vec::new(),
            task_digests: std::collections::BTreeMap::new(),
            authored: std::collections::BTreeMap::new(),
            inputs: std::collections::BTreeMap::new(),
            engine_bodies: std::collections::BTreeMap::new(),
            restacked: Vec::new(),
            withdrawn: Vec::new(),
            restored: Vec::new(),
            resume_compact_above_tokens: None,
            carried: std::collections::BTreeMap::new(),
        }
    }

    /// A real child process standing for a retained driver: this test binary,
    /// asked for a test it does not have, so it exits at once.
    fn retained_driver() -> std::process::Child {
        std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", "no-test-is-named-this"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("a retained driver starts")
    }

    /// What this host records as `pid`'s start.
    fn start_of(pid: u32) -> String {
        sys::process_start_token(pid)
            .expect("this host says when a process started")
            .recorded()
            .to_string()
    }

    /// Wait for `driver` to exit while leaving it what a launcher holds of a
    /// child that has: on Unix an unreaped pid, on Windows an open handle.
    fn exited_unreaped(driver: &mut std::process::Child) {
        #[cfg(unix)]
        {
            // SAFETY: `info` is a `siginfo_t` this frame owns for the call, and
            // `WNOWAIT` leaves the child unreaped for `driver` to reap.
            let waited = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(
                    libc::P_PID,
                    driver.id(),
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            assert_eq!(waited, 0, "{}", std::io::Error::last_os_error());
        }
        // A Windows child's handle stays open across `wait`, until it drops.
        #[cfg(windows)]
        driver.wait().expect("the retained driver exits");
    }

    /// The first driver `retained` starts whose own start does not read as
    /// `displaced`. A start token is only as fine as its host keeps it — one
    /// second for macOS's `ps lstart`, one clock tick for Linux's procfs — so a
    /// child spawned inside the displaced process's unit carries its very token,
    /// and a record naming that child under it is the child's own claim. Such a
    /// child is set aside and another spawned, until one's start is not
    /// `displaced`.
    fn retained_apart_from(
        displaced: &str,
        mut retained: impl FnMut() -> std::process::Child,
    ) -> std::process::Child {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut driver = retained();
            if sys::child_start_token(&driver)
                .expect("the retained child has a start")
                .recorded()
                != displaced
            {
                return driver;
            }
            driver.wait().expect("a set-aside driver exits");
            assert!(
                Instant::now() < deadline,
                "every retained driver started under the displaced driver's token"
            );
            std::thread::sleep(ATTACH_POLL);
        }
    }

    /// The retained-driver refusal holds where the displaced and retained
    /// processes report one start token, as macOS's one-second stamp gives a
    /// test process and the child it spawns within that second.
    ///
    /// Driven on every host by making the equality real rather than waiting for
    /// a coarse clock: the displaced token is read off the first retained child
    /// itself, so that child's pid under it *is* its claim, and
    /// [`confirm_driving`] — the driver's own claim reading — would confirm it.
    /// Only a driver whose start reads apart makes the record another
    /// process's, and that one is refused.
    #[test]
    fn a_retained_driver_sharing_the_displaced_start_token_is_set_aside() {
        let root = scratch("confirm-equal");
        let paths = RunPaths::under(&root, "retained");
        paths.create().expect("the run directory");
        let mut first = retained_driver();
        let displaced = sys::child_start_token(&first)
            .expect("the retained child has a start")
            .recorded()
            .to_string();
        ledger::write_json(
            &paths.launch(),
            &launched_by(first.id(), &sys::hostname(), &displaced),
        )
        .expect("the equal-start launch record is written");
        confirm_driving(&paths, &mut first)
            .expect("an equal start under the child's pid is its own claim");
        let mut first = Some(first);

        let mut driver =
            retained_apart_from(&displaced, || first.take().unwrap_or_else(retained_driver));
        ledger::write_json(
            &paths.launch(),
            &launched_by(driver.id(), &sys::hostname(), &displaced),
        )
        .expect("the launch record is written");
        std::fs::write(paths.driver_log(), "onepipeline: an unreadable lock\n")
            .expect("the driver's log is written");
        let refused = confirm_driving(&paths, &mut driver)
            .expect_err("a record naming the displaced start was read as this driver's claim")
            .to_string();
        assert!(refused.contains("did not claim it"), "{refused}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A retained driver whose start cannot be read is not confirmed by a record
    /// naming its pid under another process's start.
    ///
    /// Windows answers a process's start by pid only while it runs, so a driver
    /// that refused at once left nothing to compare a record against, and a
    /// record naming its pid under the displaced driver's start read as its
    /// claim. Driven by reaping the driver first, which leaves Linux and macOS
    /// no start to give for it, so a record carrying none is all its pid can
    /// decide; Windows reads the reaped child's start through its handle, which
    /// is not the displaced one's either.
    #[test]
    fn a_retained_driver_whose_start_cannot_be_read_is_not_confirmed_by_another_start() {
        let root = scratch("confirm-unread");
        let paths = RunPaths::under(&root, "retained");
        paths.create().expect("the run directory");
        let displaced = start_of(sys::pid());
        let mut driver = retained_apart_from(&displaced, retained_driver);
        driver.wait().expect("the retained driver exits");
        ledger::write_json(
            &paths.launch(),
            &launched_by(driver.id(), &sys::hostname(), &displaced),
        )
        .expect("the launch record is written");
        std::fs::write(paths.driver_log(), "onepipeline: an unreadable lock\n")
            .expect("the driver's log is written");
        let refused = confirm_driving(&paths, &mut driver)
            .expect_err("a record naming another process's start was read as this driver's claim")
            .to_string();
        assert!(refused.contains("did not claim it"), "{refused}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A detached launch's wait reads a claim as the retained driver's own — its
    /// pid **and** its start — and reports a driver that made none with what it
    /// said.
    ///
    /// The record a retained adopting driver is about to take over names the
    /// driver it displaces, and a host that hands a freed pid on within moments
    /// can give that very pid to the retained one: by pid alone, the run reads
    /// as claimed before the retained driver has done anything, and a driver
    /// that then refuses is announced as running. Each retained driver here is a
    /// real child process — this test binary, asked for a test it does not
    /// have, so it exits at once — and the record is written before the wait
    /// starts, so each case is decided by what the record says and not by when.
    #[test]
    fn a_retained_driver_s_claim_is_its_pid_under_its_own_start() {
        let root = scratch("confirm");
        let paths = RunPaths::under(&root, "retained");
        paths.create().expect("the run directory");
        let here = sys::hostname();
        let recorded = |record: &LaunchRecord| {
            ledger::write_json(&paths.launch(), record).expect("the launch record is written");
        };

        // The retained driver's pid under another process's start — this one's,
        // as the displaced driver's would be — is not its claim, and what it
        // said comes back with the refusal. This test process was itself started
        // moments ago, so the child is one whose start reads apart from it.
        let displaced = start_of(sys::pid());
        let mut driver = retained_apart_from(&displaced, retained_driver);
        recorded(&launched_by(driver.id(), &here, &displaced));
        std::fs::write(paths.driver_log(), "onepipeline: an unreadable lock\n")
            .expect("the driver's log is written");
        let refused = confirm_driving(&paths, &mut driver)
            .expect_err("a record naming another process's start was read as this driver's claim");
        let refused = refused.to_string();
        assert!(refused.contains("did not claim it"), "{refused}");
        assert!(refused.contains("an unreadable lock"), "{refused}");

        // Its own start is its claim, and stays one after it has exited: a
        // driver that took the run and settled at once did take it.
        let mut driver = retained_driver();
        recorded(&launched_by(
            driver.id(),
            &here,
            sys::child_start_token(&driver)
                .expect("the retained child has a start")
                .recorded(),
        ));
        exited_unreaped(&mut driver);
        confirm_driving(&paths, &mut driver).expect("a driver that claimed the run is confirmed");

        // And one that wrote nothing at all leaves the record naming the driver
        // it was to displace, and is reported as having said nothing.
        let mut driver = retained_driver();
        recorded(&launched_by(sys::reaped_pid(), &here, ""));
        std::fs::write(paths.driver_log(), "").expect("the driver's log is emptied");
        let refused = confirm_driving(&paths, &mut driver)
            .expect_err("a driver that claimed nothing was confirmed")
            .to_string();
        assert!(refused.contains("it said nothing"), "{refused}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a stop aims at is every claim the run holds and can prove — and
    /// never a pid nothing proves, the launch record's included.
    ///
    /// Three records, three questions. The launch record's answer is about the
    /// past: a driver that died leaves its pid there, and a stop that aimed at it
    /// alone signalled nothing while the run's dispatches kept running. The lock
    /// is the claim made now. The registry is the only one that names the work
    /// rather than a driver, which is what a stop is actually for.
    ///
    /// Each of the three is aimed at only where its own start token says its pid
    /// is still the process the record named, because a teardown aimed at a pid
    /// the host has since reissued is a teardown of somebody else's work.
    #[test]
    fn a_stop_aims_at_every_stamped_claim_the_run_holds_and_never_at_a_pid_nothing_proves() {
        let root = scratch("roots");
        let paths = RunPaths::under(&root, "stopped");
        paths.create().expect("the run directory");
        let here = sys::hostname();
        let dead = sys::reaped_pid();
        let stamp = |started: &str| ledger::LockRecord {
            pid: sys::pid(),
            host: here.clone(),
            acquired_at: sys::now_rfc3339(),
            verb: "drive".into(),
            started: started.to_string(),
        };
        let held = |record: &ledger::LockRecord| {
            ledger::write_json(&paths.lock(), record).expect("a held lock");
        };
        let proven = sys::process_start_token(sys::pid())
            .expect("this host says when a process started")
            .recorded()
            .to_string();
        let aimed_at =
            |record: &LaunchRecord| roots_to_stop(&paths, record).expect("this run's records read");
        let roots = |record: &LaunchRecord| match aimed_at(record) {
            Aim::Here { roots, .. } => roots.into_iter().map(|root| root.pid).collect::<Vec<_>>(),
            Aim::Elsewhere => panic!("a run this host's own records name read as another host's"),
        };

        // Nothing holds the lock, and the record names a driver that has died:
        // the run is this host's and there is nothing here to aim at.
        assert_eq!(
            aimed_at(&launched_by(dead, &here, &proven)),
            Aim::Here {
                roots: Vec::new(),
                unproven: Vec::new(),
                declined: Vec::new(),
            }
        );
        // The same record naming this live process, which its stamp proves.
        assert_eq!(
            roots(&launched_by(sys::pid(), &here, &proven)),
            vec![sys::pid()]
        );
        // And naming a live pid stamped as a process it is not, which is what a
        // host that has reissued that pid leaves behind: the process the record
        // was written for is over, this one is a stranger's, and a teardown
        // aimed there would end work this run never started. Nothing unresolved
        // either — the stamp *answered*, and its answer was no.
        assert_eq!(
            aimed_at(&launched_by(
                sys::pid(),
                &here,
                "the driver it named, which is not this process",
            )),
            Aim::Here {
                roots: Vec::new(),
                unproven: Vec::new(),
                declined: vec![sys::pid()],
            },
            "a stop aimed at a pid the host has since given to another process"
        );
        // The same stranger on a pid whose stamped process an earlier teardown of
        // this run ended: a reissue, over like a pid nobody holds, and neither
        // aimed at nor declined.
        let reissued = "the dispatch an earlier stop ended, which is not this process";
        ledger::record_ended(
            &paths,
            &[ledger::Ended {
                claim: ledger::ClaimedBy::LaunchRecord { pid: sys::pid() },
                started: ledger::Stamp::of(reissued).expect("a stamp"),
            }],
        )
        .expect("the ended record is written");
        assert_eq!(
            aimed_at(&launched_by(sys::pid(), &here, reissued)),
            Aim::Here {
                roots: Vec::new(),
                unproven: Vec::new(),
                declined: Vec::new(),
            },
            "a pid this run's own teardown ended was declined once the host reissued it"
        );
        std::fs::remove_file(paths.ended()).expect("the ended record is taken back");
        // A record from a build that predates the stamp proves nothing about its
        // pid either way, so it is not aimed at — and, unlike the two above, the
        // stop may not call that pid gone.
        assert_eq!(
            aimed_at(&launched_by(sys::pid(), &here, "")),
            Aim::Here {
                roots: Vec::new(),
                unproven: vec![sys::pid()],
                declined: Vec::new(),
            }
        );

        // A lock this build's own stamp proves.
        held(&stamp(&proven));
        assert_eq!(
            roots(&launched_by(dead, &here, &proven)),
            vec![sys::pid()],
            "a stop did not aim at the process the lock stamps as driving the run"
        );
        // The same live pid, stamped as a process it is not. This is the case
        // that makes the stamp worth reading: the pid answers a liveness probe,
        // and it is not the driver.
        held(&stamp("the process that took it, which is not this one"));
        assert!(
            roots(&launched_by(dead, &here, &proven)).is_empty(),
            "a stop aimed at a pid the lock's own stamp disowns"
        );
        // A lock an older build wrote carries no stamp, and an unproven pid is
        // not one a teardown may aim at either.
        held(&stamp(""));
        assert_eq!(
            aimed_at(&launched_by(dead, &here, &proven)),
            Aim::Here {
                roots: Vec::new(),
                unproven: vec![sys::pid()],
                declined: Vec::new(),
            }
        );
        // A lock taken on another machine, where a pid means nothing.
        held(&ledger::LockRecord {
            host: "a-host-this-is-not".into(),
            ..stamp(&proven)
        });
        assert!(roots(&launched_by(dead, &here, &proven)).is_empty());
        // A lock this build cannot read names nobody, so it adds no root. Unlike
        // the registry below it is not fatal: the lock narrows what a teardown
        // reaches, while the registry decides whether anything is known about the
        // work at all.
        std::fs::write(paths.lock(), "not json at all").expect("a lock nobody can read");
        assert!(roots(&launched_by(dead, &here, &proven)).is_empty());

        // And a run whose every record is another host's leaves this one nothing
        // to aim at and nothing to promise, which is what `stop` reports as
        // `elsewhere` rather than as a run whose work is over.
        assert_eq!(
            aimed_at(&launched_by(dead, "a-host-this-is-not", &proven)),
            Aim::Elsewhere
        );

        // The registry, which names the work rather than a driver. Its entries
        // are proved one at a time and on their own stamps, so a dispatch is
        // aimed at whether or not anything is still driving the run — which is
        // the case it exists for, because the driver is dead.
        std::fs::remove_file(paths.lock()).expect("the lock is given up");
        let running = |pid: u32, host: &str, started: &str| ledger::DispatchRecord {
            node: "build".into(),
            pid,
            host: host.to_string(),
            dispatched_at: sys::now_rfc3339(),
            started: started.to_string(),
        };
        let recorded = |record: &ledger::DispatchRecord| {
            ledger::write_json(&paths.dispatch(record.pid, 0), record)
                .expect("a recorded dispatch");
        };
        recorded(&running(sys::pid(), &here, &proven));
        assert_eq!(
            roots(&launched_by(dead, &here, &proven)),
            vec![sys::pid()],
            "a stop did not aim at the process the registry says the run's work is in"
        );
        // The same live pid, recorded as a process it is not, and one recorded on
        // another machine. Neither proves a pid on this host, and a teardown aims
        // at neither — and neither is a registry this build cannot read, so the
        // stop still goes ahead with what it can prove.
        for disowned in [
            running(
                sys::pid(),
                &here,
                "the process that took it, which is not this one",
            ),
            running(sys::pid(), "a-host-this-is-not", &proven),
        ] {
            recorded(&disowned);
            assert!(
                roots(&launched_by(dead, &here, &proven)).is_empty(),
                "a stop aimed at a pid the registry cannot prove: {disowned:?}"
            );
        }
        // One process named twice is one root: the driver that took the lock is
        // usually the one the record names.
        recorded(&running(sys::pid(), &here, &proven));
        held(&stamp(&proven));
        assert_eq!(
            roots(&launched_by(sys::pid(), &here, &proven)),
            vec![sys::pid()]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A registry this build cannot read stops the stop, rather than narrowing
    /// it.
    ///
    /// The distinction the whole boundary rests on. Every other record a stop
    /// consults can only *add* a root, so one it cannot read costs reach and
    /// nothing else. The registry is what says whether a run has work running at
    /// all, so a reader that met an entry it could not parse and carried on would
    /// be reporting "there was nothing to stop" about a run it never managed to
    /// ask — which is the false completion, one layer further in.
    ///
    /// An entry carrying a field this build does not know is not one of those.
    /// It is another build of this crate saying a process is running, and the
    /// stop **aims at it**: refusing the registry over the key would have taken
    /// the reach away, and dropping the entry would have left the dispatch
    /// running under a run reported stopped.
    #[test]
    fn a_registry_this_build_cannot_read_refuses_the_stop_rather_than_narrowing_it() {
        let root = scratch("roots-unreadable");
        let paths = RunPaths::under(&root, "stopped");
        paths.create().expect("the run directory");
        let here = sys::hostname();
        let launch = launched_by(sys::reaped_pid(), &here, "a driver that has since died");
        let usable = ledger::DispatchRecord {
            node: "build".into(),
            pid: sys::pid(),
            host: here.clone(),
            dispatched_at: sys::now_rfc3339(),
            started: sys::process_start_token(sys::pid())
                .expect("this host says when a process started")
                .recorded()
                .to_string(),
        };
        // A registry that is there and empty is an answer: this run has nothing
        // running, and the stop proceeds on the records that remain.
        assert!(roots_to_stop(&paths, &launch).is_ok());

        std::fs::write(
            paths.dispatch(usable.pid, 0),
            serde_json::to_string(&serde_json::json!({
                "node": "build",
                "pid": sys::pid(),
                "host": here,
                "dispatched_at": usable.dispatched_at,
                "started": usable.started,
                "reaped_by": "a build that came later",
            }))
            .expect("an entry from a newer writer"),
        )
        .expect("an entry");
        assert_eq!(
            roots_to_stop(&paths, &launch).expect("an entry from a newer writer reads"),
            Aim::Here {
                roots: vec![Root {
                    pid: usable.pid,
                    started: ledger::Stamp::of(&usable.started).expect("a stamp"),
                    claim: ledger::ClaimedBy::Dispatch {
                        pid: usable.pid,
                        node: "build".into(),
                        dispatched_at: usable.dispatched_at.clone(),
                    },
                    also: Vec::new(),
                }],
                unproven: Vec::new(),
                declined: Vec::new(),
            },
            "a dispatch recorded with a field this build does not know was left running"
        );

        for (what, entry) in [
            (
                "a record that is not JSON at all",
                "not an entry".to_string(),
            ),
            (
                "a record whose stamp proves nothing",
                serde_json::to_string(&ledger::DispatchRecord {
                    started: String::new(),
                    ..usable.clone()
                })
                .expect("an unstamped entry"),
            ),
        ] {
            std::fs::write(paths.dispatch(usable.pid, 0), entry).expect("an entry");
            let refused = roots_to_stop(&paths, &launch)
                .expect_err(&format!("{what} was read as a registry to act on"));
            assert!(
                refused.to_string().contains(&usable.pid.to_string()),
                "the refusal does not name the entry that caused it: {refused}"
            );
        }

        // And a registry that is not there at all, which every run this build
        // creates has: its absence is something having taken it away, and what
        // the run is running cannot be established without it.
        std::fs::remove_dir_all(paths.dispatches()).expect("the registry is taken away");
        let refused = roots_to_stop(&paths, &launch)
            .expect_err("a run with no registry at all was read as a run with nothing running");
        assert!(
            refused
                .to_string()
                .contains(&paths.dispatches().display().to_string()),
            "the refusal does not name the registry it could not read: {refused}"
        );
        std::fs::remove_dir_all(&root).ok();
    }
}
