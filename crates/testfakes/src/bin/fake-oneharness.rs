//! A real `oneharness` executable, at `ONEAGENTGRAPH_ONEHARNESS_BIN`.
//!
//! Only a **two-party (`kind: onejudge`) member** comes through here. A
//! single-sided member's turn is an `oneharness_core` library call in the
//! sibling's own process, and the only process under it is `fake-claude`.
//!
//! The non-obvious part is why a two-party member still spawns anything:
//! `oneagentgraph` hands onejudge a spawn hook — the seam it reaps a paid harness
//! through — and installing one is what puts onejudge on its spawning seam. So
//! every turn of the conversation, on both sides, is one `oneharness run`, and
//! this is that process. Nothing above it is stood in for: onejudge decides each
//! turn, composes both prompts, parses both answers and settles the member.
//!
//! The two sides take one argv and answer differently, which is what [`Side`]
//! decides: the agent side streams (`--events --stream`, one line per event then
//! the report) and the judge side answers in one buffered report. Both reports
//! are `oneharness_core`'s own [`RunReport`], serialized by the library that
//! declares it rather than copied — at the copy **onejudge** links, which is the
//! pin the workspace manifest explains.
//!
//! What stdout *is* follows the released CLI's `--format`, as [`View`] decides:
//! the readable text view unless JSON is asked for by name (or by `--compact`),
//! drawn through the core's own `render_event` and `render_report_text`, the
//! functions that CLI prints with.

use oneharness_core::domain::capability::{FlagKind, CAPABILITIES};
use oneharness_core::domain::dialogue::DialogueRefusal;
use oneharness_core::domain::events::ActionEvent;
use oneharness_core::domain::fallback::{startup_failure_reason, RunWork};
use oneharness_core::domain::harness::HarnessIdentity;
use oneharness_core::domain::history::{session_name, HistoryLabels};
use oneharness_core::domain::mode::PermissionMode;
use oneharness_core::domain::render::{render_event, render_report_text};
use oneharness_core::domain::report::{
    FallThrough, FallbackReport, OutputFormat, RunReport, RunResult, RunStreamEnvelope, Status,
    SCHEMA_VERSION,
};
use oneharness_core::domain::signals::{FailureKind, Usage};
use oneharness_core::io::history::HistoryWriter;
use onepipeline_testfakes as fake;
use onepipeline_testfakes::{CRITERION_MET, SUPERVISED_COMPLETE, SUPERVISOR_OPENING};
use std::collections::BTreeMap;
use std::process::ExitCode;

/// What a scripted `harness.work` turn writes into the worktree it was given.
pub const WORK_FILE: &str = "work.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Not oneharness's surface: the fixture `harness::a_worlds_teardown_*`
    // drives, so a journey can hold this double to what its teardown promises
    // about a process it started. Answered before anything is required of the
    // environment, because the descendant is started with none of it.
    match args.first().map(String::as_str) {
        Some("leave-a-descendant") => return leave_a_descendant(&args[1..]),
        Some("leave-descendants") => return leave_descendants(&args[1..]),
        Some("linger") => linger(),
        Some("linger-held-at-exit") => return linger_held_at_exit(&args[1..]),
        Some("orphan") => return orphan(&args[1..]),
        Some("hold-at-exit") => return hold_at_exit(&args[1..]),
        _ => {}
    }
    let dir = fake::script_dir();
    fake::record(&dir, "oneharness", &args);

    match args.first().map(String::as_str) {
        Some("run") => run(&args, &dir),
        Some("session") if args.get(1).map(String::as_str) == Some("context") => {
            session_context(&args[2..], &dir)
        }
        Some("compact") => compact(&args[1..], &dir),
        Some(other) => fake::refuse(&format!("unknown oneharness command '{other}'")),
        None => fake::refuse("oneharness takes a command"),
    }
}

/// `oneharness session context --session S --cwd W [--session-dir D] --config C --format json`:
/// how large the earlier conversation's context is, in the core's own [`SessionContext`].
///
/// Scripted: `oneharness.context-tokens` holds the size it reports; `oneharness.not-resumable`
/// answers the conversation unresumable with the reason it holds, as the real CLI does for one
/// whose transcript is gone. Unscripted, the conversation is resumable and its size cannot be
/// read, which is what a harness whose transcript records no usage answers.
fn session_context(args: &[String], dir: &std::path::Path) -> ExitCode {
    use oneharness_core::domain::context::{ContextStatus, SessionContext, SCHEMA_VERSION};
    let Some(session) = fake::flag(args, "--session") else {
        return fake::refuse("oneharness session context requires --session");
    };
    if fake::flag(args, "--format").as_deref() != Some("json") {
        return fake::refuse("oneharness session context was not asked for --format json");
    }
    let unresumable = fake::node_script(dir, "oneharness", "not-resumable");
    let tokens = fake::node_script(dir, "oneharness", "context-tokens").map(|tokens| {
        tokens
            .parse::<u64>()
            .unwrap_or_else(|_| fake::fail("oneharness.context-tokens is not a count"))
    });
    let answer = SessionContext {
        schema_version: SCHEMA_VERSION.to_owned(),
        session,
        harness: Some("claude-code".to_owned()),
        token: None,
        status: if unresumable.is_some() {
            ContextStatus::NotResumable
        } else {
            ContextStatus::Resumable
        },
        context_tokens: tokens.filter(|_| unresumable.is_none()),
        reason: unresumable.or_else(|| {
            tokens
                .is_none()
                .then(|| "the transcript records no model call's usage".to_owned())
        }),
    };
    println!(
        "{}",
        serde_json::to_string(&answer).expect("a session context serializes")
    );
    ExitCode::SUCCESS
}

/// `oneharness compact --session S --cwd W [--session-dir D] --config C --format json`: one
/// compaction of the earlier conversation, answered in the core's own [`CompactOutcome`] — to a
/// tenth of the size `oneharness.context-tokens` holds. `oneharness.compact.fail` holds why the
/// compaction failed, answered `failed` with exit 1, as the real CLI answers one that did not
/// complete.
fn compact(args: &[String], dir: &std::path::Path) -> ExitCode {
    use oneharness_core::domain::compact::{CompactOutcome, CompactStatus};
    let Some(session) = fake::flag(args, "--session") else {
        return fake::refuse("oneharness compact requires --session");
    };
    let before = fake::node_script(dir, "oneharness", "context-tokens").map(|tokens| {
        tokens
            .parse::<u64>()
            .unwrap_or_else(|_| fake::fail("oneharness.context-tokens is not a count"))
    });
    let failed = fake::node_script(dir, "oneharness", "compact.fail");
    let outcome = CompactOutcome {
        schema_version: oneharness_core::domain::context::SCHEMA_VERSION.to_owned(),
        status: if failed.is_some() {
            CompactStatus::Failed
        } else {
            CompactStatus::Completed
        },
        session,
        harness: "claude-code".to_owned(),
        context_tokens_before: before,
        context_tokens_after: before
            .filter(|_| failed.is_none())
            .map(|tokens| tokens / 10),
        usage: Usage::default(),
        token: None,
        error: failed.clone(),
    };
    println!(
        "{}",
        serde_json::to_string(&outcome).expect("a compaction outcome serializes")
    );
    if failed.is_some() {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Start a long-lived descendant of this double, record both pids, and then
/// either keep running (`hold`) or end at once and orphan it (`exit`).
///
/// `hold-at-exit` keeps running too, but its descendant is one that outlasts
/// its own kill: see [`linger_held_at_exit`]. The record is written once that
/// is arranged, and by the process arranging it rather than by this one.
///
/// What the run that left the Windows leg hanging had in it: a `fake-oneharness`
/// a test had started, or something under it, still running and holding the
/// standard handles it inherited after the test that started it had returned.
/// The descendant inherits this double's standard streams, as one started by
/// default does, and on Unix takes a process group of its own, as the engine
/// gives its drivers, so a teardown that only ended this double's group would
/// leave it. That group is registered as `containment` says, before the
/// record is written, so the teardown reaches it after this double has exited.
///
/// The record is `<double pid> <descendant pid>`, written whole under a
/// temporary name and renamed into place, so a reader polling for it never
/// reads half of one.
fn leave_a_descendant(args: &[String]) -> ExitCode {
    let [record, then] = args else {
        return fake::refuse(
            "leave-a-descendant takes a record path and `hold`, `exit` or `hold-at-exit`",
        );
    };
    let then = match then.as_str() {
        "hold" => Then::Hold,
        "exit" => Then::Exit,
        "hold-at-exit" => Then::HoldAtExit,
        other => {
            return fake::refuse(&format!(
                "leave-a-descendant then {other:?}: `hold`, `exit` or `hold-at-exit`"
            ))
        }
    };
    let me = std::env::current_exe()
        .unwrap_or_else(|error| fake::fail(&format!("this double cannot name itself: {error}")));
    let mut descendant = std::process::Command::new(me);
    if then == Then::HoldAtExit {
        let double = std::process::id().to_string();
        descendant.args(["linger-held-at-exit", record, &double]);
    } else {
        descendant.arg("linger");
    }
    descendant.stdin(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut descendant, 0);
    // Never waited for on the `exit` path, which is the point: this double ends
    // and leaves the descendant running, and `init` is what collects it then.
    let mut descendant = descendant
        .spawn()
        .unwrap_or_else(|error| fake::fail(&format!("cannot start the descendant: {error}")));
    // Before anything else, so the group is owned by the test even under `exit`.
    fake::own_group_of(&mut descendant);
    if then != Then::HoldAtExit {
        write_record(
            record,
            &format!("{} {}", std::process::id(), descendant.id()),
        );
    }
    if then == Then::Exit {
        return ExitCode::SUCCESS;
    }
    // Held for as long as the descendant runs, which is until something ends
    // one of them from outside.
    let _ = descendant.wait();
    linger()
}

/// Start `<count>` long-lived descendants of this double, record
/// `<double pid> <descendant pid>...`, and then keep running beside them, or,
/// given `exit`, end at once and orphan every one.
///
/// Each is started as [`leave_a_descendant`] starts its one. Many, so that a
/// teardown has more to end than its first look makes room for.
fn leave_descendants(args: &[String]) -> ExitCode {
    let usage = "leave-descendants takes a record path, a count, and `hold` or `exit`";
    let (record, count, then) = match args {
        [record, count] => (record, count, Then::Hold),
        [record, count, then] if then == "hold" => (record, count, Then::Hold),
        [record, count, then] if then == "exit" => (record, count, Then::Exit),
        _ => return fake::refuse(usage),
    };
    let Some(count) = count.parse::<usize>().ok().filter(|count| *count > 0) else {
        return fake::refuse(usage);
    };
    let me = std::env::current_exe()
        .unwrap_or_else(|error| fake::fail(&format!("this double cannot name itself: {error}")));
    let mut pids = vec![std::process::id()];
    for _ in 0..count {
        let mut descendant = std::process::Command::new(&me);
        descendant.arg("linger").stdin(std::process::Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut descendant, 0);
        // Never waited for: they run until the teardown under test ends them.
        let mut started = descendant
            .spawn()
            .unwrap_or_else(|error| fake::fail(&format!("cannot start a descendant: {error}")));
        fake::own_group_of(&mut started);
        pids.push(started.id());
    }
    let line: Vec<String> = pids.iter().map(u32::to_string).collect();
    write_record(record, &line.join(" "));
    if then == Then::Exit {
        return ExitCode::SUCCESS;
    }
    linger()
}

/// What `leave-a-descendant` does once its descendant is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// Keep running beside it.
    Hold,
    /// End at once, leaving it an orphan.
    Exit,
    /// Keep running beside a descendant that outlasts its own kill.
    HoldAtExit,
}

/// Write `line` to `record` whole, under a temporary name renamed into place,
/// so a reader polling for it never reads half of one.
fn write_record(record: &str, line: &str) {
    let staged = format!("{record}.partial");
    std::fs::write(&staged, format!("{line}\n"))
        .and_then(|()| std::fs::rename(&staged, record))
        .unwrap_or_else(|error| fake::fail(&format!("cannot record the pids: {error}")));
}

/// How long [`hold_at_exit`] keeps a killed process from finishing its exit.
///
/// Long beside the moment a teardown's kill lands and its next look at the
/// process table, so that a teardown which stops looking once the walk from
/// the test finds nothing returns well inside it.
#[cfg(target_os = "linux")]
const HELD_AT_EXIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The descendant `leave-a-descendant <record> hold-at-exit` starts: one that,
/// once killed, is still on its way out after the double above it has gone.
///
/// It starts its tracer, [`hold_at_exit`], through [`orphan`] — so that tracer
/// is no descendant of the test by the time it is in place — and lets that one
/// process trace it and no other. A kill then stops this process at its exit, still holding
/// what it inherited, and the double above it, killed beside it, hands it to
/// `init` while it waits there: out of reach of any walk from the test, but a
/// process the test started and its teardown found.
///
/// Linux only: the exit stop is `ptrace`'s `PTRACE_O_TRACEEXIT`.
#[cfg(target_os = "linux")]
fn linger_held_at_exit(args: &[String]) -> ExitCode {
    let usage = "linger-held-at-exit takes a record path and the double's pid";
    let [record, double] = args else {
        return fake::refuse(usage);
    };
    if ProcessId::parse(double).is_none() {
        return fake::refuse(usage);
    }
    let me = std::env::current_exe()
        .unwrap_or_else(|error| fake::fail(&format!("this double cannot name itself: {error}")));
    let pid = std::process::id().to_string();
    let mut tracing = std::process::Command::new(me);
    tracing
        .args(["orphan", "hold-at-exit", &pid, double, record])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Out of this process's group, which the test owns, and registered nowhere:
    // the tracer stands for what holds a killed process at its exit from outside
    // the test's reach, and it ends once its tracee has.
    std::os::unix::process::CommandExt::process_group(&mut tracing, 0);
    let started = tracing.output();
    let tracer = started
        .ok()
        .filter(|started| started.status.success())
        .and_then(|started| String::from_utf8(started.stdout).ok())
        .and_then(|pid| ProcessId::parse(pid.trim()));
    let Some(tracer) = tracer else {
        write_record(record, "refused: the tracer did not start");
        return ExitCode::FAILURE;
    };
    // SAFETY: `prctl` reads its integer arguments and touches no memory.
    let allowed = unsafe {
        libc::prctl(
            libc::PR_SET_PTRACER,
            libc::c_ulong::from(tracer.0.unsigned_abs()),
            0_u64,
            0_u64,
            0_u64,
        )
    };
    if allowed != 0 {
        write_record(
            record,
            &format!(
                "refused: the tracer at pid {} may not be let in: {}",
                tracer.0,
                std::io::Error::last_os_error()
            ),
        );
        return ExitCode::FAILURE;
    }
    linger()
}

#[cfg(not(target_os = "linux"))]
fn linger_held_at_exit(_: &[String]) -> ExitCode {
    fake::refuse("linger-held-at-exit traces through ptrace, which only Linux has")
}

/// The pid of the [`orphan`] that started this process, which is its parent
/// until that has exited and no longer once it has.
const ORPHANED_BY: &str = "FAKE_ONEHARNESS_ORPHANED_BY";

/// Start this double again with `args`, its standard streams on nothing, write
/// its pid, and exit without waiting for it, so that what it started belongs
/// to `init`.
fn orphan(args: &[String]) -> ExitCode {
    let me = std::env::current_exe()
        .unwrap_or_else(|error| fake::fail(&format!("this double cannot name itself: {error}")));
    let started = std::process::Command::new(me)
        .args(args)
        .env(ORPHANED_BY, std::process::id().to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match started {
        Ok(started) => {
            println!("{}", started.id());
            ExitCode::SUCCESS
        }
        Err(error) => fake::fail(&format!("cannot start {args:?}: {error}")),
    }
}

/// Trace `<pid>`, record `<double pid> <pid>` once that holds and this process
/// is an orphan, and keep `<pid>` at its exit for [`HELD_AT_EXIT`] once it is
/// killed. Ends when `<pid>` does.
///
/// The trace is asked for until `<pid>` has let this process in, which it does
/// only once [`orphan`] has said which process this is.
///
/// Every other stop is let go at once, without the signal that caused it: a
/// teardown's `SIGSTOP` would otherwise leave `<pid>` stopped rather than
/// exiting, which is a different process from the one this stands for.
#[cfg(target_os = "linux")]
fn hold_at_exit(args: &[String]) -> ExitCode {
    let usage = "hold-at-exit takes a pid, the double's pid and a record path";
    let [pid, double, record] = args else {
        return fake::refuse(usage);
    };
    let (Some(traced), Some(double)) = (ProcessId::parse(pid), ProcessId::parse(double)) else {
        return fake::refuse(usage);
    };
    // Named rather than read off this process's parent, which by the time it
    // is read may already be whatever `init` the starter's exit handed it to.
    let Some(starter) = std::env::var(ORPHANED_BY)
        .ok()
        .and_then(|starter| ProcessId::parse(&starter))
        .map(|starter| starter.0.unsigned_abs())
    else {
        return fake::refuse(&format!(
            "hold-at-exit is started through `orphan`, which sets {ORPHANED_BY}"
        ));
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        // SAFETY: `ptrace` reads its integer arguments; `addr` is unused by
        // SEIZE.
        let seized = unsafe {
            libc::ptrace(
                libc::PTRACE_SEIZE,
                traced.0,
                std::ptr::null_mut::<libc::c_void>(),
                libc::PTRACE_O_TRACEEXIT as usize as *mut libc::c_void,
            )
        };
        if seized == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EPERM) || std::time::Instant::now() >= deadline {
            write_record(record, &format!("refused: cannot trace {pid}: {error}"));
            return ExitCode::FAILURE;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Recorded only once nothing that started this is still running, so that a
    // reader of the record is reading about a tracer outside the test's tree.
    while std::os::unix::process::parent_id() == starter {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    write_record(record, &format!("{} {}", double.0, traced.0));
    let at_exit = libc::SIGTRAP | (libc::PTRACE_EVENT_EXIT << 8);
    loop {
        let mut status = 0;
        // SAFETY: `status` outlives the call.
        if unsafe { libc::waitpid(traced.0, &raw mut status, libc::__WALL) } != traced.0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            fake::fail(&format!("hold-at-exit lost {pid}: {error}"));
        }
        // Exited or killed: what this was holding has gone.
        if !libc::WIFSTOPPED(status) {
            return ExitCode::SUCCESS;
        }
        if status >> 8 == at_exit {
            std::thread::sleep(HELD_AT_EXIT);
        }
        // SAFETY: as above; a zero `data` delivers no signal.
        unsafe {
            libc::ptrace(
                libc::PTRACE_CONT,
                traced.0,
                std::ptr::null_mut::<libc::c_void>(),
                std::ptr::null_mut::<libc::c_void>(),
            )
        };
    }
}

/// The id of exactly one process: positive, because `ptrace`, `waitpid` and
/// `prctl` read zero and below as something other than a single process — and
/// `PR_SET_PTRACER` reads zero as lifting the restriction altogether.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessId(libc::pid_t);

#[cfg(target_os = "linux")]
impl ProcessId {
    fn parse(text: &str) -> Option<Self> {
        text.parse::<libc::pid_t>()
            .ok()
            .filter(|pid| *pid > 0)
            .map(Self)
    }
}

#[cfg(not(target_os = "linux"))]
fn hold_at_exit(_: &[String]) -> ExitCode {
    fake::refuse("hold-at-exit traces through ptrace, which only Linux has")
}

/// Run until something ends this process from outside.
///
/// In a loop because `park` may return without being unparked, and nothing here
/// unparks it.
fn linger() -> ! {
    loop {
        std::thread::park();
    }
}

/// Which side of a two-party member's conversation this turn is.
///
/// Decided by `--stream`, which onejudge sets on the agent side and only there.
/// Not by `--events`: onejudge asks a judge for its tool events too, by default
/// under a writable posture and whenever its settings say `events: true`.
/// Deciding it from the *prompt* would be a double reading the conversation
/// instead of the argv it was invoked with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Agent,
    Judge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    AValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occurs {
    Once,
    Repeatedly,
}

/// What `oneharness run` takes, and how, read off the linked core's own
/// declaration of the verb rather than a copy kept here: `CAPABILITIES`'s `run`
/// and `runStream` rows are the table that library's SDKs render their argv
/// from, and the real CLI's clap surface is reconciled against them in that
/// crate's own tests. A flag is an option the rows bind — `--flag VALUE` once,
/// once per element, or a switch — or a fragment a row always emits, whose
/// arity the fragment sequence carries (`--format json`, `--compact`,
/// `--stream`). A flag the core lists as uncovered (`--bypass`) is one no SDK
/// renders, so no onejudge built on those SDKs sends it; refused here, it
/// surfaces in `tests/e2e/turns.rs` the day one does.
fn grammar(flag: &str) -> Option<(Takes, Occurs)> {
    // A fragment that is not a flag — the `json` after `--format` — is a value,
    // and never an argument in its own right.
    if !flag.starts_with("--") {
        return None;
    }
    let rows = CAPABILITIES
        .iter()
        .filter(|capability| capability.argv == ["run"]);
    let mut found: Option<(Takes, Occurs)> = None;
    for row in rows {
        for binding in row
            .bindings
            .iter()
            .filter(|binding| binding.kind.spellings().contains(&flag))
        {
            let (takes, occurs) = match binding.kind {
                FlagKind::Switch(_) => (Takes::Nothing, Occurs::Once),
                // A history window renders exactly one of its three spellings:
                // `--all-time` alone, or `--days` / `--since` with a value.
                FlagKind::Window(window) if flag == window.all_time => {
                    (Takes::Nothing, Occurs::Once)
                }
                FlagKind::Window(_) => (Takes::AValue, Occurs::Once),
                FlagKind::Value(_) => (Takes::AValue, Occurs::Once),
                FlagKind::Repeated(_) | FlagKind::KeyValue(_) => {
                    (Takes::AValue, Occurs::Repeatedly)
                }
                FlagKind::Positional | FlagKind::Trailing => continue,
            };
            found = Some(widen(found, takes, occurs));
        }
        let mut always = row.always.iter().peekable();
        while let Some(fragment) = always.next() {
            if *fragment != flag {
                continue;
            }
            let takes = match always.peek() {
                Some(next) if !next.starts_with("--") => Takes::AValue,
                _ => Takes::Nothing,
            };
            found = Some(widen(found, takes, Occurs::Once));
        }
    }
    found
}

/// Two declarations of one flag — `--prompt` is bound once for a single prompt
/// and repeated for a batch — and the double takes the wider reading of each.
fn widen(found: Option<(Takes, Occurs)>, takes: Takes, occurs: Occurs) -> (Takes, Occurs) {
    match found {
        None => (takes, occurs),
        Some((was_takes, was_occurs)) => (
            if was_takes == Takes::AValue {
                was_takes
            } else {
                takes
            },
            if was_occurs == Occurs::Repeatedly {
                was_occurs
            } else {
                occurs
            },
        ),
    }
}

/// Refuses an argv the real `oneharness run` would not take.
///
/// This is the only thing a double is worth: an argument waved through here is
/// one no journey can catch — onejudge grows a flag oneharness does not take,
/// every member settles green, and the first thing to say otherwise is a real
/// `oneharness`.
///
/// The refusals are the ones `fake::flag` cannot report: it answers with the
/// first occurrence and cannot tell a flag sent empty from one never sent.
fn declared(args: &[String]) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    let mut at = 1;
    while at < args.len() {
        let arg = &args[at];
        let Some((takes, occurs)) = grammar(arg) else {
            return Err(format!("oneharness run takes no argument {arg:?}"));
        };
        if occurs == Occurs::Once && seen.contains(&arg.as_str()) {
            return Err(format!(
                "oneharness run was given {arg} more than once, and it takes one"
            ));
        }
        seen.push(arg);
        at += 1;
        if takes == Takes::AValue {
            match args.get(at) {
                None => {
                    return Err(format!(
                        "oneharness run's {arg} takes a value, and nothing followed it"
                    ))
                }
                Some(next) if grammar(next).is_some() => {
                    return Err(format!(
                        "oneharness run's {arg} takes a value, and {next} followed it"
                    ))
                }
                Some(_) => at += 1,
            }
        }
    }
    Ok(())
}

/// `oneharness run …` — one turn of one side.
fn run(args: &[String], dir: &std::path::Path) -> ExitCode {
    if let Err(refusal) = declared(args) {
        return fake::refuse(&refusal);
    }
    // Read **before** anything is refused. onejudge writes the prompt onto this
    // process's stdin after spawning it, so a refusal that exited without draining
    // it reaches the caller as `could not write prompt: Broken pipe` — a transport
    // failure hiding whichever refusal this double actually made.
    let Some(prompt) = prompt(args) else {
        return fake::refuse(
            "oneharness run requires the prompt, on `--prompt-file -` or on `--prompt`",
        );
    };
    // The judge side is the one whose prompt opens on a judge's brief — the
    // supervisor's decision or the evaluator's verdict. Since onejudge 0.21 no
    // flag tells the two apart: both sides stream, so each says where its
    // history is as its run begins, and a judge whose posture can change the
    // tree asks for its events as the agent does.
    let side = if prompt.contains(SUPERVISOR_OPENING) || prompt.contains(fake::EVALUATOR_OPENING) {
        Side::Judge
    } else {
        Side::Agent
    };
    let streamed = args.iter().any(|arg| arg == "--stream");
    let view = match View::of(args) {
        Ok(view) => view,
        Err(refusal) => return fake::refuse(&refusal),
    };
    // The agent side's events are what its stream carries, so its turn is one
    // the sibling reads as it happens.
    if side == Side::Agent && !streamed {
        return fake::refuse("oneharness run was asked for --events with no --stream");
    }
    // The config is something `oneagentgraph` composed rather than passed
    // through, and both sides carry one: the judge side names its own, and the
    // agent side's rides the spawn hook the sibling installs. A double that ran
    // without reading it would answer a turn whose launch was prepared against
    // nothing. Repeatable, as the real flag is: each later file is layered over
    // the ones before it.
    let configs = fake::flags(args, "--config");
    if configs.is_empty() {
        return fake::refuse("oneharness run requires --config");
    }
    let mut recorded = vec![prompt.clone()];
    for config in &configs {
        if !std::path::Path::new(config).is_file() {
            return fake::refuse(&format!(
                "oneharness run was given --config {config}, which is not a file"
            ));
        }
        match std::fs::read_to_string(config) {
            Ok(text) => recorded.push(text),
            Err(error) => return fake::refuse(&format!("cannot read --config {config}: {error}")),
        }
    }
    let selection = match selection(&configs) {
        Ok(selection) => selection,
        Err(refusal) => {
            return fake::refuse(&format!(
                "--config {}: {refusal}",
                configs.join(" --config ")
            ))
        }
    };
    fake::record(dir, "oneharness-config", &recorded);
    // The worktree, which is the agent side's whole working context — a turn that
    // wrote its work anywhere else would leave a publication with nothing to
    // publish. The judge side carries one only when its question is *about* the
    // worktree: the supervisor's is, and a stateless verdict over the finished
    // transcript is not, so it is required here rather than everywhere.
    let cwd = fake::flag(args, "--cwd");
    if let Some(cwd) = &cwd {
        if !std::path::Path::new(cwd).is_dir() {
            return fake::refuse(&format!(
                "oneharness run was given --cwd {cwd}, which is not a directory"
            ));
        }
    }

    // Whether this run writes its history record, and where: resolved as the
    // real CLI resolves it, so a journey reading the store or the pointer file
    // back reads what a launch's environment and onejudge's argv *asked* for.
    let history = match History::of(args, &prompt) {
        Ok(history) => history,
        Err(refusal) => return fake::refuse(&refusal),
    };
    // The permission mode the turn was asked to run under, held to oneharness's
    // own spectrum by that library's parser: a word it does not spell is a launch
    // the real CLI refuses, and a double that ran anyway would settle a member on
    // it. Absent, the turn runs as this suite's configs select — unattended.
    let mode = match fake::flag(args, "--mode") {
        Some(word) => match PermissionMode::parse(&word) {
            Ok(mode) => mode,
            Err(refusal) => return fake::refuse(&format!("--mode {refusal}")),
        },
        None => PermissionMode::Bypass,
    };

    control::open(args, dir);
    let ended = match side {
        Side::Agent => match cwd {
            Some(cwd) => agent_turn(
                &prompt,
                &cwd,
                dir,
                &selection,
                &configs,
                history.as_ref(),
                mode,
                view,
            ),
            None => fake::refuse("oneharness run requires --cwd for the side that does the work"),
        },
        Side::Judge => judge_turn(
            &prompt,
            cwd.as_deref(),
            dir,
            selection.first(),
            history.as_ref(),
            mode,
            view,
            streamed,
        ),
    };
    control::close();
    ended
}

/// What this double records when a held turn is **aborted** by a redirect: the
/// held turn's own prompt. A turn aborted this way never records [`TURN_ENDED`].
const TURN_ABORTED: &str = "oneharness-turn-aborted";

/// What this double records when a turn runs to its own end: the prompt it ran
/// on — the replacement's, for a turn a redirect replaced.
const TURN_ENDED: &str = "oneharness-turn-ended";

/// Out-of-band turn control, as `oneharness run --control` offers it: a unix
/// socket at the address onejudge derives from the turn's `--session`, which
/// answers a redirect by aborting the turn being held and opening its
/// replacement on the redirect's input.
///
/// **Opt-in**, by `harness.control`: `serve` answers redirects for as long as a
/// turn is held, and `unreachable` binds the address and answers nothing, so a
/// redirect is refused and the held turn goes on. Absent, the turn offers no
/// control at all — a harness with no control mechanism — and a note waits for
/// the turn to end. A turn is redirectable from the moment it binds its socket,
/// as a real run's is, so a redirect that arrives before the turn has reached its
/// hold is kept and ends that hold at once: a journey's signal that a turn is
/// held is written before the hold begins, and refusing in that window turned a
/// note the turn could take into one it never would. Only a *held* turn is
/// redirected: one that ends without holding refuses what it took as having no
/// active turn, exactly as the real run refuses one between turns. The request
/// and the answers are the core's own types, read and written through its
/// `parse_request` and `ControlResponse::to_line`.
mod control {
    use onepipeline_testfakes as fake;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock, PoisonError};

    /// A redirect a held turn took: its input, and the answer the request that
    /// carried it is waiting for.
    pub(super) struct Redirect {
        pub(super) input: String,
        /// Handed the acknowledgement the request sends once `redirected` is
        /// written back to it.
        answer: std::sync::mpsc::Sender<std::sync::mpsc::Sender<()>>,
    }

    impl Redirect {
        /// The replacement turn has opened on it, so the request is answered
        /// `redirected` — and this returns only once that answer is written, so
        /// a turn that ends straight after cannot exit with it unsent, which the
        /// requester would read as a refused redirect for a turn already aborted.
        pub(super) fn delivered(self) {
            let (written, acknowledged) = std::sync::mpsc::channel();
            if self.answer.send(written).is_ok() {
                let _ = acknowledged.recv();
            }
        }
    }

    /// Where the turn's control stands: past its hold or its end, so nothing can
    /// be redirected, or in flight, with the redirect that ends its hold once one
    /// arrives.
    #[derive(Default)]
    enum State {
        #[default]
        Idle,
        InFlight {
            taken: Option<Redirect>,
        },
    }

    struct Bound {
        socket: PathBuf,
        /// The `--session` the socket was derived from, which the report names.
        session: String,
        /// Written once a redirect is taken, so a hold waiting on its gate wakes.
        marker: PathBuf,
        state: std::sync::Arc<Mutex<State>>,
    }

    static BOUND: OnceLock<Option<Bound>> = OnceLock::new();

    /// Bind this turn's control socket, when the turn asked for control and the
    /// journey scripted one.
    pub(super) fn open(args: &[String], dir: &Path) {
        let _ = BOUND.set(bind(args, dir));
    }

    /// What the run's report says of its control, as the real CLI reports it for a run
    /// given `--control`: the socket it listened on, the harness mechanism behind it, and no
    /// request served — which is where a later run continuing the conversation finds it. `None`
    /// for a turn that bound no socket.
    pub(super) fn reported() -> Option<oneharness_core::domain::control::ControlReport> {
        use oneharness_core::domain::control::{AbsolutePath, ControlReport, ControlShape};
        let Some(Some(bound)) = BOUND.get() else {
            return None;
        };
        Some(ControlReport {
            socket: AbsolutePath::new(bound.socket.clone()).ok()?,
            mechanism: ControlShape::ClaudeControlRequest,
            interrupts: Vec::new(),
            app_server: None,
        })
    }

    /// The session the report names beside its control, as the real CLI names the handle
    /// `--session` gave it.
    pub(super) fn session_reported() -> Option<oneharness_core::domain::report::SessionReport> {
        let Some(Some(bound)) = BOUND.get() else {
            return None;
        };
        Some(oneharness_core::domain::report::SessionReport {
            name: bound.session.clone(),
            phase: oneharness_core::domain::session::SessionPhase::Create,
            token: Some(format!("fake-{}", bound.session)),
            store_file: None,
        })
    }

    /// Unbind it, so a later turn of the same session binds afresh, refusing a
    /// redirect the turn took and never held for.
    pub(super) fn close() {
        if let Some(Some(bound)) = BOUND.get() {
            drop(std::mem::take(
                &mut *bound.state.lock().unwrap_or_else(PoisonError::into_inner),
            ));
            let _ = std::fs::remove_file(&bound.socket);
            let _ = std::fs::remove_file(&bound.marker);
        }
    }

    /// Hold the turn until `gate` is released, or until a redirect aborts it —
    /// answering which.
    pub(super) fn hold(gate: &Path) -> Option<Redirect> {
        let Some(Some(bound)) = BOUND.get() else {
            fake::wait_for(gate);
            return None;
        };
        fake::wait_for_any(&[gate.to_path_buf(), bound.marker.clone()]);
        let mut state = bound.state.lock().unwrap_or_else(PoisonError::into_inner);
        match std::mem::take(&mut *state) {
            State::InFlight { taken } => taken,
            State::Idle => None,
        }
    }

    /// Put the turn back in flight for the replacement a redirect opened, so that
    /// replacement can be held and redirected in its turn. Called before the
    /// redirect is answered: a requester that has its answer may send the next one
    /// at once, and the real run would take it.
    pub(super) fn reopen() {
        if let Some(Some(bound)) = BOUND.get() {
            let _ = std::fs::remove_file(&bound.marker);
            *bound.state.lock().unwrap_or_else(PoisonError::into_inner) =
                State::InFlight { taken: None };
        }
    }

    #[cfg(unix)]
    fn bind(args: &[String], dir: &Path) -> Option<Bound> {
        use oneharness_core::domain::control::socket_path;
        use std::os::unix::net::UnixListener;
        if !args.iter().any(|arg| arg == "--control") {
            return None;
        }
        let serving = match fake::node_script(dir, "harness", "control")?.as_str() {
            "serve" => true,
            "unreachable" => false,
            other => fake::fail(&format!(
                "harness.control holds {other:?}; it is `serve` or `unreachable`"
            )),
        };
        let session = fake::flag(args, "--session")
            .unwrap_or_else(|| fake::fail("oneharness run --control requires --session"));
        let store = oneharness_core::io::session::resolve_dir(None)
            .unwrap_or_else(|| fake::fail("no session store to bind a control socket under"));
        let socket = socket_path(&store, &session).unwrap_or_else(|too_long| {
            fake::fail(&format!(
                "the control socket {} is past this platform's address limit",
                too_long.path().display()
            ))
        });
        if let Some(parent) = socket.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap_or_else(|error| {
            fake::fail(&format!("cannot bind {}: {error}", socket.display()))
        });
        let marker = dir.join(format!("redirect.{}", std::process::id()));
        let state = std::sync::Arc::new(Mutex::new(State::InFlight { taken: None }));
        if serving {
            let (state, marker) = (std::sync::Arc::clone(&state), marker.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    serve(stream, &state, &marker);
                }
            });
        } else {
            // Bound and let go: the address exists and nothing answers it.
            drop(listener);
        }
        Some(Bound {
            socket,
            session,
            marker,
            state,
        })
    }

    #[cfg(not(unix))]
    fn bind(_: &[String], _: &Path) -> Option<Bound> {
        None
    }

    /// Answer one request on the control socket.
    #[cfg(unix)]
    fn serve(stream: std::os::unix::net::UnixStream, state: &Mutex<State>, marker: &Path) {
        use oneharness_core::domain::control::{
            parse_request, ControlReason, ControlResponse, ControlShape,
        };
        use std::io::{BufRead, Write};
        let mut line = String::new();
        let Ok(reader) = stream.try_clone() else {
            return;
        };
        if std::io::BufReader::new(reader)
            .read_line(&mut line)
            .is_err()
        {
            return;
        }
        let mut acknowledge = None;
        let response = match parse_request(&line) {
            Err(why) => ControlResponse::refused(why, ControlReason::Unsupported),
            Ok(request) => match request.input() {
                None => ControlResponse::refused(
                    "this double redirects a held turn and does nothing else",
                    ControlReason::Unsupported,
                ),
                Some(input) => {
                    let (answer, answered) = std::sync::mpsc::channel();
                    let taken = {
                        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                        match &mut *state {
                            State::InFlight {
                                taken: taken @ None,
                            } => {
                                *taken = Some(Redirect {
                                    input: input.as_str().to_string(),
                                    answer,
                                });
                                true
                            }
                            State::InFlight { taken: Some(_) } | State::Idle => false,
                        }
                    };
                    if taken && std::fs::write(marker, "redirected").is_ok() {
                        match answered.recv() {
                            Ok(written) => {
                                acknowledge = Some(written);
                                ControlResponse::redirected(ControlShape::ClaudeControlRequest)
                            }
                            Err(_) => ControlResponse::refused(
                                "the turn ended before its replacement opened",
                                ControlReason::NoActiveTurn,
                            ),
                        }
                    } else {
                        ControlResponse::refused(
                            "the run is alive but no turn is in flight",
                            ControlReason::NoActiveTurn,
                        )
                    }
                }
            },
        };
        let mut stream = stream;
        let _ = stream.write_all(response.to_line().as_bytes());
        let _ = stream.flush();
        if let Some(written) = acknowledge {
            let _ = written.send(());
        }
    }
}

/// What this run's stdout is: the released CLI's `--format` and `--compact`,
/// read as that CLI reads the pair.
///
/// Neither is the **text** view — oneharness 0.20.0 made it the default on a
/// stream as well as on a report, so a caller that reads the NDJSON protocol
/// asks for it by name. `--format json`, or `--compact` alone, is the JSON
/// contract; `--format text` beside `--compact` is a contradiction that CLI
/// refuses. A stream is drawn one [`render_event`] line per event under the text
/// view, and as `RunStreamEnvelope` lines under the JSON one.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the CLI's `StdoutFormat` is a
// private clap type in the `oneharness` binary crate, which publishes no library a double
// can link, so the four-way table is restated here. Its gate is
// `tests/e2e/harness.rs`'s `the_harness_double_draws_its_stream_as_the_released_cli_does`,
// which drives each of the four readings against the compiled double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Text,
    Json { compact: bool },
}

impl View {
    fn of(args: &[String]) -> Result<Self, String> {
        let compact = args.iter().any(|arg| arg == "--compact");
        match (fake::flag(args, "--format").as_deref(), compact) {
            (Some("text"), true) => Err(
                "oneharness run was given `--format text` beside `--compact`, which only a JSON \
                 document takes"
                    .to_string(),
            ),
            (Some("text") | None, false) => Ok(Self::Text),
            (Some("json"), compact) => Ok(Self::Json { compact }),
            (None, true) => Ok(Self::Json { compact: true }),
            (Some(other), _) => Err(format!(
                "oneharness run was asked for `--format {other}`; it prints `text` or `json`"
            )),
        }
    }

    /// One streamed event, as this view draws it. `Ok(false)` is an event the
    /// text view deliberately does not draw — a `tool_result`, whose call was
    /// already drawn.
    fn event(self, event: &ActionEvent) -> Result<bool, String> {
        let line = match self {
            Self::Text => match render_event(event) {
                Some(line) => line,
                None => return Ok(false),
            },
            Self::Json { .. } => document(&RunStreamEnvelope::Event {
                event: event.clone(),
            })?,
        };
        println!("{line}");
        Ok(true)
    }

    /// Say where a candidate's history is being written, before its events: the
    /// JSON stream's `run-started` line. The text view draws nothing for it.
    fn begun(self, begun: &oneharness_core::domain::history::RunBegun) -> Result<(), String> {
        if let Self::Json { .. } = self {
            println!(
                "{}",
                document(&RunStreamEnvelope::RunStarted(begun.clone()))?
            );
        }
        Ok(())
    }

    /// The report that closes a stream: the text report, set off by a blank line
    /// from any event drawn above it, or the terminal `result` envelope.
    fn closing(self, report: RunReport, drew_any: bool) -> Result<(), String> {
        match self {
            Self::Text => {
                if drew_any {
                    println!();
                }
                print!("{}", render_report_text(&report));
            }
            Self::Json { .. } => println!("{}", document(&RunStreamEnvelope::Result { report })?),
        }
        Ok(())
    }

    /// One buffered report, as this view draws it.
    fn report(self, report: &RunReport) -> Result<String, String> {
        match self {
            Self::Text => Ok(render_report_text(report)),
            Self::Json { compact: true } => document(report),
            Self::Json { compact: false } => serde_json::to_string_pretty(report)
                .map(|json| format!("{json}\n"))
                .map_err(|error| format!("cannot serialize what this turn answers with: {error}")),
        }
    }
}

/// A model name, from a config's `[harness.<id>].model` or a `harness.serves`
/// script.
///
/// A type for the reason [`Identity`] is one: a blank is not a model, and a
/// result carrying `model: ""` would be a candidate asked for nothing and
/// refused for serving something else. Constructed only by [`Model::named`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Model(String);

impl Model {
    /// The model `raw` names, or the reason it names none.
    fn named(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("names no model".to_string());
        }
        Ok(Self(raw.to_string()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// One harness identity, which is a name.
///
/// A type rather than a `String` because the empty one is not an identity and
/// must not be able to reach a report: `harness` and `harness_id` are how a
/// consumer selects the same candidate again, and a result naming `""` is a turn
/// attributed to nothing. Constructed only by [`Identity::named`], so a value of
/// this type has a name in it by construction.
struct Identity(String);

impl Identity {
    /// The identity `raw` names, or the reason it names none.
    fn named(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("an identity chain candidate has no name".to_string());
        }
        Ok(Self(raw.to_string()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// A config's identity chain, in the order a run tries it: the first candidate is
/// the one a run that stepped past nothing reports, and the next is where a
/// refusal the chain steps past lands.
///
/// Every candidate is checked, not only the first — a nameless entry anywhere is
/// a config a real `oneharness` would refuse, and this turn not reaching it is no
/// reason to wave it through. Non-empty by construction.
struct Chain(Vec<Identity>);

impl Chain {
    /// The chain `candidates` names, or the reason it names none.
    fn of(candidates: &[String]) -> Result<Self, String> {
        let named = candidates
            .iter()
            .map(|candidate| Identity::named(candidate))
            .collect::<Result<Vec<_>, _>>()?;
        if named.is_empty() {
            return Err("its identity chain names no candidate to run the turn".to_string());
        }
        Ok(Self(named))
    }
}

/// What a config selects: the chain a turn under it is tried down, and the model
/// each candidate was asked for.
struct Selection {
    chain: Chain,
    /// The `model` of each `[harness.<id>]` section that states one, by id.
    requested: BTreeMap<String, Model>,
}

impl Selection {
    /// The candidate a run that steps past nothing runs as.
    fn first(&self) -> &Identity {
        &self.chain.0[0]
    }

    /// The candidate after `identity`, if the chain names one.
    fn after(&self, identity: &Identity) -> Option<&Identity> {
        let at = self
            .chain
            .0
            .iter()
            .position(|candidate| candidate.as_str() == identity.as_str())?;
        self.chain.0.get(at + 1)
    }

    /// The model `identity` was asked to run under, where its section states one.
    fn requested(&self, identity: &Identity) -> Option<&Model> {
        self.requested.get(identity.as_str())
    }
}

/// What a turn under the configs at `paths` selects, each later file layered
/// over the ones before it.
///
/// Read through oneharness's **own** config *loader*, by path and not by text,
/// for both halves of what the real CLI does with `--config`: a config the
/// sibling composed that the real CLI would refuse — an unknown key, an unknown
/// harness id — is refused here rather than answered around, and a config whose
/// chain or model lives in an `extends` parent selects what the real CLI selects
/// rather than what the one document says. Reading the text alone would discover
/// a chain for a role file that names one in its parent — a double answering a
/// turn nothing prepared. The `[harness.<id>]` section is that library's
/// declaration rather than a copy of it; what makes a chain resolvable at all is
/// [`Chain`]'s — what is left here is the one case a chain cannot answer.
fn selection(paths: &[String]) -> Result<Selection, String> {
    let paths: Vec<std::path::PathBuf> = paths.iter().map(std::path::PathBuf::from).collect();
    // Explicit files are never discovered, so the start directory is only ever
    // read for a relative path — the first file's own, as a single one had.
    let start = paths
        .first()
        .and_then(|path| path.parent())
        .unwrap_or(std::path::Path::new(""))
        .to_path_buf();
    let config = oneharness_core::io::config::load(&paths, false, &start)
        .map_err(|error| format!("this is not a config oneharness could run: {error}"))?
        .config;
    let chain = match &config.harnesses {
        Some(candidates) => Chain::of(candidates)?,
        // What oneharness does with a config that names no chain: discover one.
        // There is one harness in this suite, so that is what it discovers.
        None => Chain(vec![Identity::named(DISCOVERED)?]),
    };
    let requested = config
        .harness
        .iter()
        .filter_map(|(id, section)| section.model.as_deref().map(|model| (id, model)))
        .map(|(id, model)| {
            Model::named(model)
                .map(|model| (id.clone(), model))
                .map_err(|reason| format!("[harness.{id}].model {reason}"))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    Ok(Selection { chain, requested })
}

/// The identity oneharness discovers when a config names no chain — the only one
/// this suite provides a binary for, at `ONEHARNESS_BIN_CLAUDE_CODE`.
const DISCOVERED: &str = "claude-code";

/// The prompt this turn was given.
///
/// onejudge sends it on **stdin**, behind `--prompt-file -`: that is what keeps a
/// transcript that grows with every turn under the OS argument ceiling. `--prompt`
/// is taken too, because it is the same value by another spelling and a double
/// that refused it would be refusing a legal `oneharness run`.
///
/// Blank is no prompt, whichever spelling it arrived in: a turn with nothing to
/// answer is a caller that composed one wrongly, and both ways in are held to
/// that so a journey cannot pass on the argv what it would be refused on stdin.
fn prompt(args: &[String]) -> Option<String> {
    if let Some(prompt) = fake::flag(args, "--prompt") {
        return (!prompt.trim().is_empty()).then_some(prompt);
    }
    if fake::flag(args, "--prompt-file").as_deref() != Some("-") {
        return None;
    }
    use std::io::Read;
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

#[allow(
    clippy::too_many_arguments,
    reason = "one turn's whole context, handed on to `work` as it arrived"
)]
fn agent_turn(
    prompt: &str,
    cwd: &str,
    dir: &std::path::Path,
    selection: &Selection,
    configs: &[String],
    history: Option<&History>,
    mode: PermissionMode,
    view: View,
) -> ExitCode {
    match work(prompt, cwd, dir, selection, configs, history, mode, view) {
        Ok(outcome) => outcome.exit_code(),
        Err(refusal) => fake::refuse(&refusal),
    }
}

/// The turn itself, answering with how it *ended* — which is not the same as this
/// process having refused, and is why the two are separate results: a turn that
/// did the work and did not get there still streamed and still reported, and a
/// refusal never started.
#[allow(
    clippy::too_many_arguments,
    reason = "one turn's whole context — see `agent_turn`"
)]
fn work(
    prompt: &str,
    cwd: &str,
    dir: &std::path::Path,
    selection: &Selection,
    configs: &[String],
    history: Option<&History>,
    mode: PermissionMode,
    view: View,
) -> Result<Outcome, String> {
    let ran = chain_step(dir, selection)?;
    // A worker turn that leaves something behind in the worktree it was given.
    // Only when scripted, and only for the worker: a publication needs a diff —
    // `onevcs publish` on a clean tree publishes nothing and says so — and a
    // journey that means to reach a real change request has to have a turn that
    // made one. Every other journey here is about the dispatch, and a file
    // appearing in a worktree unasked would be a change nobody made.
    let observing = prompt.contains("Observe this run");
    if !observing {
        if let Some(body) = fake::node_script(dir, "harness", "work") {
            let path = std::path::Path::new(cwd).join(WORK_FILE);
            std::fs::write(&path, format!("{body}\n"))
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
            // Recorded where every other thing a double did is recorded: a
            // publication that turns out to have had nothing to publish is
            // asked, first, whether the turn before it wrote anything.
            fake::record(dir, "oneharness-work", &[path.display().to_string()]);
        }
        // A worker that runs a **nested tool which is itself an `oneharness
        // run`** — what a repository's own agent structure may do under a
        // dispatch, and what the engine can see only through the environment
        // this process inherited and hands on. Each line of `harness.nested` is
        // the extra arguments of one such run, and each is run through this
        // very executable — the oneharness a nested tool under this dispatch
        // resolves — as a judge-side evaluator turn over the outer turn's own
        // config, inheriting this process's environment untouched, and recorded
        // with its exit. Judge-side on purpose: an agent-side nested turn would
        // read this script again and nest without end.
        if let Some(script) = fake::node_script(dir, "harness", "nested") {
            let this = std::env::current_exe()
                .map_err(|error| format!("cannot name this executable: {error}"))?;
            for extra in script.lines().filter(|line| !line.trim().is_empty()) {
                let status = std::process::Command::new(&this)
                    .args(["run", "--format", "json", "--compact"])
                    .args(
                        configs
                            .iter()
                            .flat_map(|config| ["--config", config.as_str()]),
                    )
                    .args(extra.split_whitespace())
                    .args(["--prompt", fake::EVALUATOR_OPENING])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .status()
                    .map_err(|error| format!("cannot run the nested oneharness: {error}"))?;
                fake::record(
                    dir,
                    "oneharness-nested",
                    &[
                        extra.trim().to_string(),
                        status.code().unwrap_or(-1).to_string(),
                    ],
                );
            }
        }
    }

    // The turn itself. The monitor member's prompt says it is watching the run,
    // so this turn watches it — the same work the `oneagentgraph` double does
    // when it is standing in for the whole sibling. It changes nothing: no
    // engine verb exists for it to run.
    //
    // `harness.fail` is the other way a turn ends: it did the work and did not
    // get there. Scripted rather than inferred, because a turn that fails
    // *after* it has started and streamed is its own case — a member settles on
    // the pair of a non-zero exit and a report that says the run failed, and that
    // pair is what a caller reading the graph's settlement sees. Without it the
    // only failing member this suite could produce was one that refused on the
    // way in, which never reaches a settlement at all.
    // `harness.rejects-once` is the provider refusing one turn and answering the next: taken
    // by the turn that meets it, so the dispatch asked again finds it gone.
    let rejected_once = std::fs::remove_file(dir.join("harness.rejects-once")).is_ok();
    let outcome = if rejected_once || fake::node_script(dir, "harness", "rejects").is_some() {
        Outcome::ProviderRejected
    } else if fake::node_script(dir, "harness", "fail").is_some()
        || (observing && fake::observe(dir) != ExitCode::SUCCESS)
    {
        Outcome::TurnFailed
    } else {
        Outcome::Answered
    };

    // What the agent thought before it acted, then the exchange: the order a
    // real turn reaches them in, and every kind a person watching it reads.
    // A streamed turn with history on begins its history run before its first
    // event and says where on the stream, as the real CLI does: the opening line
    // carrying the whole prompt is on disk, and the `run-started` line is what
    // lets the sibling stamp each record it relays with a reference into it.
    let begun = match (history, view) {
        (Some(history), View::Json { .. }) => {
            let begun = history.begin(std::path::Path::new(cwd), prompt, &ran.identity)?;
            view.begun(&begun.0.run_begun(&begun.1, begun.2))?;
            Some(begun)
        }
        _ => None,
    };
    let mut events = vec![
        spoken(0, "reasoning", REASONED),
        call(1, "echo the turn ran"),
        observation(2),
    ];
    let mut drew_any = false;
    // Each event is on disk before it is drawn, as the real CLI appends every
    // normalized event to the session before it reaches the stream: a record
    // the sibling relays off this stream resolves the moment it is relayed.
    let mut persisted = std::collections::BTreeSet::new();
    let mut draw = |event: &ActionEvent| -> Result<bool, String> {
        if let Some((writer, identity, run_id)) = &begun {
            writer
                .append_event(*run_id, identity.as_str(), event.clone())
                .map_err(|error| format!("cannot append a live history event: {error}"))?;
            persisted.insert(event.index);
        }
        view.event(event)
    };
    // `turn.file-changes` holds the changes this turn's history records beside its
    // tool calls, one per line: the first after the opening exchange, and the rest
    // after the held one, once `turn.change.go` is there.
    let mut changes = if observing {
        Vec::new()
    } else {
        scripted_changes(dir)?
    }
    .into_iter();
    if let Some(change) = changes.next() {
        events.push(file_change(events.len(), change));
    }
    for event in &events {
        drew_any |= draw(event)?;
    }
    // A worker turn that reports again after a hold: what a live readout of a
    // running dispatch is read against. The first event proves the stream
    // arrives; a second, released while the node is still in flight, proves the
    // readout *advances*. The driver's own turn is left alone — it is the
    // member running the engine verbs, not the one being watched.
    let gates = if !observing && dir.join("turn.hold").exists() {
        turn_gates(dir, prompt)?
    } else {
        None
    };
    let mut ran_on = prompt.to_string();
    let hold = || {
        gates
            .as_ref()
            .and_then(|[go, _]| control::hold(&dir.join(go)))
    };
    let mut redirect = hold();
    let redirected = redirect.is_some();
    // A replacement turn ends as soon as it opens, unless a journey scripts
    // `turn.hold-replacement`: then it is held on the same gate, so a redirect
    // that follows finds it live and aborts it in turn.
    let hold_replacement = fake::node_script(dir, "turn", "hold-replacement").is_some();
    while let Some(taken) = redirect {
        // Aborted: the held turn never ends on its own, and its replacement
        // opens on the redirect's input — recorded as the prompt it is.
        fake::record(dir, TURN_ABORTED, &[ran_on]);
        let mut replacement = vec![taken.input.clone()];
        for config in configs {
            replacement.push(std::fs::read_to_string(config).unwrap_or_default());
        }
        fake::record(dir, "oneharness-config", &replacement);
        ran_on = taken.input.clone();
        if hold_replacement {
            control::reopen();
        }
        taken.delivered();
        redirect = if hold_replacement { hold() } else { None };
    }
    // A redirected turn never makes the calls a released one does.
    if let Some([go, settle]) = gates.filter(|_| !redirected) {
        // The call a held turn makes once released: a journey names its command
        // with `turn.held-call`, and it is `cargo llvm-cov --workspace` otherwise;
        // and what it returned with `turn.held-output`, [`OBSERVED`] otherwise.
        let command = fake::node_script(dir, "turn", "held-call")
            .unwrap_or_else(|| "cargo llvm-cov --workspace".to_string());
        let next = events.len();
        let mut answered = observation(next + 1);
        if let Some(output) = fake::node_script(dir, "turn", "held-output") {
            answered.output = Some(output);
        }
        let held = [call(next, &command), answered];
        for event in &held {
            drew_any |= draw(event)?;
        }
        events.extend(held);
        for change in changes {
            fake::wait_for(&dir.join("turn.change.go"));
            let change = file_change(events.len(), change);
            drew_any |= draw(&change)?;
            events.push(change);
        }
        // Held again, so the node is *still in flight* when the second reading
        // is taken: a readout that only advances as the dispatch ends proves
        // nothing about supervising a live one.
        fake::wait_for(&dir.join(&settle));
        // A journey that needs the turn *after* this one held too asks for it
        // with `turn.hold-each`, and the gates are consumed here rather than
        // re-armed by the journey afterwards. Re-arming from outside is a race
        // against the next turn, which starts as soon as this one ends — and
        // the one journey that needs it is about what a note did to a node that
        // is still in flight, which is exactly the window that race loses.
        //
        // The script's own text narrows it to the member whose prompt carries
        // that text, because the default gates are one pair for the whole world: a
        // second node's turn consuming them would take the gate the first one is
        // still waiting on, and hang it.
        if fake::node_script(dir, "turn", "hold-each")
            .is_some_and(|marker| marker.trim().is_empty() || prompt.contains(marker.trim()))
        {
            for gate in [&go, &settle] {
                let _ = std::fs::remove_file(dir.join(gate));
            }
        }
    }

    // The agent's own last words close the turn, as a real turn's final
    // message does: the same text its report answers with.
    let said = spoken(events.len(), "message", outcome.text());
    drew_any |= draw(&said)?;
    events.push(said);

    fake::record(dir, TURN_ENDED, &[ran_on.clone()]);
    let mut report = report(outcome.text(), Some(events), outcome, &ran.identity, mode);
    report.results[0].observed_model = ran
        .observed_model
        .as_ref()
        .map(|model| model.as_str().to_string());
    if let Some(refused) = ran.refused {
        // The candidate stepped past goes first, as oneharness orders a chain's
        // attempts, and the fallback block says which one ran — with the reason
        // read through oneharness's own rule rather than restated beside it.
        let reason = startup_failure_reason(
            refused.status,
            refused.failure_kind,
            false,
            refused.work.unwrap_or(RunWork::None),
        )
        .ok_or_else(|| {
            format!(
                "a chain does not step past a candidate refused as {:?}",
                refused.failure_kind
            )
        })?;
        report.fallback = Some(FallbackReport {
            ran: Some(ran.identity.as_str().to_string()),
            fell_through: vec![FallThrough {
                harness: refused.harness.clone(),
                reason,
                detail: refused.error.clone(),
            }],
            stopped_without_work: false,
        });
        report.results.insert(0, refused);
    }
    if let Some(history) = history {
        report.history_file = Some(history.write(
            std::path::Path::new(cwd),
            &ran_on,
            mode,
            &report.results,
            begun.map(|begun| (begun, persisted)),
        )?);
    }
    view.closing(report, drew_any)?;
    Ok(outcome)
}

/// How this turn's chain resolved: the candidate that ran the turn, what its
/// server said the turn would run under, and the candidate stepped past on the
/// way, if any.
struct Ran {
    identity: Identity,
    /// The model the candidate's server reported the turn would run under —
    /// only where the harness stand-in reports one, which is where a journey
    /// scripted `harness.serves`. `None` is the honest answer on every other
    /// path, exactly as it is on every oneharness path but codex's app-server.
    observed_model: Option<Model>,
    /// The first candidate, refused before any token was spent, in oneharness's
    /// own result shape — the one a supervisor attributes and a chain steps past.
    refused: Option<RunResult>,
}

/// Resolve the chain: which candidate runs this turn, and whether the first was
/// stepped past.
///
/// `harness.serves` scripts what the first candidate's server says the thread
/// would run under — codex's `thread/start` statement, made before any token is
/// spent — and it is held against that candidate's own `model` the way
/// oneharness holds it. A chain with nothing after a refused candidate is a
/// scenario nobody wrote here, and is refused rather than acted out as exhausted.
fn chain_step(dir: &std::path::Path, selection: &Selection) -> Result<Ran, String> {
    let first = selection.first();
    let Some(served) = fake::node_script(dir, "harness", "serves") else {
        return Ok(Ran {
            identity: Identity::named(first.as_str())?,
            observed_model: None,
            refused: None,
        });
    };
    let served = Model::named(&served).map_err(|reason| format!("harness.serves {reason}"))?;
    match selection.requested(first) {
        Some(requested) if *requested != served => {
            let next = selection.after(first).ok_or_else(|| {
                format!(
                    "the chain names nothing after '{}', which was refused for serving {:?} \
                     where {:?} was requested; a chain this double steps past has a next \
                     candidate",
                    first.as_str(),
                    served.as_str(),
                    requested.as_str()
                )
            })?;
            Ok(Ran {
                identity: Identity::named(next.as_str())?,
                observed_model: None,
                refused: Some(refused(first, requested, &served)),
            })
        }
        _ => Ok(Ran {
            identity: Identity::named(first.as_str())?,
            observed_model: Some(served),
            refused: None,
        }),
    }
}

/// The result oneharness writes for a candidate refused before its turn started
/// because the server named a model other than the requested one: no exit code,
/// because the server was torn down rather than exited, and the `error` composed
/// by that library's [`DialogueRefusal`] so the sentence is oneharness's.
fn refused(identity: &Identity, requested: &Model, served: &Model) -> RunResult {
    let refusal = DialogueRefusal::ModelMismatch {
        requested: requested.as_str().to_string(),
        observed: served.as_str().to_string(),
    };
    RunResult {
        domain: None,
        skills_invoked: None,
        text_chars: None,
        harness: identity.as_str().into(),
        variant: None,
        harness_id: identity.as_str().into(),
        bin: identity.as_str().into(),
        available: true,
        status: Status::Nonzero,
        prompt: None,
        model: Some(requested.as_str().to_string()),
        observed_model: Some(served.as_str().to_string()),
        exit_code: None,
        duration_ms: Some(1),
        telemetry: None,
        command: vec![identity.as_str().into(), "app-server".into()],
        output_format: OutputFormat::StreamJson,
        text: None,
        text_source: None,
        usage: Usage {
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_usd: None,
        },
        usage_source: None,
        calls: None,
        diagnostics: Vec::new(),
        skills: Vec::new(),
        overlay_env: std::collections::BTreeMap::new(),
        overlay_timings: None,
        codex_reindex: None,
        startup: None,
        session_id: None,
        events: None,
        events_source: None,
        structured: None,
        schema_valid: None,
        schema_attempts: None,
        schema_error: None,
        failure_kind: Some(FailureKind::ModelMismatch),
        failure_kind_source: Some("app-server".into()),
        work: None,
        stdout: String::new(),
        stderr: String::new(),
        error: Some(refusal.error(identity.as_str())),
    }
}

/// This run's history, as the real `oneharness run` resolves it: whether it is
/// on, the store, the session's name and labels, and the run's pointer file.
///
/// The argv's own say — `--history`, `--no-history`, `--history-name` — over
/// the `ONEHARNESS_*` environment, read through the core's **own** reader
/// (`config::from_env`) so the double reads exactly the keys the real CLI reads
/// and refuses exactly the values it refuses. Which is the point: the engine
/// under test stamps a launch through that environment and nothing else, so a
/// double that ignored it would prove nothing about what a repository's
/// oneharness meets. The store is where the environment resolves it —
/// `ONEHARNESS_HISTORY_DIR`, else the platform state directory — and never a
/// directory of this double's own choosing: a journey redirects the platform
/// state directory (`XDG_STATE_HOME`; `%LOCALAPPDATA%` on Windows) so that
/// resolution lands inside its world, exactly as an operator's process
/// resolves it into theirs.
#[derive(Debug)]
struct History {
    store: std::path::PathBuf,
    name: String,
    labels: HistoryLabels,
    pointer_file: Option<std::path::PathBuf>,
}

impl History {
    /// `None` is history off — the default, as it is for the real CLI.
    fn of(args: &[String], prompt: &str) -> Result<Option<Self>, String> {
        let env = oneharness_core::domain::config::from_env(|name| std::env::var(name).ok())
            .map_err(|error| {
                format!("the ONEHARNESS_* environment is not one oneharness runs under: {error}")
            })?
            .unwrap_or_default();
        // CLI over environment over the built-in default, as the real CLI ranks
        // them: `--no-history` beats a launch's `ONEHARNESS_HISTORY=1`.
        // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the ranking
        // is the core's own, in `io::run`'s private history opener, and the core does
        // not publish it as data — `RunRequest::no_history` states it in prose only
        // — so a double that must answer "history on or off" restates it; what holds
        // the restatement is `tests/e2e/agents.rs`, whose `--no-history` turn leaves
        // no pointer line while the launch's environment says history is on.
        let enabled = if args.iter().any(|arg| arg == "--no-history") {
            false
        } else if args.iter().any(|arg| arg == "--history") {
            true
        } else {
            env.history.unwrap_or(false)
        };
        // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
        if !enabled {
            return Ok(None);
        }
        // Refused rather than warned past as the real CLI does: a double that
        // quietly skipped history would leave a journey asserting on a store
        // that was never written, with nothing saying why.
        let store = oneharness_core::io::history::resolve_dir(env.history_dir.as_deref())
            .ok_or_else(|| {
                "history is on and no store could be resolved: set ONEHARNESS_HISTORY_DIR, or \
                 the platform state directory oneharness-core resolves its default under"
                    .to_string()
            })?;
        Ok(Some(History {
            store,
            name: fake::flag(args, "--history-name").unwrap_or_else(|| session_name(prompt)),
            labels: env.history_labels.unwrap_or_default(),
            pointer_file: env
                .history_pointer_file
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from),
        }))
    }

    /// Write this run's history records — one per attempted candidate, in
    /// result order — through oneharness's **own** writer, which chooses each
    /// record's schema version from what it carries and, when the run names a
    /// pointer file, appends that run's pointer line as it begins each harness
    /// run; and answer with the session file's path for the report's
    /// `history_file`.
    fn write(
        &self,
        project: &std::path::Path,
        prompt: &str,
        mode: PermissionMode,
        results: &[RunResult],
        begun: Option<(Begun, std::collections::BTreeSet<usize>)>,
    ) -> Result<String, String> {
        let (writer, mut begun) = match begun {
            Some(((writer, identity, run_id), persisted)) => {
                (writer, Some((identity, run_id, persisted)))
            }
            None => (self.open(project)?, None),
        };
        for result in results {
            // The identity the pointer line names, parsed by the library's own
            // grammar: a result naming a harness oneharness does not know is a
            // report the real CLI could not have written.
            let identity: HarnessIdentity = result.harness_id.parse().map_err(|error| {
                format!(
                    "the result's harness id '{}' is not a harness identity: {error}",
                    result.harness_id
                )
            })?;
            // The candidate the stream already announced keeps the id it was
            // announced under, so what was relayed resolves to what is written.
            let (run_id, persisted) = match begun.take() {
                Some((announced, run_id, persisted)) if announced == identity => {
                    (run_id, persisted)
                }
                other => {
                    begun = other;
                    (
                        writer.begin_harness_run(&identity, prompt),
                        std::collections::BTreeSet::new(),
                    )
                }
            };
            writer
                .append_streamed(
                    run_id,
                    mode,
                    result.model.as_deref(),
                    prompt,
                    result,
                    &persisted,
                )
                .map_err(|error| {
                    format!(
                        "cannot write the history record for '{}': {error}",
                        result.harness_id
                    )
                })?;
        }
        Ok(writer.path().display().to_string())
    }

    /// Open this run's session file, as the real CLI does once per invocation.
    fn open(&self, project: &std::path::Path) -> Result<HistoryWriter, String> {
        Ok(
            HistoryWriter::open(&self.store, project, &self.name, self.labels.clone())
                .map_err(|error| {
                    format!(
                        "cannot open a history session under {}: {error}",
                        self.store.display()
                    )
                })?
                .with_pointer_file(self.pointer_file.clone()),
        )
    }

    /// Begin the candidate that runs: its opening line and pointer line written,
    /// and the id its events will be recorded under.
    fn begin(
        &self,
        project: &std::path::Path,
        prompt: &str,
        identity: &Identity,
    ) -> Result<Begun, String> {
        let writer = self.open(project)?;
        let identity: HarnessIdentity = identity.as_str().parse().map_err(|error| {
            format!(
                "the running harness id '{}' is not a harness identity: {error}",
                identity.as_str()
            )
        })?;
        let run_id = writer.begin_harness_run(&identity, prompt);
        Ok((writer, identity, run_id))
    }
}

/// A candidate whose history run began before its events: the session's
/// writer, the candidate, and the id it was begun under.
type Begun = (
    HistoryWriter,
    HarnessIdentity,
    oneharness_core::domain::history::HistoryId,
);

/// The side that supervises: one buffered document carrying the answer.
///
/// Two questions reach it over one conversation and both arrive as the same argv,
/// so the prompt is the only thing that tells them apart. A third is refused
/// rather than guessed at: onejudge reads each answer strictly, and one given to
/// the wrong question is a protocol failure it reports as the *member* dying.
#[allow(
    clippy::too_many_arguments,
    reason = "one judgement's whole context, as `agent_turn` carries one turn's"
)]
fn judge_turn(
    prompt: &str,
    cwd: Option<&str>,
    dir: &std::path::Path,
    identity: &Identity,
    history: Option<&History>,
    mode: PermissionMode,
    view: View,
    streamed: bool,
) -> ExitCode {
    let project = match cwd {
        Some(cwd) => std::path::PathBuf::from(cwd),
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(error) => {
                return fake::refuse(&format!("this process has no working directory: {error}"))
            }
        },
    };
    // A streamed judgement says where its history is before it answers, as the
    // agent side does — which is what lets a judge's own words be relayed as a
    // reference into its own session.
    let begun = match (history, view, streamed) {
        (Some(history), View::Json { .. }, true) => {
            match history.begin(&project, prompt, identity).and_then(|begun| {
                view.begun(&begun.0.run_begun(&begun.1, begun.2))?;
                Ok(begun)
            }) {
                Ok(begun) => Some(begun),
                Err(refusal) => return fake::refuse(&refusal),
            }
        }
        _ => None,
    };
    let mut ran_on = prompt.to_string();
    let answer = if prompt.contains(SUPERVISOR_OPENING) {
        match hold_the_supervisor(dir) {
            // Aborted, as a held worker turn is: the decision is re-taken on the
            // redirect's input, which is the replacement turn's whole prompt.
            Some(redirect) => {
                fake::record(dir, TURN_ABORTED, &[prompt.to_string()]);
                fake::record(
                    dir,
                    "oneharness-config",
                    std::slice::from_ref(&redirect.input),
                );
                let decided = supervision(dir);
                ran_on.clone_from(&redirect.input);
                redirect.delivered();
                decided
            }
            None => supervision(dir),
        }
    } else if prompt.contains(fake::EVALUATOR_OPENING) {
        verdict(dir)
    } else {
        Err(format!(
            "the judge side was asked something this double does not answer; it speaks the \
             supervisor decision ({SUPERVISOR_OPENING:?}) and the boolean verdict ({:?}), \
             and nothing else",
            fake::EVALUATOR_OPENING
        ))
    };
    // A judgement is `Answered` whatever it decided: the turn that reached the
    // decision succeeded, and a supervisor saying the work is not done is not a
    // harness that failed to run. Its history is written as the real CLI writes
    // it — this side is one `oneharness run` too, and the record a journey
    // finds through the run's pointer file is every turn's, not the worker's
    // alone. The project is the worktree where the question was about one, and
    // this process's own directory otherwise, as the real CLI's `project_start`
    // is.
    fake::record(dir, TURN_ENDED, &[ran_on]);
    let recorded = answer.and_then(|answer| {
        let mut report = report(&answer, None, Outcome::Answered, identity, mode);
        if let Some(history) = history {
            report.history_file = Some(history.write(
                &project,
                prompt,
                mode,
                &report.results,
                begun.map(|begun| (begun, std::collections::BTreeSet::new())),
            )?);
        }
        // Streamed, the answer is the stream's terminal `result` line; buffered,
        // it is the one document.
        if streamed {
            view.closing(report, false).map(|()| String::new())
        } else {
            view.report(&report)
        }
    });
    match recorded {
        Ok(document) => {
            print!("{document}");
            ExitCode::SUCCESS
        }
        Err(refusal) => fake::refuse(&refusal),
    }
}

/// The supervisor's decision: send the agent back when a journey scripted an
/// instruction for it to send, and otherwise call the work done.
///
/// **A bounded number of times**, counted rather than remembered by a marker:
/// each turn is its own process, so without a bound the conversation would only
/// ever end at its turn ceiling. Counted before the instruction is handed over,
/// so a later ask reads it whether or not the turn it asked for got anywhere.
///
/// The bound is one unless a journey names another with `judge.asks-again-times`,
/// which exists for the one shape a single ask cannot state: a supervisor
/// decision *re-taken* — as a note delivered into a live judge turn re-takes it —
/// that is still not the conversation's last, so the note rides a response that
/// opens another worker turn rather than one that ends the work.
fn supervision(dir: &std::path::Path) -> Result<String, String> {
    let asked_again = dir.join("judge.asked-again");
    let nth = fake::count(dir, "judge-supervision");
    let times = asks_again_times(dir)?;
    match fake::node_script(dir, "judge", "asks-again") {
        Some(instruction) if nth <= times => {
            fake::record(dir, "judge-asks-again", std::slice::from_ref(&instruction));
            // Refused rather than unwrapped: a marker this process could not write
            // is a journey reading a conversation whose shape it cannot see.
            std::fs::write(&asked_again, &instruction).map_err(|error| {
                format!(
                    "cannot record the supervisor's ask at {}: {error}",
                    asked_again.display()
                )
            })?;
            document(&serde_json::json!({
                "completion": false,
                "message": instruction,
                "reason": "the work is not there yet",
            }))
        }
        _ => Ok(SUPERVISED_COMPLETE.to_string()),
    }
}

/// How many supervisor decisions send the agent back before one calls it done.
///
/// One, unless `judge.asks-again-times` names another. A script holding anything
/// that is not a count is a scenario nobody wrote, and reading it as the default
/// would run a journey against a conversation it did not ask for.
fn asks_again_times(dir: &std::path::Path) -> Result<usize, String> {
    match fake::node_script(dir, "judge", "asks-again-times") {
        None => Ok(1),
        Some(text) => text.parse().map_err(|error| {
            format!("judge.asks-again-times holds {text:?}, which is not a count: {error}")
        }),
    }
}

/// The pair of gates a held worker turn waits on: `turn.go` and `turn.settle`,
/// unless `turn.gates` names others — and `None`, for a turn that is not held.
///
/// The default pair is one for the whole world, so releasing it releases every
/// held turn at once. A journey about one held conversation answering while
/// another is still held names a pair per turn instead: each line of
/// `turn.gates` is `<marker> <name>` — the name is its last word — and a turn
/// whose prompt carries `<marker>` waits on `<name>.go` and `<name>.settle`; the
/// first line that matches wins. Where `turn.gates` is written, a turn whose
/// prompt carries none of its markers is not held: a journey naming its gates
/// holds exactly the turns it names.
///
/// A line with no marker, or a name that is not one file name of letters,
/// digits, `-` and `_`, is a scenario nobody wrote, and is refused rather than
/// read as something it might have meant — wherever it stands, so every line is
/// read before any is matched.
fn turn_gates(dir: &std::path::Path, prompt: &str) -> Result<Option<[String; 2]>, String> {
    let pair = |name: &str| Some([format!("{name}.go"), format!("{name}.settle")]);
    let Some(gates) = fake::node_script(dir, "turn", "gates") else {
        return Ok(pair("turn"));
    };
    let mut named_gates = Vec::new();
    for line in gates.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let named = line
            .rsplit_once(' ')
            .map(|(marker, name)| (marker.trim(), name))
            .filter(|(marker, name)| {
                !marker.is_empty()
                    && !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            });
        let Some((marker, name)) = named else {
            return Err(format!(
                "turn.gates holds {line:?}, which is not `<marker> <name>` with a name of \
                 letters, digits, `-` and `_`"
            ));
        };
        named_gates.push((marker, name));
    }
    Ok(named_gates
        .into_iter()
        .find(|(marker, _)| prompt.contains(marker))
        .and_then(|(_, name)| pair(name)))
}

/// Hold this supervisor turn open, when a journey asked for one that is.
///
/// The judge's side of `turn.hold`, and the only way a journey can offer anything
/// — a manager's note, in particular — while the **supervisor** is the party
/// taking a turn: a worker hold reaches the other party and holds the wrong one.
/// The marker is written before the wait so the journey can tell a supervisor turn
/// that is live from one that has not opened yet, and the gate is a file rather
/// than a clock so the note really arrives inside the turn.
///
/// The gate is not consumed, so a decision re-taken *because* of what arrived
/// runs straight through: what a journey holds is the turn it is delivering into,
/// not every turn after it.
///
/// Under `harness.control` the hold can end the other way too: a redirect
/// aborts it, and what comes back is that redirect, for the decision to be
/// re-taken on.
fn hold_the_supervisor(dir: &std::path::Path) -> Option<control::Redirect> {
    fake::node_script(dir, "judge", "hold")?;
    let holding = dir.join("judge.holding");
    if let Err(error) = std::fs::write(&holding, "holding") {
        fake::fail(&format!(
            "cannot say the supervisor turn is live at {}: {error}",
            holding.display()
        ));
    }
    control::hold(&dir.join("judge.go"))
}

/// The evaluator's verdict over the finished conversation: the criterion holds,
/// unless a journey scripted `judge.unmet` with the reason it does not.
///
/// The one way a member fails its **own** bar through the real supervisor: a
/// conversation the supervisor called complete and the evaluator then refused
/// settles `completed: false` on its verdict, where every other failure this
/// double can act out is a harness that refused, died, or contradicted itself.
fn verdict(dir: &std::path::Path) -> Result<String, String> {
    match fake::node_script(dir, "judge", "unmet") {
        Some(reason) if !reason.trim().is_empty() => {
            document(&serde_json::json!({"value": false, "reason": reason.trim()}))
        }
        Some(_) => Err("judge.unmet names no reason the criterion is unmet".to_string()),
        None => Ok(CRITERION_MET.to_string()),
    }
}

/// How a turn ended.
///
/// One value rather than a boolean beside four uses of it: held apart, the words,
/// the `status`, the exit code, the `error` and this process's own exit could each
/// say something the others do not — and a result reporting success beside a
/// non-zero exit is exactly the pair a caller settles a member on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The turn reached what it was asked for.
    Answered,
    /// It did not, and says so in the report as well as with a non-zero exit.
    TurnFailed,
    /// The turn **ran, answered and was billed**, and the provider then rejected
    /// it — declared in the same terminal record while the process exits 0. What
    /// oneharness writes down for such a turn is a record that contradicts its own
    /// classification: `status: ok`, `exit_code: 0` and billed usage beside
    /// `failure_kind: rate_limit`. This double writes exactly that record, in
    /// oneharness's own types, because it is the pair a supervisor has to
    /// reconcile and no other outcome here can produce it.
    ProviderRejected,
}

impl Outcome {
    /// The visible answer, which is also the turn's last words.
    ///
    /// The same every time, so a journey can read a turn's own words back rather
    /// than assert that it had some: `tests/e2e/dispatch.rs` finds them in a
    /// rendered transcript and `tests/e2e/turns.rs` in a relayed `turn-message`,
    /// so a double that changed its mind about what a turn says fails in both
    /// places rather than passing quietly in either.
    ///
    /// A failing turn still *answers*. A double that fell silent instead would be
    /// the other failure — a producer that died mid-stream, which onejudge
    /// classifies as a broken transport rather than as a turn that did not get
    /// there.
    fn text(self) -> &'static str {
        match self {
            Self::Answered | Self::ProviderRejected => "Ran what the task asked for.",
            Self::TurnFailed => "The turn did the work and did not get there.",
        }
    }

    /// The `status` this turn's result carries.
    fn status(self) -> Status {
        match self {
            // `Ok` on the rejection too, and that is the whole point: the process
            // ran to completion, so the record says so however the turn was
            // classified.
            Self::Answered | Self::ProviderRejected => Status::Ok,
            Self::TurnFailed => Status::Nonzero,
        }
    }

    /// The harness's own exit code, which the result reports and this process
    /// answers with.
    fn code(self) -> i32 {
        match self {
            Self::Answered | Self::ProviderRejected => 0,
            Self::TurnFailed => 1,
        }
    }

    /// The problem the result names, which is `null` on a turn that had none.
    ///
    /// `null` on the rejection as well: oneharness's record holds a failure text
    /// only where the status reported a failure, and this one says `ok` — so a
    /// text beside it is a record that library's own writer refuses, not the
    /// contradiction it writes. The classification alone is the contradiction.
    fn error(self) -> Option<String> {
        match self {
            Self::Answered | Self::ProviderRejected => None,
            Self::TurnFailed => Some(self.text().to_string()),
        }
    }

    /// What the harness classified this turn as, which is the field a supervisor
    /// publishes a death on. `None` where the record has nothing to say.
    fn failure_kind(self) -> Option<FailureKind> {
        match self {
            Self::Answered | Self::TurnFailed => None,
            Self::ProviderRejected => Some(FailureKind::RateLimit),
        }
    }

    /// What the provider billed for this turn.
    ///
    /// One token each is the ordinary reading; the rejection's is real money on a
    /// real turn, because *billed* is the half of the record that says a turn was
    /// paid for and got — the reading a reconciliation asks about.
    fn usage(self) -> Usage {
        match self {
            Self::Answered | Self::TurnFailed => Usage {
                input_tokens: Some(1),
                output_tokens: Some(1),
                cache_read_tokens: None,
                cache_write_tokens: None,
                cost_usd: None,
            },
            Self::ProviderRejected => Usage {
                input_tokens: Some(41233),
                output_tokens: Some(9812),
                cache_read_tokens: None,
                cache_write_tokens: None,
                cost_usd: Some(12.11),
            },
        }
    }

    /// What this run has to show for itself, which the report carries only where
    /// `failure_kind` has nothing to say — a success needs no such reading.
    ///
    /// A failing turn here is one that ran: it billed usage and it answers in its
    /// own words. Reported `none` instead, it would read to onejudge's fallback
    /// verdict as a candidate that never got started — which is a chain this
    /// double would fall through rather than the turn it is acting out.
    fn work(self) -> Option<RunWork> {
        match self {
            Self::Answered => None,
            Self::TurnFailed | Self::ProviderRejected => Some(RunWork::Done),
        }
    }

    fn exit_code(self) -> ExitCode {
        match self {
            Self::Answered | Self::ProviderRejected => ExitCode::SUCCESS,
            Self::TurnFailed => ExitCode::from(1),
        }
    }
}

/// What the tool below returned. Recognisable, and the same every time, so a
/// journey can assert on the observation a turn was given rather than on the fact
/// that it was given one.
const OBSERVED: &str = "the turn ran";

fn call(index: usize, command: &str) -> ActionEvent {
    ActionEvent {
        category: None,
        chars: None,
        kind: "tool_call".into(),
        name: Some("bash".into()),
        input: Some(serde_json::json!({"command": command})),
        output: None,
        index,
        tool_call_id: Some(format!("toolu_{index}")),
        started_at: None,
        finished_at: None,
        duration_ms: None,
        status: None,
        timing_source: None,
    }
}

/// What the agent reasoned before it reached for the tool. Recognisable for the
/// reason [`OBSERVED`] is.
const REASONED: &str = "The quickest proof is to run it.";

/// One of the agent's own items — its `message` or its `reasoning` — which is
/// text and nothing else: no tool, no input and no call identity.
fn spoken(index: usize, kind: &str, text: &str) -> ActionEvent {
    ActionEvent {
        category: None,
        chars: None,
        kind: kind.into(),
        name: None,
        input: None,
        output: Some(text.into()),
        index,
        tool_call_id: None,
        started_at: None,
        finished_at: None,
        duration_ms: None,
        status: None,
        timing_source: None,
    }
}

/// One line of `turn.file-changes`: a `files_changed` event's `input` and `output`,
/// as the history spells them. Not read through oneharness's own types, because what
/// a journey scripts may be what a later release of it writes.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptedChange {
    input: serde_json::Value,
    output: Option<String>,
}

fn scripted_changes(dir: &std::path::Path) -> Result<Vec<ScriptedChange>, String> {
    fake::node_script(dir, "turn", "file-changes")
        .unwrap_or_default()
        .lines()
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|error| format!("turn.file-changes holds {line:?}: {error}"))
        })
        .collect()
}

/// What changed on disk during a window of the turn, as the history records it.
fn file_change(index: usize, change: ScriptedChange) -> ActionEvent {
    ActionEvent {
        category: None,
        chars: None,
        kind: oneharness_core::domain::file_changes::KIND.into(),
        name: None,
        input: Some(change.input),
        output: change.output,
        index,
        tool_call_id: None,
        started_at: None,
        finished_at: None,
        duration_ms: None,
        status: None,
        timing_source: None,
    }
}

/// The observation that answered the call before it, joined to it by the same
/// call id.
///
/// Emitted with every call rather than scripted, because a real turn has no other
/// way to go: a model that asked for a tool and was told nothing could not take
/// another step. It carries **no tool name**, which is the shape rather than an
/// omission — a result answers a call already named.
fn observation(index: usize) -> ActionEvent {
    ActionEvent {
        category: None,
        chars: None,
        kind: "tool_result".into(),
        name: None,
        input: None,
        output: Some(OBSERVED.into()),
        index,
        tool_call_id: Some(format!("toolu_{}", index - 1)),
        started_at: None,
        finished_at: None,
        duration_ms: None,
        status: None,
        timing_source: None,
    }
}

/// One document, serialized by the library that declares it.
///
/// Fallible rather than unwrapped, because what a refusal costs is the whole
/// difference: a panic here reaches onejudge as a producer that died mid-stream,
/// which it classifies and reports as the *member* failing. The message says
/// which document, so the journey reading that member's death is told the double
/// could not write one rather than left to infer it from a stack trace on a
/// stderr nobody kept.
fn document<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value)
        .map_err(|error| format!("cannot serialize what this turn answers with: {error}"))
}

/// The report one turn answers with, where `said` is what onejudge reads back as
/// the turn's reply.
///
/// Free text rather than [`Outcome::text`] because the two sides do not answer the
/// same way: the agent's words *are* its outcome, and the supervisor's are a
/// decision it reached over a turn that succeeded.
///
/// `fallback` is absent, which is what says this run stepped past nothing — a
/// report with a chain and no `ran` is an exhausted chain, and this turn ran.
/// [`work`] adds the block, and the candidate it stepped past, where the chain
/// did step.
fn report(
    said: &str,
    events: Option<Vec<ActionEvent>>,
    outcome: Outcome,
    identity: &Identity,
    mode: PermissionMode,
) -> RunReport {
    RunReport {
        schema_version: SCHEMA_VERSION.into(),
        oneharness_version: "0.0.0-fake".into(),
        prompt: String::new(),
        model: None,
        models: None,
        resume: None,
        fork: false,
        session: control::session_reported(),
        permission_mode: mode,
        bypass_permissions: mode == PermissionMode::Bypass,
        dry_run: false,
        schema: None,
        schema_max_retries: None,
        batch: None,
        fallback: None,
        mock_rules: None,
        spy_file: None,
        history_file: None,
        config_files: Vec::new(),
        control: control::reported(),
        results: vec![RunResult {
            domain: None,
            skills_invoked: None,
            text_chars: None,
            harness: identity.as_str().into(),
            variant: None,
            harness_id: identity.as_str().into(),
            bin: "fake-claude".into(),
            available: true,
            status: outcome.status(),
            prompt: None,
            model: None,
            observed_model: None,
            exit_code: Some(outcome.code()),
            duration_ms: Some(1),
            telemetry: None,
            command: vec!["fake-claude".into()],
            output_format: OutputFormat::StreamJson,
            text: Some(said.into()),
            text_source: Some("json:result".into()),
            usage: outcome.usage(),
            usage_source: Some("json".into()),
            calls: None,
            diagnostics: Vec::new(),
            skills: Vec::new(),
            overlay_env: std::collections::BTreeMap::new(),
            overlay_timings: None,
            codex_reindex: None,
            startup: None,
            session_id: Some("fake-oneharness-session".into()),
            events,
            events_source: Some("json".into()),
            structured: None,
            schema_valid: None,
            schema_attempts: None,
            schema_error: None,
            failure_kind: outcome.failure_kind(),
            failure_kind_source: outcome.failure_kind().map(|_| "stdout".to_string()),
            work: outcome.work(),
            stdout: String::new(),
            stderr: String::new(),
            error: outcome.error(),
        }],
    }
}
