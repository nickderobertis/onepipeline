//! A driver's ending, on the run's own record.
//!
//! Every driver that lets go of a run without crashing journals one
//! `driver-exited` — the run settled, paused on a decision, left with nothing it
//! can drive, or a driver-side error it reports — after its last outcome line,
//! before any run-end hook of that ending, and while it still holds the run's
//! ownership lock. A driver killed by a signal writes nothing, so the absence of
//! one after the last `driver-adopted` is how a crash reads, and a driver that
//! panics writes nothing either. `status` prints the last record, and names
//! every command envelope claimed off the queue that has no outcome line — which
//! the driver that next takes the run answers before anything it claims itself,
//! from the journal where a record already names the envelope.

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] measured rather than
// assumed: the nineteen journeys here take about 25 seconds on the wall under nextest's
// parallelism, each driving a real detached or attached driver to its ending. What they
// exercise is how a driver lets go of a run — `engine`, `driver`, `channel`, `projection`,
// `views` and `hooks` together — which any change under `src/` can move, so a project edged
// narrower than the crate would drop them out of `nx affected` for the very changes they
// exist to catch. Same grounds as `driver.rs`, `run_end_hooks.rs` and `shutdown.rs`.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary. The run-end hook and the node validator are not substitutions either:
// each is the operator's own command, and these journeys supply real ones. `harness.rs`
// carries the same suppression and the full rationale.

#[cfg(unix)]
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[cfg(unix)]
use crate::harness::end_process;
use crate::harness::{agent, human, plan_of, World, NOTHING_DRIVING};
use crate::run_end_hooks::{hook, records, HOOK_TIMEOUT, RECORD_ENV};

fn hooked_world(name: &str) -> World {
    let world = World::new(name);
    std::fs::create_dir_all(records(&world)).expect("a record directory");
    let record = records(&world).to_string_lossy().into_owned();
    world.with_env(RECORD_ENV, &record)
}

/// Start `run` over `nodes`, naming the fixture as both run-end hooks.
///
/// Detached, so the driver is a process of its own: the pid it announces is the
/// one its record has to name, and the lock it holds is one a journey can watch
/// from outside. Answers that pid.
fn start_detached(world: &World, run: &str, nodes: Vec<Value>, extra: &[&str]) -> u32 {
    let hook = hook(world);
    let path = world.plan(run, &plan_of(run, nodes));
    let mut args = vec![
        "start",
        path.as_str(),
        "--detach",
        "--success-hook",
        &hook,
        "--failure-hook",
        &hook,
        "--hook-timeout",
        HOOK_TIMEOUT,
    ];
    args.extend_from_slice(extra);
    let started = world.run_from(&world.project, &args);
    started.exited(0);
    let announced: Value = serde_json::from_str(started.stdout.trim())
        .unwrap_or_else(|error| panic!("a detached launch announces itself: {error}"));
    announced["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the launch announced no driver: {announced}"))
}

fn start_attached(world: &World, run: &str, nodes: Vec<Value>) -> crate::harness::Run {
    let hook = hook(world);
    let path = world.plan(run, &plan_of(run, nodes));
    world.run_from(
        &world.project,
        &[
            "start",
            &path,
            "--attach",
            "--success-hook",
            &hook,
            "--failure-hook",
            &hook,
            "--hook-timeout",
            HOOK_TIMEOUT,
        ],
    )
}

fn first(world: &World, run: &str, kind: &str) -> usize {
    world
        .kinds(run)
        .iter()
        .position(|written| written == kind)
        .unwrap_or_else(|| panic!("{run} recorded no {kind}: {:?}", world.kinds(run)))
}

fn the_exit(world: &World, run: &str) -> Value {
    let exits = world.events_of(run, "driver-exited");
    assert_eq!(
        exits.len(),
        1,
        "{run} carries {} driver-exited records: {:?}",
        exits.len(),
        world.kinds(run)
    );
    exits[0].clone()
}

fn recorded_driver(world: &World, run: &str) -> Value {
    world.run_json(run, "launch.json")["pid"].clone()
}

fn an_applied_edit(world: &World, run: &str, model: &str) {
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [
                {"op": "set-run-node-sets", "sets": [format!("members.worker.agent.model={model}")]}
            ]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
}

fn highest_outcome(world: &World, run: &str) -> Option<u64> {
    world
        .command_outcomes(run)
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .max()
}

/// A reader of the run's ownership lock, from outside the driver.
///
/// Polls the lock file for the moment it goes, and reads the journal at that
/// moment: what a reader that finds the run free finds on its record. Started
/// while the driver holds the lock, and answers `Err` for a lock it never saw
/// held or never saw released.
struct LockReader {
    reading: std::thread::JoinHandle<Result<bool, String>>,
}

impl LockReader {
    fn of(world: &World, run: &str) -> Self {
        let lock = world.run_file(run, "owner.lock");
        let journal = world.run_file(run, "events.jsonl");
        assert!(
            lock.is_file(),
            "the driver does not hold {}",
            lock.display()
        );
        let reading = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(300);
            while Instant::now() < deadline {
                if !lock.exists() {
                    let read = std::fs::read_to_string(&journal)
                        .map_err(|error| format!("{}: {error}", journal.display()))?;
                    return Ok(read
                        .lines()
                        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                        .any(|event| event["kind"] == "driver-exited"));
                }
                onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(1));
            }
            Err("the run's ownership lock was never released".to_string())
        });
        Self { reading }
    }

    /// Whether the record was already there when the lock was found released.
    fn found_the_record(self) -> bool {
        self.reading
            .join()
            .expect("the lock reader does not panic")
            .unwrap_or_else(|why| panic!("{why}"))
    }
}

/// **A complete run.** The driver answers two edits while it drives, settles the
/// run, and lets go: one record, naming it, `complete`, no reason, and the later
/// of the two edits it answered — written after that answer, found by a reader
/// the instant the run is free, and on the record before the success hook fires.
/// While that hook runs the run is undriven, and `status` already says how its
/// driver ended.
#[test]
fn a_driver_that_completes_its_run_records_its_exit_before_the_run_is_free() {
    let world = hooked_world("exit-complete");
    let run = "completed";
    world.script("build.wait", "hold");
    std::fs::write(records(&world).join(format!("{run}.hold")), "").expect("the hold is scripted");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let reader = LockReader::of(&world, run);

    // Two edits the driver answers while it drives, so it has outcome lines to
    // name — the record names the higher, and has to come after both.
    an_applied_edit(&world, run, "first");
    an_applied_edit(&world, run, "second");
    world.release("build.go");

    let started = records(&world).join(run).join("1").join("started");
    world.until("the success hook to be running", |_| started.is_file());
    // The hook runs after the let-go, so the run is free while it does — and the
    // record of how its driver ended is already there.
    assert!(
        !world.run_file(run, "owner.lock").exists(),
        "the run is still held while its hook runs"
    );
    assert!(
        reader.found_the_record(),
        "the run was free before its record"
    );
    world
        .run(&["status", run])
        .exited(0)
        .out_has("driver exited")
        .out_has("settled complete");
    std::fs::write(records(&world).join(format!("{run}.go")), "go").expect("the hold is released");
    world.until("the success hook to finish", |world| {
        !world.events_of(run, "run-hook-finished").is_empty()
    });

    let exited = the_exit(&world, run);
    assert_eq!(recorded_driver(&world, run), json!(pid));
    let answered = highest_outcome(&world, run).expect("the edits were answered");
    assert_eq!(answered, 1, "{:?}", world.command_outcomes(run));
    assert_eq!(
        exited["payload"],
        json!({
            "pid": pid,
            "settlement": "complete",
            "reason": null,
            "last_answered_command": answered,
        })
    );
    assert_eq!(exited["labels"]["run_id"], run);
    // After everything the driver recorded of the edit it answered, and before the
    // hook its ending fired.
    assert!(first(&world, run, "edit-committed") < first(&world, run, "driver-exited"));
    assert!(first(&world, run, "driver-exited") < first(&world, run, "run-hook-fired"));
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

/// **An attached launch with no observer leaves once its driver has.** Nothing
/// relays an observer's last envelopes, so the launch has nothing to drain once its
/// loop has finished: it prints its settlement and exits without waiting out the two
/// seconds it gives an observer's stream to close.
#[test]
fn an_attached_launch_with_no_observer_exits_once_its_driver_has_exited() {
    let world = World::new("exit-no-observer");
    let run = "unobserved";
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    let launched = world
        .cmd(&["start", &path, "--attach"])
        .current_dir(&world.project)
        .output()
        .expect("the binary runs");
    let left = crate::harness::now_millis();
    assert_eq!(
        launched.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&launched.stderr)
    );
    assert!(String::from_utf8_lossy(&launched.stdout).contains("\"settlement\":\"complete\""));
    let launch = world.run_json(run, "launch.json");
    assert!(
        launch["graph"].as_str().unwrap_or_default().is_empty(),
        "the launch named an observer graph: {launch}"
    );

    let exited = crate::harness::epoch_millis(
        the_exit(&world, run)["ts"]
            .as_str()
            .expect("the record is stamped"),
    );
    let after = left.saturating_sub(exited);
    assert!(
        after < 2_000,
        "the launch exited {after} ms after its driver recorded its exit — it waited out \
         the drain an observer's stream is given, with no observer to drain"
    );
}

/// **A run paused on a person.** The record says `awaiting-planner` — the word
/// the attached launch printed — answers no command, and comes before the hook
/// the pause withheld.
#[test]
fn a_driver_that_pauses_on_a_waiting_human_node_records_awaiting_planner() {
    let world = hooked_world("exit-awaiting");
    let run = "paused";
    start_attached(&world, run, vec![human("approve", &[])])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");

    let exited = the_exit(&world, run);
    let handed_to = recorded_driver(&world, run);
    assert_eq!(
        exited["payload"],
        json!({
            "pid": exited["payload"]["pid"],
            "settlement": "awaiting-planner",
            "reason": null,
            "last_answered_command": null,
        })
    );
    assert!(first(&world, run, "driver-exited") < first(&world, run, "run-hook-withheld"));
    assert!(world.events_of(run, "run-hook-fired").is_empty());
    // The launch handed its paused run to a driver that waits on the decision, which the
    // record now names in place of the launcher whose exit is recorded.
    assert_ne!(exited["payload"]["pid"], handed_to);
    world
        .run(&["status", run])
        .exited(0)
        .out_has("PAUSED")
        .out_has("driver: live, adopted");
}

/// **A run left with nothing to drive.** Its one node failed, so nothing is
/// ready and nothing is waiting on a person: `unattended`, before the failure
/// hook fires.
#[test]
fn a_driver_left_with_nothing_it_can_drive_records_unattended_before_the_failure_hook() {
    let world = hooked_world("exit-unattended");
    let run = "abandoned";
    world.script("build.fail", "1");
    start_attached(&world, run, vec![agent("build", &[])])
        .exited(NOTHING_DRIVING)
        .out_has("\"settlement\":\"unattended\"");

    let exited = the_exit(&world, run);
    assert_eq!(
        exited["payload"],
        json!({
            "pid": recorded_driver(&world, run),
            "settlement": "unattended",
            "reason": null,
            "last_answered_command": null,
        })
    );
    assert!(first(&world, run, "driver-exited") < first(&world, run, "run-hook-fired"));
    assert_eq!(
        world.events_of(run, "run-hook-fired")[0]["payload"]["hook"],
        "failure"
    );
}

/// **A driver-side error it reports.** The run's command queue stops being
/// readable under a live driver, so its next pass fails: the record says
/// `error` with the error's own message, is there the instant the run is free,
/// fires no hook, and `status` repeats the reason.
#[test]
fn a_driver_that_reports_an_error_records_it_while_it_still_holds_the_run() {
    let world = hooked_world("exit-error");
    let run = "broken";
    world.script("build.wait", "hold");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let reader = LockReader::of(&world, run);

    // llmlint: ignore-block[tests_mirror_real_usage] a queue log that stops being a file
    // under a live driver is a storage fault, and no verb writes one; it is the narrowest
    // fault that makes the compiled driver's own pass fail and report it, and the driver, its
    // journal, its lock and its hooks around it are all the real ones.
    std::fs::create_dir_all(world.run_file(run, "channel/commands.jsonl"))
        .expect("the queue log is replaced by a directory");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("build.go");
    world.until("the driver to record its error", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });

    assert!(
        reader.found_the_record(),
        "the run was free before its record"
    );
    let exited = the_exit(&world, run);
    assert_eq!(exited["payload"]["pid"], json!(pid));
    assert_eq!(exited["payload"]["settlement"], "error");
    assert_eq!(exited["payload"]["last_answered_command"], Value::Null);
    let reason = exited["payload"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("an error carries its message: {exited}"));
    assert!(reason.contains("commands"), "{reason}");
    assert!(world.events_of(run, "run-hook-fired").is_empty());
    world
        .run(&["status", run])
        .exited(0)
        .out_has("settled error — ")
        .out_has(reason.lines().next().unwrap_or(reason));
}

/// **A driver killed by a signal writes nothing.** The record's absence after
/// the last `driver-adopted`, on a driver proved over, is how the crash reads —
/// and the driver that adopts the run and settles it writes the one record,
/// naming itself and none of the edits the killed driver answered — not even
/// an outcome line this build cannot decode: what it answered is counted from
/// where it took the run.
#[cfg(unix)]
#[test]
fn a_driver_killed_by_a_signal_leaves_no_record_and_its_adopter_writes_its_own() {
    let world = hooked_world("exit-signal");
    let run = "killed";
    world.script("build.wait", "hold");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    an_applied_edit(&world, run, "before-the-kill");
    end_process(pid);
    // llmlint: ignore-block[tests_mirror_real_usage] an outcome line a newer build wrote,
    // naming an envelope id higher than any this run answered: no verb of this build writes
    // one it cannot read back, and the outcome log is the one place such a line reaches the
    // driver that adopts the run.
    let mut outcomes = std::fs::OpenOptions::new()
        .append(true)
        .open(world.run_file(run, "channel/command-outcomes.jsonl"))
        .expect("the outcome log opens");
    std::io::Write::write_all(&mut outcomes, b"{\"id\":99,\"from\":\"a newer build\"}\n")
        .expect("the line is appended");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world
        .run(&["status", run])
        .exited(0)
        .out_has("DRIVER DEAD")
        .out_lacks("driver exited");
    assert!(world.events_of(run, "driver-exited").is_empty());

    let adopted = std::thread::scope(|scope| {
        scope.spawn(|| {
            world.until("the adopter to re-dispatch the held node", |world| {
                world.events_of(run, "node-dispatched").len() >= 2
            });
            world.release("build.go");
        });
        world.run(&["adopt", run])
    });
    adopted.exited(0);
    let exited = the_exit(&world, run);
    let adopter = world.events_of(run, "driver-adopted")[0]["payload"]["pid"].clone();
    assert_ne!(adopter, json!(pid));
    assert_eq!(exited["payload"]["pid"], adopter);
    assert_eq!(exited["payload"]["settlement"], "complete");
    assert_eq!(highest_outcome(&world, run), Some(99));
    assert_eq!(
        exited["payload"]["last_answered_command"],
        Value::Null,
        "the adopter named an edit the driver before it answered"
    );
    assert!(first(&world, run, "driver-adopted") < first(&world, run, "driver-exited"));
}

/// **A driver that panics writes nothing.** A run's driver is killed, and an
/// attached `adopt` takes the run over and journals its `driver-adopted`. Its
/// terminal then goes away while it drives: the next line its attached stream
/// writes fails, and `eprintln!` panics on a failed write — a real panic in the
/// real driver, reached only by closing the pipe this journey holds. The process
/// ends as a panicking Rust process does, and no `driver-exited` names it.
#[cfg(unix)]
#[test]
fn a_driver_that_panics_after_adoption_leaves_no_record() {
    let world = World::new("exit-panic");
    let run = "panicked";
    let build = world.rendezvous("build");
    let ship = world.rendezvous("ship");
    let killed = start_detached(
        &world,
        run,
        vec![agent("build", &[]), agent("ship", &[])],
        &[],
    );
    let _original_build = build.arrived_within_a_step(&world, "the original build dispatch");
    let _original_ship = ship.arrived_within_a_step(&world, "the original ship dispatch");
    // Ended and reaped, not only ended: the engine reads a zombie as the live driver,
    // so an adoption made before `init` reaps this orphan is refused and dispatches
    // nothing — and the arrivals below would then wait for a worker no process is left
    // to start.
    assert_eq!(crate::harness::end_driver(&world, run), killed);

    let mut adopt = world.cmd(&["adopt", run]);
    adopt
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut adopting = adopt.spawn().expect("the adoption starts");
    let pid = adopting.id();
    // These connections prove both replacement workers reached their holds, however
    // long a loaded runner takes to adopt and launch them. The step's bound only names
    // a dispatch that never comes, where the runner's timeout could name only this test.
    let adopted_build = build.arrived_within_a_step(&world, "the adopted build dispatch");
    let adopted_ship = ship.arrived_within_a_step(&world, "the adopted ship dispatch");
    assert!(
        world
            .events_of(run, "driver-adopted")
            .iter()
            .any(|adopted| { adopted["payload"]["pid"] == json!(pid) }),
        "the adopter dispatched without journalling its adoption: {}",
        world.dump()
    );
    for node in ["build", "ship"] {
        assert_eq!(
            world
                .events_of(run, "node-dispatched")
                .iter()
                .filter(|event| event["labels"]["node"] == node)
                .count(),
            2,
            "{node} must have an original and an adopted dispatch"
        );
    }
    // The terminal goes away: every later line the attached stream writes fails.
    drop(adopting.stderr.take());
    // One node settles, which the attached stream writes about; the other is
    // still held, so the driver has work in flight when it panics.
    adopted_build.release();

    // The adopter's own exit is the event: the failing write panics it. The deadline
    // only names an adopter that never ends; it decides nothing of a passing run.
    let deadline = Instant::now() + Duration::from_secs(120);
    let ended = loop {
        if let Some(status) = adopting.try_wait().expect("the adoption is waited on") {
            break status;
        }
        assert!(Instant::now() < deadline, "the adopter never ended");
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(50));
    };
    // 101 is the status a Rust process exits with when a panic ends it.
    assert_eq!(ended.code(), Some(101), "the adopter ended with {ended:?}");
    let exits = world.events_of(run, "driver-exited");
    assert!(
        !exits
            .iter()
            .any(|exited| exited["payload"]["pid"] == json!(pid)),
        "the panicking driver {pid} wrote a driver-exited: {exits:?}"
    );
    assert!(exits.is_empty(), "{exits:?}");
    adopted_ship.release();
}

/// A node validator that passes the edit it is offered at submission, and holds
/// the second offer — the one the driver makes after claiming the envelope —
/// until `go` exists.
#[cfg(unix)]
fn validator_holding_its_second_offer(world: &World) -> (String, PathBuf, PathBuf) {
    let seen = world.root.join("validator.seen");
    let holding = world.root.join("validator.holding");
    let go = world.root.join("validator.go");
    let path = world.root.join("hold-second-offer.sh");
    onepipeline_testfakes::executable(
        &path,
        format!(
            "#!/bin/sh\ncat > /dev/null\nif [ -e '{seen}' ]; then\n  : > '{holding}'\n  \
             i=0\n  while [ ! -e '{go}' ] && [ \"$i\" -lt 3000 ]; do sleep 0.1; i=$((i+1)); \
             done\nfi\n: > '{seen}'\nexit 0\n",
            seen = seen.display(),
            holding = holding.display(),
            go = go.display(),
        ),
    );
    (path.to_string_lossy().into_owned(), holding, go)
}

/// A `reply` left waiting on its answer as a process of its own, patient enough
/// that it never takes the run over while a journey reads it.
#[cfg(unix)]
fn waiting_reply(
    world: &World,
    run: &str,
    commands: Value,
) -> onepipeline_testfakes::profile::process::Child {
    use std::io::Write;
    let mut reply = world.cmd(&["reply", run]);
    reply
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "600")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut replying = reply.spawn().expect("the reply starts");
    let mut stdin = replying.stdin.take().expect("the reply's stdin");
    stdin
        .write_all(
            json!({"version": 3, "commands": commands})
                .to_string()
                .as_bytes(),
        )
        .expect("the envelope is written");
    replying
}

#[cfg(unix)]
fn unanswered_line(world: &World, run: &str) -> Option<String> {
    let status = world.run(&["status", run]);
    status.exited(0);
    status
        .stdout
        .lines()
        .find(|line| line.trim_start().starts_with("claimed with no outcome:"))
        .map(str::to_string)
}

/// **A claimed envelope nobody answered.** The driver answers one edit, takes a
/// second off the queue, and is killed while its validator is still judging it;
/// a third is still waiting behind the cursor. `status` names the second alone —
/// not the one answered, not the one nobody claimed — and says nothing of a
/// driver exit, because none was written.
#[cfg(unix)]
#[test]
fn status_names_an_envelope_the_driver_claimed_and_never_answered() {
    let world = hooked_world("exit-unanswered");
    let run = "unanswered";
    world.script("build.wait", "hold");
    let (validator, holding, go) = validator_holding_its_second_offer(&world);
    let pid = start_detached(
        &world,
        run,
        vec![agent("build", &[])],
        &["--node-validator", &validator],
    );
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    assert_eq!(unanswered_line(&world, run), None);

    // Envelope 0: answered. It names no task, so no validator is asked about it.
    an_applied_edit(&world, run, "answered");
    // Envelope 1: claimed, and held inside the driver's own validation of it.
    let mut claimed = waiting_reply(
        &world,
        run,
        json!([{"op": "add", "node": agent("fresh", &[])}]),
    );
    world.until("the driver to be judging the claimed envelope", |_| {
        holding.is_file()
    });
    // Envelope 2: queued behind the cursor, never claimed.
    let mut queued = waiting_reply(
        &world,
        run,
        json!([{"op": "set-run-node-sets", "sets": ["members.worker.agent.model=queued"]}]),
    );
    world.until("the third envelope to be on the queue", |world| {
        std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl"))
            .is_ok_and(|log| log.lines().count() == 3)
    });
    end_process(pid);

    assert_eq!(
        unanswered_line(&world, run).as_deref().map(str::trim_start),
        Some(
            "claimed with no outcome: command envelope(s) 1 — taken off the queue and not \
             answered yet, so their submitters have been told nothing; the run's next driver \
             answers each before anything it claims itself"
        )
    );
    world
        .run(&["status", run])
        .exited(0)
        .out_lacks("driver exited");
    let answered: Vec<u64> = world
        .command_outcomes(run)
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(answered, [0]);
    assert!(world.events_of(run, "driver-exited").is_empty());

    // An outcome log this reader cannot read names nothing, rather than every
    // envelope ever claimed as though none had been answered.
    // llmlint: ignore-block[tests_mirror_real_usage] an outcome log that stops being a file
    // is a storage fault no verb makes; it is the narrowest one that reaches `status`'s read
    // of it through the compiled binary.
    let log = world.run_file(run, "channel/command-outcomes.jsonl");
    std::fs::remove_file(&log).expect("the outcome log is removed");
    std::fs::create_dir_all(&log).expect("a directory takes its place");
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert_eq!(unanswered_line(&world, run), None);

    std::fs::write(&go, "go").expect("the validator is released");
    world.release("build.go");
    for reply in [&mut claimed, &mut queued] {
        let _ = reply.kill();
        let _ = reply.wait();
    }
}

/// A `reply` left waiting on its answer, as [`waiting_reply`], through the
/// linked `oneagentgraph` a two-party conversation runs under.
#[cfg(unix)]
fn waiting_reply_on_agentgraph(
    world: &World,
    run: &str,
    commands: Value,
) -> onepipeline_testfakes::profile::process::Child {
    use std::io::Write;
    let mut reply = world.agentgraph_cmd(&["reply", run]);
    reply
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "600")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut replying = reply.spawn().expect("the reply starts");
    replying
        .stdin
        .take()
        .expect("the reply's stdin")
        .write_all(
            json!({"version": 3, "commands": commands})
                .to_string()
                .as_bytes(),
        )
        .expect("the envelope is written");
    replying
}

/// What a waiting `reply` was told, once it has been told something.
#[cfg(unix)]
fn receipt(reply: onepipeline_testfakes::profile::process::Child) -> (Option<i32>, String) {
    let output = reply.wait_with_output().expect("the reply is waited on");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

#[cfg(unix)]
fn committed_from(world: &World, run: &str, id: u64) -> Vec<Value> {
    world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["envelope"] == json!(id))
        .collect()
}

/// The note text a run recorded delivering, once per delivery.
#[cfg(unix)]
fn deliveries_of(world: &World, run: &str, text: &str) -> usize {
    world
        .events_of(run, "edit-committed")
        .iter()
        .flat_map(|event| {
            event["payload"]["operations"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter(|operation| operation["kind"] == "note-delivered" && operation["text"] == text)
        .count()
}

#[cfg(unix)]
const RECOVERED_NOTE: &str = "the fixture moved to fixtures/v2; start from there";
#[cfg(unix)]
const RECOVERED_RULING: &str = "build only what fixtures/v2 needs";
#[cfg(unix)]
const LATER_RULING: &str = "build only what fixtures/v3 needs";

/// **The envelopes a dead driver claimed are its adopter's first work.** A
/// driver hands a live note to a node whose worker turn is held and answers its
/// envelope at once, with the note `queued`; then it claims an `amend` of the
/// same node and is killed while its validator is still judging it. The amend's
/// submitter is still waiting, and `status` names it as claimed with no outcome.
/// A later `amend` of the node reaches the queue behind it. The driver that
/// adopts the run takes the claimed one back ahead of it: the claimed amend is
/// applied — journalled under its envelope id — before the later one, whose text
/// is the one that stands, and its waiting `reply` is told so, with no envelope
/// left unanswered. The note's envelope keeps the one answer it was given: the
/// conversation its note was handed to died with the driver, so the adopter
/// records the note refused rather than offering it again, and no turn of the
/// run carries it.
#[cfg(unix)]
#[test]
fn an_adopter_answers_the_envelopes_its_dead_driver_claimed_and_never_answered() {
    let world = World::new("exit-recovers");
    let run = "recovers";
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let (validator, holding, go) = validator_holding_its_second_offer(&world);
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach", "--node-validator", &validator])
        .exited(0);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });

    // Envelope 0: a live note, answered as it is handed to the held turn's inbox.
    let (code, said) = receipt(waiting_reply_on_agentgraph(
        &world,
        run,
        json!([{"op": "note", "id": "build", "addressee": "worker",
                "text": RECOVERED_NOTE, "deliver": "live"}]),
    ));
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"state\":\"applied\""), "{said}");
    assert!(said.contains("\"notes\":{\"build\":\"queued\"}"), "{said}");
    // Envelope 1: an amend of the same node, claimed and held inside the
    // driver's own validation of it.
    let amend = waiting_reply_on_agentgraph(
        &world,
        run,
        json!([{"op": "amend", "id": "build", "text": RECOVERED_RULING}]),
    );
    world.until("the driver to be judging the claimed amend", |_| {
        holding.is_file()
    });
    crate::harness::end_driver(&world, run);
    std::fs::write(&go, "go").expect("the validator is released");
    let answered: Vec<u64> = world
        .command_outcomes(run)
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(answered, [0]);
    assert!(
        unanswered_line(&world, run).is_some_and(|line| line.contains("envelope(s) 1 ")),
        "{:?}",
        unanswered_line(&world, run)
    );
    // Envelope 2: a later amend of the same node, queued as a host's channel
    // server queues one, with nothing driving the run to claim it.
    crate::malformed_envelopes::sent_through_the_bus(
        &world,
        run,
        &json!({"version": 3, "commands": [
            {"op": "amend", "id": "build", "text": LATER_RULING}
        ]}),
    );
    assert_eq!(crate::malformed_envelopes::queued(&world, run).len(), 3);

    let mut adopt = world.agentgraph_cmd(&["adopt", run]);
    adopt
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut adopting = adopt.spawn().expect("the adoption starts");

    // The amend commits, under its envelope's id, with the worker's turn still
    // held: nothing of it waits on a turn.
    world.until("the adopter to apply and answer both amends", |world| {
        !committed_from(world, run, 2).is_empty() && world.command_outcomes(run).len() == 3
    });
    assert!(world.events_of(run, "node-settled").is_empty());
    let (code, said) = receipt(amend);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"state\":\"applied\""), "{said}");

    let amended = committed_from(&world, run, 1);
    assert_eq!(amended.len(), 1, "{amended:?}");
    assert_eq!(amended[0]["payload"]["command"]["op"], "amend");
    assert_eq!(amended[0]["payload"]["command"]["text"], RECOVERED_RULING);
    let answered: Vec<u64> = world
        .command_outcomes(run)
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(answered, [0, 1, 2]);
    assert_eq!(unanswered_line(&world, run), None);
    let amended: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "amend")
        .map(|event| event["payload"]["command"]["text"].clone())
        .collect();
    assert_eq!(amended, [json!(RECOVERED_RULING), json!(LATER_RULING)]);

    // The note's one record is the adopter's refusal of it, and its envelope's
    // answer is the one written as it was handed.
    let refused: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["text"] == RECOVERED_NOTE)
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["payload"]["envelope"], json!(0));
    let first = &world.command_outcomes(run)[0];
    assert_eq!(first["applied"], json!(true), "{first}");
    assert_eq!(first["results"][0]["outcome"], json!("queued"), "{first}");

    // And the adopter's own dispatch is not composed with it: the turn that
    // dispatch opens carries no note.
    world.until("the adopter's dispatch to open its turn", |world| {
        let journal = world.journal(run);
        journal
            .iter()
            .position(|event| event["kind"] == "driver-adopted")
            .is_some_and(|adopted| {
                journal[adopted..]
                    .iter()
                    .any(|event| event["kind"] == "turn-started")
            })
    });

    world.release("turn.go");
    world.release("turn.settle");
    let deadline = Instant::now() + Duration::from_secs(300);
    while adopting
        .try_wait()
        .expect("the adoption is waited on")
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "the adopter never let the run go"
        );
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(100));
    }
    let carrying: Vec<Value> = world
        .events_of(run, "turn-started")
        .into_iter()
        .filter(|event| {
            event["payload"]["instruction"]
                .as_str()
                .is_some_and(|said| said.contains(RECOVERED_NOTE))
        })
        .collect();
    assert!(carrying.is_empty(), "{carrying:?}");
    assert_eq!(deliveries_of(&world, run, RECOVERED_NOTE), 0);
    assert_eq!(world.command_outcomes(run).len(), 3);
}

/// A node validator that passes the edit it is offered at submission and
/// refuses the driver's own offer of it, writing one line to its log per offer.
#[cfg(unix)]
fn validator_refusing_its_second_offer(world: &World) -> (String, PathBuf) {
    let offers = world.root.join("validator.offers");
    let path = world.root.join("refuse-second-offer.sh");
    onepipeline_testfakes::executable(
        &path,
        format!(
            "#!/bin/sh\ncat > /dev/null\nseen=0\n[ -e '{offers}' ] && seen=1\necho offered >> \
             '{offers}'\nif [ \"$seen\" = 1 ]; then\n  echo 'the second look refuses it' >&2\n  \
             exit 1\nfi\nexit 0\n",
            offers = offers.display(),
        ),
    );
    (path.to_string_lossy().into_owned(), offers)
}

/// **An envelope whose effects were journalled and whose answer was not is
/// answered from the journal.** A driver answers six envelopes and dies between
/// journalling each one's effects and writing its outcome line, which is the
/// window those two writes leave. What its adopter answers each with is read
/// off the records naming it:
///
/// - an applied edit is answered `applied`, and committed exactly once;
/// - a refusal — its node validator passes the add at submission and refuses it
///   when the driver offers it, beside a command that validated — gets the very
///   outcome it was given, sibling's `validated` included, with no second
///   `edit-rejected` and no second offer to the validator;
/// - a `finding`, which commits nothing and is journalled `command-accepted`, is
///   answered `applied` and accepted once;
/// - a record no build decodes, refused as it was claimed, gets its refusal
///   again with nothing journalled a second time;
/// - an edit whose record names no envelope, as a build before the field wrote
///   it, is nobody's evidence, so it is judged and committed again;
/// - and a two-command envelope the driver died between journalling — its first
///   command's record written and its second's not — is finished: its second
///   command is committed after the adoption, from what the driver wrote down
///   before its first record, and each command has exactly one record.
#[cfg(unix)]
#[test]
fn an_envelope_journalled_and_never_answered_is_answered_from_the_journal_and_not_applied_again() {
    let world = hooked_world("exit-journalled");
    let run = "journalled";
    world.script("build.wait", "hold");
    let (validator, offers) = validator_refusing_its_second_offer(&world);
    let pid = start_detached(
        &world,
        run,
        vec![agent("build", &[])],
        &["--node-validator", &validator],
    );
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let reply = |commands: Value| {
        world.run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": commands}).to_string(),
        )
    };
    let model = |model: &str| json!({"op": "set-run-node-sets", "sets": [format!("members.worker.agent.model={model}")]});
    // Envelope 0: applied.
    an_applied_edit(&world, run, "journalled-once");
    // Envelope 1: refused by the driver after its submission passed, beside a
    // command that validated.
    reply(json!([model("beside-the-refusal"), {"op": "add", "node": agent("fresh", &[])}]))
        .exited(crate::harness::REFUSED)
        .err_has("the second look refuses it");
    // Envelope 2: a finding, accepted and committing nothing.
    reply(json!([{"op": "finding", "id": "build", "message": "the fixture moved"}])).exited(0);
    // Envelope 3: a record no build decodes, refused as it is claimed.
    let undecodable = u64::try_from(crate::malformed_envelopes::queued(&world, run).len())
        .expect("a queue length");
    crate::malformed_envelopes::appended_beneath_the_layout(
        &world,
        run,
        &json!({"id": undecodable, "commands": [{"op": "drop", "id": "build"}]}),
    );
    world.until("the undecodable record to be refused", |world| {
        world.command_outcomes(run).len() == 4
    });
    // Envelope 4: applied.
    reply(json!([model("from-an-older-build")])).exited(0);
    // Envelope 5: two commands, both applied — the last the driver commits.
    reply(json!([model("first-half"), model("second-half")])).exited(0);
    let answered_first = world.command_outcomes(run);
    assert_eq!(answered_first.len(), 6, "{answered_first:?}");
    let rejections = world.events_of(run, "edit-rejected").len();
    end_process(pid);

    // llmlint: ignore-block[tests_mirror_real_usage] a driver killed between journalling an
    // envelope's effects and appending its outcome line: the writes are adjacent, so no
    // signal can be timed into the gap from outside, and taking the outcome lines back out of
    // the log — and envelope 5's second record and envelope 4's attribution out of the
    // journal, as a death between two records and a build before the field leave them — is
    // the one way to leave the store such a death leaves. What the driver wrote down before
    // envelope 5's first record is left exactly as it wrote it.
    std::fs::write(world.run_file(run, "channel/command-outcomes.jsonl"), "")
        .expect("the outcome log is emptied");
    let journal = world.run_file(run, "events.jsonl");
    let rewritten: String = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter_map(|line| {
            let mut record: Value = serde_json::from_str(line).expect("a journal record");
            let payload = &mut record["payload"];
            if payload["envelope"] == json!(5) && payload["command"] == model("second-half") {
                return None;
            }
            if payload["envelope"] == json!(4) {
                payload
                    .as_object_mut()
                    .expect("a payload")
                    .remove("envelope");
            }
            Some(format!("{record}\n"))
        })
        .collect();
    std::fs::write(&journal, rewritten).expect("the journal is rewritten");
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert!(
        unanswered_line(&world, run)
            .is_some_and(|line| line.contains("envelope(s) 0, 1, 2, 3, 4, 5 ")),
        "{:?}",
        unanswered_line(&world, run)
    );
    let offered = std::fs::read_to_string(&offers).expect("the validator's log");

    let adopted = std::thread::scope(|scope| {
        scope.spawn(|| {
            world.until("the adopter to re-dispatch the held node", |world| {
                world.events_of(run, "node-dispatched").len() >= 2
            });
            world.release("build.go");
        });
        world.run(&["adopt", run])
    });
    adopted.exited(0);

    let outcomes = world.command_outcomes(run);
    // A record no build decodes is refused as it is taken back, ahead of the
    // envelopes around it: nothing of it applies, so nothing is judged against it.
    let mut ids: Vec<u64> = outcomes
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(ids[0], 3, "{outcomes:?}");
    ids.sort_unstable();
    assert_eq!(ids, [0, 1, 2, 3, 4, 5], "{outcomes:?}");
    let outcomes: Vec<Value> = (0..6)
        .map(|id| {
            outcomes
                .iter()
                .find(|outcome| outcome["id"] == json!(id))
                .cloned()
                .expect("answered")
        })
        .collect();
    for applied in [0, 2, 4, 5] {
        assert_eq!(
            outcomes[applied]["applied"],
            json!(true),
            "{}",
            outcomes[applied]
        );
    }
    for refused in [1, 3] {
        assert_eq!(
            outcomes[refused], answered_first[refused],
            "a refusal was answered differently"
        );
    }
    assert_eq!(answered_first[1]["results"][0]["outcome"], "validated");
    assert_eq!(world.events_of(run, "edit-rejected").len(), rejections);
    assert_eq!(
        std::fs::read_to_string(&offers).expect("the validator's log"),
        offered,
        "the refused envelope was offered to its validator again"
    );
    assert_eq!(committed_from(&world, run, 0).len(), 1);
    let accepted = world.events_of(run, "command-accepted");
    assert_eq!(accepted.len(), 1, "{accepted:?}");
    assert_eq!(accepted[0]["payload"]["envelope"], json!(2));
    // Each half once, in command order, the second committed by the adopter.
    let journal = world.journal(run);
    let halves: Vec<(usize, Value)> = journal
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            event["kind"] == "edit-committed" && event["payload"]["envelope"] == json!(5)
        })
        .map(|(at, event)| (at, event["payload"]["command"].clone()))
        .collect();
    let commands: Vec<&Value> = halves.iter().map(|(_, command)| command).collect();
    assert_eq!(commands, [&model("first-half"), &model("second-half")]);
    let adopted_at = journal
        .iter()
        .position(|event| event["kind"] == "driver-adopted")
        .expect("the adoption is journalled");
    assert!(
        halves[0].0 < adopted_at && adopted_at < halves[1].0,
        "{halves:?}"
    );
    let older: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"] == model("from-an-older-build"))
        .map(|event| event["payload"]["envelope"].clone())
        .collect();
    assert_eq!(older, [Value::Null, json!(4)]);
    assert_eq!(unanswered_line(&world, run), None);
}

/// **A record that does not read as its kind is no evidence.** A driver applies
/// an edit and dies before answering it, and the record of that edit is left
/// naming its envelope but missing the command it committed. The adopter does
/// not take that as proof the envelope applied: it judges the envelope, commits
/// it under its id, and answers it.
#[cfg(unix)]
#[test]
fn a_journalled_record_that_does_not_read_as_its_payload_is_no_proof_an_envelope_applied() {
    let world = hooked_world("exit-malformed-evidence");
    let run = "malformedevidence";
    world.script("build.wait", "hold");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    an_applied_edit(&world, run, "malformed-evidence");
    end_process(pid);

    // llmlint: ignore-block[tests_mirror_real_usage] a record damaged on disk after a
    // driver died between journalling an edit and answering it: no verb writes a payload
    // missing its command, and editing the store is the one way to put one in front of the
    // adopter through the compiled binary.
    std::fs::write(world.run_file(run, "channel/command-outcomes.jsonl"), "")
        .expect("the outcome log is emptied");
    let journal = world.run_file(run, "events.jsonl");
    let damaged: String = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).expect("a journal record");
            if record["kind"] == "edit-committed" && record["payload"]["envelope"] == json!(0) {
                record["payload"]
                    .as_object_mut()
                    .expect("a payload")
                    .remove("command");
            }
            format!("{record}\n")
        })
        .collect();
    std::fs::write(&journal, damaged).expect("the journal is rewritten");
    // llmlint: ignore-end[tests_mirror_real_usage]

    let adopted = std::thread::scope(|scope| {
        scope.spawn(|| {
            world.until("the adopter to re-dispatch the held node", |world| {
                world.events_of(run, "node-dispatched").len() >= 2
            });
            world.release("build.go");
        });
        world.run(&["adopt", run])
    });
    adopted.exited(0);

    let outcomes = world.command_outcomes(run);
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert_eq!(outcomes[0]["id"], json!(0));
    assert_eq!(outcomes[0]["applied"], json!(true));
    let named = committed_from(&world, run, 0);
    assert_eq!(named.len(), 2, "{named:?}");
    assert!(named[0]["payload"].get("command").is_none());
    assert_eq!(named[1]["payload"]["command"]["op"], "set-run-node-sets");
    assert_eq!(unanswered_line(&world, run), None);
}

/// Take back out of the store what a driver killed between an envelope's records
/// leaves missing: the outcome line and the record of the second command of each
/// of `envelopes`.
// llmlint: ignore-block[tests_mirror_real_usage] a driver killed between two adjacent
// writes — two records of one envelope, then its outcome line — cannot be timed from outside
// the binary; taking those writes back out of the store is the one way to leave what such a
// death leaves, and everything the driver wrote before it is left exactly as written.
#[cfg(unix)]
fn died_between_records(world: &World, run: &str, envelopes: &[u64]) {
    let log = world.run_file(run, "channel/command-outcomes.jsonl");
    let answered: String = std::fs::read_to_string(&log)
        .expect("the outcome log reads")
        .lines()
        .filter(|line| {
            let outcome: Value = serde_json::from_str(line).expect("an outcome line");
            !outcome["id"]
                .as_u64()
                .is_some_and(|id| envelopes.contains(&id))
        })
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&log, answered).expect("the outcome log is rewritten");
    let journal = world.run_file(run, "events.jsonl");
    let mut seen = std::collections::BTreeSet::new();
    let kept: String = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter(|line| {
            let record: Value = serde_json::from_str(line).expect("a journal record");
            let Some(id) = record["payload"]["envelope"].as_u64() else {
                return true;
            };
            record["kind"] != "edit-committed" || !envelopes.contains(&id) || seen.insert(id)
        })
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&journal, kept).expect("the journal is rewritten");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The commands an envelope's `edit-committed` records carry, in journal order.
#[cfg(unix)]
fn committed_commands(world: &World, run: &str, id: u64) -> Vec<Value> {
    committed_from(world, run, id)
        .iter()
        .map(|event| event["payload"]["command"].clone())
        .collect()
}

#[cfg(unix)]
fn model(model: &str) -> Value {
    json!({"op": "set-run-node-sets", "sets": [format!("members.worker.agent.model={model}")]})
}

/// **An envelope that cannot be finished is not answered as if it were.** A
/// driver dies between the two records of each of four two-command envelopes,
/// and what each wrote down before its first record cannot be used: removed,
/// overwritten with what is not JSON, replaced by another envelope's, or naming
/// the envelope with one command's operations too few. The adopter commits
/// nothing it cannot read, answers none of the four — `status` goes on naming
/// them claimed with no outcome — and surfaces each to the planner, naming the
/// command it was journalled through; the run itself goes on to settle. A fifth
/// two-command envelope, answered before the driver died, has what was written
/// down for it removed, while the four still owed keep theirs.
#[cfg(unix)]
#[test]
fn an_envelope_whose_write_ahead_cannot_be_read_is_left_unanswered_and_surfaced() {
    let world = hooked_world("exit-unrecoverable");
    let run = "unrecoverable";
    world.script("build.wait", "hold");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    for (first, second) in [
        ("gone-1", "gone-2"),
        ("torn-1", "torn-2"),
        ("other-1", "other-2"),
        ("short-1", "short-2"),
        ("answered-1", "answered-2"),
    ] {
        world
            .run_with_stdin(
                &["reply", run],
                &json!({"version": 3, "commands": [model(first), model(second)]}).to_string(),
            )
            .exited(0);
    }
    end_process(pid);
    died_between_records(&world, run, &[0, 1, 2, 3]);
    let written = |id: u64| world.run_file(run, &format!("committing/{id}.json"));
    assert!(
        written(4).is_file(),
        "the answered envelope was not written down"
    );
    // llmlint: ignore-block[tests_mirror_real_usage] what a store fault does to the run's
    // private write-ahead files — one lost, one torn, one replaced, one cut short — which no
    // verb does and the adopter has to refuse to trust.
    let another = std::fs::read_to_string(written(0)).expect("envelope 0 was written down");
    std::fs::remove_file(written(0)).expect("the first is removed");
    std::fs::write(written(1), "{\"envelope\": 1, \"operations\": [").expect("the second is torn");
    std::fs::write(written(2), another).expect("the third names another envelope");
    let mut short: Value =
        serde_json::from_str(&std::fs::read_to_string(written(3)).expect("envelope 3 was written"))
            .expect("what was written is JSON");
    short["operations"]
        .as_array_mut()
        .expect("one list per command")
        .truncate(1);
    std::fs::write(written(3), short.to_string()).expect("the fourth is cut short");
    // llmlint: ignore-end[tests_mirror_real_usage]

    let adopted = std::thread::scope(|scope| {
        scope.spawn(|| {
            world.until("the adopter to re-dispatch the held node", |world| {
                world.events_of(run, "node-dispatched").len() >= 2
            });
            world.release("build.go");
        });
        world.run(&["adopt", run])
    });
    adopted.exited(0);

    let answered: Vec<u64> = world
        .command_outcomes(run)
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(answered, [4]);
    assert!(
        unanswered_line(&world, run).is_some_and(|line| line.contains("envelope(s) 0, 1, 2, 3 ")),
        "{:?}",
        unanswered_line(&world, run)
    );
    for (id, first) in [(0, "gone-1"), (1, "torn-1"), (2, "other-1"), (3, "short-1")] {
        assert_eq!(committed_commands(&world, run, id), [model(first)]);
    }
    assert!(
        !written(4).exists(),
        "the answered envelope's write-ahead was kept"
    );
    for owed in [1, 2, 3] {
        assert!(
            written(owed).is_file(),
            "envelope {owed}'s write-ahead was removed"
        );
    }
    let surfaced: Vec<String> = world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter(|event| event["payload"]["kind"] == "envelope-unrecovered")
        .map(|event| {
            event["payload"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(surfaced.len(), 4, "{surfaced:?}");
    for (message, id) in surfaced.iter().zip([0, 1, 2, 3]) {
        assert!(
            message.contains(&format!(
                "envelope {id} was journalled through command 1 of 2"
            )),
            "{message}"
        );
    }
}

#[cfg(unix)]
const HELD_NOTE: &str = "the fixture moved to fixtures/v4; start from there";

/// **What one recovered envelope writes down never costs another its own.** A
/// driver hands a live note to a node whose turn is held, answering it `queued`;
/// commits a two-command `amend` of that node at once, the note's turn
/// notwithstanding; commits a later two-command envelope naming no node — and
/// dies between the two records of each of those two envelopes. A `reply` then
/// finds nothing driving and becomes the writer, reconciling in claim order with
/// no delivery thread: the queued note is recorded refused under the answer it
/// already has, then the amend is finished from what its driver wrote down —
/// committing its second command ahead — then the later envelope from what its
/// driver wrote down too, and then its own. Every envelope is answered once, each
/// command recorded exactly once, the amend's second command before the later
/// envelope's.
#[cfg(unix)]
#[test]
fn a_recovered_envelope_committed_ahead_keeps_what_a_later_half_journalled_one_needs() {
    let world = World::new("exit-keeps-write-ahead");
    let run = "keepswriteahead";
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });
    // Envelope 0: a live note, answered as it is handed to the held turn's inbox.
    let (code, said) = receipt(waiting_reply_on_agentgraph(
        &world,
        run,
        json!([{"op": "note", "id": "build", "addressee": "worker",
                "text": HELD_NOTE, "deliver": "live"}]),
    ));
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"notes\":{\"build\":\"queued\"}"), "{said}");
    // Envelope 1: two amends of the same node, committed while the note waits.
    let amends = json!([
        {"op": "amend", "id": "build", "text": "the first amendment"},
        {"op": "amend", "id": "build", "text": "the second amendment"},
    ]);
    let (code, said) = receipt(waiting_reply_on_agentgraph(&world, run, amends.clone()));
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"state\":\"applied\""), "{said}");
    // Envelope 2: two commands naming no node.
    let (code, said) = receipt(waiting_reply_on_agentgraph(
        &world,
        run,
        json!([model("first-half"), model("second-half")]),
    ));
    assert_eq!(code, Some(0), "{said}");
    crate::harness::end_driver(&world, run);
    died_between_records(&world, run, &[1, 2]);
    assert_eq!(committed_commands(&world, run, 1), [amends[0].clone()]);
    assert_eq!(committed_commands(&world, run, 2), [model("first-half")]);

    // Envelope 3: a reply that finds nothing driving.
    let (code, said) = receipt(waiting_reply_on_agentgraph(
        &world,
        run,
        json!([model("after")]),
    ));
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"state\":\"applied\""), "{said}");

    let outcomes = world.command_outcomes(run);
    let applied: Vec<(u64, bool)> = outcomes
        .iter()
        .map(|outcome| {
            (
                outcome["id"].as_u64().expect("an id"),
                outcome["applied"] == json!(true),
            )
        })
        .collect();
    assert_eq!(
        applied,
        [(0, true), (1, true), (2, true), (3, true)],
        "{outcomes:?}"
    );
    assert_eq!(outcomes[0]["results"][0]["outcome"], json!("queued"));
    assert_eq!(
        committed_commands(&world, run, 1),
        amends.as_array().expect("a list").clone()
    );
    assert_eq!(
        committed_commands(&world, run, 2),
        [model("first-half"), model("second-half")]
    );
    assert_eq!(committed_commands(&world, run, 3), [model("after")]);
    let refused: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["text"] == HELD_NOTE)
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    let journal = world.journal(run);
    let at = |id: u64, command: &Value| {
        journal
            .iter()
            .position(|event| {
                event["kind"] == "edit-committed"
                    && event["payload"]["envelope"] == json!(id)
                    && event["payload"]["command"] == *command
            })
            .expect("committed")
    };
    assert!(at(1, &amends[1]) < at(2, &model("second-half")));
    assert_eq!(unanswered_line(&world, run), None);
}

/// **A `reply` that finds nothing driving answers what the dead driver claimed
/// first.** A driver claims an `add` and is killed while its validator is still
/// judging it, with that envelope's `reply` waiting. A second `reply` then
/// submits the same `add`: nothing drives the run, so it is the run's writer —
/// and rather than apply its own envelope ahead of the one claimed before it, it
/// queues it behind that one and reconciles the queue. The claimed `add` is
/// applied and its waiting `reply` told so; the second, judged after it against
/// the node it added, is refused.
#[cfg(unix)]
#[test]
fn a_reply_that_takes_the_run_over_answers_what_the_dead_driver_claimed_before_its_own() {
    let world = hooked_world("exit-reply-recovers");
    let run = "replyrecovers";
    world.script("build.wait", "hold");
    let (validator, holding, go) = validator_holding_its_second_offer(&world);
    let pid = start_detached(
        &world,
        run,
        vec![agent("build", &[])],
        &["--node-validator", &validator],
    );
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let add = json!([{"op": "add", "node": agent("fresh", &[])}]);
    // Envelope 0: claimed, and held inside the driver's own validation of it.
    let claimed = waiting_reply_on_agentgraph(&world, run, add.clone());
    world.until("the driver to be judging the claimed envelope", |_| {
        holding.is_file()
    });
    end_process(pid);
    std::fs::write(&go, "go").expect("the validator is released");
    assert!(
        unanswered_line(&world, run).is_some_and(|line| line.contains("envelope(s) 0 ")),
        "{:?}",
        unanswered_line(&world, run)
    );

    // Envelope 1: the same add, from a reply that finds nothing driving.
    let second = world.run_with_stdin(
        &["reply", run],
        &json!({"version": 3, "commands": add}).to_string(),
    );
    second.exited(crate::harness::REFUSED);

    let (code, said) = receipt(claimed);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\"state\":\"applied\""), "{said}");
    let outcomes = world.command_outcomes(run);
    let ids: Vec<u64> = outcomes
        .iter()
        .filter_map(|outcome| outcome["id"].as_u64())
        .collect();
    assert_eq!(ids, [0, 1], "{outcomes:?}");
    assert_eq!(outcomes[0]["applied"], json!(true));
    assert_eq!(outcomes[1]["applied"], json!(false));
    let added = committed_from(&world, run, 0);
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["payload"]["command"]["op"], "add");
    assert!(committed_from(&world, run, 1).is_empty());
    assert_eq!(unanswered_line(&world, run), None);
    world.release("build.go");
}

/// **A driver that cannot write its record.** The run's journal stops taking
/// writes under a live driver, so the record of how it ended cannot be written:
/// the driver says so on its log and lets go of the run anyway, rather than
/// leaving it claimed over a record about leaving.
#[cfg(unix)]
#[test]
fn a_driver_that_cannot_write_its_record_says_so_and_still_lets_go() {
    use std::os::unix::fs::PermissionsExt;
    let world = hooked_world("exit-unwritten");
    let run = "unwritten";
    world.script("build.wait", "hold");
    start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let journal = world.run_file(run, "events.jsonl");
    let writable = std::fs::metadata(&journal)
        .expect("the journal is there")
        .permissions();
    // llmlint: ignore-block[tests_mirror_real_usage] a journal that stops taking writes under
    // a live driver is a storage fault — a full or read-only filesystem — that no verb makes;
    // a read-only file is the narrowest one that reaches the driver's own record of its
    // ending through the compiled binary.
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o444))
        .expect("the journal is made read-only");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("build.go");

    let log = world.run_file(run, "driver.log");
    world.until("the driver to say its record could not be written", |_| {
        std::fs::read_to_string(&log)
            .is_ok_and(|said| said.contains("could not record how its driver ended"))
    });
    world.until("the driver to let go of the run", |world| {
        !world.run_file(run, "owner.lock").exists()
    });
    std::fs::set_permissions(&journal, writable).expect("the journal is writable again");
    assert!(world.events_of(run, "driver-exited").is_empty());
    world
        .run(&["status", run])
        .exited(0)
        .out_has("DRIVER DEAD")
        .out_lacks("driver exited");
}

/// **A driver that cannot hand the run on.** Its handover gate cannot be taken
/// as it lets go, so it leaves its claim standing for the next writer — and
/// still writes the one record of how it ended, holding the run as it does.
#[test]
fn a_driver_that_cannot_hand_the_run_on_still_records_its_exit_and_leaves_the_claim() {
    let world = hooked_world("exit-claimed");
    let run = "unhanded";
    world.script("build.wait", "hold");
    let pid = start_detached(&world, run, vec![agent("build", &[])], &[]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    // llmlint: ignore-block[tests_mirror_real_usage] a handover gate whose place is taken
    // by something that is not a directory is a run store an operator has been in, or a
    // filesystem that ran out; no verb makes one, and it is the narrowest fault that reaches
    // the let-go that cannot hand over through the compiled driver.
    std::fs::write(world.run_file(run, "channel/handover"), "not a directory")
        .expect("the gate's place is taken");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("build.go");
    world.until("the driver to record its exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });

    let exited = the_exit(&world, run);
    assert_eq!(
        exited["payload"],
        json!({
            "pid": pid,
            "settlement": "complete",
            "reason": null,
            "last_answered_command": null,
        })
    );
    let log = world.run_file(run, "driver.log");
    world.until("the driver to say it left the run claimed", |_| {
        std::fs::read_to_string(&log)
            .is_ok_and(|said| said.contains("is being left claimed rather than released"))
    });
    assert!(
        world.run_file(run, "owner.lock").is_file(),
        "a driver that could not hand the run on released it"
    );
    assert!(world.events_of(run, "run-hook-fired").is_empty());
}

/// **Two drivers, two records, and `status` reads the latest.** The first driver
/// pauses on a person; the person attests, and the driver that adopts the run
/// completes it. `status` says how that last driver ended, not the first.
#[test]
fn status_reads_the_last_driver_exit_when_a_run_has_had_several() {
    let world = hooked_world("exit-latest");
    let run = "twice";
    start_attached(
        &world,
        run,
        vec![human("approve", &[]), agent("build", &["approve"])],
    )
    .exited(0)
    .out_has("\"settlement\":\"awaiting-planner\"");
    // The attestation reaches the driver the paused launch handed its run to, which drives
    // it to the end: no adoption.
    world.run(&["attest", run, "approve"]).exited(0);
    world.until("the waiting driver to complete the run", |world| {
        world.events_of(run, "driver-exited").len() == 2
    });
    assert!(
        world.events_of(run, "driver-adopted").len() == 1,
        "only the hand-off adopted the run"
    );

    let exits = world.events_of(run, "driver-exited");
    let settlements: Vec<&Value> = exits
        .iter()
        .map(|exited| &exited["payload"]["settlement"])
        .collect();
    assert_eq!(
        settlements,
        [&json!("awaiting-planner"), &json!("complete")]
    );
    let status = world.run(&["status", run]);
    status.exited(0);
    let said: Vec<&str> = status
        .stdout
        .lines()
        .filter(|line| line.contains("driver exited"))
        .collect();
    assert_eq!(said.len(), 1, "{}", status.stdout);
    assert!(
        said[0].contains(exits[1]["ts"].as_str().expect("a time")),
        "{}",
        said[0]
    );
    assert!(said[0].ends_with("settled complete"), "{}", said[0]);
}

/// Append one record to a run's journal, as a newer build writing into this
/// runs root would.
fn append_to_journal(world: &World, run: &str, record: &Value) {
    // llmlint: ignore-block[tests_mirror_real_usage] what a newer build appends to a runs
    // root this one reads: no verb of this build writes a settlement word it does not have,
    // and the journal is the one place such a record reaches a reader.
    let mut journal = std::fs::OpenOptions::new()
        .append(true)
        .open(world.run_file(run, "events.jsonl"))
        .expect("the journal opens");
    std::io::Write::write_all(&mut journal, format!("{record}\n").as_bytes())
        .expect("the record is appended");
    // llmlint: ignore-end[tests_mirror_real_usage]
}

/// What a reader is shown of a run, through every view that reads its fold —
/// `status` without the lines this record adds or that measure the host, then
/// `results`, `runs` and a bounded `watch` — so two runs' readings compare
/// line for line.
fn readings(world: &World, run: &str) -> Vec<String> {
    let status = world.run(&["status", run]);
    status.exited(0);
    let mut read: Vec<String> = status
        .stdout
        .lines()
        .filter(|line| {
            !line.contains("driver exited")
                && !line.trim_start().starts_with("driver:")
                && !line.contains("free space")
                && !line.contains("providers:")
        })
        .map(str::to_string)
        .collect();
    for args in [vec!["results", run], vec!["runs"]] {
        let shown = world.run(&args);
        shown.exited(0);
        read.extend(shown.stdout.lines().map(str::to_string));
    }
    let watched = world.run(&["watch", run, "--timeout", "1"]);
    read.push(format!("watch exited {}", watched.code));
    // How long an update has waited unread is the clock, not the run.
    read.iter()
        .map(|line| match line.split_once("unread for ") {
            Some((before, after)) => format!(
                "{before}unread for _{}",
                after.trim_start_matches(|c: char| c.is_ascii_digit())
            ),
            None => line.clone(),
        })
        .collect()
}

/// **The record changes no reading.** The same run read with its
/// `driver-exited`, with a later one beside it, and with none — `status` apart
/// from its own line, `results`, the listing, and `watch` — reads the same.
/// Nothing folds it, not even as a write: a listing sorts by when each run last
/// wrote, and a `driver-exited` stamped after a second run's every record still
/// leaves that second run listed first.
#[test]
fn a_run_reads_the_same_with_its_driver_exit_as_without_it() {
    let world = hooked_world("exit-inert");
    let run = "inert";
    start_attached(
        &world,
        run,
        vec![agent("build", &[]), human("approve", &[])],
    )
    .exited(0)
    .out_has("\"settlement\":\"awaiting-planner\"");
    // The run rests with nothing driving it: the driver the paused launch handed it to is
    // ended, as a host going down would end it.
    crate::harness::end_driver(&world, run);
    // A second run that writes after this one, so the listing has an order that
    // when each run last wrote decides.
    start_attached(&world, "later", vec![agent("ship", &[])])
        .exited(0)
        .out_has("\"settlement\":\"complete\"");
    let with = readings(&world, run);
    let ours = the_exit(&world, run);

    // A later driver's record, stamped a year after anything either run wrote.
    let last = the_exit(&world, "later")["ts"]
        .as_str()
        .expect("a time")
        .to_string();
    let year: u32 = last[..4].parse().expect("an RFC 3339 year");
    let mut later = ours.clone();
    later["ts"] = json!(format!("{}{}", year + 1, &last[4..]));
    later["stream"] = json!("~a-later-driver");
    append_to_journal(&world, run, &later);
    assert_eq!(world.events_of(run, "driver-exited").len(), 2);
    assert_eq!(readings(&world, run), with);

    // llmlint: ignore-block[tests_mirror_real_usage] the run as an older build, which never
    // wrote the kind, would have left it: no verb removes a record, and taking it out of the
    // store is the only way to read one run both ways through the compiled binary.
    let journal = world.run_file(run, "events.jsonl");
    let kept: String = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter(|line| !line.contains("\"kind\":\"driver-exited\""))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&journal, kept).expect("the journal is rewritten");
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert!(world.events_of(run, "driver-exited").is_empty());
    assert_eq!(readings(&world, run), with);
}

/// **A record written before records named their envelope reads as it did.**
/// A run that applied an edit, refused one at the driver, and carried a note —
/// each record naming the envelope it came in — is read through every view; the
/// same run with every `envelope` taken back out of its journal, as a build
/// before the field wrote it, reads the same in each of them, and `status`
/// names no envelope claimed with no outcome.
#[cfg(unix)]
#[test]
fn a_run_journalled_before_records_named_their_envelope_reads_the_same() {
    let world = hooked_world("exit-unnamed");
    let run = "unnamed";
    world.script("build.wait", "hold");
    let (validator, _) = validator_refusing_its_second_offer(&world);
    start_detached(
        &world,
        run,
        vec![agent("build", &[])],
        &["--node-validator", &validator],
    );
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    an_applied_edit(&world, run, "named");
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [
                {"op": "add", "node": agent("fresh", &[])}
            ]})
            .to_string(),
        )
        .exited(crate::harness::REFUSED);
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [
                {"op": "note", "id": "build", "addressee": "worker",
                 "text": "the fixture moved", "deliver": "next"}
            ]})
            .to_string(),
        )
        .exited(0);
    world.release("build.go");
    world.until("the run to settle and its driver to let go", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    // The success hook outlives the driver, and `status` reads it as still running
    // until it ends: both readings must be taken after it has.
    world.until("the success hook to finish", |world| {
        !world.events_of(run, "run-hook-finished").is_empty()
    });
    let named = world.journal(run);
    let carrying = |journal: &[Value]| {
        journal
            .iter()
            .filter(|event| {
                event["payload"].get("envelope").is_some()
                    || event["payload"]["operations"]
                        .as_array()
                        .is_some_and(|ops| ops.iter().any(|op| op.get("envelope").is_some()))
            })
            .count()
    };
    // The edit, the rejection, and the note — the last naming it twice over.
    assert_eq!(carrying(&named), 3, "{named:?}");
    let with = readings(&world, run);

    // llmlint: ignore-block[tests_mirror_real_usage] the run as a build before the field
    // would have left it: no verb rewrites a record, and taking the field out of the store is
    // the only way to read one run both ways through the compiled binary.
    let journal = world.run_file(run, "events.jsonl");
    let unnamed: String = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).expect("a journal record");
            if let Some(payload) = record["payload"].as_object_mut() {
                payload.remove("envelope");
                if let Some(operations) =
                    payload.get_mut("operations").and_then(Value::as_array_mut)
                {
                    for operation in operations {
                        if let Some(operation) = operation.as_object_mut() {
                            operation.remove("envelope");
                        }
                    }
                }
            }
            format!("{record}\n")
        })
        .collect();
    std::fs::write(&journal, unnamed).expect("the journal is rewritten");
    // The checkpoint names offsets into the bytes the rewrite moved, which no run an
    // earlier build wrote carries: it goes with them, as the derived state it is.
    std::fs::remove_file(world.run_file(run, "checkpoint.json")).expect("the checkpoint goes");
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert_eq!(carrying(&world.journal(run)), 0);
    assert_eq!(readings(&world, run), with);
    assert_eq!(unanswered_line(&world, run), None);
}

/// **A record this build cannot read.** A `driver-exited` a newer build wrote,
/// with a settlement word this one does not know, is still a driver that exited
/// at that time: `status` says so and says the rest could not be read, rather
/// than guessing a settlement or dropping the line. A sibling's envelope of the
/// same spelling is not read as one at all.
#[test]
fn status_says_a_driver_exit_it_cannot_read_could_not_be_read() {
    let world = hooked_world("exit-unreadable");
    let run = "newer";
    start_attached(&world, run, vec![agent("build", &[])])
        .exited(0)
        .out_has("\"settlement\":\"complete\"");
    // At the instant this build's own record was written, from a stream that sorts
    // after it, so it is the last one in the store's merge order.
    let ours = the_exit(&world, run);
    let at = ours["ts"].as_str().expect("a time").to_string();
    // A sibling's envelope spelled the same way is not this run's driver: the kind
    // is this library's only when this library produced it.
    append_to_journal(
        &world,
        run,
        &json!({"v": 1, "ts": at, "stream": "~a-sibling", "seq": 999,
                "source": "agentgraph", "kind": "driver-exited",
                "labels": {"run_id": run},
                "payload": {"settlement": "a-sibling-word"},
                "artifacts": []}),
    );
    world
        .run(&["status", run])
        .exited(0)
        .out_has("settled complete")
        .out_lacks("a-sibling-word");

    append_to_journal(
        &world,
        run,
        &json!({"v": 2, "ts": at, "stream": "~newer-build", "seq": 0,
                "source": "pipeline", "kind": "driver-exited",
                "labels": {"run_id": run},
                "payload": {"pid": 1, "settlement": "handed-elsewhere", "reason": null,
                            "last_answered_command": null},
                "artifacts": []}),
    );

    world
        .run(&["status", run])
        .exited(0)
        .out_has(&format!(
            "({at}): its driver-exited record could not be read"
        ))
        .out_lacks("handed-elsewhere");
}

/// One edit a planner sends a run whose driver has converged, and what a retried node is.
#[cfg(unix)]
enum LiveEdit {
    /// A `retry` of the failed node.
    Retry,
    /// An `add` committed with a `retry`, as one envelope.
    AddWithRetry,
    /// A `retry` of the node a first `retry` replaced, once that one failed too.
    RetryOfARetry,
}

/// A command node running `script`.
#[cfg(unix)]
fn command_node(id: &str, script: &std::path::Path) -> Value {
    json!({"id": id, "kind": "command", "command": [script.display().to_string()], "deps": []})
}

/// The `stream` the record of `kind` for `node` was journalled on: which driver wrote it.
#[cfg(unix)]
fn stream_of(world: &World, run: &str, kind: &str, node: &str) -> Option<String> {
    world
        .events_of(run, kind)
        .iter()
        .find(|event| event["labels"]["node"] == node)
        .and_then(|event| event["stream"].as_str().map(str::to_owned))
}

/// Land `edit` on a run whose detached driver has converged with its one node failed — held at
/// the failpoint between its last pass and its let-go, which is where the planning run's three
/// edits landed — and see the node it readied dispatched by that same driver.
#[cfg(unix)]
fn a_live_edit_is_driven_by_the_driver_it_reached(name: &str, edit: &LiveEdit) {
    let world = World::new(name);
    let passes = world.root.join("passes");
    let flaky = crate::harness::posix_script(
        &world.root,
        "flaky.sh",
        &format!("test -f {}", crate::harness::shell_path(&passes)),
    );
    let fine = crate::harness::posix_script(&world.root, "fine.sh", "exit 0");
    let project = world.plan(name, &plan_of(name, vec![command_node("a", &flaky)]));
    // llmlint: ignore-block[tests_mirror_real_usage] an ordering failpoint holds the real
    // driver between its converged pass and its let-go, which no user-facing input can place;
    // the launch, the replies and every reading of the run are the real CLI's own.
    let gate = crate::harness::Rendezvous::failpoint();
    let mut start = world.cmd(&["start", &project, "--detach"]);
    start.env("ONEPIPELINE_TEST_CONVERGED_GATE", gate.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.run_on(start, "start --detach").exited(0);
    let run = name;
    let reply = |commands: Value| {
        // Queued: the held driver is still driving the run, so it is the one to apply it.
        world
            .run_with_stdin(
                &["reply", run],
                &json!({"version": 2, "commands": commands}).to_string(),
            )
            .exited(0)
            .out_has("\"state\":\"queued\"");
    };

    let held = gate.arrived();
    let driver = stream_of(&world, run, "node-settled", "a").expect("a settled");
    let readied = match edit {
        LiveEdit::Retry => {
            reply(json!([{"op": "retry", "id": "a", "node": command_node("a-r2", &flaky)}]));
            std::fs::write(&passes, "").expect("the retry is made to pass");
            held.release();
            vec!["a-r2"]
        }
        LiveEdit::AddWithRetry => {
            reply(json!([
                {"op": "add", "node": command_node("b", &fine)},
                {"op": "retry", "id": "a", "node": command_node("a-r2", &flaky)},
            ]));
            std::fs::write(&passes, "").expect("the retry is made to pass");
            held.release();
            vec!["b", "a-r2"]
        }
        LiveEdit::RetryOfARetry => {
            reply(json!([{"op": "retry", "id": "a", "node": command_node("a-r2", &flaky)}]));
            held.release();
            // The first retry fails as its node did, and the same driver converges again.
            let again = gate.arrived();
            reply(json!([{"op": "retry", "id": "a-r2", "node": command_node("a-r3", &flaky)}]));
            std::fs::write(&passes, "").expect("the second retry is made to pass");
            again.release();
            vec!["a-r2", "a-r3"]
        }
    };
    gate.release_the_rest();

    world.until("the run's driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    let exits = world.events_of(run, "driver-exited");
    assert_eq!(
        exits.len(),
        1,
        "one driver drove the run to its end: {exits:?}"
    );
    assert_eq!(
        exits[0]["payload"]["settlement"], "complete",
        "the driver let go of a run its edit had readied: {exits:?}"
    );
    assert!(
        world.events_of(run, "driver-adopted").is_empty(),
        "the run needed an adoption to dispatch what an edit readied"
    );
    for node in readied {
        assert_eq!(
            // A command node's dispatch is its command starting.
            stream_of(&world, run, "command-started", node).as_deref(),
            Some(driver.as_str()),
            "'{node}' was not dispatched by the driver the edit reached"
        );
        assert_eq!(
            world
                .events_of(run, "node-settled")
                .iter()
                .filter(|event| event["labels"]["node"] == node)
                .map(|event| event["payload"]["status"].clone())
                .collect::<Vec<_>>(),
            [
                if node == "a-r2" && matches!(edit, LiveEdit::RetryOfARetry) {
                    json!("failed")
                } else {
                    json!("done")
                }
            ],
            "'{node}' settled other than the edit's own run of it"
        );
    }
}

// The planning run's three exits, each reproduced on a running driver: a driver that applies
// an edit after it has converged goes back to driving rather than letting go `unattended`.
#[cfg(unix)]
#[test]
fn a_live_retry_of_a_failed_node_is_dispatched_by_the_running_driver() {
    a_live_edit_is_driven_by_the_driver_it_reached("live-retry", &LiveEdit::Retry);
}

#[cfg(unix)]
#[test]
fn a_live_add_with_a_retry_is_dispatched_by_the_running_driver() {
    a_live_edit_is_driven_by_the_driver_it_reached("live-add-retry", &LiveEdit::AddWithRetry);
}

#[cfg(unix)]
#[test]
fn a_live_retry_of_a_retried_node_is_dispatched_by_the_running_driver() {
    a_live_edit_is_driven_by_the_driver_it_reached("live-retry-again", &LiveEdit::RetryOfARetry);
}

/// `watch RUN --until settled`, bounded, and the condition and status it returned on.
#[cfg(unix)]
fn watched_until_settled(world: &World, run: &str) -> (String, i32) {
    let watched = world.run(&["watch", run, "--until", "settled", "--timeout", "120"]);
    let last: Value = serde_json::from_str(
        watched
            .stdout
            .lines()
            .last()
            .unwrap_or_else(|| panic!("the watch wrote nothing:\n{}", watched.stderr)),
    )
    .expect("the watch's last line is its return record");
    (
        last["condition"].as_str().unwrap_or_default().to_owned(),
        watched.code,
    )
}

/// A run launched attached that returns `awaiting-planner` keeps moving once its decision is
/// made — a blocking question answered over its channel, a human action attested — from
/// another process, with nobody adopting it, and so does a detached one, whose driver waits on
/// the decision; an adoption after the decision is refused as the run being driven.
/// `watch --until settled` armed after the answer returns the run's ending, as it does at once
/// when armed after the run has already ended.
#[cfg(unix)]
#[test]
fn an_attached_run_paused_on_a_decision_continues_once_it_is_made() {
    let world = World::new("decision-continues");
    let answered = world.root.join("answered");
    // A node that raises a blocking question on its run's channel and fails until it is
    // answered: nothing else can move, so the run waits on the planner.
    let asks = crate::harness::posix_script(
        &world.root,
        "asks.sh",
        &format!(
            "test -f {answered} && exit 0\n\
             printf '%s' '{{\"version\": 2, \"commands\": [{{\"op\": \"finding\", \"blocking\": \
             true, \"id\": \"ask\", \"message\": \"Which schema does the export use?\"}}]}}' \
             | {binary} reply \"$ONEPIPELINE_RUN_ID\" >/dev/null\nexit 1",
            answered = crate::harness::shell_path(&answered),
            binary = crate::harness::shell_path(&crate::harness::binary()),
        ),
    );
    let fine = crate::harness::posix_script(&world.root, "fine.sh", "exit 0");
    let after = |deps: &[&str]| {
        let mut node = command_node("after", &fine);
        node["deps"] = json!(deps);
        node
    };

    let question = "question";
    let path = world.plan(
        question,
        &plan_of(question, vec![command_node("ask", &asks), after(&["ask"])]),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");
    let human_run = "approval";
    let path = world.plan(
        human_run,
        &plan_of(human_run, vec![human("approve", &[]), after(&["approve"])]),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");

    // The decisions, each from a process of its own and neither an adoption.
    std::fs::write(&answered, "").expect("the question is answered");
    world
        .run_with_stdin(
            &["reply", question],
            &json!({"version": 2, "commands": [
                {"op": "retry", "id": "ask", "node": command_node("ask-r2", &asks)}
            ]})
            .to_string(),
        )
        .exited(0);
    world.run(&["attest", human_run, "approve"]).exited(0);

    for run in [question, human_run] {
        // Armed after the answer, the watch waits for the run's ending.
        assert_eq!(
            watched_until_settled(&world, run),
            ("settled".to_owned(), 0),
            "{run} did not settle once its decision was made"
        );
        // The graph reads complete a moment before its driver records how it let go.
        assert_eq!(world.until_continued(run), "complete", "{run}");
        assert!(
            world
                .events_of(run, "command-started")
                .iter()
                .any(|event| event["labels"]["node"] == "after"),
            "{run}'s remaining node was never dispatched"
        );
        let exits: Vec<Value> = world
            .events_of(run, "driver-exited")
            .iter()
            .map(|exited| exited["payload"]["settlement"].clone())
            .collect();
        assert_eq!(
            exits,
            [json!("awaiting-planner"), json!("complete")],
            "{run}"
        );
        // One adoption — the paused launch's hand-off — and no `adopt` anybody ran.
        assert_eq!(world.events_of(run, "driver-adopted").len(), 1, "{run}");
        // Armed after the run has ended, the watch returns that ending at once.
        let began = Instant::now();
        assert_eq!(
            watched_until_settled(&world, run),
            ("settled".to_owned(), 0),
            "{run}"
        );
        assert!(began.elapsed() < Duration::from_secs(60), "{run}");
    }

    // A detached launch's driver waits on its decision too: the run reads `PAUSED` with that
    // driver live, and the attestation alone continues it. While the continued run is still
    // working, an adoption is refused as the run being driven.
    let detached = "detached-approval";
    let held = world.rendezvous("held");
    let path = world.plan(
        detached,
        &plan_of(
            detached,
            vec![human("approve", &[]), agent("held", &["approve"])],
        ),
    );
    world.start_paused(&[path.as_str()]);
    assert!(
        world.events_of(detached, "driver-exited").is_empty(),
        "the detached driver let go of its run on the decision"
    );
    world.run(&["attest", detached, "approve"]).exited(0);
    let working = held.arrived();
    world
        .run(&["adopt", detached])
        .exited(2)
        .err_has("still being driven");
    drop(working);
    world.unscript("held.rendezvous");
    assert_eq!(
        watched_until_settled(&world, detached),
        ("settled".to_owned(), 0)
    );
    assert!(world.events_of(detached, "driver-adopted").is_empty());

    // A run that ended without completing answers the same watch at once with that ending:
    // one whose node failed, which its driver let go of with nothing it could move.
    let failed = "failed-detached";
    let broken = crate::harness::posix_script(&world.root, "broken.sh", "exit 1");
    let path = world.plan(
        failed,
        &plan_of(failed, vec![command_node("broken", &broken)]),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the failed run's driver to let go", |world| {
        !world.events_of(failed, "driver-exited").is_empty()
    });
    let began = Instant::now();
    assert_eq!(
        watched_until_settled(&world, failed),
        ("nothing-driving".to_owned(), 3)
    );
    assert!(began.elapsed() < Duration::from_secs(60));
}

/// A human action readied by a node that settles without a dispatch — an `expects_no_diff`
/// one — on the pass a decision continued the run is raised as a decision of its own, which the
/// driver waits on and an attestation answers, so the run completes with nobody adopting it.
/// The pass that settled that node used to read the graph as over and close out before any
/// pass recorded the human action, leaving the waiting driver on a decision nobody had raised,
/// which `attest` refused as no waiting human action.
#[cfg(unix)]
#[test]
fn a_human_action_readied_after_a_decision_is_raised_and_its_attestation_continues_the_run() {
    let world = World::new("decision-readies-human");
    let run = "second-approval";
    let note = json!({
        "id": "note",
        "expects_no_diff": true,
        "task": "## What\nChange nothing.\n\n## Acceptance criteria\n- Nothing changed.",
        "deps": ["approve"],
    });
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![human("approve", &[]), note, human("release", &["note"])],
        ),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");
    world.run(&["attest", run, "approve"]).exited(0);
    world.until(
        "the readied human action to be raised as a decision",
        |world| {
            world
                .events_of(run, "decision-pending")
                .iter()
                .any(|event| event["payload"]["reference"] == "release")
                && world.attestable(run)
        },
    );
    world.run(&["attest", run, "release"]).exited(0);
    assert_eq!(
        watched_until_settled(&world, run),
        ("settled".to_owned(), 0)
    );
    assert_eq!(world.until_continued(run), "complete");
    // One adoption — the paused launch's hand-off — and no `adopt` anybody ran.
    assert_eq!(world.events_of(run, "driver-adopted").len(), 1);
}

/// Two `kind: human` nodes in sequence: attesting the first readies the second, which the
/// driver waiting on the run records and raises as a decision of its own — attestable with
/// nobody adopting the run — and attesting it settles the run. The attestation is an edit, so
/// the pass after it records the second action; a human action readied *inside* a pass, by a
/// node that settles without a dispatch, is the close-out case
/// `a_human_action_readied_after_a_decision_is_raised_and_its_attestation_continues_the_run`
/// holds.
#[cfg(unix)]
#[test]
fn attesting_one_human_action_readies_the_next_for_attestation_with_no_adoption() {
    let world = World::new("sequential-human");
    let run = "two-approvals";
    let path = world.plan(
        run,
        &plan_of(run, vec![human("first", &[]), human("second", &["first"])]),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");
    world.run(&["attest", run, "first"]).exited(0);
    world.until(
        "the second human action to be raised as a decision `attest` takes",
        |world| {
            world
                .events_of(run, "decision-pending")
                .iter()
                .any(|event| event["payload"]["reference"] == "second")
                && world.attestable(run)
        },
    );
    world.run(&["attest", run, "second"]).exited(0);
    assert_eq!(
        watched_until_settled(&world, run),
        ("settled".to_owned(), 0)
    );
    assert_eq!(world.until_continued(run), "complete");
    // One adoption — the paused launch's hand-off — and no `adopt` anybody ran.
    assert_eq!(world.events_of(run, "driver-adopted").len(), 1);
}

/// A decision that lands after a waiting driver's last read of its queue found nothing, and
/// before that driver begins to wait, still continues the run: the wait is measured from the
/// channel as it stood before that read, not from a look taken after the decision arrived.
#[cfg(unix)]
#[test]
fn a_decision_landing_as_its_driver_begins_to_wait_still_continues_the_run() {
    let world =
        World::new("decision-before-wait").with_env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "2");
    let run = "late-approval";
    let fine = crate::harness::posix_script(&world.root, "fine.sh", "exit 0");
    let mut after = command_node("after", &fine);
    after["deps"] = json!(["approve"]);
    let path = world.plan(run, &plan_of(run, vec![human("approve", &[]), after]));
    // llmlint: ignore-block[tests_mirror_real_usage] an ordering failpoint holds the real
    // driver between its empty read of the queue and its wait, which no user-facing input can
    // place; the launch, the attestation and every reading of the run are the real CLI's own.
    let gate = crate::harness::Rendezvous::failpoint();
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_TEST_AWAIT_GATE", gate.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.run_on(start, "start --detach").exited(0);
    let held = gate.arrived();
    // The held driver applies nothing, so the attestation is queued for it.
    world
        .run(&["attest", run, "approve"])
        .exited(0)
        .out_has("\"state\":\"queued\"");
    held.release();
    gate.release_the_rest();
    assert_eq!(
        watched_until_settled(&world, run),
        ("settled".to_owned(), 0),
        "the attestation queued before its driver began to wait never continued the run"
    );
    assert_eq!(world.until_continued(run), "complete");
}

/// An attestation that ends the run, applied by the driver waiting on it after that driver's
/// drive has returned, closes the run out as a drive does: the decision it answered is reported
/// cleared, and the run's home is marked `done` with its one `home-status` record — not merely
/// the outcome recorded and the run let go of.
#[cfg(unix)]
#[test]
fn an_attestation_that_ends_the_run_is_closed_out_by_the_driver_waiting_on_it() {
    let world = World::new("attested-close-out");
    let run = "last-approval";
    let fine = crate::harness::posix_script(&world.root, "fine.sh", "exit 0");
    let mut approve = human("approve", &[]);
    approve["deps"] = json!(["before"]);
    let path = world.plan(
        run,
        &plan_of(run, vec![command_node("before", &fine), approve]),
    );
    // llmlint: ignore-block[tests_mirror_real_usage] an ordering failpoint holds the real
    // driver once its drive has returned and before it waits, so the attestation is applied by
    // that waiting loop and not inside a drive; the launch, the attestation and every reading of
    // the run are the real CLI's own.
    let gate = crate::harness::Rendezvous::failpoint();
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_TEST_AWAIT_GATE", gate.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.run_on(start, "start --detach").exited(0);
    let held = gate.arrived();
    world
        .run(&["attest", run, "approve"])
        .exited(0)
        .out_has("\"state\":\"queued\"");
    held.release();
    gate.release_the_rest();
    assert_eq!(
        watched_until_settled(&world, run),
        ("settled".to_owned(), 0)
    );
    assert_eq!(world.until_continued(run), "complete");
    world.until("the driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_eq!(
        world.events_of(run, "decision-cleared").len(),
        1,
        "the attested decision was never reported cleared: {:#?}",
        world.events_of(run, "decision-pending")
    );
    assert_eq!(
        world.events_of(run, "home-status").len(),
        1,
        "the run settled without marking its home done"
    );
}

/// A driver waiting on a decision never outlives its run. `stop` on a run paused on its decision
/// ends the driver waiting on it; and a run that reaches an ending from its decision — completed
/// by an attestation, or ended by a `drop` of the step it waited on — leaves no driver waiting.
#[cfg(unix)]
#[test]
fn a_driver_waiting_on_a_decision_never_outlives_its_run() {
    let world = World::new("waiting-driver-ends");
    let fine = crate::harness::posix_script(&world.root, "fine.sh", "exit 0");
    let paused = |run: &str| {
        let mut after = command_node("after", &fine);
        after["deps"] = json!(["approve"]);
        let path = world.plan(run, &plan_of(run, vec![human("approve", &[]), after]));
        world
            .run(&["start", &path, "--attach"])
            .exited(0)
            .out_has("\"settlement\":\"awaiting-planner\"");
        let driver = world.waiting_driver(run);
        assert!(
            !crate::harness::process_ended(driver),
            "{run}: no driver waits on the decision, so this proves nothing"
        );
        driver
    };
    let gone = |run: &str, driver: u32| {
        world.until("the driver waiting on the decision to be gone", |_| {
            crate::harness::process_ended(driver)
        });
        assert!(
            world.events_of(run, "driver-adopted").len() == 1,
            "{run}: something adopted the run besides the paused launch's hand-off"
        );
    };

    // Stopped: the stop reaches the driver waiting on the decision and ends it.
    let stopped = "stopped";
    let driver = paused(stopped);
    world
        .run(&["stop", stopped])
        .exited(0)
        .out_has("\"stopped\":true");
    gone(stopped, driver);
    assert!(world.events_of(stopped, "command-started").is_empty());

    // Completed by its decision: the driver drives the rest and exits with the run.
    let attested = "attested";
    let driver = paused(attested);
    world.run(&["attest", attested, "approve"]).exited(0);
    gone(attested, driver);
    assert_eq!(world.until_continued(attested), "complete");

    // Ended by an edit to the step it waited on: dropped with its dependent, nothing is left
    // to wait for and the driver goes.
    let dropped = "dropped";
    let driver = paused(dropped);
    world
        .run_with_stdin(
            &["reply", dropped],
            &json!({"version": 2, "commands": [
                {"op": "drop", "id": "approve", "dependents": "drop"}
            ]})
            .to_string(),
        )
        .exited(0);
    gone(dropped, driver);
    assert!(world.events_of(dropped, "command-started").is_empty());
}

/// `watch --until settled` armed on a run that ended on its decision — let go of there by a
/// driver of an earlier build, which let go on a decision rather than waiting on it — answers
/// `surface-waiting` at once, and one whose driver ended on an error of its own answers
/// `nothing-driving` at once.
#[cfg(unix)]
#[test]
fn watch_until_settled_answers_a_run_ended_on_a_decision_or_an_error_at_once() {
    let world = World::new("watch-ended-endings");
    let run = "decided";
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![human("approve", &[]), agent("after", &["approve"])],
        ),
    );
    world.run(&["start", &path, "--attach"]).exited(0);
    // The driver the paused launch handed its run to is ended, and an earlier build's driver's
    // record of letting go on the decision is the run's last word: this build's own drivers
    // wait on a decision, so no verb of it ends a run there.
    world.paused_and_ended(run);
    // llmlint: ignore-block[tests_mirror_real_usage] the record an earlier build's driver left on
    // letting go at a decision, which no verb of this build writes — its drivers wait there — and
    // the journal is the one place such a record reaches a reader; the watch is the CLI's own.
    let mut exited = world.events_of(run, "driver-exited")[0].clone();
    exited["ts"] = json!("2999-01-01T00:00:00.000Z");
    exited["stream"] = json!("~an-earlier-driver");
    append_to_journal(&world, run, &exited);
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert_eq!(exited["payload"]["settlement"], "awaiting-planner");
    let began = Instant::now();
    assert_eq!(
        watched_until_settled(&world, run),
        ("surface-waiting".to_owned(), 4)
    );
    assert!(began.elapsed() < Duration::from_secs(60));

    // A driver that ended on an error of its own: an adoption over a record naming no node
    // graph, as a record from before that field was resolved at the launch does.
    // llmlint: ignore-block[tests_mirror_real_usage] no verb of this build writes a launch
    // record without its resolved node graph; an older producer's record is the fault arranged,
    // and the adoption, its ending and the watch are the compiled CLI's own.
    let record = world.run_file(run, "launch.json");
    let mut launch: Value =
        serde_json::from_str(&std::fs::read_to_string(&record).expect("the record reads"))
            .expect("the record parses");
    launch["node_graph"] = json!("");
    std::fs::write(&record, launch.to_string()).expect("the record is rewritten");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world
        .run(&["adopt", run])
        .exited(crate::harness::REFUSED)
        .err_has("has no resolved node graph");
    let exits = world.events_of(run, "driver-exited");
    assert_eq!(
        exits[exits.len() - 1]["payload"]["settlement"],
        "error",
        "{exits:?}"
    );
    let began = Instant::now();
    assert_eq!(
        watched_until_settled(&world, run),
        ("nothing-driving".to_owned(), 3)
    );
    assert!(began.elapsed() < Duration::from_secs(60));
}
