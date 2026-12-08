//! What the subprocess doubles share.
//!
//! These are **doubles for what is outside the crate under test**, never for
//! anything inside it, and never for a library it links — there is no `onevcs`
//! double here, because that sibling is called rather than spawned. One is a
//! real executable speaking `oneagentgraph`'s command surface, so the code under
//! test composes it exactly as it composes the real one, by executing a program
//! and reading its stdout. The other three stand further out than a sibling:
//! Claude Code's headless surface, at oneharness's own
//! `ONEHARNESS_BIN_CLAUDE_CODE`, which is where the paid model turn is replaced
//! for the journeys that drive the real `oneagentgraph`; `oneharness`'s, at the
//! process boundary that sibling still has; and `gh`'s, at `onevcs`'s own
//! override, for the journeys that need a host to decide something without a
//! network or a credential.
//!
//! Each is scripted from a directory the test prepares: what a node's dispatch
//! does, whether it waits for a rendezvous, and what it exits with are all files
//! on disk, so a test states its scenario instead of arranging call
//! expectations.

use std::path::{Path, PathBuf};

#[cfg(unix)]
pub mod codex_app_server;
pub mod containment;
pub mod hosted;
pub mod profile;
pub mod yaml;

/// The environment variable naming the directory a double is scripted from.
pub const SCRIPT_DIR_ENV: &str = "ONEPIPELINE_FAKE_DIR";

/// The environment variable naming the run a launch or a dispatch belongs to.
///
/// The doubles read it out of their own environment, because that is where the
/// processes they stand in for read it: an observer addresses the run it was
/// started for, and a worker addresses the run it may ask its manager on.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the crate under test declares
// this key in a module `src/lib.rs` keeps private, so there is no item to import and no
// source to share. The reconciling gate is a journey, as it is for `MODES` in
// `fake-claude.rs`: a spelling that drifted leaves [`ask_manager`] with no run to ask on,
// and the journeys that read the question off the channel fail.
pub const RUN_ID_ENV: &str = "ONEPIPELINE_RUN_ID";

/// The environment variable naming the `onepipeline` executable a double asks
/// its manager through.
///
/// The operator's `ask-manager` wrapper finds it on the `PATH`; a double is told
/// where it is, because the binary under test is built to a path this suite
/// holds a private name for and the directory it sits in holds every other
/// binary cargo built too.
pub const CLI_BIN_ENV: &str = "ONEPIPELINE_FAKE_CLI_BIN";

/// The environment variable a member's own harness config stamps its name into.
///
/// A single-sided member's turn is a library call inside `oneagentgraph`, so the
/// harness oneharness spawns for it is handed no member name and the run
/// publishes no argv to read one off. What it *is* handed is that member's
/// resolved oneharness config `[env]` block, which is where a journey writing one
/// puts this key so the turn can say which member it was.
pub const MEMBER_ENV: &str = "ONEPIPELINE_FAKE_MEMBER";

/// The terminal event `codex exec --json` ends on when its server cannot accept
/// the turn, as `fake-codex` answers every attempt with it.
///
/// Codex's own wire, which no crate in this dependency graph declares as data:
/// the one reader of it here is the linked `oneharness_core`'s classifier, and
/// that is what it is gated against —
/// `tests/e2e/dispatch.rs`'s
/// `the_codex_doubles_overload_answer_is_the_one_the_linked_classifier_reads`
/// drives this line through that classifier and refuses a build whose linked
/// core no longer reads it as `server_overloaded`, and the journey beside it
/// drives the double itself through the real graph. Named here rather than in
/// the double so that gate and the double print one line.
pub const CODEX_SERVER_OVERLOADED: &str =
    r#"{"type":"turn.failed","error":{"codex_error_info":"server_overloaded"}}"#;

/// How onejudge opens the prompt it hands its **evaluator**: the boolean verdict
/// that scores a criterion over the finished transcript, which is what a member's
/// `done_when` is re-judged as once the conversation ends.
///
/// A different question from the supervisor's, asked at a different point and
/// answered in a different shape, so `fake-oneharness` matches it separately
/// rather than folding it into one "the judge side" case.
///
/// Named here rather than in the double because a journey that needs a turn the
/// double *answers* has to open its prompt with this exact line, so the double
/// and the journeys print one line rather than each their own copy.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] onejudge composes this
// prompt in a private function and declares no constant for it, so there is nothing
// upstream to share with. Its gate is `fake-oneharness`'s own refusal: the real
// onejudge builds the prompt and that process reads it, so an opening it stops
// writing is a loud refusal in `tests/e2e/turns.rs` rather than a double that
// quietly answers the wrong question.
pub const EVALUATOR_OPENING: &str = "You are a strict, careful evaluator";

/// How onejudge opens the prompt it hands its supervisor side.
///
/// Matched on the opening rather than on the whole prompt, which carries the
/// task, the persona and the transcript so far. It is the *supervisor* prompt
/// specifically: onejudge builds this one for the decision that continues or ends
/// the conversation, and its answer is the discriminated JSON below rather than
/// the `value`/`reason` pair a boolean verdict takes.
///
/// Here rather than in one double because two answer it: `fake-oneharness`, and
/// `fake-claude` where a journey leaves the real `oneharness` between them.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] onejudge composes this
// prompt in a private function and declares no constant for it, so there is nothing to
// share. Its gate is `fake-oneharness`'s own refusal: the real onejudge builds the
// prompt and that process reads it, so an opening it stops writing is a loud refusal in
// `tests/e2e/turns.rs` rather than a double that quietly answers the wrong question.
pub const SUPERVISOR_OPENING: &str = "You are the simulated USER and completion supervisor";

/// What the supervisor answers: this turn's work is done.
///
/// onejudge's own discriminated shape — a `completion: true` carries a non-empty
/// `reason` and no `message`, and anything else it refuses as a protocol failure.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same prompt contract as
// `SUPERVISOR_OPENING` above and gated the same way: onejudge's own `parse_supervisor`
// reads this document, so a shape it stops accepting is a member that dies in
// `tests/e2e/turns.rs` naming the protocol failure.
pub const SUPERVISED_COMPLETE: &str =
    "{\"completion\":true,\"reason\":\"the turn did what the task asked\"}";

/// What the evaluator answers: the criterion is satisfied.
///
/// onejudge's own verdict shape — a `value` of the type the query asked for, and
/// the reason beside it. The doubles are only ever asked the boolean form, because
/// a member's `done_when` is the one criterion `oneagentgraph` scores.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same prompt contract as
// `SUPERVISOR_OPENING` above, gated the same way.
pub const CRITERION_MET: &str = "{\"value\":true,\"reason\":\"the turn did what the task asked\"}";

/// Create `path` holding `body`, runnable — and spawnable the moment this
/// returns, whatever else the calling process is spawning.
///
/// This is how every test in this repository makes a program it then runs: a
/// hook, a stand-in on a `PATH`, a probe, a validator. It exists because the
/// obvious way — write the file, chmod it, spawn it — fails intermittently in a
/// multithreaded test process, and fails as the test rather than as the code
/// under test.
///
/// The file that is run is never open for writing in the calling process. Linux
/// refuses to execute a file any process holds open for writing (`ETXTBSY`), and
/// a fork inherits every open descriptor: a script written here would be
/// inherited by any child another thread spawned while it was open, and that
/// child holds it until it execs — later, under load, than the caller execs the
/// script. Closing the descriptor here does not close the inherited copy;
/// measured under four threads spawning continuously, a script written in
/// process failed about one spawn in thirty. So the body is staged in a file this
/// process creates with its mode and never runs, and `cp` — which creates its copy
/// with the source's mode in the one `open(2)` that creates it — makes the program
/// from it in a child. Once that child has been waited for, nothing anywhere holds
/// the program open, and nothing has changed a mode after the fact.
///
/// Owner-only (`0700`): the test process and the children it starts are the only
/// things that run a fixture, and they all run as its owner.
///
/// A file already at `path` is unlinked first rather than truncated, so a
/// rewrite is a fresh file too: `cp` onto an existing file keeps that file's mode
/// and writes through its inode, which is the in-place write this exists to avoid.
///
/// Elsewhere the file is written in process: Windows decides what is runnable by
/// extension and forks nothing, so there is no descriptor to inherit.
///
/// A failure panics, because every caller is a test whose fixture could not be
/// made.
pub fn executable(path: &Path, body: impl AsRef<[u8]>) {
    create(path, body.as_ref());
}

#[cfg(unix)]
fn create(path: &Path, body: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = path
        .file_name()
        .unwrap_or_else(|| panic!("{} names no file", path.display()))
        .to_owned();
    name.push(format!(".staged.{}", std::process::id()));
    let staging = path.with_file_name(name);
    let _ = std::fs::remove_file(&staging);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&staging)
        .and_then(|mut file| file.write_all(body))
        .unwrap_or_else(|error| panic!("{} could not be staged: {error}", path.display()));
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("{} could not be replaced: {error}", path.display()),
    }
    let copied = std::process::Command::new("cp")
        .arg(&staging)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .status()
        .unwrap_or_else(|error| {
            panic!(
                "the copy that creates {} did not run: {error}",
                path.display()
            )
        });
    let _ = std::fs::remove_file(&staging);
    assert!(
        copied.success(),
        "{} was not created: {copied}",
        path.display()
    );
}

#[cfg(not(unix))]
fn create(path: &Path, body: &[u8]) {
    std::fs::write(path, body)
        .unwrap_or_else(|error| panic!("{} could not be written: {error}", path.display()));
}

/// The directory this double reads its script from and records into.
///
/// A double with no script directory has nothing to act out, which is a
/// misconfigured test rather than a scenario — so it is reported and the
/// process exits, the way any program does when its configuration is missing.
pub fn script_dir() -> PathBuf {
    match std::env::var(SCRIPT_DIR_ENV) {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => fail(&format!(
            "{SCRIPT_DIR_ENV} is unset: no scenario to act out"
        )),
    }
}

/// Report a configuration failure and exit, rather than unwinding.
pub fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(78);
}

/// Register the process group `child` leads, which this double has just made,
/// as [`containment::own_group`] says — or, where the register cannot be
/// written, end `child` and fail, so a group no teardown could reach is never
/// left running behind a refusal.
pub fn own_group_of(child: &mut std::process::Child) {
    if let Err(error) = containment::own_group(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        fail(&error);
    }
}

/// The exit code a double answers a command line it does not speak with.
pub const USAGE: u8 = 64;

/// Refuse a command line this double does not speak.
///
/// A double that succeeds on anything is a weak oracle: the crate under test
/// could reach the sibling with a verb the real one has never had, or leave a
/// required argument off, and the suite would go green on it. The real CLIs
/// refuse both, so these do too.
pub fn refuse(message: &str) -> std::process::ExitCode {
    eprintln!("{message}");
    std::process::ExitCode::from(USAGE)
}

/// A required positional argument, or a refusal naming what was missing.
pub fn required(
    args: &[String],
    at: usize,
    name: &str,
) -> std::result::Result<String, std::process::ExitCode> {
    args.get(at)
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or_else(|| refuse(&format!("missing required argument {name}")))
}

/// Record one invocation, so a test can assert on what it was asked for.
pub fn record(dir: &Path, tool: &str, args: &[String]) {
    let line = serde_json::json!({"tool": tool, "args": args}).to_string();
    append(&dir.join("invocations.jsonl"), &line);
}

/// Record one invocation that was handed its task in a file, with the text that
/// file held when the double read it.
///
/// The file belongs to the launch that wrote it and goes when that launch does,
/// so a test reading the invocation afterwards has only this copy of what the
/// child was given. `args` is recorded as it was, `--task-file` and all, so the
/// form the task arrived in stays assertable beside the text.
pub fn record_with_task(dir: &Path, tool: &str, args: &[String], task: &str) {
    let line = serde_json::json!({"tool": tool, "args": args, "task": task}).to_string();
    append(&dir.join("invocations.jsonl"), &line);
}

/// How many times this double has been asked for `what`, counting this one.
///
/// A file per counter rather than a count of `invocations.jsonl` lines: several
/// doubles record into that file at once, and what a walk of pages needs is
/// "which call of *this* verb is this", which only this program can say.
pub fn count(dir: &Path, what: &str) -> usize {
    let path = dir.join(format!("{what}.calls"));
    let so_far = match std::fs::read_to_string(&path) {
        Ok(text) => text.trim().parse::<usize>().unwrap_or_else(|error| {
            fail(&format!(
                "cannot read counter {} as an integer: {error}",
                path.display()
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => fail(&format!("cannot read counter {}: {error}", path.display())),
    };
    let nth = so_far
        .checked_add(1)
        .unwrap_or_else(|| fail(&format!("counter {} is exhausted", path.display())));
    // Written beside the counter and renamed over it: `fs::write` truncates
    // before it writes, so a double counting concurrently — a panel's judges
    // run at once — could read the counter empty in between and fail its turn.
    let staged = dir.join(format!("{what}.calls.{}", std::process::id()));
    let written =
        std::fs::write(&staged, nth.to_string()).and_then(|()| std::fs::rename(&staged, &path));
    if let Err(error) = written {
        fail(&format!("cannot count into {}: {error}", path.display()));
    }
    nth
}

/// Append one line to a file, creating it if needed.
///
/// A double that cannot record what it was asked for would let a test assert
/// against a gap, so the failure ends the process instead.
pub fn append(path: &Path, line: &str) {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    // One `write_all` of the record and its terminator: several doubles record
    // into this file at once, and `writeln!` writes the text and the newline
    // separately, so a second appender in between tears the line and the test
    // reading it sees a gap rather than a dispatch.
    let written = opened.and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()));
    if let Err(error) = written {
        fail(&format!("cannot record into {}: {error}", path.display()));
    }
}

/// The value of a `--flag VALUE` pair, if it was given.
pub fn flag(args: &[String], name: &str) -> Option<String> {
    flags(args, name).into_iter().next()
}

/// Every value of a repeatable `--flag VALUE` pair, in the order they were
/// given.
///
/// A named flag with nothing after it is refused rather than skipped. Read
/// leniently it is indistinguishable from the flag never having been passed —
/// so a caller that stopped sending a value would look, to every assertion in
/// the suite, exactly like one that still sent it correctly.
pub fn flags(args: &[String], name: &str) -> Vec<String> {
    args.iter()
        .enumerate()
        .filter(|(_, arg)| arg.as_str() == name)
        .map(|(at, _)| match args.get(at + 1) {
            Some(value) => value.clone(),
            None => fail(&format!("{name} was given with no value after it")),
        })
        .collect()
}

/// One reserved label's value, from the `--label k=v` pairs.
pub fn label(args: &[String], key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    flags(args, "--label")
        .into_iter()
        .find_map(|pair| pair.strip_prefix(&prefix).map(str::to_string))
}

/// One externally-supplied name, as a single path segment.
///
/// A double is handed node ids and session tokens that came off a plan or a
/// command line, and it writes files named after them. Interpolated raw, a name
/// carrying a separator or a `..` would put a double's scratch outside the
/// directory the test gave it. So exactly three characters survive beside
/// letters and digits — `-`, `_`, and nothing else — which leaves neither a
/// separator nor a dot to build one out of, and an empty result gets a name of
/// its own rather than resolving to the directory itself.
pub fn segment(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if mapped.is_empty() {
        "unnamed".to_string()
    } else {
        mapped
    }
}

/// What `fake-claude` opens each `turn.activity` reasoning block with, followed by
/// a space, the block's ordinal, the millisecond it was emitted at and the emitting
/// turn's pid — the same three words it appends to `activity-emitted.txt` for every
/// block. One definition, read by the double that writes it and by
/// `tests/journal_workload`, which finds the blocks in the run's journal.
pub const ACTIVITY_MARK: &str = "journal-workload activity";

/// A per-node script file, e.g. `build.fail`.
pub fn node_script(dir: &Path, node: &str, suffix: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(format!("{node}.{suffix}")))
        .ok()
        .map(|text| text.trim().to_string())
}

/// Record what this process's own environment holds for each variable a
/// `report-env` script names, one name per line, under `who`.
///
/// The record a journey about the dispatch-env hook reads: the hook's additions
/// reach the child launch and nothing else, and the child is the double that
/// runs this. Each row is `[who, name, "set" | "unset", value]`, in the script
/// directory beside every other invocation — never on the run's own stream,
/// because a value the hook printed must never reach the run's storage, and a
/// double that put it there would fail the very journey proving that. Whether
/// `who` is a node key, an observer, or a member's turn is the caller's to say.
pub fn report_env(dir: &Path, script: &str, who: &str) {
    let Some(names) = node_script(dir, script, "report-env") else {
        return;
    };
    for name in names.lines().map(str::trim).filter(|name| !name.is_empty()) {
        let (state, value) = match std::env::var(name) {
            Ok(value) => ("set", value),
            Err(_) => ("unset", String::new()),
        };
        record(
            dir,
            &format!("{script}-env"),
            &[who.to_string(), name.to_string(), state.to_string(), value],
        );
    }
}

/// Keep working through the ask to stop, as a wedged worker does.
///
/// The one dispatch behaviour a rendezvous cannot act out. A teardown's polite
/// ask is `SIGTERM`, whose default action ends the process, so every other
/// double here goes the instant it is signalled — and a suite where nothing
/// survives the ask cannot tell a stop that *ended* a run's tree from one that
/// only signalled it and walked away. This is the second half of that pair; the
/// forceful ask still ends it, because `SIGKILL` cannot be handled.
///
/// A no-op off Unix, where the teardown draws no such distinction: `taskkill`
/// is asked forcefully in both modes, for the reason `sys::platform_stop`
/// records there.
/// The one failure here is **fatal to the double**, and deliberately loud: a
/// dispatch that was asked to survive `SIGTERM` and did not install the
/// disposition dies at the first ask, and the journey around it then proves the
/// opposite of what it says — that a stop ended a tree that would have gone
/// anyway. There is nothing to recover to, so the double says so and stops.
pub fn ignore_the_polite_ask() {
    #[cfg(unix)]
    {
        // SAFETY: `signal` sets this process's disposition for one signal and
        // borrows nothing; `SIG_IGN` is a valid disposition for `SIGTERM`.
        let installed = unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        // llmlint: ignore[no_panics_on_recoverable_errors] there is nothing to
        // recover to here, which is the paragraph above rather than an oversight.
        // This double's whole contract is to still be running after `SIGTERM`, so a
        // host that refuses the disposition has taken away the only behaviour the
        // call has; returning would leave it dying at the first ask while the
        // journey around it recorded that a stop had ended a wedged tree. Nor is
        // there a caller to propagate to: the one call site is `fake-oneagentgraph`
        // acting out `<key>.ignores-the-ask`, which has no other way to be that
        // worker. Failing loudly at the disposition is what keeps the journey from
        // proving the opposite of what it claims.
        assert!(
            installed != libc::SIG_ERR,
            "this double was asked to work through a polite stop and this host would not let it \
             ignore SIGTERM: {}",
            std::io::Error::last_os_error()
        );
    }
}

/// The script that names where a dispatch meets its test: `<key>.rendezvous`
/// holds the address the test is listening on.
///
/// The one spelling of that path, for the double that reads it and the
/// harness that writes it.
pub fn rendezvous_script(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.rendezvous"))
}

/// Meet the test at `address`, and hold there until it lets go.
///
/// The clock-free half of a two-way handshake; `World::rendezvous` in
/// `tests/e2e/harness.rs` is the other. Connecting **is** arriving — the test's
/// `accept` returns the moment this connects and not before — and the pid sent
/// as the first line says which dispatch arrived, because one dispatch after
/// another may meet the test at the same key and a takeover has to tell the one
/// it stopped from the one its fresh driver started. Then this blocks on a read
/// that ends only when the test writes a byte or its end of the connection
/// closes: nothing here polls, and nothing here counts.
///
/// **Unbounded on purpose**, where [`wait_for`] is bounded. That hold is a
/// file the test writes, so a test that died leaves it unwritten for ever and
/// the bound is what ends the dispatch; this one is a connection the test's
/// process owns, and the operating system closes it when that process goes,
/// which releases the hold the same instant. A test that never releases and
/// never ends is the runner's to end, and that ends this too.
pub fn meet(address: &str) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(address)
        .unwrap_or_else(|error| fail(&format!("cannot meet the test at {address}: {error}")));
    if let Err(error) = stream.write_all(format!("{}\n", std::process::id()).as_bytes()) {
        fail(&format!(
            "cannot announce this dispatch at {address}: {error}"
        ));
    }
    // A byte is the release and so is the end of the stream; what this must
    // not do is return on a read *error* as though it had been released, since
    // a hold that let go on a refused read would be the disguise [`wait_for`]
    // exists to prevent.
    let mut released = [0u8; 1];
    if let Err(error) = stream.read(&mut released) {
        fail(&format!(
            "the hold at {address} ended on an error rather than a release: {error}"
        ));
    }
}

/// Wait until a rendezvous file appears, so a test can hold a dispatch open
/// while it does something else — issue a live edit, kill a driver, read a
/// surface.
///
/// Bounded, and the bound **ends this process**. Returning instead would let a
/// hold nobody released continue as though it had been: the dispatch completes,
/// the node settles, the run settles, and the test fails several steps later on
/// something that reads like a real defect — a reply refused because the run it
/// named had settled. That disguise cost this suite two rounds of diagnosis, so
/// an expired rendezvous now says so and takes the dispatch with it.
pub fn wait_for(path: &Path) {
    wait_for_any(std::slice::from_ref(&path.to_path_buf()));
}

/// Wait until **any** of several rendezvous files appears.
///
/// The second one is what a turn that stops when it is asked to looks like: it
/// is held open like any other dispatch, and the redirection an `interrupt`
/// delivers is itself what releases it. A hold that only the test could release
/// can act out a worker that ignores the ask, and nothing else — so a suite with
/// one form of hold cannot tell a dispatch that stopped politely from one that
/// had to be reaped.
///
/// Bounded exactly as [`wait_for`] is, and for the same reason: an expired
/// rendezvous ends the process rather than continuing as though it had been
/// released.
pub fn wait_for_any(paths: &[PathBuf]) {
    // A hold with no clock of its own: `Duration::MAX` never elapses, so the
    // tick below never fires and this waits exactly as it always has.
    wait_for_any_ticking(paths, std::time::Duration::MAX, &mut || {});
}

/// [`wait_for_any`], running `tick` about every `every` for as long as it waits.
///
/// What a dispatch that goes on *saying* something while it holds needs: a real
/// harness publishes its liveness whether or not the turn is doing anything, and
/// a double that could only hold silently cannot act out a wedged worker at all.
/// The bound is unchanged — an unreleased hold still ends the process.
pub fn wait_for_any_ticking(paths: &[PathBuf], every: std::time::Duration, tick: &mut dyn FnMut()) {
    let timeout = rendezvous_timeout();
    // Checked, because adding to an `Instant` panics on overflow and a panic
    // here is the one failure this file cannot report: it unwinds out of a
    // double whose whole contract is to say what was misconfigured and exit.
    // The bound below makes an overflow impossible on any clock this suite
    // runs on, so this reports a clock that cannot hold the hold at all rather
    // than standing in for that bound.
    let deadline = match std::time::Instant::now().checked_add(timeout) {
        Some(deadline) => deadline,
        None => fail(&format!(
            "a hold of {} seconds is further ahead than this clock can represent",
            timeout.as_secs()
        )),
    };
    let mut ticked = std::time::Instant::now();
    while std::time::Instant::now() < deadline {
        if paths.iter().any(|path| path.exists()) {
            return;
        }
        if ticked.elapsed() >= every {
            tick();
            ticked = std::time::Instant::now();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let named: Vec<String> = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    fail(&format!(
        "no rendezvous of {} ever appeared: nothing released this dispatch",
        named.join(", ")
    ));
}

/// The longest hold this double will wait out.
///
/// A rendezvous is a test holding a dispatch open while it does something else,
/// so an hour is already far longer than any suite waits — a scripted value past
/// it is a mistyped number rather than a longer test. Bounding it is also what
/// keeps the deadline representable: seconds arrive off the environment, and an
/// arbitrarily large number of them is a duration no clock can be advanced by.
const MAX_RENDEZVOUS_SECONDS: u64 = 60 * 60;

/// How long a hold waits before it gives up.
///
/// A scripted value that is not a number of seconds inside that bound is refused
/// rather than defaulted or clamped: `0` would make every hold expire before it
/// began, which is the silent opposite of what a test asking for one means, and
/// a value past the ceiling is a scenario nobody wrote — either way the double
/// says which value it was handed and exits, the way it reports every other
/// misconfiguration.
fn rendezvous_timeout() -> std::time::Duration {
    let seconds = match std::env::var("ONEPIPELINE_FAKE_RENDEZVOUS_SECONDS") {
        Err(_) => 30,
        Ok(value) => match value.trim().parse::<u64>() {
            Ok(seconds) if seconds > 0 && seconds <= MAX_RENDEZVOUS_SECONDS => seconds,
            _ => fail(&format!(
                "ONEPIPELINE_FAKE_RENDEZVOUS_SECONDS holds {value:?}, which is not a \
                 number of seconds between 1 and {MAX_RENDEZVOUS_SECONDS}"
            )),
        },
    };
    std::time::Duration::from_secs(seconds)
}

/// Hold this party at a point until `parties` of them have reached it.
///
/// What a scenario about *concurrency* needs and no hold can give: a rendezvous
/// one side releases proves only that the other was somewhere, while a barrier
/// releases when every party is inside, so each party knows the others are
/// running at that instant. Every assertion after it is about a moment when they
/// all were.
///
/// Bounded exactly as [`wait_for`] is, and for the same reason — a barrier the
/// last party never reaches ends the process rather than hanging the suite — and
/// it names how many arrived, because "one party never started" and "one party
/// started late" are different scenarios failing.
///
/// One arrival is one **line**, so `party` is flattened onto one: arrivals are
/// counted by line, and a party whose name carried a newline would be counted as
/// two and release a barrier nobody else had reached.
///
/// `parties` is a [`NonZeroUsize`](std::num::NonZeroUsize) because a barrier of
/// nought releases before anybody arrives, which is a rendezvous that holds
/// nothing and an assertion after it that proves nothing.
pub fn barrier(path: &Path, party: &str, parties: std::num::NonZeroUsize) {
    let arrived = |path: &Path| {
        std::fs::read_to_string(path)
            .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count())
            .unwrap_or(0)
    };
    let party = &party.replace(['\n', '\r'], " ");
    append(path, party);
    let timeout = rendezvous_timeout();
    let deadline = match std::time::Instant::now().checked_add(timeout) {
        Some(deadline) => deadline,
        None => fail(&format!(
            "a barrier of {} seconds is further ahead than this clock can represent",
            timeout.as_secs()
        )),
    };
    while std::time::Instant::now() < deadline {
        if arrived(path) >= parties.get() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    fail(&format!(
        "{party}: only {} of {parties} parties reached {} within {}s",
        arrived(path),
        path.display(),
        timeout.as_secs()
    ));
}

/// The journey clock a double was handed some other way than its environment.
static JOURNEY_CLOCK: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// The file in a scenario directory naming the journey clock the world's processes run on:
/// what a double started with no environment of the world's — a store plugin, which its host
/// hands only its configuration — reads that clock from.
pub const JOURNEY_CLOCK_FILE: &str = "journey-clock";

/// Take the journey clock `scenario`'s [`JOURNEY_CLOCK_FILE`] names, where it names one. A
/// file that is there and cannot be read, or names no directory, is a scenario this double
/// cannot run, and fails it rather than leaving the double on the host's clock.
pub fn read_journey_clock_from(scenario: &Path) {
    let path = scenario.join(JOURNEY_CLOCK_FILE);
    let named = match std::fs::read_to_string(&path) {
        Ok(dir) if !dir.trim().is_empty() => Some(PathBuf::from(dir.trim())),
        Ok(_) => fail(&format!("{} names no journey clock", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => fail(&format!("{} cannot be read: {error}", path.display())),
    };
    let _ = JOURNEY_CLOCK.set(named);
}

/// How far a journey has moved the clock its processes share (`ONEPIPELINE_TEST_CLOCK`, the
/// debug engine's `src/timescale.rs`), in milliseconds, or `0` where there is none: what a
/// double adds to every time it reads, so what it stamps and what it times agree with the
/// engine it answers. A clock that cannot be read is a journey that cannot be run.
pub fn journey_offset_ms() -> u64 {
    let Some(dir) = JOURNEY_CLOCK
        .get()
        .cloned()
        .flatten()
        .or_else(|| std::env::var_os("ONEPIPELINE_TEST_CLOCK").map(PathBuf::from))
    else {
        return 0;
    };
    let path = dir.join("offset");
    // The journey replaces the file as it moves the clock; a read in that instant is retried.
    // The give-up below is a double's report of a broken journey rather than a behaviour any
    // journey drives: making it reachable means withholding the clock for a tenth of a second
    // from a double mid-call, a race no journey can order, and every journey on a clock proves
    // the reads that land.
    for _ in 0..100 {
        if let Some(offset) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
        {
            return offset;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    fail(&format!(
        "the journey's clock at {} cannot be read",
        path.display()
    ))
}

/// Epoch milliseconds on the clock the engine stamps its records with: the host's, plus
/// whatever a journey has moved its clock on by.
pub fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
        .saturating_add(journey_offset_ms())
}

/// Milliseconds on the host's monotonic clock: the one every process on the machine
/// reads alike and nothing steps, so two calls a double recorded in two processes are
/// as far apart as the engine — which times its intervals on `Instant`, the same
/// clock, and on a journey's clock that plus the journey's moves, as this does — kept them. The wall clock is no measure of that: re-synchronising it steps
/// it, so a difference of two wall-clock stamps is not the time between them. Only a
/// difference of two of these means anything.
pub fn monotonic_ms() -> u64 {
    #[cfg(unix)]
    {
        let mut at = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `at` is a valid, writable `timespec`, and `CLOCK_MONOTONIC` is a clock
        // every unix this crate builds on provides.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut at) } != 0 {
            fail("the monotonic clock could not be read");
        }
        let secs = u64::try_from(at.tv_sec).unwrap_or(0);
        let nanos = u64::try_from(at.tv_nsec).unwrap_or(0);
        secs.saturating_mul(1_000)
            .saturating_add(nanos / 1_000_000)
            .saturating_add(journey_offset_ms())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Performance::{
            QueryPerformanceCounter, QueryPerformanceFrequency,
        };
        let (mut count, mut frequency) = (0i64, 0i64);
        // SAFETY: each call writes one `i64` through a pointer to a live local.
        let read = unsafe {
            QueryPerformanceCounter(&mut count) != 0
                && QueryPerformanceFrequency(&mut frequency) != 0
        };
        if !read || frequency <= 0 {
            fail("the monotonic clock could not be read");
        }
        u64::try_from(i128::from(count) * 1_000 / i128::from(frequency))
            .unwrap_or(0)
            .saturating_add(journey_offset_ms())
    }
}

/// An RFC 3339 millisecond UTC timestamp, in the envelope's one format.
pub fn now() -> String {
    moved_by(0)
}

/// The same stamp, moved by a signed number of milliseconds — behind now where
/// the offset is negative, past it where it is positive.
///
/// What a producer publishing **out of its own order** needs: a record stamped
/// when its session opened rather than when it was written reaches a consumer
/// behind records already on the wire, and one a scenario places in front of
/// them has to be stamped in front of them.
pub fn moved_by(ms: i64) -> String {
    let millis = wall_ms().saturating_add_signed(ms);
    let secs = millis / 1_000;
    let ms = millis % 1_000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        sod / 3_600,
        (sod % 3_600) / 60,
        sod % 60
    )
}

/// Put one question to this run's manager, the way a dispatched agent does.
///
/// The operator's `ask-manager` wrapper is a dispatched agent's one supported
/// way to stop and ask: it reads the run out of **its own environment** — it is
/// told none and infers none, and refuses without one — and puts the question on
/// that run's channel. So this does that, through the real `onepipeline` and the
/// same verb an operator raises a surface with; a double that wrote the queue
/// itself would leave a journey asserting against a file rather than against a
/// question its manager can read.
///
/// A refusal ends the dispatch, loudly. An ask that did not land leaves the
/// journey around it waiting on a question nobody put, and why it did not land
/// belongs in that node's own evidence rather than in a gap.
pub fn ask_manager(question: &str) {
    let run = match std::env::var(RUN_ID_ENV) {
        Ok(run) if !run.is_empty() => run,
        _ => fail(&format!(
            "{RUN_ID_ENV} is unset: no run to ask a manager on"
        )),
    };
    let cli = match std::env::var(CLI_BIN_ENV) {
        Ok(cli) if !cli.is_empty() => cli,
        _ => fail(&format!(
            "{CLI_BIN_ENV} is unset: no channel to put a question on"
        )),
    };
    let asked = std::process::Command::new(&cli)
        .args(["surface", &run, "--kind", "check-in", "--message", question])
        .stdin(std::process::Stdio::null())
        .output();
    match asked {
        Err(error) => fail(&format!("cannot run `{cli} surface {run}`: {error}")),
        Ok(asked) if !asked.status.success() => fail(&format!(
            "`onepipeline surface {run}` was refused, so this dispatch has no manager to \
             ask: {}",
            String::from_utf8_lossy(&asked.stderr).trim()
        )),
        Ok(_) => {}
    }
}

/// Read the run this process belongs to through the real `onepipeline status <RUN> --json`,
/// and append the one line it prints to `record`.
///
/// The run is read out of this process's own environment, as [`ask_manager`] reads it, and the
/// runs root the dispatch was handed is the one the verb reads. A refusal ends the dispatch,
/// loudly: a read that did not happen would leave a journey asserting on nothing.
pub fn read_own_status(record: &Path) {
    let run = match std::env::var(RUN_ID_ENV) {
        Ok(run) if !run.is_empty() => run,
        _ => fail(&format!("{RUN_ID_ENV} is unset: no run to read")),
    };
    let cli = match std::env::var(CLI_BIN_ENV) {
        Ok(cli) if !cli.is_empty() => cli,
        _ => fail(&format!(
            "{CLI_BIN_ENV} is unset: no engine to read it with"
        )),
    };
    let read = std::process::Command::new(&cli)
        .args(["status", &run, "--json"])
        .stdin(std::process::Stdio::null())
        .output();
    match read {
        Err(error) => fail(&format!("cannot run `{cli} status {run} --json`: {error}")),
        Ok(read) if !read.status.success() => fail(&format!(
            "`onepipeline status {run} --json` was refused: {}",
            String::from_utf8_lossy(&read.stderr).trim()
        )),
        Ok(read) => append(record, String::from_utf8_lossy(&read.stdout).trim_end()),
    }
}

/// Start `onepipeline stop --force` on the run this process belongs to, with
/// what it prints going to `<record>.out`, record its pid in `<record>.pid`,
/// and do not wait for it.
///
/// The run is read out of this process's own environment, as [`ask_manager`]
/// reads it. Not waited for, because the stop ends the process that started
/// it; `--force` because the dispatch is not the session that launched the run.
/// The pid is how a reader knows the stop has answered: once that process has
/// ended, what it printed is all there is.
pub fn stop_own_run(record: &Path) {
    let run = match std::env::var(RUN_ID_ENV) {
        Ok(run) if !run.is_empty() => run,
        _ => fail(&format!("{RUN_ID_ENV} is unset: no run to stop")),
    };
    let cli = match std::env::var(CLI_BIN_ENV) {
        Ok(cli) if !cli.is_empty() => cli,
        _ => fail(&format!(
            "{CLI_BIN_ENV} is unset: no engine to stop it with"
        )),
    };
    // The process that becomes the stop records its own pid first, and then
    // becomes it: a pid written by this process after the spawn could come too
    // late, because the stop ends this process.
    let script = "printf '%s\\n' \"$$\" >\"$2.partial\" && mv \"$2.partial\" \"$2\" \
        && exec \"$0\" stop \"$1\" --force >\"$3\" 2>&1";
    let started = std::process::Command::new("sh")
        .args(["-c", script])
        .arg(&cli)
        .arg(&run)
        .arg(format!("{}.pid", record.display()))
        .arg(format!("{}.out", record.display()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Err(error) = started {
        fail(&format!("cannot run `{cli} stop {run}`: {error}"));
    }
}

/// Act as the dag-scope graph's monitor member: observe, and change nothing.
///
/// Exactly what the shipped `monitor` persona is for. It runs **no engine
/// verb** — there are none, and nothing an agent does makes a run advance — so
/// what it acts out is watching: it records that it saw the run and that the
/// run's ledger was there to read, holds if a test asks it to, and returns.
///
/// Shared by both doubles, because the monitor is a *member* rather than a
/// graph: the `oneagentgraph` double acts it out when it is standing in for the
/// whole sibling, and the harness double acts it out when the real sibling is
/// running the graph and only the paid turn is being replaced.
pub fn observe(dir: &Path) -> std::process::ExitCode {
    // Required, not defaulted: an empty run id would leave every assertion
    // about what this observer saw pointing at a run named by nothing.
    let run = match std::env::var(RUN_ID_ENV) {
        Ok(run) if !run.is_empty() => run,
        _ => fail(&format!("{RUN_ID_ENV} is unset: no run to observe")),
    };
    // Which observer of this world's runs this is, counting this one, so a
    // journey can address the hold below to one of them.
    let nth = count(dir, "observe");
    // The first thing a real monitor member does is read the run's ledger, so
    // the first thing this one records is whether that ledger was there to be
    // read. A launcher that started its observer before writing the launch
    // record leaves this `false`.
    append(
        &dir.join("observer-saw.jsonl"),
        &serde_json::json!({
            "run": run,
            "launch_record": launch_record(&run).is_some_and(|path| path.is_file()),
        })
        .to_string(),
    );

    if dir.join("observer.wait").exists() {
        // Either release: `observer.go` frees every observer this world starts,
        // which is what a journey that only needs one held asks for, and
        // `observer.go.<nth>` frees the *nth* one alone. A run's driver starts
        // another observer when the one watching it stops, so a journey about
        // that sequence has to let go of them one at a time — and holding each
        // until it is released is also what makes every one of them a graph that
        // has announced itself before it goes, rather than one whose launcher
        // may have met its exit first.
        let released = [
            dir.join("observer.go"),
            dir.join(format!("observer.go.{nth}")),
        ];
        // `observer.heartbeat` holds a number of milliseconds and makes the held
        // observer's monitor member beat on that clock, as a real one does every
        // fifteen seconds: a member of no dispatch, so its beats name no node.
        match std::fs::read_to_string(dir.join("observer.heartbeat"))
            .ok()
            .and_then(|every| every.trim().parse::<u64>().ok())
            .filter(|every| *every > 0)
        {
            Some(every) => {
                let mut seq = 0u64;
                wait_for_any_ticking(
                    &released,
                    std::time::Duration::from_millis(every),
                    &mut || {
                        use std::io::Write;
                        // A driver that stopped reading closes the pipe, and a beat
                        // nobody reads is no failure of this double's.
                        let _ = writeln!(
                            std::io::stdout(),
                            "{}",
                            serde_json::json!({
                                "v": 1,
                                "ts": now(),
                                "stream": format!("fake-observer-{}", std::process::id()),
                                "seq": seq,
                                "source": "agentgraph",
                                "kind": oneagentgraph::event::EventKind::MemberHeartbeat.as_str(),
                                "labels": {"run_id": format!("fake-observer-{}", std::process::id()), "member": "monitor"},
                                "payload": {},
                            })
                        );
                        seq += 1;
                    },
                );
            }
            None => wait_for_any(&released),
        }
    }
    // What a real monitor member reads once it is let go, where a journey asks
    // (`observer.monitor`): the run's whole merged stream, through the very
    // `onepipeline monitor RUN --filter detailed` it is told to read — the
    // build under test, not a copy of its rendering — kept as it was printed.
    if dir.join("observer.monitor").exists() {
        let cli = std::env::var(CLI_BIN_ENV)
            .unwrap_or_else(|_| fail(&format!("{CLI_BIN_ENV} is unset: no monitor to read")));
        let read = std::process::Command::new(cli)
            .args(["monitor", &run, "--filter", "detailed"])
            .output()
            .unwrap_or_else(|error| {
                fail(&format!("the observer's monitor could not run: {error}"))
            });
        if !read.status.success() {
            fail(&format!(
                "the observer's monitor refused: {}",
                String::from_utf8_lossy(&read.stderr)
            ));
        }
        append(
            &dir.join("observer-monitor.txt"),
            &String::from_utf8_lossy(&read.stdout),
        );
    }
    std::process::ExitCode::SUCCESS
}

/// The script naming how many supervision turns the observer member takes.
///
/// Absent, this double is the watcher it always was and runs no judge side at
/// all — which is what every journey that never asked for one keeps getting.
const SUPERVISE_SCRIPT: &str = "observer.supervise";

const SUPERVISION_RECORD: &str = "observer-supervision.jsonl";

/// Act as the observer member's **judge side**, through the provider its graph
/// declares.
///
/// A `kind: onejudge` member is two sides in one conversation: the monitor takes
/// a turn, and the side supervising it answers. Where that side is a **command
/// provider**, the answer is one line of the command's stdout, and it has to be
/// a supervisor ruling — a provider that answers with anything else has not
/// supervised the turn, and the member ends on it. That is the boundary the
/// whole channel hangs off, so this acts it out: the provider the graph names is
/// run, a frame goes to it, the line that comes back must be a ruling, and a
/// member handed something else dies saying so, in the words the real one used.
///
/// The command is read out of the graph document rather than restated here,
/// through the sibling's own parser: a graph that named a different provider
/// would otherwise be supervised by the one this double remembered.
pub fn supervise(dir: &Path, graph: &str) -> std::process::ExitCode {
    use std::io::{BufRead, BufReader, Write};

    let Some(turns) = node_script(dir, "observer", "supervise") else {
        return std::process::ExitCode::SUCCESS;
    };
    let Ok(turns) = turns.trim().parse::<u32>() else {
        fail(&format!(
            "{SUPERVISE_SCRIPT} holds {turns:?}, which is not a number of turns"
        ));
    };
    let run = match std::env::var(RUN_ID_ENV) {
        Ok(run) if !run.is_empty() => run,
        _ => fail(&format!("{RUN_ID_ENV} is unset: no run to supervise")),
    };
    let record = dir.join(SUPERVISION_RECORD);
    // A graph this double cannot supervise through is recorded before it is
    // reported: the launcher does not relay a graph's stderr, so a journey
    // asserting that the misconfiguration was *named* has nowhere else to read
    // it — and "named" is exactly what distinguishes this from the member dying
    // on whatever an unchecked command resolved to.
    let (program, arguments) = match judge_command(graph) {
        Ok(command) => command,
        Err(why) => {
            append(
                &record,
                &serde_json::json!({"run": run, "misconfigured": why}).to_string(),
            );
            fail(&why)
        }
    };

    let mut provider = match std::process::Command::new(&program)
        .args(&arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
    {
        Ok(provider) => provider,
        Err(error) => fail(&format!(
            "cannot run the judge side {program} {arguments:?}: {error}"
        )),
    };
    let mut asking = provider
        .stdin
        .take()
        .expect("the provider's stdin is piped");
    let mut answering = BufReader::new(
        provider
            .stdout
            .take()
            .expect("the provider's stdout is piped"),
    );

    for turn in 1..=turns {
        let asked = format!("turn {turn}: the run has been quiet — anything to correct?");
        append(
            &record,
            &serde_json::json!({"run": run, "turn": turn, "asked": asked}).to_string(),
        );
        let frame =
            serde_json::json!({"kind": "monitor-question", "message": asked, "blocking": true});
        if let Err(error) = writeln!(asking, "{frame}").and_then(|()| asking.flush()) {
            fail(&format!(
                "cannot raise turn {turn} with the judge side: {error}"
            ));
        }

        let mut answer = String::new();
        match answering.read_line(&mut answer) {
            Err(error) => fail(&format!("cannot read the judge side's answer: {error}")),
            Ok(0) => fail(&format!(
                "the judge side ended without answering turn {turn}"
            )),
            Ok(_) => {}
        }
        let answer = answer.trim().to_string();

        // The one thing the supervising side may not be handed. A graph edit is
        // not a ruling about this turn, so the member has not been supervised
        // and cannot take another: it ends here, saying what it was given.
        if !is_a_ruling(&answer) {
            append(
                &record,
                &serde_json::json!({"run": run, "turn": turn, "died": answer}).to_string(),
            );
            eprintln!(
                "provider error (supervisor): channel-serve: the planner channel's answer \
                 for run {run} is not a supervisor ruling: {answer}"
            );
            return std::process::ExitCode::FAILURE;
        }
        append(
            &record,
            &serde_json::json!({"run": run, "turn": turn, "ruling": answer}).to_string(),
        );
    }

    // Supervision is over because this member has taken every turn it was
    // scripted for; the provider goes with it. How it went is part of the
    // supervision: a judge side that could not be waited on, or that ended
    // badly, is a member whose conversation did not close cleanly, and a
    // journey reading only the rulings would call that a clean run.
    drop(asking);
    match provider.wait() {
        Err(error) => fail(&format!("cannot wait for the judge side to end: {error}")),
        Ok(status) if !status.success() => fail(&format!(
            "the judge side ended badly after {turns} turn(s): {status}"
        )),
        Ok(_) => std::process::ExitCode::SUCCESS,
    }
}

/// Whether one answer from the supervising side is a ruling at all.
///
/// A **typed** reading rather than a probe for keys: a `reason` that is a number
/// is not a reason, and a side that accepted it would be a weaker oracle than
/// the provider it stands in for.
fn is_a_ruling(answer: &str) -> bool {
    // llmlint: ignore[boundary_inputs_validated] rejecting unknown fields here would
    // invert the very routing this double exists to police: an envelope carrying both
    // halves arrives with `version` and `commands` beside its verdict, and denying those
    // would make the one shape that *is* a ruling read as not one. The validation this
    // boundary owes is that each half it does name is the type the wire declares, which
    // is what the typed read below gives it; the crate under test is what owns the
    // envelope's own strictness, and it has `deny_unknown_fields` on `Reply`.
    // llmlint: ignore[invalid_states_unrepresentable] three independent options is the
    // wire, and the state the rule wants unrepresentable — no half present — is the
    // exact input this function was written to recognize. A type that could not hold it
    // could not be parsed into from an answer that had it, and the member would die on a
    // deserialization error instead of the named refusal. No value of it escapes: what
    // leaves is the yes-or-no, so nothing downstream can hold a ruling that carries none.
    #[derive(serde::Deserialize)]
    struct Halves {
        completion: Option<bool>,
        message: Option<String>,
        reason: Option<String>,
    }

    serde_json::from_str::<Halves>(answer).is_ok_and(|halves| {
        halves.completion.is_some() || halves.message.is_some() || halves.reason.is_some()
    })
}

/// The program and arguments the graph declares its observer member's judge
/// side is, resolved for this world — or why the document names none.
///
/// `${VAR}` in an argument is the environment the launcher composed — the run id
/// reaches the provider that way and no other — and `onepipeline` is the build
/// under test rather than whatever an operator has installed, which is the same
/// substitution [`ask_manager`] makes.
fn judge_command(graph: &str) -> std::result::Result<(String, Vec<String>), String> {
    let (program, arguments) = declared_judge_command(graph)?;
    let program = match expand(&program) {
        program if program == "onepipeline" => match std::env::var(CLI_BIN_ENV) {
            Ok(cli) if !cli.is_empty() => cli,
            _ => fail(&format!(
                "{CLI_BIN_ENV} is unset: no build to supervise through"
            )),
        },
        program => program,
    };
    Ok((program, arguments.iter().map(|part| expand(part)).collect()))
}

/// The member one graph document declares on a schedule — its pacemaker — or
/// why it declares none.
///
/// Read through `oneagentgraph`'s own config types, as [`declared_judge_command`]
/// reads the judge, so the name this double dies under is the one the graph it
/// was launched with declares rather than a copy of the shipped graph's kept
/// here: a graph that renamed its pacemaker would die under the new name.
pub fn scheduled_member(graph: &str) -> std::result::Result<String, String> {
    use oneagentgraph::config::Member;

    let text = std::fs::read_to_string(graph)
        .map_err(|error| format!("cannot read the graph {graph}: {error}"))?;
    let config: oneagentgraph::config::GraphConfig = crate::yaml::from_str(&text)
        .map_err(|error| format!("{graph} is not an agent graph: {error}"))?;
    oneagentgraph::config::validate(&config)
        .map_err(|refusal| format!("{graph} is not a graph oneagentgraph would run: {refusal}"))?;
    config
        .members
        .iter()
        .find_map(|(name, member)| match member {
            Member::Oneharness(member) if member.schedule.is_some() => Some(name.clone()),
            _ => None,
        })
        .ok_or_else(|| format!("{graph} declares no member on a schedule"))
}

/// Every member one graph document declares, as the sibling records them, or
/// why it declares none.
///
/// Read through `oneagentgraph`'s own config types and its own `validate`, as
/// [`scheduled_member`] is, so the members a double says a run has are the ones
/// the real CLI would have recorded for it.
pub fn declared_members(graph: &str) -> std::result::Result<Vec<String>, String> {
    let text = std::fs::read_to_string(graph)
        .map_err(|error| format!("cannot read the graph {graph}: {error}"))?;
    let config: oneagentgraph::config::GraphConfig = crate::yaml::from_str(&text)
        .map_err(|error| format!("{graph} is not an agent graph: {error}"))?;
    oneagentgraph::config::validate(&config)
        .map_err(|refusal| format!("{graph} is not a graph oneagentgraph would run: {refusal}"))?;
    if config.members.is_empty() {
        return Err(format!("{graph} declares no member"));
    }
    Ok(config.members.keys().cloned().collect())
}

/// The command one graph document declares a command judge with, or why it
/// declares none this double can run.
///
/// The document is external input like any other, and it is read through
/// `oneagentgraph`'s own config types **and its own `validate`** — so a graph
/// this double acts out is one the real CLI would run, and the rules it is held
/// to, among them that a command judge needs a command, are the sibling's rather
/// than a second copy kept here. Answers rather than exiting, so the refusal is
/// the caller's to report at its own boundary and a test can state it.
///
/// A member's `judge` is a **list** of sides judged as one panel, and the one
/// this double supervises with is the first command side in it: a harness or
/// an llmlint side is a judge this double has no process to stand in for.
fn declared_judge_command(graph: &str) -> std::result::Result<(String, Vec<String>), String> {
    use oneagentgraph::config::{JudgeSide, Member};

    let text = std::fs::read_to_string(graph)
        .map_err(|error| format!("cannot read the graph {graph}: {error}"))?;
    let config: oneagentgraph::config::GraphConfig = crate::yaml::from_str(&text)
        .map_err(|error| format!("{graph} is not an agent graph: {error}"))?;
    oneagentgraph::config::validate(&config)
        .map_err(|refusal| format!("{graph} is not a graph oneagentgraph would run: {refusal}"))?;
    let declared = config
        .members
        .values()
        .find_map(|member| match member {
            Member::Onejudge(member) => member.judge.iter().find_map(|side| match side {
                JudgeSide::Command(command) => Some(command.command.clone()),
                JudgeSide::Harness(_) | JudgeSide::Llmlint(_) => None,
            }),
            _ => None,
        })
        .ok_or_else(|| format!("{graph} declares no command judge to supervise with"))?;
    let (program, arguments) = declared
        .split_first()
        .ok_or_else(|| format!("{graph} declares a command judge with no command to run"))?;
    Ok((program.clone(), arguments.to_vec()))
}

/// One `${VAR}` reference in a declared command, from this process's own
/// environment.
fn expand(part: &str) -> String {
    let Some(name) = part
        .strip_prefix("${")
        .and_then(|part| part.strip_suffix('}'))
    else {
        return part.to_string();
    };
    std::env::var(name).unwrap_or_else(|_| fail(&format!("{name} is unset: {part} names nothing")))
}

/// The launch record of the run this observer was started for.
///
/// Resolved from the same two variables the launcher hands every launched
/// graph, so the probe above reads exactly the file the engine loop opens
/// first.
fn launch_record(run: &str) -> Option<PathBuf> {
    let root = std::env::var("ONEPIPELINE_RUNS_DIR").ok()?;
    (!root.is_empty() && !run.is_empty()).then(|| PathBuf::from(root).join(run).join("launch.json"))
}

/// The answer a `review-reply` dispatch gives: `review-reply.result`, a JSON value
/// written verbatim, where a journey scripted one; otherwise one reply per comment the
/// task's `## Comments` names — `answered`, linking the first commit `## Commits`
/// lists, where it lists one, and `declined` with the reason's first line otherwise.
/// `None` for any task that is not a reply drafting's. Shared by `fake-oneagentgraph`,
/// which answers a drafting whole, and `fake-claude`, which answers the turn a real
/// `oneagentgraph` runs for one, so both compose the same answer from the same task.
pub fn replied_answer(task: &str, dir: &Path) -> Option<serde_json::Value> {
    if !task.starts_with("Draft one terse reply to each review comment") {
        return None;
    }
    if let Some(scripted) = node_script(dir, "review-reply", "result") {
        return Some(
            serde_json::from_str(&scripted)
                .unwrap_or_else(|error| fail(&format!("review-reply.result is not JSON: {error}"))),
        );
    }
    let section = |name: &str| -> String {
        task.split(&format!("\n## {name}\n"))
            .nth(1)
            .map(|rest| rest.split("\n## ").next().unwrap_or_default().to_owned())
            .unwrap_or_default()
    };
    let comments: Vec<String> = section("Comments")
        .lines()
        .filter_map(|line| line.strip_prefix("### ").map(str::to_owned))
        .collect();
    let commit = section("Commits")
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .find_map(|line| line.split_whitespace().last().map(str::to_owned));
    let reason = section("Reason")
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("out of scope")
        .chars()
        .take(400)
        .collect::<String>();
    Some(
        serde_json::json!({"replies": comments.iter().map(|comment| match &commit {
        Some(url) => serde_json::json!({"comment": comment, "disposition": "answered",
            "body": format!("Addressed in {url}.")}),
        None => serde_json::json!({"comment": comment, "disposition": "declined",
            "body": format!("Left as it is: {reason}")}),
    }).collect::<Vec<_>>()}),
    )
}
