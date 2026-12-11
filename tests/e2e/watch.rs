//! `onepipeline watch` — the bounded, resumable wait a supervisor writes their
//! wake loop around.
//!
//! Each journey below drives the compiled binary and asserts on its exit status,
//! on the lines it wrote to standard error, and on the NDJSON it wrote to
//! standard output beside them. The two forms are checked **against each other**
//! rather than one at a time: the failure this verb replaces is a watcher that
//! matched prose, and a machine-readable form that quietly said something else
//! would leave that failure exactly where it was.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes one *sibling* —
// `oneagentgraph` — at its subprocess boundary, and nothing inside the crate under test,
// which is driven here as a real compiled binary against a real run store. What the
// double buys is a dispatch this journey can hold open or fail on demand, which a real
// agent would need paid model turns to produce. `harness.rs` carries the same suppression
// and the full rationale.

use std::io::Write;

use serde_json::{json, Value};

use crate::harness::{
    agent, ended, epoch_seconds, human, plan_of, Run, World, NODE_SETTLED, NOTHING_DRIVING,
    REFUSED, RENDER_COST_ENV, RUN_CHANGED, SURFACE_WAITING, USAGE_ERROR, WATCH_ELAPSED,
};

/// A window long enough that the tree before `watch` waited on the bus — which
/// read the run once a second whatever it did — would have read it again inside.
const QUIET: std::time::Duration = std::time::Duration::from_millis(2_500);

/// How soon a watch reports what moved: the local transport looks for a change
/// every 20ms, and what a watch adds is one read of the run and the lines it
/// writes. Stated with room for a loaded host, and still under the second the
/// tree before this change slept between reads.
const REPORTED_WITHIN: std::time::Duration = std::time::Duration::from_millis(750);

/// A watch reads the run again only when something it decides from moved, and a
/// blocking surface raised while it waits is reported within the local
/// transport's change latency.
///
/// The reads are counted as work rather than inferred from time: a watch records
/// each read of the run where `ONEPIPELINE_RENDER_COST` names a file, so a window
/// in which none of the run's own files moved is a window in which that count may
/// not move either, and nothing may be written to either stream.
#[test]
fn a_watch_reads_the_run_only_when_it_moves_and_reports_a_raised_surface_at_once() {
    use std::io::{BufRead, BufReader, Read};
    use std::time::Instant;

    let world = World::new("watch-changes");
    world.script("build.wait", "hold");
    let run = running(&world, "watchchanges", vec![agent("build", &[])]);
    let renders = world.root.join("watch.renders");
    let reads = || {
        std::fs::read_to_string(&renders)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|act| act["view"] == json!("watch") && act["act"] == json!("render"))
            .count()
    };
    let surfaces = world.run_file(&run, "channel/surfaces.jsonl");
    let marks = || -> Vec<Option<(u64, std::time::SystemTime)>> {
        [
            world.run_file(&run, "events.jsonl"),
            world.run_file(&run, "launch.json"),
            surfaces.clone(),
            world.run_file(&run, "channel/replies.jsonl"),
            world.run_file(&run, "channel/commands.jsonl"),
        ]
        .iter()
        .map(|file| {
            std::fs::metadata(file)
                .ok()
                .map(|meta| (meta.len(), meta.modified().expect("a modification time")))
        })
        .collect()
    };

    let mut watching = world
        .cmd(&[
            "watch",
            &run,
            "--until",
            "surface",
            "--timeout",
            "600",
            "--tick-interval",
            "0",
        ])
        // llmlint: ignore[tests_mirror_real_usage] what this journey proves is that a watch reads the run again only when it moved, and a read that prints nothing is invisible on the CLI's streams — so it is counted by the render record the binary itself writes, which `tests/e2e/loopcost.rs` counts a driver's work by for the same reason. Everything else here is the real `watch` over a real run root.
        .env(RENDER_COST_ENV, &renders)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the watch starts");
    let (printed, lines) = std::sync::mpsc::channel::<(Instant, String)>();
    let stdout = watching.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let _ = printed.send((Instant::now(), line.expect("the watch's output reads")));
        }
    });
    world.until("the watch to read the run", |_| reads() >= 1);

    // A window the run did not move across. The held dispatch writes nothing, but
    // a driver settling in may still record something, so a window in which a
    // file moved is taken again rather than counted. The count is read after a
    // settle, so a change the watch was already reading when the window opened is
    // not counted against it.
    let mut held_still = false;
    for _ in 0..10 {
        let before = marks();
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(500));
        let read_before = reads();
        onepipeline_testfakes::profile::thread::sleep(QUIET);
        if marks() == before {
            assert_eq!(
                reads(),
                read_before,
                "the watch read the run again across {QUIET:?} in which nothing it reads moved"
            );
            held_still = true;
            break;
        }
    }
    assert!(
        held_still,
        "the run never held still for {QUIET:?}:\n{}",
        world.dump()
    );
    let quiet_until = Instant::now();

    let mut serving = world
        .host_channel(&run)
        // Nobody answers this one, and the server's own wait is not under test —
        // only long enough that the question is still open when the watch reads it.
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "5")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    let length = || std::fs::metadata(&surfaces).map_or(0, |meta| meta.len());
    let unraised = length();
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"raised while the watch waits","blocking":true,"node":"build"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");

    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    let mut raised_at = None;
    let exited = loop {
        if raised_at.is_none() && length() > unraised {
            raised_at = Some(Instant::now());
        }
        if let Some(status) = watching.try_wait().expect("the watch is waited on") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the watch never returned:\n{}",
            world.dump()
        );
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(2));
    };
    let exited_at = Instant::now();
    reader.join().expect("the reader finishes");
    let mut said = String::new();
    watching
        .stderr
        .take()
        .expect("stderr is piped")
        .read_to_string(&mut said)
        .expect("the human form reads");
    let raised_at = raised_at.expect("the surface reached the channel before the watch returned");

    assert_eq!(exited.code(), Some(SURFACE_WAITING), "{said}");
    let latency = exited_at.saturating_duration_since(raised_at);
    assert!(
        latency < REPORTED_WITHIN,
        "a surface raised while the watch waited was reported {latency:?} after it was \
         queued, past {REPORTED_WITHIN:?}"
    );
    let records: Vec<(Instant, Value)> = lines
        .try_iter()
        .map(|(at, line)| {
            let record = serde_json::from_str(&line).unwrap_or_else(|e| {
                panic!("the watch wrote a line that is not JSON ({e}): {line}")
            });
            (at, record)
        })
        .collect();
    assert!(
        records.iter().all(|(at, _)| *at > quiet_until),
        "the watch wrote while the run was not moving: {records:?}"
    );
    let last = &records.last().expect("the watch says why it returned").1;
    assert_eq!(last["condition"], json!("surface-waiting"), "{last}");
    // What reached it is the surface as the channel carries it: the engine
    // journals nothing for a surface a host's server raised, so the return line
    // is where the watch says what is waiting and of which kind.
    assert_eq!(
        last["unread"]["kinds"],
        json!([{"kind": "blocker", "count": 1}]),
        "the surface raised while the watch waited never reached it: {records:?}"
    );

    drop(stdin);
    ended(serving);
    world.release("build.go");
}

/// How many watches have armed on `run`: the records a watch writes under the
/// run's root once every refusal it could make has been made, which is the
/// moment it starts waiting.
fn armed(world: &World, run: &str) -> usize {
    std::fs::read_dir(world.run_file(run, "watchers")).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .count()
    })
}

fn running(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let path = world.plan(name, &plan_of(name, nodes));
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the run to dispatch something", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    name.to_string()
}

/// Every NDJSON record the watch wrote to standard output, in order.
///
/// Parsed strictly: a line that is not JSON is the machine-readable form failing
/// at the one thing it promises, so it fails the journey rather than being
/// skipped into an assertion that then passes over what is left.
fn machine(watched: &Run) -> Vec<Value> {
    watched
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|e| {
                panic!(
                    "`onepipeline {}` wrote a line to stdout that is not JSON ({e}): {line}",
                    watched.args
                )
            })
        })
        .collect()
}

fn returned(watched: &Run) -> Value {
    let records = machine(watched);
    let last = records
        .last()
        .unwrap_or_else(|| panic!("`onepipeline {}` wrote nothing at all", watched.args))
        .clone();
    assert_eq!(
        last["watch"],
        json!("return"),
        "the last record a watch wrote is not the one saying why it returned: {last}"
    );
    last
}

fn emitted(watched: &Run) -> Vec<String> {
    machine(watched)
        .into_iter()
        .filter(|record| record["watch"] == json!("event"))
        .map(|record| {
            record["event"]["kind"]
                .as_str()
                .unwrap_or_else(|| panic!("an emitted event carries no kind: {record}"))
                .to_string()
        })
        .collect()
}

/// Assert the exit status the binary returned is the one its own machine form
/// declared.
///
/// The whole promise of the verb is that a caller branches on the status without
/// reading anything, so a status that disagreed with the record beside it would
/// be two answers to one question.
fn agreed(watched: &Run, condition: &str, code: i32) {
    watched.exited(code);
    let last = returned(watched);
    assert_eq!(last["condition"], json!(condition), "{last}");
    assert_eq!(last["exit"], json!(code), "{last}");
    assert!(
        watched.stderr.contains(condition),
        "the human form beside the machine one does not say `{condition}`:\n{}",
        watched.stderr
    );
}

/// The three classes this verb exists for — a graph edit, a surface being raised
/// and a node settling — each reach the watch as a line of its own, and the
/// machine-readable form carries the same three. The other five meaningful kinds
/// are driven by the journey below this one.
///
#[test]
fn an_edit_a_surface_and_a_settlement_each_reach_the_watch_as_a_line() {
    let world = World::new("watch-classes");
    world.script("build.wait", "hold");
    let run = running(&world, "watchclasses", vec![agent("build", &[])]);

    // A graph edit issued through the public reply boundary.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                       "task": "## What\nsweep\n\n## Acceptance criteria\n- It is done."}}
            ]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    // And an accepted command that changes no graph, which is journalled under
    // its own kind and is as much a thing to act on as one that moved the graph.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "finding", "id": "build", "message": "the branch has no commits yet"}
            ]})
            .to_string(),
        )
        .exited(0);
    // A surface raised, before anybody has read it.
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the base moved under us",
        ])
        .exited(0);
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // From the run's first byte: a watch given no cursor starts where the run's
    // checkpoint stops, and what this holds is how each record of the run is shown.
    let from_the_start = format!("1:{run}:0");
    let watched = world.run(&[
        "watch",
        &run,
        "--cursor",
        &from_the_start,
        "--timeout",
        "60",
        "--tick-interval",
        "0",
    ]);
    agreed(&watched, "settled", 0);

    for line in [
        "edit-committed",
        "command-accepted",
        "planner-surface-queued",
        "node-settled",
        "the base moved under us",
    ] {
        assert!(
            watched.stderr.contains(line),
            "the watch emitted no line carrying {line:?}:\n{}",
            watched.stderr
        );
    }

    let kinds = emitted(&watched);
    for kind in [
        "edit-committed",
        "command-accepted",
        "planner-surface-queued",
        "node-settled",
    ] {
        assert!(
            kinds.iter().any(|emitted| emitted == kind),
            "the machine form carries no `{kind}`, only {kinds:?}"
        );
    }
    // The edit reaches the caller with its author, which is the whole point of
    // emitting it: the author is on the record the watch handed over, so a
    // supervisor never has to go back to the store to find out whose it was.
    let edit = machine(&watched)
        .into_iter()
        .find(|record| record["event"]["kind"] == json!("edit-committed"))
        .expect("the edit was emitted");
    assert_eq!(
        edit["event"]["payload"]["author"],
        json!("planner"),
        "{edit}"
    );

    // The profile selection is `monitor`'s and shapes the event view exactly as
    // it does there: the shipped `planner` profile a watch reads through when it
    // is given neither is every pipeline-level event, so the same three survive
    // `--all` and the shipped `monitor` profile too. Given neither — and given no
    // bound either — the defaults carry a watch over a run that has finished.
    for selection in [
        vec!["watch", &run, "--cursor", &from_the_start],
        vec!["watch", &run, "--cursor", &from_the_start, "--all"],
        vec![
            "watch",
            &run,
            "--cursor",
            &from_the_start,
            "--filter",
            "detailed",
        ],
    ] {
        let again = world.run(&selection);
        agreed(&again, "settled", 0);
        let kinds = emitted(&again);
        for kind in [
            "edit-committed",
            "command-accepted",
            "planner-surface-queued",
            "node-settled",
        ] {
            assert!(
                kinds.iter().any(|emitted| emitted == kind),
                "{selection:?} lost `{kind}`, leaving {kinds:?}"
            );
        }
    }
}

/// The decision, completion and stop records a supervisor acts on reach the
/// watch as lines too — including the edit the reconciler refused, which is as
/// much a thing to act on as one that landed.
#[test]
fn the_decision_completion_and_stop_records_reach_the_watch_as_lines_too() {
    let world = World::new("watch-decisions");
    world.script("build.wait", "hold");
    let run = running(&world, "watchdecisions", vec![agent("build", &[])]);

    // llmlint: ignore-block[tests_mirror_real_usage] the durable queue is written
    // directly for the one reason `live_edit.rs` writes it directly: an edit the
    // *reconciler* refuses is the case a user cannot type, because the submission check
    // would reject this one first and `edit-rejected` — the record this journey is here
    // to see emitted — would never be written. Everything else below goes through the
    // binary's own verbs.
    std::fs::write(
        world.run_file(&run, "channel/commands.jsonl"),
        format!(
            "{}\n",
            json!({"id": 0, "commands": [{"op": "cancel", "id": "nowhere"}]})
        ),
    )
    .expect("the command is queued");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.until("the reconciler to refuse the edit", |world| {
        !world.events_of(&run, "edit-rejected").is_empty()
    });

    // A blocking surface begins holding the subtree that depends on the node it
    // names, and answering it releases exactly that subtree.
    let mut serving = world
        .host_channel(&run)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"is this still wanted?","blocking":true,"node":"build"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");
    world.until("the decision to begin holding the subtree", |world| {
        !world.events_of(&run, "decision-pending").is_empty()
    });
    world.run(&["next", &run]).exited(0);
    world
        .run_with_stdin(
            &["reply", &run],
            r#"{"completion":false,"reason":"carry on"}"#,
        )
        .exited(0);
    world.until("the decision to clear", |world| {
        !world.events_of(&run, "decision-cleared").is_empty()
    });
    drop(stdin);
    ended(serving);

    // The planner asks for completion, independently of any graph mutation.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "complete", "reason": "that is as far as this goes"}
            ]})
            .to_string(),
        )
        .exited(0);
    world.until("the completion request to be recorded", |world| {
        !world.events_of(&run, "completion-requested").is_empty()
    });

    world.run(&["stop", &run, "--force"]).exited(0);
    world.until("the stop to be recorded", |world| {
        !world.events_of(&run, "run-stopped").is_empty()
    });

    // From the run's first byte: a watch given no cursor starts where the run's
    // checkpoint stops, and what this holds is how each record of the run is shown.
    let from_the_start = format!("1:{run}:0");
    let watched = world.run(&[
        "watch",
        &run,
        "--cursor",
        &from_the_start,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    let kinds = emitted(&watched);
    for kind in [
        "edit-rejected",
        "decision-pending",
        "decision-cleared",
        "completion-requested",
        "run-stopped",
    ] {
        assert!(
            kinds.iter().any(|emitted| emitted == kind),
            "the watch calls `{kind}` meaningful and emitted none, only {kinds:?}"
        );
    }

    world.release("build.go");
}

/// With nothing happening, the watch says so on the interval it was given — and
/// every heartbeat carries how many planner surfaces are unread and of which
/// kinds.
///
/// This is the failure the verb exists to end. A watch went quiet while
/// twenty-six updates queued and a question was asked three times, because the
/// loop around it filtered for event lines and there were none. Here there is
/// one unread surface and no events at all, and the count rides the line that is
/// written *because* nothing is happening.
#[test]
fn a_quiet_run_gets_heartbeats_that_count_what_is_unread_and_then_the_wait_elapses() {
    let world = World::new("watch-heartbeat");
    world.script("build.wait", "hold");
    let run = running(&world, "watchheartbeat", vec![agent("build", &[])]);
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "nobody has read this",
        ])
        .exited(0);

    // Told to wait for the run alone, so the unread surface is counted on every
    // heartbeat rather than ending the wait, which is what a default one does.
    let watched = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "4",
        "--tick-interval",
        "1",
    ]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);

    let beats: Vec<Value> = machine(&watched)
        .into_iter()
        .filter(|record| record["watch"] == json!("heartbeat"))
        .collect();
    assert!(
        !beats.is_empty(),
        "a four-second watch on a one-second interval said nothing while nothing \
         happened:\n{}",
        watched.stdout
    );
    for beat in &beats {
        assert_eq!(beat["unread"]["count"], json!(1), "{beat}");
        assert_eq!(
            beat["unread"]["kinds"][0]["kind"],
            json!("finding"),
            "{beat}"
        );
        assert_eq!(beat["unread"]["kinds"][0]["count"], json!(1), "{beat}");
        // Which run is beating. A supervisor watching several runs reads these
        // off one pipe, and a heartbeat that did not say whose it was would be
        // the silence this verb replaces wearing a different shape.
        assert_eq!(beat["run_id"], json!(run), "{beat}");
        // How long the oldest of them has been waiting, as a number rather than
        // the null an empty queue serves: a count says a question is there, and
        // this is what says it has been there a while.
        assert!(
            beat["unread"]["oldest_seconds"].is_number(),
            "a heartbeat over a waiting surface does not say how long it has waited: {beat}"
        );
    }
    // The return record names the run too, on the same terms.
    assert_eq!(returned(&watched)["run_id"], json!(run));
    assert!(
        watched
            .stderr
            .contains("1 unread planner surface(s): 1 finding"),
        "the human heartbeat does not state what is unread and of which kind:\n{}",
        watched.stderr
    );

    world.release("build.go");
}

/// A watch told not to tick says nothing while it waits.
///
/// The interval is a caller's, and `0` is the value that turns the heartbeat off
/// — for a caller that wants events and nothing else on the pipe. It has to be
/// asserted over a watch that is actually *waiting*: every other journey here
/// pairs a zero tick with a zero timeout, which reads once and returns, and would
/// report no heartbeats however the flag behaved.
#[test]
fn a_watch_told_not_to_tick_stays_silent_for_the_whole_wait() {
    let world = World::new("watch-no-tick");
    world.script("build.wait", "hold");
    let run = running(&world, "watchnotick", vec![agent("build", &[])]);
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "nobody has read this either",
        ])
        .exited(0);

    // Four seconds of real waiting. The journey above beats four times over the
    // same span on a one-second interval, so silence here is the flag working
    // rather than the wait being too short for anything to have happened.
    let watched = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "4",
        "--tick-interval",
        "0",
    ]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    let beats: Vec<Value> = machine(&watched)
        .into_iter()
        .filter(|record| record["watch"] == json!("heartbeat"))
        .collect();
    assert!(
        beats.is_empty(),
        "a watch given `--tick-interval 0` beat anyway:\n{}",
        watched.stdout
    );
    // The count still reaches the caller on the record that ends the watch, so
    // turning the heartbeat off never turns the signal off.
    assert_eq!(returned(&watched)["unread"]["count"], json!(1));

    world.release("build.go");
}

/// A blocking surface returns a status of its own — and only when the watch was
/// asked to return on one.
#[test]
fn a_blocking_surface_returns_a_status_of_its_own_and_only_when_asked_for() {
    let world = World::new("watch-surface");
    world.script("build.wait", "hold");
    let run = running(&world, "watchsurface", vec![agent("build", &[])]);

    // Through the host's channel server, because that is the only author of a
    // blocking surface: `surface --kind finding` is a report and holds nothing back.
    let mut serving = world
        .host_channel(&run)
        // Nobody answers this one, and the server's own wait is not under test.
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"the gate refused; retry?","blocking":true,"node":"build"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");
    world.until("the blocking surface to reach the planner", |world| {
        world
            .queued_surfaces(&run)
            .iter()
            .any(|surface| surface["blocking"] == json!(true))
    });

    let watched = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&watched, "surface-waiting", SURFACE_WAITING);
    let last = returned(&watched);
    assert_eq!(
        last["unread"]["kinds"][0]["kind"],
        json!("blocker"),
        "{last}"
    );
    assert!(
        watched
            .stderr
            .contains("1 unread planner surface(s): 1 blocker"),
        "the return line does not say what is waiting:\n{}",
        watched.stderr
    );

    // Asked to wait for the run instead, the same watch over the same state
    // reports the surface and goes on waiting.
    let waited = world.run(&[
        "watch",
        &run,
        "--timeout",
        "2",
        "--tick-interval",
        "1",
        "--until",
        "settled",
    ]);
    agreed(&waited, "elapsed", WATCH_ELAPSED);
    assert!(
        waited.stdout.contains("\"blocker\""),
        "the surface stopped being counted once it stopped ending the wait:\n{}",
        waited.stdout
    );

    // The server is blocked reading the pipe this test still holds; closing it is
    // what lets the frame stream end and the process exit.
    drop(stdin);
    ended(serving);
    world.release("build.go");
}

/// A profile that excludes a meaningful event suppresses it, exactly as it does
/// for `monitor`: what makes an event *meaningful* decides what a watch may
/// emit, and the profile decides what this reader is shown of it.
#[test]
fn a_profile_that_excludes_a_meaningful_event_keeps_it_off_the_watch() {
    let world = World::new("watch-filtered");
    world.script("build.wait", "hold");
    let run = running(&world, "watchfiltered", vec![agent("build", &[])]);
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the base moved under us",
        ])
        .exited(0);
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // From the run's first byte: a watch given no cursor starts where the run's
    // checkpoint stops, and what this holds is how each record of the run is shown.
    let from_the_start = format!("1:{run}:0");
    let shaped = world.run(&[
        "watch",
        &run,
        "--cursor",
        &from_the_start,
        "--filter",
        r#"{"exclude": [{"kind": "planner-surface-queued"}]}"#,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&shaped, "settled", 0);
    let kinds = emitted(&shaped);
    assert!(
        kinds.iter().any(|kind| kind == "node-settled"),
        "the profile took an event it does not exclude: {kinds:?}"
    );
    assert!(
        !kinds.iter().any(|kind| kind == "planner-surface-queued"),
        "the profile excluded the surface and the watch emitted it anyway: {kinds:?}"
    );
    shaped.err_lacks("the base moved under us");
}

/// A run held on a **ready human action** is not a run held on a blocking
/// surface, and `--until surface` deliberately does not return on one.
///
/// The scope this verb was given, asserted rather than left to a reader of the
/// divergence record: `status` calls both a decision point, this returns on one
/// of them, and which one is the thing a caller has to know.
#[test]
fn a_run_waiting_on_a_person_is_not_a_blocking_surface_and_the_wait_runs_out() {
    let world = World::new("watch-human");
    let run = "watchhuman";
    // A held node beside the action, so the run is still being *driven* while it
    // waits on a person: a plan whose only node is a ready human action has no
    // driver left, which is the different answer this journey is not about.
    world.script("build.wait", "hold");
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), human("sign", &[])]),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the human action to be waiting on a person", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["payload"]["status"] == json!("waiting"))
    });

    let watched = world.run(&["watch", run, "--timeout", "3", "--tick-interval", "1"]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    // Nothing is unread either: a ready human action produces no surface, which
    // is exactly why a watch cannot report it as one.
    assert!(
        watched.stderr.contains("0 unread planner surfaces"),
        "a ready human action was counted as an unread surface:\n{}",
        watched.stderr
    );

    world.release("build.go");
}

/// A watch that cannot write what it has to say refuses, rather than going on
/// emitting into a descriptor nobody can take it.
///
/// The unwritable descriptor is a pipe whose reader is gone, which is the shape
/// this failure actually has — the caller reading a blocking watch went away —
/// and which every platform this suite runs on provides. It replaces
/// `/dev/full`, which proved the property on Linux alone: the `cross` matrix's
/// macOS leg has no such device node, so the journey panicked opening it and
/// reported on the host rather than on the binary. A descriptor opened
/// read-only is not the portable substitute it looks like — `std` turns the
/// `EBADF` that produces into a *successful* write, so the binary never sees a
/// failed one and watches out its whole timeout. The behaviour is not
/// platform-specific: a watch is a blocking verb, and one that swallowed a
/// failed write would be reporting a run to nobody for as long as its timeout.
#[test]
fn a_watch_whose_output_cannot_be_written_refuses_instead_of_going_on() {
    let world = World::new("watch-unwritable");
    world.script("build.wait", "hold");
    let run = running(&world, "watchunwritable", vec![agent("build", &[])]);

    for descriptor in ["stdout", "stderr"] {
        // The reader is dropped before the watch starts, so the *first* write to
        // this descriptor fails rather than the one that happens to fill the pipe.
        let (reader, unwritable) = std::io::pipe().expect("a pipe to hand the watch");
        drop(reader);
        let mut command = world.cmd(&["watch", &run, "--timeout", "600", "--tick-interval", "1"]);
        if descriptor == "stdout" {
            command
                .stdout(unwritable)
                .stderr(std::process::Stdio::piped());
        } else {
            command
                .stderr(unwritable)
                .stdout(std::process::Stdio::piped());
        }
        // The wait is ten minutes and the interval is one second, so a command
        // that returns at all returned because a write failed rather than
        // because it ran out of time.
        let finished = command.output().expect("the watch runs");
        assert_ne!(
            finished.status.code(),
            Some(0),
            "a watch whose {descriptor} could not be written reported success: {}{}",
            String::from_utf8_lossy(&finished.stdout),
            String::from_utf8_lossy(&finished.stderr)
        );
        if descriptor == "stdout" {
            // Standard error still works here, so the refusal is reportable and
            // says which descriptor failed.
            assert_eq!(finished.status.code(), Some(REFUSED));
            let said = String::from_utf8_lossy(&finished.stderr);
            assert!(
                said.contains("could not write to standard output"),
                "the refusal does not say which descriptor failed: {said}"
            );
        } else {
            // The refusal itself is unreportable here — the descriptor that
            // would carry it is the dead one — so what this holds is the
            // machine form: every record on it declares an outcome, and this
            // process is not returning one, so there must be no record at all.
            // A watch that wrote its stdout line first would leave one behind,
            // and a caller branching on the machine form would read a settled
            // run off a process that refused.
            let written = String::from_utf8_lossy(&finished.stdout);
            assert!(
                written.trim().is_empty(),
                "the watch left an outcome on stdout that its exit status contradicts: {written}"
            );
        }
    }

    world.release("build.go");
}

/// A watch armed on a run nothing is driving waits rather than returning at
/// once, and runs to its deadline when nothing moves.
///
/// A supervisor arming a watch on such a run is waiting for somebody to act on
/// it; a watch that returned `nothing-driving` at once is what sent supervisors
/// back to hand-written waits that said nothing until they finished.
#[test]
fn a_watch_armed_on_a_run_nothing_is_driving_waits_and_ends_at_its_deadline() {
    let world = World::new("watch-undriven");
    let run = "watchundriven";
    // The one node fails, so nothing is ready, nothing waits on a person, and no
    // surface blocks: the run is simply not being driven any more.
    world.script("build.fail", "1");
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the run to stop being driven", |world| {
        world
            .run(&["status", run, "--json"])
            .stdout
            .contains("\"driven\":false")
    });

    let began = std::time::Instant::now();
    let watched = world.run(&["watch", run, "--timeout", "3", "--tick-interval", "0"]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    assert!(
        began.elapsed() >= std::time::Duration::from_secs(3),
        "a watch armed on a run nothing is driving returned before its deadline:\n{}",
        watched.stderr
    );
    // A converged graph with a failed node in it is *not* a run that settled,
    // and exit 0 over it would be the false completion this crate exists to stop
    // reporting.
    assert_ne!(
        watched.code, 0,
        "a failed run was reported as a settled one"
    );
    // The settlement that ended the run is in front of where a watch given no
    // cursor starts — the run's checkpoint — so it is not printed again; that it
    // did not end this watch is what the exit above holds.
    let last = returned(&watched);
    assert_eq!(last["summary"]["settled_since_cursor"], json!([]), "{last}");
}

/// `nothing-driving` is the run going from driven to undriven **while** the
/// watch waits, and naming it, or `settled`, returns exactly what that
/// transition returns; a bare watch answers the node settling, because a
/// settlement after it armed is in its default set.
///
/// The bare watch is given its own moment: a second node keeps the run driven
/// after the first settles, so the settlement is not raced by the driver's exit
/// inside one tick, where `nothing-driving` rightly ranks first.
#[test]
fn a_driver_that_dies_during_the_wait_ends_it_nothing_driving() {
    use std::process::Stdio;

    let world = World::new("watch-nothing-driving");
    world.script("build.wait", "hold");
    world.script("build.fail", "1");
    world.script("later.wait", "hold");
    world.script("later.fail", "1");
    let run = running(
        &world,
        "watchnothingdriving",
        vec![agent("build", &[]), agent("later", &[])],
    );

    let spawn = |until: &[&str]| {
        let mut args = vec!["watch", run.as_str()];
        args.extend_from_slice(until);
        args.extend(["--timeout", "120", "--tick-interval", "1"]);
        world
            .cmd(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the watch starts")
    };
    let bare = spawn(&[]);
    let transitions = [
        (spawn(&["--until", "nothing-driving"]), "nothing-driving"),
        (spawn(&["--until", "settled"]), "nothing-driving"),
    ];
    // Each is armed, and blocking with nothing to say, before a node is let
    // go: a watch the run had already left undriven would be the other journey.
    world.until("every watch to be armed", |world| {
        armed(world, &run) > transitions.len()
    });
    world.release("build.go");
    let settled = bare.wait_with_output().expect("the bare watch exits");
    // Only once the bare watch has answered does the run lose its last node.
    world.release("later.go");

    let transitioned = transitions.into_iter().map(|(watching, expected)| {
        (
            watching.wait_with_output().expect("the watch exits"),
            expected,
        )
    });
    for (finished, expected) in std::iter::once((settled, "node-settled")).chain(transitioned) {
        let stdout = String::from_utf8_lossy(&finished.stdout);
        let last: Value = serde_json::from_str(
            stdout
                .lines()
                .last()
                .unwrap_or_else(|| panic!("the watch wrote nothing:\n{stdout}")),
        )
        .expect("the return is JSON");
        assert_eq!(last["condition"], json!(expected), "{last}");
        assert_eq!(last["exit"], json!(finished.status.code()), "{last}");
        let code = match expected {
            "nothing-driving" => NOTHING_DRIVING,
            _ => NODE_SETTLED,
        };
        assert_eq!(finished.status.code(), Some(code), "{last}");
        assert!(last.get("summary").is_none(), "{last}");
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] its eight-second wait is
// the behaviour under test — a watch armed on an `ACTIVE` run has to outlast the run turning
// `PARKED` to show it does not end `nothing-driving` — and it measured 9.4s a run over five
// stress runs. The code it guards is `views::DriverLiveness` and `src/watch.rs`, under the
// crate's own edge, so a narrower project would drop it out of `nx affected` for the changes
// it exists to catch; the `onepipeline-note-journeys` edge belongs to this project already,
// as `mod watch` in `tests/e2e/main.rs` records.
/// A live driver that goes quiet while a watch waits is still driving the run:
/// a watch armed while the run read `ACTIVE` does not end `nothing-driving` when
/// the run turns `PARKED`, and runs out its own bound instead.
///
/// A quiet journal is not a stopped driver — a relay blocked on a slow dispatch
/// reads exactly like this and then writes again — and a watch that ended
/// `nothing-driving` here sent a supervisor to adopt live work
/// (onepipeline#528).
#[test]
fn a_driver_that_goes_quiet_during_the_wait_does_not_end_it_nothing_driving() {
    use std::process::Stdio;

    let world = World::new("watch-quiet-driver");
    world.script("build.wait", "hold");
    let run = running(&world, "watchquietdriver", vec![agent("build", &[])]);
    // The shortest threshold the arming below can still beat, and a bound a few
    // seconds past it: the run turns `PARKED` inside the wait, and the wait then
    // runs out.
    let parked_after = ("ONEPIPELINE_PARKED_AFTER_SECONDS", "2");
    let read = |world: &World| {
        let mut status = world.cmd(&["status", &run, "--json"]);
        status.env(parked_after.0, parked_after.1);
        world.run_on(status, "status --json").json()
    };

    // A reply lands in the run's journal just before the watch arms, so the run
    // is freshly written — `ACTIVE` — when it does.
    world
        .run_with_stdin(&["reply", &run], r#"{"message": "keep going"}"#)
        .exited(0);
    let watching = world
        .cmd(&[
            "watch",
            &run,
            "--until",
            "nothing-driving",
            "--timeout",
            "8",
            "--tick-interval",
            "1",
        ])
        .env(parked_after.0, parked_after.1)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the watch starts");
    world.until("the watch to arm", |world| armed(world, &run) > 0);
    assert_eq!(
        read(&world)["liveness"],
        "ACTIVE",
        "the run was not active when the watch armed, so this is not the transition under test"
    );

    // The held dispatch keeps the driver alive and the journal silent, so the run
    // turns `PARKED` while the watch waits — and is still driven.
    world.until("the run to turn parked", |world| {
        read(world)["liveness"] == "PARKED"
    });

    let (code, last, said) = finished(watching);
    assert_eq!(code, WATCH_ELAPSED, "{last}\n{said}");
    assert_eq!(last["condition"], json!("elapsed"), "{last}");
    let reading = read(&world);
    assert_eq!(reading["liveness"], "PARKED", "{reading}");
    assert_eq!(reading["driven"], true, "{reading}");
    world.release("build.go");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// What happens **while** the watch is already blocking reaches it as it happens.
///
/// This is the verb working rather than the verb reporting: every journey above
/// asks a run that has already done something, and a watch that only ever read
/// the past would pass all of them while telling a live supervisor nothing. So
/// this one starts the watch on a run where nothing has happened, waits for the
/// heartbeat that proves it is blocking with nothing to say, and only then
/// raises a surface and lets the node finish.
#[test]
fn what_happens_while_the_watch_is_blocking_reaches_it_as_it_happens() {
    use std::io::{BufRead, BufReader, Read};

    let world = World::new("watch-live");
    world.script("build.wait", "hold");
    let run = running(&world, "watchlive", vec![agent("build", &[])]);

    // Told to wait for the run to settle, so the surface raised below is a line
    // it reports and waits through rather than what ends it.
    let mut watching = world
        .cmd(&[
            "watch",
            &run,
            "--until",
            "settled",
            "--timeout",
            "600",
            "--tick-interval",
            "1",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the watch starts");
    let mut records = BufReader::new(
        watching
            .stdout
            .take()
            .expect("the watch writes its machine form to standard output"),
    )
    .lines()
    .map(|line| {
        let line = line.expect("the watch's output reads");
        serde_json::from_str::<Value>(&line)
            .unwrap_or_else(|e| panic!("the watch wrote a line that is not JSON ({e}): {line}"))
    });

    // A heartbeat is only written after an interval in which nothing happened,
    // so reading one is what proves the watch is blocking rather than finished.
    let mut before = Vec::new();
    loop {
        let record = records
            .next()
            .expect("the watch keeps writing while it waits");
        let beat = record["watch"] == json!("heartbeat");
        before.push(record);
        if beat {
            break;
        }
    }
    assert!(
        before
            .iter()
            .all(|record| record["watch"] != json!("event")),
        "the watch emitted an event before anything had happened: {before:?}"
    );

    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "raised while the watch was already blocking",
        ])
        .exited(0);
    world.release("build.go");

    // Everything from here arrived after the watch was already waiting.
    let after: Vec<Value> = records.collect();
    let mut said = String::new();
    watching
        .stderr
        .take()
        .expect("the watch writes its human form to standard error")
        .read_to_string(&mut said)
        .expect("the human form reads");
    let ended = watching.wait().expect("the watch exits");

    let kinds: Vec<&str> = after
        .iter()
        .filter(|record| record["watch"] == json!("event"))
        .filter_map(|record| record["event"]["kind"].as_str())
        .collect();
    for kind in ["planner-surface-queued", "node-settled"] {
        assert!(
            kinds.contains(&kind),
            "`{kind}` happened while the watch was blocking and never reached it, \
             leaving {kinds:?}"
        );
    }
    assert!(
        said.contains("raised while the watch was already blocking"),
        "the human form beside it missed what arrived while it waited:\n{said}"
    );
    let last = after.last().expect("the watch says why it returned");
    assert_eq!(last["watch"], json!("return"), "{last}");
    assert_eq!(last["condition"], json!("settled"), "{last}");
    assert_eq!(ended.code(), Some(0), "{last}");
}

/// A watch resumed from a cursor picks up where the one before it stopped, and
/// repeats nothing.
#[test]
fn a_resumed_watch_does_not_repeat_what_the_one_before_it_emitted() {
    let world = World::new("watch-cursor");
    world.script("build.wait", "hold");
    let run = running(&world, "watchcursor", vec![agent("build", &[])]);
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the first thing",
        ])
        .exited(0);

    // `--timeout 0` reads once and returns, which is the shape a caller uses to
    // take a cursor without waiting at all. `--until settled`, so the unread
    // surface is reported rather than ending the read.
    let first = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
    ]);
    agreed(&first, "elapsed", WATCH_ELAPSED);
    assert!(
        first.stderr.contains("the first thing"),
        "the first watch never saw what it is being resumed past:\n{}",
        first.stderr
    );
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the second thing",
        ])
        .exited(0);

    let second = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "2",
        "--tick-interval",
        "0",
        "--cursor",
        &cursor,
    ]);
    agreed(&second, "elapsed", WATCH_ELAPSED);
    assert!(
        second.stderr.contains("the second thing"),
        "the resumed watch missed what happened after the cursor:\n{}",
        second.stderr
    );
    second.err_lacks("the first thing");
    assert_eq!(
        machine(&second)
            .into_iter()
            .filter(|record| record["watch"] == json!("event"))
            .count(),
        1,
        "the resumed watch re-emitted what the first one already had:\n{}",
        second.stdout
    );

    world.release("build.go");
}

/// A watch holds its cursor **before** a record whose writer has not finished it,
/// and emits that record once the writer has.
///
/// The tail behind the cursor is the one place a supervisor loses an event
/// outright rather than late: a watch that counted a half-written line as read
/// would move its cursor past it and never come back for it, and on a live run
/// the line being appended is the newest thing there is to say. Driven through
/// the binary because the cursor is the binary's output — what a caller resumes
/// from is the token printed on exit, not a value a function returned.
#[test]
fn a_watch_holds_at_a_record_its_writer_has_not_finished_and_emits_it_after() {
    let world = World::new("watch-torn");
    let run = "watchtorn".to_string();
    // Attached, so the launch returns only once its driver has exited. A
    // `result.json` is not that moment: the driver writes it and then journals
    // its `driver-exited`, a finished record the watch's profile hides and its
    // cursor rightly steps past — so a journey that went on at `result.json`
    // could see its cursor move with no record of its own behind it.
    let path = world.plan(&run, &plan_of(&run, vec![agent("build", &[])]));
    world.run(&["start", &path, "--attach"]).exited(0).settled();

    // llmlint: ignore-block[tests_mirror_real_usage] the journal is appended to
    // directly because the case under test is a *writer caught halfway through an
    // append*, which is a moment rather than a command: no verb of this binary can be
    // asked to leave half a record behind, and a driver reached that state by chance
    // would make the journey a race. The run's driver has exited first, so this
    // journey is the only writer while it stands in for that moment, and everything it
    // then asks is a real `watch` invocation.
    let journal = world.run_file(&run, "events.jsonl");
    let settlement: Value = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == json!("node-settled"))
        .expect("a settled run recorded a settlement");
    // A record of its own rather than a second copy of that one: its own stream
    // and a later timestamp, so what the resumed watch emits can only be this.
    let mut appended = settlement;
    appended["ts"] = json!("2099-01-01T00:00:00.000Z");
    appended["stream"] = json!("a-writer-caught-halfway");
    let record = serde_json::to_string(&appended).expect("the record renders");
    let (opening, rest) = record.split_at(record.len() / 2);

    let first = world.run(&["watch", &run, "--timeout", "0", "--tick-interval", "0"]);
    agreed(&first, "settled", 0);
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    append(&journal, opening);
    let held = world.run(&[
        "watch",
        &run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &cursor,
    ]);
    agreed(&held, "settled", 0);
    assert!(
        emitted(&held).is_empty(),
        "a watch emitted a record whose writer had not finished it:\n{}",
        held.stdout
    );
    assert_eq!(
        returned(&held)["cursor"].as_str(),
        Some(cursor.as_str()),
        "a watch moved its cursor past a record it did not emit, so nothing will \
         ever emit that record:\n{}",
        held.stdout
    );

    append(&journal, &format!("{rest}\n"));
    // llmlint: ignore-end[tests_mirror_real_usage]
    let after = world.run(&[
        "watch",
        &run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &cursor,
    ]);
    agreed(&after, "settled", 0);
    assert_eq!(
        emitted(&after),
        vec!["node-settled".to_string()],
        "the finished record never reached the watch resuming from the cursor that \
         stopped before it:\n{}",
        after.stdout
    );
    assert_ne!(
        returned(&after)["cursor"].as_str(),
        Some(cursor.as_str()),
        "the cursor never moved past the record it finally emitted:\n{}",
        after.stdout
    );
}

/// A record whose writer finishes it **while a watch is reading** is either
/// emitted by that watch or held in front of — never stepped over — and a watch
/// that held in front of it resumes onto it.
///
/// The journey above finishes the record between two watches. This one finishes
/// it inside one watch's read, at both places a writer can land there: with the
/// view read and the journal not yet tailed, where the tail sees the record
/// whole and has to emit it; and with the journal tailed and the cursor not yet
/// printed, where the tail saw half a record and the cursor has to stay before
/// it. Each window is held open by the binary's own ordering failpoint, so the
/// interleaving is the same on every run.
#[test]
fn a_record_finished_while_a_watch_reads_it_is_emitted_or_held_before_and_never_passed() {
    for (window, gate, emitted_in_the_read) in [
        ("before-tail", "ONEPIPELINE_TEST_WATCH_TAIL_GATE", true),
        ("after-tail", "ONEPIPELINE_TEST_WATCH_TAILED_GATE", false),
    ] {
        let world = World::new(&format!("watch-torn-{window}"));
        let run = format!("watchtorn{}", window.replace('-', ""));
        // Attached, so its driver has exited and this journey is the journal's
        // only writer — see the journey above.
        let path = world.plan(&run, &plan_of(&run, vec![agent("build", &[])]));
        world.run(&["start", &path, "--attach"]).exited(0).settled();

        let first = world.run(&["watch", &run, "--timeout", "0", "--tick-interval", "0"]);
        agreed(&first, "settled", 0);
        let before = returned(&first)["cursor"]
            .as_str()
            .expect("a watch prints a cursor on exit")
            .to_string();

        // llmlint: ignore-block[tests_mirror_real_usage] the record is appended to the
        // journal directly for the reason the journey above gives: a writer caught
        // halfway is a moment, not a command. Its second half is appended from inside
        // a real `watch`'s read, held there by that watch's own ordering failpoint,
        // which is the interleaving under test and one no verb can be asked for.
        let journal = world.run_file(&run, "events.jsonl");
        let settlement: Value = std::fs::read_to_string(&journal)
            .expect("the journal reads")
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|event| event["kind"] == json!("node-settled"))
            .expect("a settled run recorded a settlement");
        let mut appended = settlement;
        appended["ts"] = json!("2099-01-01T00:00:00.000Z");
        appended["stream"] = json!("a-writer-caught-halfway");
        let record = serde_json::to_string(&appended).expect("the record renders");
        let (opening, rest) = record.split_at(record.len() / 2);
        let record_ends = byte_of(&before) + record.len() as u64 + 1;
        append(&journal, opening);

        let reading = crate::harness::Rendezvous::failpoint();
        let argv = [
            "watch",
            &run,
            "--timeout",
            "0",
            "--tick-interval",
            "0",
            "--cursor",
            &before,
        ];
        let mut command = world.cmd(&argv);
        command.env(gate, reading.address());
        let during = std::thread::scope(|scope| {
            scope.spawn(|| {
                let inside = reading.arrived_within_a_step(&world, "the watch inside its read");
                append(&journal, &format!("{rest}\n"));
                inside.release();
            });
            world.run_on(command, &argv.join(" "))
        });
        // llmlint: ignore-end[tests_mirror_real_usage]
        agreed(&during, "settled", 0);
        let shown = emitted(&during);
        let returned_at = returned(&during)["cursor"]
            .as_str()
            .expect("a watch prints a cursor on exit")
            .to_string();
        assert!(
            !shown.is_empty() || byte_of(&returned_at) <= byte_of(&before),
            "[{window}] a watch moved its cursor past a record it did not emit, so nothing \
             will ever emit that record:\n{}",
            during.stdout
        );
        assert_eq!(
            !shown.is_empty(),
            emitted_in_the_read,
            "[{window}] the record finished in this window was {} by the watch reading it:\n{}",
            if shown.is_empty() { "held" } else { "emitted" },
            during.stdout
        );

        // Resumed from what that watch printed: a record it held before is emitted
        // now, and one it already emitted is not emitted again.
        let resumed = world.run(&[
            "watch",
            &run,
            "--timeout",
            "0",
            "--tick-interval",
            "0",
            "--cursor",
            &returned_at,
        ]);
        agreed(&resumed, "settled", 0);
        let expected = if emitted_in_the_read {
            assert_eq!(shown, vec!["node-settled".to_string()], "{}", during.stdout);
            Vec::new()
        } else {
            assert_eq!(returned_at, before, "{}", during.stdout);
            vec!["node-settled".to_string()]
        };
        assert_eq!(
            emitted(&resumed),
            expected,
            "[{window}] resuming from the cursor the reading watch printed:\n{}",
            resumed.stdout
        );
        assert_eq!(
            byte_of(
                returned(&resumed)["cursor"]
                    .as_str()
                    .expect("a watch prints a cursor on exit")
            ),
            record_ends,
            "[{window}] the resumed watch does not end just past the finished record:\n{}",
            resumed.stdout
        );
    }
}

/// A cursor is a place in **one** run's journal, and one pasted against another
/// run is refused by name rather than resumed from.
///
/// This is the refusal neither store check can make. The token below is built to
/// pass both of them against the run it is aimed at: its byte is lifted from
/// *that* run's own journal, so it is in range and sits exactly on one of its
/// record boundaries. Only the run inside the token says it was printed somewhere
/// else — and without it this watch would resume, silently, from a position in a
/// different run that happens to be a number.
#[test]
fn a_cursor_from_another_run_is_refused_rather_than_resumed_from() {
    let world = World::new("watch-foreign-cursor");
    let mine = running(&world, "watchcursormine", vec![agent("build", &[])]);
    let theirs = running(&world, "watchcursortheirs", vec![agent("build", &[])]);
    for run in [&mine, &theirs] {
        world.until("the run to settle", |world| {
            world.run_file(run, "result.json").is_file()
        });
    }

    let watched = world.run(&["watch", &mine, "--timeout", "0", "--tick-interval", "0"]);
    agreed(&watched, "settled", 0);
    let cursor = returned(&watched)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();
    assert!(
        cursor.starts_with(&format!("1:{mine}:")),
        "the cursor does not name the run it was printed for: {cursor}"
    );

    // A byte that is a real record boundary of the run this is about to be aimed
    // at, so the length and boundary checks both pass and the run is the only
    // thing left that can refuse it.
    let journal = std::fs::read_to_string(world.run_file(&theirs, "events.jsonl"))
        .expect("the journal reads");
    let boundary = journal
        .find('\n')
        .expect("the other run recorded at least one record")
        + 1;
    let foreign = format!("1:{mine}:{boundary}");

    world
        .run(&[
            "watch",
            &theirs,
            "--timeout",
            "0",
            "--tick-interval",
            "0",
            "--cursor",
            &foreign,
        ])
        .exited(REFUSED)
        // The refusal is *this* one, and not the length or boundary refusal
        // standing in for it: those two cannot see this token at all.
        .err_has("was printed by a `watch` or `monitor` of run")
        .err_has(&mine)
        .err_has(&theirs);

    // The same byte, named for the run it belongs to, is accepted — so what the
    // refusal above rejected is the run in the token and nothing else about it.
    let own = format!("1:{theirs}:{boundary}");
    let resumed = world.run(&[
        "watch",
        &theirs,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &own,
    ]);
    agreed(&resumed, "settled", 0);
}

/// A journal whose length this watch cannot read refuses the cursor checked
/// against it, rather than measuring as an empty one every cursor fits inside.
///
/// The journal's length is what the bounds and record-boundary checks are made
/// against, so a length that could not be read leaves them checking nothing: a
/// cursor at byte 0 would be accepted off a store this process cannot measure at
/// all. A journal that is merely *absent* is a different fact — a run whose
/// driver has appended nothing yet — and byte 0 of that one stays legal.
#[cfg(unix)]
#[test]
fn a_cursor_checked_against_an_unreadable_journal_is_refused() {
    let world = World::new("watch-unreadable-journal");
    let run = running(&world, "watchunreadable", vec![agent("build", &[])]);
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // A path whose length cannot be read, in the one spelling this suite can
    // produce on demand without a privileged mount: a symlink to itself, which
    // answers every attempt to measure it with a loop. What this holds is not
    // that failure in particular but any failure to read the length.
    let journal = world.run_file(&run, "events.jsonl");
    let saved = std::fs::read(&journal).expect("the journal reads");
    std::fs::remove_file(&journal).expect("the journal is moved aside");
    std::os::unix::fs::symlink("events.jsonl", &journal).expect("the loop is made");

    let start = format!("1:{run}:0");
    let refused = world.run(&[
        "watch",
        &run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &start,
    ]);
    std::fs::remove_file(&journal).expect("the loop is removed");
    std::fs::write(&journal, saved).expect("the journal is put back");
    refused
        .exited(REFUSED)
        .err_has("whose journal could not be read");

    // The same token against the same run, once the journal can be measured, is
    // accepted — so what the refusal above rejected is the unreadable journal
    // and nothing about the cursor.
    let resumed = world.run(&[
        "watch",
        &run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &start,
    ]);
    agreed(&resumed, "settled", 0);
}

/// A kind is a wire string that no library owns, so a **sibling's** event spelled
/// like one of this crate's own is not emitted as one.
///
/// The merged stream carries three libraries, and this verb's meaningful set is
/// this crate's vocabulary. An event from `oneagentgraph` that happens to spell
/// `node-settled` would, on a kind test alone, reach a supervisor as a node
/// settling — reporting as settled work that settled nothing.
#[test]
fn a_siblings_event_spelled_like_this_crates_own_is_not_emitted_as_one() {
    let world = World::new("watch-collision");
    world.script("build.wait", "hold");
    let run = running(&world, "watchcollision", vec![agent("build", &[])]);
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // `--all` throughout: the shipped profile already rejects a sibling's records,
    // so under it this journey would pass whether or not the verb checked the
    // source. The widest selection is the one where the kind is all that is left
    // to tell the two libraries apart, which is the case under test.
    let first = world.run(&[
        "watch",
        &run,
        "--all",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
    ]);
    agreed(&first, "settled", 0);
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    // llmlint: ignore-block[tests_mirror_real_usage] the journal is appended to
    // directly because no verb of this binary can be asked to emit a *sibling's*
    // envelope under this crate's own kind: the relay writes a sibling's records with
    // that sibling's own vocabulary, and the collision under test is a spelling this
    // build must survive rather than one it can be made to produce. The run has
    // settled first, so this journey is the only writer, and the `watch` below is a
    // real invocation reading a real store.
    let settlement: Value = std::fs::read_to_string(world.run_file(&run, "events.jsonl"))
        .expect("the journal reads")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == json!("node-settled"))
        .expect("a settled run recorded a settlement");
    let mut collision = settlement;
    collision["ts"] = json!("2099-01-01T00:00:00.000Z");
    collision["stream"] = json!("a-sibling-that-spells-it-the-same-way");
    collision["source"] = json!("agentgraph");
    append(
        &world.run_file(&run, "events.jsonl"),
        &format!(
            "{}\n",
            serde_json::to_string(&collision).expect("the record renders")
        ),
    );
    // llmlint: ignore-end[tests_mirror_real_usage]

    let after = world.run(&[
        "watch",
        &run,
        "--all",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &cursor,
    ]);
    agreed(&after, "settled", 0);
    assert!(
        emitted(&after).is_empty(),
        "a sibling's event reached the watch as one of this crate's own:\n{}",
        after.stdout
    );
    assert!(
        !after
            .stderr
            .contains("a-sibling-that-spells-it-the-same-way"),
        "the human form named a sibling's event as a settlement:\n{}",
        after.stderr
    );
}

/// A run with something settled, something still to settle, and a driver still
/// driving it — the state every selector journey below needs.
///
/// The second node holds, so the run is live throughout: a run that had finished
/// would end each of these waits on the condition every wait returns on, and
/// prove nothing about the one it was asked for.
fn settling_run(world: &World, name: &str) -> String {
    world.script("check.wait", "hold");
    let run = running(
        world,
        name,
        vec![agent("build", &[]), agent("check", &["build"])],
    );
    world.until("the first node to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == json!("build"))
    });
    run
}

/// More than one condition on one command line: the wait returns on the first to
/// fire, and says which one did.
///
/// This is the half that makes a wake loop unnecessary. A supervisor that could
/// name only one condition wrote the rest of them itself, and every hand-written
/// loop here has gone silent in a new way.
#[test]
fn several_conditions_on_one_command_line_return_on_the_first_to_fire_and_say_which() {
    let world = World::new("watch-selector");
    let run = settling_run(&world, "watchselector");

    // Two conditions, one of which the run has met past the cursor — the
    // journal's start. The record names the fact rather than the flag — the
    // word, the status and the node — which is what a caller branches on without
    // reading the line beside it.
    let from_start = format!("1:{run}:0");
    let watched = world.run(&[
        "watch",
        &run,
        "--until",
        "node=check",
        "--until",
        "node-settled",
        "--cursor",
        &from_start,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&watched, "node-settled", NODE_SETTLED);
    let last = returned(&watched);
    assert_eq!(
        last["node"],
        json!("build"),
        "the return does not name the node that settled: {last}"
    );
    assert!(
        watched.stderr.contains("node-settled build"),
        "the human form does not name the node either:\n{}",
        watched.stderr
    );

    // The named node on its own, over the same run: `build` settled, so this is
    // the condition firing rather than the one beside it. Without it a build that
    // ignored a named node entirely would pass the journey above, because
    // `node-settled` fired on the same settlement.
    let named = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--cursor",
        &from_start,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&named, "node-settled", NODE_SETTLED);
    assert_eq!(returned(&named)["node"], json!("build"));

    // And the node that has *not* settled, on its own, over the same run in the
    // same state: the wait runs out, so a named condition answers for its own
    // node rather than for any settlement that happens to arrive.
    let waited = world.run(&[
        "watch",
        &run,
        "--until",
        "node=check",
        "--timeout",
        "2",
        "--tick-interval",
        "0",
    ]);
    agreed(&waited, "elapsed", WATCH_ELAPSED);
    assert!(
        returned(&waited).get("node").is_none(),
        "an ending that settled no node named one: {}",
        waited.stdout
    );

    world.release("check.go");
}

/// A condition the run has **already** satisfied past a cursor is answered; the
/// same condition past the cursor that answered it is refused.
///
/// This is the line between "already" and "never", and it is the whole of it: a
/// settlement at or past this watch's cursor is read on the first pass and
/// returns immediately, and one behind the cursor was handed to the watch that
/// printed it. Both waits below are unbounded, so a build that got either side
/// wrong would hang here rather than fail quietly. A watch given **no** cursor
/// counts no settlement from before it armed, so the same `done` node is refused
/// to it too.
#[test]
fn a_condition_already_met_returns_at_once_and_the_same_one_past_its_cursor_is_refused() {
    let world = World::new("watch-already-met");
    let run = settling_run(&world, "watchalreadymet");

    let uncursored = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    uncursored
        .exited(REFUSED)
        .err_has("would never fire")
        .err_has("before this watch armed");
    assert!(machine(&uncursored).is_empty(), "{}", uncursored.stdout);

    let from_start = format!("1:{run}:0");
    let met = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--cursor",
        &from_start,
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    agreed(&met, "node-settled", NODE_SETTLED);
    let last = returned(&met);
    assert_eq!(last["node"], json!("build"), "{last}");
    // The cursor is read off the record the watch wrote, and handed straight to
    // the next invocation: a caller carries it between waits without parsing a
    // word of the line beside it.
    let cursor = last["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    let refused = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--cursor",
        &cursor,
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    refused
        .exited(REFUSED)
        .err_has("would never fire")
        .err_has("build");
    // Refused *before* anything was streamed, which is the property that makes a
    // wait with no bound safe to offer at all.
    assert!(
        machine(&refused).is_empty(),
        "a refused watch wrote records before refusing:\n{}",
        refused.stdout
    );

    // And the refusal is about that node rather than about naming nodes: from the
    // same cursor, the node that has not settled is accepted and waited on.
    let waited = world.run(&[
        "watch",
        &run,
        "--until",
        "node=check",
        "--cursor",
        &cursor,
        "--timeout",
        "2",
        "--tick-interval",
        "0",
    ]);
    agreed(&waited, "elapsed", WATCH_ELAPSED);

    world.release("check.go");
}

/// Every condition is checked when the command is invoked: one this verb does
/// not offer, and one naming a node this run's graph does not hold.
///
/// Each is asked with a wait that has **no bound**, which is what these refusals
/// are for: a mistyped condition on an unbounded wait is a silence with no end,
/// so a command that returns at all here returned because it refused.
#[test]
fn a_condition_this_verb_cannot_answer_is_refused_before_anything_is_streamed() {
    let world = World::new("watch-unanswerable");
    let run = settling_run(&world, "watchunanswerable");

    // A condition this verb does not offer, refused naming the ones it does —
    // read out of the crate's own vocabulary rather than restated here.
    let unknown = world.run(&["watch", &run, "--until", "whenever", "--timeout", "none"]);
    unknown.exited(USAGE_ERROR);
    for condition in onepipeline::cli::watch_conditions() {
        assert!(
            unknown.stderr.contains(condition),
            "the refusal does not name `{condition}`, which this verb returns on:\n{}",
            unknown.stderr
        );
    }
    assert!(
        unknown.stdout.trim().is_empty(),
        "a refused watch wrote to standard output:\n{}",
        unknown.stdout
    );

    // A node this run's graph does not hold, refused naming that node and the ids
    // the graph does hold — so a caller who mistyped one reads what to type.
    let stranger = world.run(&["watch", &run, "--until", "node=deploy", "--timeout", "none"]);
    stranger
        .exited(REFUSED)
        .err_has("deploy")
        .err_has("build")
        .err_has("check");
    assert!(
        machine(&stranger).is_empty(),
        "a refused watch wrote records before refusing:\n{}",
        stranger.stdout
    );

    world.release("check.go");
}

/// A wait for **any** node to settle, past a run that has settled every node it
/// has, is refused as one that could never fire.
///
/// The other half of the line, and the case where refusing costs something: this
/// run would have ended the wait on the condition every wait returns on, and the
/// refusal comes first anyway. A condition that cannot fire is a mistake in the
/// command, and answering it with another condition's status would hide it behind
/// an exit code the caller reads as an answer.
#[test]
fn a_wait_for_any_settlement_past_a_finished_run_could_never_fire_and_is_refused() {
    let world = World::new("watch-all-done");
    let run = running(&world, "watchalldone", vec![agent("build", &[])]);
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // Everything this run will ever settle is ahead of a watch whose cursor is
    // the beginning of its journal, so the condition is answerable — and what
    // answers it is the run settling, which outranks it and ends every wait.
    let from_start = format!("1:{run}:0");
    let first = world.run(&[
        "watch",
        &run,
        "--until",
        "node-settled",
        "--cursor",
        &from_start,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
    ]);
    agreed(&first, "settled", 0);
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    let refused = world.run(&[
        "watch",
        &run,
        "--until",
        "node-settled",
        "--cursor",
        &cursor,
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    refused
        .exited(REFUSED)
        .err_has("would never fire")
        .err_has("build");
    assert!(
        machine(&refused).is_empty(),
        "a refused watch wrote records before refusing:\n{}",
        refused.stdout
    );

    // Given no cursor, the same condition waits for a settlement after the
    // watch armed, which nothing in this finished run will journal — refused
    // too. And the default set, which nobody asked for, is never refused: the
    // run having settled is what a bare watch answers.
    let uncursored = world.run(&[
        "watch",
        &run,
        "--until",
        "node-settled",
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    uncursored
        .exited(REFUSED)
        .err_has("would never fire")
        .err_has("before this watch armed");
    let bare = world.run(&["watch", &run, "--timeout", "none", "--tick-interval", "0"]);
    agreed(&bare, "settled", 0);
}

/// A run whose graph holds nothing refuses a wait for any node to settle, on its
/// own terms.
///
/// The third state a node condition can be in, beside "already" and "never
/// again": there is nothing to settle at all. A graph is emptied by an edit —
/// dropping the last node is an edit nothing refuses — and a wait for a
/// settlement over it would be a wait for a node that does not exist, which on an
/// unbounded timeout is the silence this verb exists to end.
#[test]
fn a_wait_for_any_settlement_on_a_run_holding_no_nodes_could_never_fire() {
    let world = World::new("watch-empty-graph");
    world.script("build.wait", "hold");
    let run = running(&world, "watchemptygraph", vec![agent("build", &[])]);

    // The planner drops the only node this run has, which leaves its graph with
    // nothing in it. The planner's, because removing work from a graph is a
    // decomposition decision this crate refuses the monitor.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "drop", "id": "build", "dependents": "detach"}
            ]})
            .to_string(),
        )
        .exited(0);
    world.until("the graph to be emptied", |world| {
        !world.events_of(&run, "edit-committed").is_empty()
    });

    let refused = world.run(&[
        "watch",
        &run,
        "--until",
        "node-settled",
        "--timeout",
        "none",
        "--tick-interval",
        "0",
    ]);
    refused
        .exited(REFUSED)
        .err_has("would never fire")
        // On its own terms, rather than through the refusal for a run whose
        // every node is `done`: that sentence over an empty graph would be
        // saying that every one of no nodes had settled.
        .err_has("holds no nodes at all")
        .err_lacks("settled `done`");
    assert!(
        machine(&refused).is_empty(),
        "a refused watch wrote records before refusing:\n{}",
        refused.stdout
    );

    world.release("build.go");
}

/// A wait with no bound blocks where `--timeout 0` reads once and returns, and
/// ends on the condition it was given rather than on a clock.
///
/// The two values are the point: `0` keeps exactly the meaning it was published
/// with, and `none` — a value it is spelled differently from — is what a
/// supervisor asks for when it wants to be woken by the run rather than by a
/// number it guessed.
#[test]
fn an_unbounded_wait_blocks_where_a_zero_one_reads_once_and_ends_on_its_condition() {
    use std::io::{BufRead, BufReader, Read};

    let world = World::new("watch-unbounded");
    world.script("build.wait", "hold");
    world.script("keep.wait", "hold");
    // A second node that holds throughout, so the settlement under test is not
    // also the run finishing: the run settling ends every wait, and a journey
    // whose node was the last one would be watching that instead.
    let run = running(
        &world,
        "watchunbounded",
        vec![agent("build", &[]), agent("keep", &[])],
    );

    let once = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
    ]);
    agreed(&once, "elapsed", WATCH_ELAPSED);

    let mut watching = world
        .cmd(&[
            "watch",
            &run,
            "--until",
            "node=build",
            "--timeout",
            "none",
            "--tick-interval",
            "1",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the watch starts");
    let mut records = BufReader::new(
        watching
            .stdout
            .take()
            .expect("the watch writes its machine form to standard output"),
    )
    .lines()
    .map(|line| {
        let line = line.expect("the watch's output reads");
        serde_json::from_str::<Value>(&line)
            .unwrap_or_else(|e| panic!("the watch wrote a line that is not JSON ({e}): {line}"))
    });

    // Two heartbeats: the same command bounded at `0` had already returned by
    // the first of them, so a watch still writing at the second is one the clock
    // is not ending.
    let mut beats = 0;
    while beats < 2 {
        let record = records
            .next()
            .expect("an unbounded watch keeps writing while it waits");
        assert_ne!(
            record["watch"],
            json!("return"),
            "an unbounded wait returned while nothing had happened: {record}"
        );
        if record["watch"] == json!("heartbeat") {
            beats += 1;
        }
    }

    world.release("build.go");

    let after: Vec<Value> = records.collect();
    let mut said = String::new();
    watching
        .stderr
        .take()
        .expect("the watch writes its human form to standard error")
        .read_to_string(&mut said)
        .expect("the human form reads");
    let ended = watching.wait().expect("the watch exits");
    let last = after
        .last()
        .expect("the watch says why it returned")
        .clone();
    assert_eq!(last["watch"], json!("return"), "{last}");
    assert_eq!(last["condition"], json!("node-settled"), "{last}");
    assert_eq!(last["node"], json!("build"), "{last}");
    assert_eq!(ended.code(), Some(NODE_SETTLED), "{last}\n{said}");

    world.release("keep.go");
}

/// The cursor a `monitor` ends on, read off the one resume line it must print as
/// the last line of its stdout.
///
/// Exactly one, and last: a caller resumes by reading the final line, so a second
/// resume line — or anything written after it — is a monitor handing that caller
/// the wrong place to resume from.
fn resume_line(read: &Run) -> String {
    read.exited(0);
    let resumes: Vec<&str> = read
        .stdout
        .lines()
        .filter(|line| line.starts_with("-- cursor "))
        .collect();
    assert_eq!(
        resumes.len(),
        1,
        "`onepipeline {}` did not end on exactly one resume line:\n{}",
        read.args,
        read.stdout
    );
    assert!(
        read.stdout.ends_with(&format!("{}\n", resumes[0])),
        "`onepipeline {}` wrote something after its resume line:\n{}",
        read.args,
        read.stdout
    );
    resumes[0]["-- cursor ".len()..].to_string()
}

/// The event lines a `monitor` rendered: everything between the header and the
/// two `-- ` lines it ends on.
fn monitor_events(read: &Run) -> Vec<String> {
    let mut lines = read.stdout.lines();
    assert_eq!(
        lines.next(),
        Some("Concise graph events; ask the producing library for full detail by stream id."),
        "`onepipeline {}` lost its header:\n{}",
        read.args,
        read.stdout
    );
    lines
        .filter(|line| !line.starts_with("-- "))
        .map(str::to_string)
        .collect()
}

fn byte_of(cursor: &str) -> u64 {
    cursor
        .rsplit_once(':')
        .and_then(|(_, byte)| byte.parse().ok())
        .unwrap_or_else(|| panic!("not a cursor: {cursor}"))
}

/// A `monitor` ends on a cursor, and a `monitor` resumed from it renders what was
/// recorded since and nothing it already rendered — under the default profile,
/// under a named one, and under `--all`.
///
/// This is what lets an observer keep no cursor file of its own: the verb it reads
/// hands back the place to resume from on every pass.
#[test]
fn a_monitor_resumed_from_the_cursor_it_printed_repeats_nothing_and_misses_nothing() {
    let world = World::new("monitor-cursor");
    world.script("build.wait", "hold");
    let run = running(&world, "monitorcursor", vec![agent("build", &[])]);

    let mut said: Vec<String> = Vec::new();
    for selection in [Vec::new(), vec!["--filter", "planner"], vec!["--all"]] {
        let with = |cursor: Option<&str>| {
            let mut argv = vec!["monitor", run.as_str()];
            argv.extend(selection.iter().copied());
            if let Some(cursor) = cursor {
                argv.extend(["--cursor", cursor]);
            }
            world.run(&argv)
        };
        let first = with(None);
        let taken = resume_line(&first);
        assert!(
            taken.starts_with(&format!("1:{run}:")),
            "the cursor does not name the run it was printed for: {taken}"
        );
        for earlier in &said {
            first.out_has(earlier);
        }

        let message = format!("recorded after the cursor, read through {selection:?}");
        world
            .run(&["surface", &run, "--kind", "finding", "--message", &message])
            .exited(0);

        let resumed = with(Some(&taken));
        let next = resume_line(&resumed);
        let rendered_message = format!(
            "message={}",
            serde_json::to_string(&message).expect("the message renders")
        );
        resumed
            .out_has(&rendered_message)
            .out_has(&format!("-- {run}  "));
        for earlier in &said {
            resumed.out_lacks(earlier);
        }
        assert!(
            byte_of(&next) > byte_of(&taken),
            "the cursor did not move past what the resumed monitor rendered: {taken} -> {next}"
        );

        let again = with(Some(&next));
        resume_line(&again);
        again.out_lacks(&rendered_message);
        said.push(rendered_message);
    }

    world.release("build.go");
}

/// The byte a `monitor` ends on is past every finished record — the ones its
/// profile hid included — and short of a record whose writer has not finished it.
///
/// Both halves lose an event if they are wrong. A cursor that stopped at the last
/// record the profile *showed* would re-read the hidden ones for ever, and one
/// that stepped past a half-written record would never come back for it.
#[test]
fn a_monitor_cursor_passes_hidden_records_and_holds_before_an_unfinished_one() {
    let world = World::new("monitor-torn");
    world.script("build.wait", "hold");
    let run = running(&world, "monitortorn", vec![agent("build", &[])]);
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let journal = world.run_file(&run, "events.jsonl");
    let held = || {
        std::fs::metadata(&journal)
            .expect("the journal is there")
            .len()
    };

    // A settled run nothing writes to: the cursor is the whole journal, and a
    // monitor from byte 0 renders exactly what a monitor with no cursor does.
    let whole = world.run(&["monitor", &run]);
    let end = resume_line(&whole);
    assert_eq!(end, format!("1:{run}:{}", held()), "{}", whole.stdout);
    assert!(!monitor_events(&whole).is_empty(), "{}", whole.stdout);
    let from_start = world.run(&["monitor", &run, "--cursor", &format!("1:{run}:0")]);
    assert_eq!(resume_line(&from_start), end);
    assert_eq!(monitor_events(&from_start), monitor_events(&whole));

    // Nothing recorded since: no event, and still the resume line, unmoved.
    let nothing = world.run(&["monitor", &run, "--cursor", &end]);
    assert_eq!(resume_line(&nothing), end);
    assert!(monitor_events(&nothing).is_empty(), "{}", nothing.stdout);
    nothing.out_has(&format!("-- {run}  "));

    // llmlint: ignore-block[tests_mirror_real_usage] the journal is appended to
    // directly because the two records under test are a *sibling's* envelope the
    // planner profile hides and a writer caught halfway through an append — the first
    // is a relay this double does not make on demand, and the second is a moment
    // rather than a command. The run has settled first, so this journey is the only
    // writer, and every `monitor` and `watch` below is a real invocation.
    let settlement: Value = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == json!("node-settled"))
        .expect("a settled run recorded a settlement");
    let mut hidden = settlement.clone();
    hidden["ts"] = json!("2099-01-01T00:00:00.000Z");
    hidden["stream"] = json!("hidden-by-the-planner-profile");
    hidden["source"] = json!("agentgraph");
    append(
        &journal,
        &format!("{}\n", serde_json::to_string(&hidden).expect("renders")),
    );
    let past_hidden = format!("1:{run}:{}", held());
    let mut torn = settlement;
    torn["ts"] = json!("2099-02-02T00:00:00.000Z");
    torn["stream"] = json!("a-writer-caught-halfway");
    let torn = serde_json::to_string(&torn).expect("renders");
    let (opening, rest) = torn.split_at(torn.len() / 2);
    append(&journal, opening);

    // The planner profile hides the sibling's record and nothing is finished past
    // it: no event, and a cursor past the hidden record but short of the torn one.
    for cursor in [None, Some(end.as_str())] {
        let mut argv = vec!["monitor", run.as_str()];
        if let Some(cursor) = cursor {
            argv.extend(["--cursor", cursor]);
        }
        let read = world.run(&argv);
        assert_eq!(resume_line(&read), past_hidden, "{}", read.stdout);
        read.out_lacks("2099-01-01").out_lacks("2099-02-02");
    }
    // The same place under `--all`, which does show the sibling's record.
    let all = world.run(&["monitor", &run, "--all", "--cursor", &end]);
    assert_eq!(resume_line(&all), past_hidden);
    let shown = monitor_events(&all);
    assert_eq!(shown.len(), 1, "{}", all.stdout);
    assert!(shown[0].starts_with("2099-01-01"), "{}", all.stdout);
    all.out_lacks("2099-02-02");

    // Once the writer finishes, the record the cursor held before is rendered.
    append(&journal, &format!("{rest}\n"));
    // llmlint: ignore-end[tests_mirror_real_usage]
    let finished = world.run(&["monitor", &run, "--cursor", &past_hidden]);
    assert_eq!(resume_line(&finished), format!("1:{run}:{}", held()));
    let shown = monitor_events(&finished);
    assert_eq!(shown.len(), 1, "{}", finished.stdout);
    assert!(shown[0].starts_with("2099-02-02"), "{}", finished.stdout);
}

/// A cursor `watch` prints is one `monitor` resumes from, and the other way round:
/// one spelling, one parser, one place in the journal.
#[test]
fn a_cursor_either_verb_prints_is_one_the_other_resumes_from() {
    let world = World::new("monitor-interchange");
    world.script("build.wait", "hold");
    let run = running(&world, "monitorinterchange", vec![agent("build", &[])]);
    world.release("build.go");
    // The driver's exit, not `result.json`: the driver writes that and then
    // journals its `driver-exited`, so a journey going on at `result.json` could
    // read the journal's end once before that record and once after it.
    world.until("the run's driver to exit", |world| {
        !world.events_of(&run, "driver-exited").is_empty()
    });
    let journal = world.run_file(&run, "events.jsonl");

    let watched = world.run(&["watch", &run, "--timeout", "0", "--tick-interval", "0"]);
    agreed(&watched, "settled", 0);
    let from_watch = returned(&watched)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();
    // Over a journal nothing is writing, both verbs name the same place.
    assert_eq!(resume_line(&world.run(&["monitor", &run])), from_watch);

    // llmlint: ignore-block[tests_mirror_real_usage] a record is appended directly so
    // that each verb has exactly one known record past the other's cursor to find; the
    // run has settled, so no verb of this binary would record another, and this
    // journey is the only writer. Both reads are real invocations.
    let settlement: Value = std::fs::read_to_string(&journal)
        .expect("the journal reads")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == json!("node-settled"))
        .expect("a settled run recorded a settlement");
    let record = |ts: &str| {
        let mut appended = settlement.clone();
        appended["ts"] = json!(ts);
        format!("{}\n", serde_json::to_string(&appended).expect("renders"))
    };
    append(&journal, &record("2099-03-03T00:00:00.000Z"));

    // `watch`'s cursor, resumed by `monitor`.
    let monitored = world.run(&["monitor", &run, "--cursor", &from_watch]);
    let from_monitor = resume_line(&monitored);
    let shown = monitor_events(&monitored);
    assert_eq!(shown.len(), 1, "{}", monitored.stdout);
    assert!(shown[0].starts_with("2099-03-03"), "{}", monitored.stdout);

    append(&journal, &record("2099-04-04T00:00:00.000Z"));
    // llmlint: ignore-end[tests_mirror_real_usage]

    // `monitor`'s cursor, resumed by `watch`.
    let resumed = world.run(&[
        "watch",
        &run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &from_monitor,
    ]);
    agreed(&resumed, "settled", 0);
    assert_eq!(emitted(&resumed), vec!["node-settled".to_string()]);
    assert!(resumed.stderr.contains("2099-04-04"), "{}", resumed.stderr);
    assert!(!resumed.stderr.contains("2099-03-03"), "{}", resumed.stderr);
    assert_eq!(
        returned(&resumed)["cursor"].as_str(),
        Some(resume_line(&world.run(&["monitor", &run])).as_str())
    );
}

/// Every cursor `watch` refuses, `monitor` refuses the same way, and before it
/// renders anything: not the header, not an event, not a resume line.
#[test]
fn every_cursor_a_monitor_cannot_place_is_refused_before_it_renders_anything() {
    let world = World::new("monitor-refusals");
    world.script("build.wait", "hold");
    let run = running(&world, "monitorrefusals", vec![agent("build", &[])]);

    let refused = |cursor: &str, reason: &str| {
        for selection in [Vec::new(), vec!["--all"]] {
            let mut argv = vec!["monitor", run.as_str(), "--cursor", cursor];
            argv.extend(selection);
            let read = world.run(&argv);
            read.exited(REFUSED).err_has(reason);
            assert!(
                read.stdout.is_empty(),
                "a refused monitor wrote to stdout:\n{}",
                read.stdout
            );
        }
    };
    for token in [
        "nonsense",
        "2:monitorrefusals:0",
        "1:monitorrefusals:later",
        "1:monitorrefusals:-1",
        "1::0",
        "1:0",
    ] {
        refused(token, "is not a cursor this build reads");
    }
    refused(
        "1:someotherrun:0",
        "was printed by a `watch` or `monitor` of run",
    );
    refused("1:monitorrefusals:99999999", "whose store holds");
    refused("1:monitorrefusals:3", "inside a record");

    world.release("build.go");
}

fn append(journal: &std::path::Path, bytes: &str) {
    std::fs::OpenOptions::new()
        .append(true)
        .open(journal)
        .expect("the journal is appendable")
        .write_all(bytes.as_bytes())
        .expect("the bytes are appended");
}

/// Everything a watch refuses, it refuses **before** it blocks.
///
/// A watch that waited out its whole timeout to report a mistyped profile or a
/// cursor from another run would be worse than the shell loop it replaces, so
/// each of these is given a bound long enough that a command which returned
/// after waiting could not be mistaken for one that refused.
#[test]
fn every_refusal_a_watch_makes_is_made_before_it_blocks() {
    let world = World::new("watch-refusals");
    world.script("build.wait", "hold");
    let run = running(&world, "watchrefusals", vec![agent("build", &[])]);

    // A run this host does not hold, and a profile this run does not have —
    // named the way `monitor` takes it.
    world
        .run(&["watch", "nosuchrun", "--timeout", "600"])
        .exited(REFUSED)
        .err_has("nosuchrun");
    world
        .run(&[
            "watch",
            &run,
            "--filter",
            "nosuchprofile",
            "--timeout",
            "600",
        ])
        .exited(REFUSED)
        .err_has("nosuchprofile");

    // A cursor is external input like any other. Tokens this build cannot read —
    // no separator, a version it does not speak, a byte that is not one, and the
    // pre-run spelling that named a byte without the run it was a byte of.
    for token in [
        "nonsense",
        "2:watchrefusals:0",
        "1:watchrefusals:later",
        "1:watchrefusals:-1",
        "1::0",
        "1:0",
    ] {
        world
            .run(&["watch", &run, "--cursor", token, "--timeout", "600"])
            .exited(REFUSED)
            .err_has("is not a cursor this build reads");
    }
    // Then the three a token can read as and still not be a place in this run:
    // another run's, one past the end of this store — which would otherwise read
    // as a run where nothing was happening — and one that fits but points into
    // the middle of a record rather than after one.
    world
        .run(&[
            "watch",
            &run,
            "--cursor",
            "1:someotherrun:0",
            "--timeout",
            "600",
        ])
        .exited(REFUSED)
        .err_has("was printed by a `watch` or `monitor` of run");
    world
        .run(&[
            "watch",
            &run,
            "--cursor",
            "1:watchrefusals:99999999",
            "--timeout",
            "600",
        ])
        .exited(REFUSED)
        .err_has("whose store holds");
    world
        .run(&[
            "watch",
            &run,
            "--cursor",
            "1:watchrefusals:3",
            "--timeout",
            "600",
        ])
        .exited(REFUSED)
        .err_has("inside a record");
    // And a wait no clock can reach is a value to refuse, not a process to abort.
    world
        .run(&["watch", &run, "--timeout", &u64::MAX.to_string()])
        .exited(REFUSED)
        .err_has("this host's clock");
    // A wait that is neither a number of seconds nor the word for no bound at
    // all, refused naming both of the values that are not simply seconds.
    world
        .run(&["watch", &run, "--timeout", "later"])
        .exited(USAGE_ERROR)
        .err_has("is not a wait this verb can take")
        .err_has("reads the run once and returns")
        .err_has("none");

    // The two clocks are on two verbs and neither takes the other's flag: this
    // stream's interval, and the pacemaker cadence a launch sets.
    world
        .run(&["watch", &run, "--heartbeat-interval", "5"])
        .exited(USAGE_ERROR)
        .err_has("--heartbeat-interval");
    let path = world.plan(
        "unstarted",
        &plan_of("unstarted", vec![agent("build", &[])]),
    );
    world
        .run(&["start", &path, "--tick-interval", "5"])
        .exited(USAGE_ERROR)
        .err_has("--tick-interval");
    // A condition the verb does not offer is refused naming the ones it does.
    world
        .run(&["watch", &run, "--until", "whenever", "--timeout", "600"])
        .exited(USAGE_ERROR)
        .err_has("surface");

    world.release("build.go");
}

/// One frame a watch wrote: its machine record as the bytes it printed, and
/// the human line beside it.
type Frame = (String, String);

/// Pair a watch's machine records with the human lines it wrote beside them,
/// one for one, as `say` writes them.
///
/// An elapsed ending's human form is its ending line and the summary lines
/// indented beneath it, so an indented line belongs to the line before it.
fn framed(watched: &Run, human: &str) -> Vec<Frame> {
    let records: Vec<String> = watched.stdout.lines().map(str::to_string).collect();
    let mut lines: Vec<String> = Vec::new();
    for line in human.lines() {
        match lines.last_mut() {
            Some(last) if line.starts_with("   ") => {
                last.push('\n');
                last.push_str(line);
            }
            _ => lines.push(line.to_string()),
        }
    }
    assert_eq!(
        records.len(),
        lines.len(),
        "`{}` did not write one human line per machine record:\n--- stdout ---\n{}\n--- human ---\n{human}",
        watched.args,
        watched.stdout
    );
    records.into_iter().zip(lines).collect()
}

fn parsed(line: &str) -> Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("not a JSON record ({e}): {line}"))
}

/// A return record's bytes with every age — the unread age and an elapsed
/// summary's, each a function of when it was read, not of what — written as a
/// placeholder.
fn ageless(line: &str) -> String {
    let mut line = line.to_string();
    for age in [
        "\"oldest_seconds\":",
        "\"last_progress_seconds\":",
        "\"waited_seconds\":",
    ] {
        let mut from = 0;
        while let Some(at) = line[from..].find(age).map(|at| from + at + age.len()) {
            let digits = line[at..].bytes().take_while(u8::is_ascii_digit).count();
            line = format!("{}<age>{}", &line[..at], &line[at + digits..]);
            from = at;
        }
    }
    line
}

/// A human ending with the durations its summary lines state — functions of
/// when it was read — written as a placeholder, and its ending line as it is.
fn timeless(human: &str) -> String {
    let mut lines = human.lines();
    let ending = lines.next().unwrap_or_default().to_string();
    lines.fold(ending, |text, line| {
        let mut out = String::new();
        let mut in_digits = false;
        for c in line.chars() {
            match (c.is_ascii_digit(), in_digits) {
                (true, false) => out.push('#'),
                (false, _) => out.push(c),
                _ => {}
            }
            in_digits = c.is_ascii_digit();
        }
        format!("{text}\n{out}")
    })
}

/// The byte a cursor token names.
fn cursor_byte(token: &str) -> u64 {
    token
        .rsplit(':')
        .next()
        .and_then(|at| at.parse().ok())
        .unwrap_or_else(|| panic!("`{token}` is not a cursor"))
}

/// The events a watch prints of the run, each with its human line — read once,
/// without the log, from `cursor` or, with none, from the run's start.
fn events_since(world: &World, run: &str, cursor: Option<&str>) -> Vec<Frame> {
    // The whole run is read from its first byte: a watch given no cursor starts
    // where the run's checkpoint stops.
    let from_the_start = format!("1:{run}:0");
    let cursor = cursor.unwrap_or(&from_the_start);
    let args = vec![
        "watch",
        run,
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        cursor,
    ];
    let resumed = world.run(&args);
    assert!(
        resumed.code != REFUSED && resumed.code != USAGE_ERROR,
        "`{}` was refused: {}",
        resumed.args,
        resumed.stderr
    );
    let mut frames = framed(&resumed, &resumed.stderr);
    frames.pop();
    frames
}

/// Run one watch twice — as it always ran, then with `--log` — and hold the two
/// to one answer: the same exit status and the same standard output, nothing on
/// standard error, and the human lines appended to the log after whatever it
/// held already.
///
/// "The same standard output" is read against what the verb itself prints of
/// the whole run rather than byte for byte, because the run is live between the
/// two: each watch reads from wherever the run stood when it started and returns
/// wherever it stood when its condition fired, so the second can print an event
/// the first never reached, and returns at a later cursor. So the events each
/// printed must be one unbroken stretch, byte for byte and with the same human
/// lines, of what a watch reading the run from its start prints afterwards; what
/// the later one printed past the earlier one's end must be exactly what a watch
/// resumed from the earlier one's cursor prints; resuming from the later one's
/// cursor must print none of what it already did; and the return records must
/// agree byte for byte in everything but the cursor and the unread age, which
/// are functions of when each one read.
///
/// Answers the watch without the log, so the caller's assertions about the
/// human form read the lines it wrote to standard error.
fn logged_alike(world: &World, args: &[&str], log: &std::path::Path) -> Run {
    let plain = world.run(&[&["watch"], args].concat());
    let before = std::fs::read_to_string(log).unwrap_or_default();
    let path = log.display().to_string();
    let logged = world.run(&[&["watch"], args, &["--log", &path]].concat());
    assert_eq!(
        logged.code, plain.code,
        "`{}` exited differently from the same watch without the log",
        logged.args
    );
    assert_eq!(
        logged.stderr, "",
        "`{}` still wrote to standard error",
        logged.args
    );
    let after = std::fs::read_to_string(log).expect("the log reads");
    let appended = after.strip_prefix(&before).unwrap_or_else(|| {
        panic!(
            "`{}` did not append to what the log held:\n--- before ---\n{before}\n--- after ---\n{after}",
            logged.args
        )
    });

    let differ = |what: &str| {
        format!(
            "`{}` wrote a different machine form from the same watch without the log — {what}:\n--- logged ---\n{}\n--- plain ---\n{}",
            logged.args, logged.stdout, plain.stdout
        )
    };
    let mut plain_frames = framed(&plain, &plain.stderr);
    let mut logged_frames = framed(&logged, appended);
    let (plain_end, logged_end) = (
        plain_frames.pop().expect("a watch ends on a return"),
        logged_frames.pop().expect("a watch ends on a return"),
    );
    let run = parsed(&plain_end.0)["run_id"]
        .as_str()
        .expect("a return names its run")
        .to_string();
    let run = run.as_str();

    // Each watch's events are one unbroken stretch of what the verb prints of
    // the whole run.
    let whole = events_since(world, run, None);
    let stretch = |frames: &[Frame]| -> std::ops::Range<usize> {
        let from = frames.first().map_or(0, |first| {
            whole
                .iter()
                .position(|frame| frame == first)
                .unwrap_or_else(|| {
                    panic!(
                        "{}",
                        differ(&format!("`{}` is no event of the run", first.0))
                    )
                })
        });
        assert_eq!(
            whole.get(from..from + frames.len()),
            Some(frames),
            "{}",
            differ("its events are not one stretch of what a watch of the whole run prints")
        );
        from..from + frames.len()
    };
    let plain_at = stretch(&plain_frames);
    let logged_at = stretch(&logged_frames);

    // The return: the same answer, at a cursor each resume confirms.
    let unplaced = |(line, human): &Frame| {
        let cursor = parsed(line)["cursor"]
            .as_str()
            .expect("a return carries a cursor")
            .to_string();
        (
            ageless(&line.replace(&cursor, "<cursor>")),
            timeless(&human.replace(&cursor, "<cursor>")),
            cursor,
        )
    };
    let (plain_return, plain_line, plain_cursor) = unplaced(&plain_end);
    let (logged_return, logged_line, logged_cursor) = unplaced(&logged_end);
    assert_eq!(
        logged_return,
        plain_return,
        "{}",
        differ("the return record")
    );
    assert_eq!(logged_line, plain_line, "{}", differ("the ending line"));

    // Past the earlier return, the later watch printed exactly what a watch
    // resumed from the earlier cursor prints first; and a watch resumed from the
    // later cursor prints what follows that, and none of it again.
    let (earlier, later) = if cursor_byte(&logged_cursor) >= cursor_byte(&plain_cursor) {
        ((&plain_cursor, plain_at), (&logged_cursor, logged_at))
    } else {
        ((&logged_cursor, logged_at), (&plain_cursor, plain_at))
    };
    let past = &whole[earlier.1.end.max(later.1.start)..later.1.end];
    let since_earlier = events_since(world, run, Some(earlier.0));
    assert_eq!(
        since_earlier.get(..past.len()),
        Some(past),
        "{}",
        differ(&format!(
            "past `{}`, other than a watch resumed from it prints",
            earlier.0
        ))
    );
    let since_later = events_since(world, run, Some(later.0));
    assert_eq!(
        since_later.get(..since_earlier.len() - past.len()),
        Some(&since_earlier[past.len()..]),
        "{}",
        differ(&format!("`{}` is not where it stopped reading", later.0))
    );
    plain
}

/// `--log PATH` moves the human lines into a file and changes nothing else, on
/// every ending a watch returns on without the run moving under it: the status,
/// the machine form and the ending line with its cursor — and an elapsed one's
/// summary lines — are each what the same watch without the flag gives. The two
/// endings that need the run to move while the watch waits, `nothing-driving`
/// and `run-changed`, are driven by journeys of their own below; one watch run
/// twice cannot be handed the same move twice.
///
/// A supervisor used to get this with a shell redirect, which no allowlist can
/// approve as one simple command.
#[test]
fn a_logged_watch_answers_every_ending_as_an_unlogged_one_does() {
    let world = World::new("watch-logged-endings");
    let log = world.root.join("endings.log");

    // Node `build` has settled and `check` is held. From the journal's start,
    // so `build`'s settlement is past the cursor and answers the condition.
    let run = settling_run(&world, "watchlogged");
    let from_start = format!("1:{run}:0");
    agreed(
        &logged_alike(
            &world,
            &[
                &run,
                "--until",
                "node-settled",
                "--cursor",
                &from_start,
                "--timeout",
                "30",
                "--tick-interval",
                "0",
            ],
            &log,
        ),
        "node-settled",
        NODE_SETTLED,
    );
    agreed(
        &logged_alike(
            &world,
            &[
                &run,
                "--until",
                "node=check",
                "--timeout",
                "0",
                "--tick-interval",
                "0",
            ],
            &log,
        ),
        "elapsed",
        WATCH_ELAPSED,
    );
    world.release("check.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    agreed(
        &logged_alike(
            &world,
            &[&run, "--timeout", "30", "--tick-interval", "0"],
            &log,
        ),
        "settled",
        0,
    );

    // A blocking surface, raised through the host's channel server as the
    // journey above raises one.
    world.script("gate.wait", "hold");
    let gated = running(&world, "watchloggedgate", vec![agent("gate", &[])]);
    let mut serving = world
        .host_channel(&gated)
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"logged, not printed","blocking":true,"node":"gate"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");
    world.until("the blocking surface to reach the planner", |world| {
        world
            .queued_surfaces(&gated)
            .iter()
            .any(|surface| surface["blocking"] == json!(true))
    });
    agreed(
        &logged_alike(
            &world,
            &[&gated, "--timeout", "30", "--tick-interval", "0"],
            &log,
        ),
        "surface-waiting",
        SURFACE_WAITING,
    );
    drop(stdin);
    ended(serving);
    world.release("gate.go");

    // A run nothing is driving, which a watch waits on rather than returning
    // at once: the one node fails, and the wait runs out with its summary.
    world.script("lone.fail", "1");
    let undriven = "watchloggedundriven";
    let path = world.plan(undriven, &plan_of(undriven, vec![agent("lone", &[])]));
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the run to stop being driven", |world| {
        world
            .run(&["status", undriven, "--json"])
            .stdout
            .contains("\"driven\":false")
    });
    let waited = logged_alike(
        &world,
        &[undriven, "--timeout", "1", "--tick-interval", "0"],
        &log,
    );
    agreed(&waited, "elapsed", WATCH_ELAPSED);
    assert!(
        returned(&waited)["summary"].is_object(),
        "an elapsed return carried no summary: {}",
        waited.stdout
    );
}

/// The log is appended to and never truncated — a watch re-armed from the last
/// one's cursor goes on writing the same file — and a line is in the file, for
/// anyone reading it, while the watch that wrote it is still blocked.
#[test]
fn a_logged_watch_appends_across_a_resume_and_each_line_is_readable_as_it_is_written() {
    use std::io::Read;

    let world = World::new("watch-logged-resume");
    world.script("build.wait", "hold");
    let run = running(&world, "watchloggedresume", vec![agent("build", &[])]);
    let log = world.root.join("resume.log");
    let path = log.display().to_string();
    std::fs::write(&log, "a line written before any watch\n").expect("the log is seeded");

    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the first thing",
        ])
        .exited(0);
    let first = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--log",
        &path,
    ]);
    first.exited(WATCH_ELAPSED);
    assert_eq!(first.stderr, "", "{}", first.args);
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("a watch prints a cursor on exit")
        .to_string();

    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the second thing",
        ])
        .exited(0);
    let second = world.run(&[
        "watch",
        &run,
        "--until",
        "settled",
        "--timeout",
        "0",
        "--tick-interval",
        "0",
        "--cursor",
        &cursor,
        "--log",
        &path,
    ]);
    second.exited(WATCH_ELAPSED);
    assert_eq!(second.stderr, "", "{}", second.args);

    let logged = std::fs::read_to_string(&log).expect("the log reads");
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(
        lines.first(),
        Some(&"a line written before any watch"),
        "the log was truncated:\n{logged}"
    );
    let at = |needle: &str| {
        lines
            .iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("the log carries no line with `{needle}`:\n{logged}"))
    };
    let first_ending = format!("cursor {cursor}");
    assert!(
        at("the first thing") < at(&first_ending) && at(&first_ending) < at("the second thing"),
        "the resumed watch's lines are not after the first watch's:\n{logged}"
    );
    assert_eq!(
        logged.matches("the first thing").count(),
        1,
        "the resumed watch repeated what the first had logged:\n{logged}"
    );
    // The last line a watch writes that is not one of an elapsed ending's
    // summary lines, which are indented beneath it.
    assert!(
        lines
            .iter()
            .rev()
            .find(|line| !line.starts_with("   "))
            .is_some_and(|line| line.starts_with("-- watch ")),
        "the log does not end on the resumed watch's ending line:\n{logged}"
    );
    assert!(
        logged.contains("   last progress: "),
        "an elapsed watch's summary did not reach the log:\n{logged}"
    );

    // Live: a heartbeat is only written after an interval in which nothing
    // happened, so reading one in the file while the process has not exited is
    // a line readable while the watch is still blocked.
    let already = logged.len();
    let mut watching = world
        .cmd(&[
            "watch",
            &run,
            "--until",
            "settled",
            "--timeout",
            "600",
            "--tick-interval",
            "1",
            "--log",
            &path,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the watch starts");
    world.until("a heartbeat to reach the log", |_| {
        std::fs::read_to_string(&log)
            .is_ok_and(|text| text[already..].contains(&format!("-- watching {run}")))
    });
    assert!(
        watching
            .try_wait()
            .expect("the watch is asked after")
            .is_none(),
        "the watch had already returned when its heartbeat was read"
    );
    world.release("build.go");
    let status = watching.wait().expect("the watch exits");
    let mut said = String::new();
    watching
        .stderr
        .take()
        .expect("stderr is piped")
        .read_to_string(&mut said)
        .expect("stderr reads");
    assert_eq!(status.code(), Some(0), "{said}");
    assert_eq!(said, "", "a logged watch wrote to standard error");
    let logged = std::fs::read_to_string(&log).expect("the log reads");
    assert!(
        logged
            .lines()
            .last()
            .is_some_and(|line| line.contains(" settled ")),
        "the live watch's ending line is not the log's last:\n{logged}"
    );
}

/// A log that cannot be opened for appending is refused before anything waits,
/// naming the path, with the refusal status every other refusal of this verb
/// exits with.
#[test]
fn a_log_that_cannot_be_opened_is_refused_before_the_wait() {
    let world = World::new("watch-log-unopenable");
    world.script("build.wait", "hold");
    let run = running(&world, "watchlogunopenable", vec![agent("build", &[])]);

    let missing = world.root.join("no-such-directory").join("watch.log");
    for log in [missing, world.root.clone()] {
        let path = log.display().to_string();
        let started = std::time::Instant::now();
        // Ten minutes, with nothing to end it sooner: a command that returns at
        // all returned on the refusal.
        let refused = world.run(&[
            "watch",
            &run,
            "--timeout",
            "600",
            "--tick-interval",
            "1",
            "--log",
            &path,
        ]);
        refused.exited(REFUSED);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "`{}` waited before refusing",
            refused.args
        );
        refused.err_has(&path);
        assert_eq!(refused.stdout, "", "`{}` wrote a record", refused.args);
    }

    world.release("build.go");
}

/// A log that stops taking writes part-way through a watch ends it as a broken
/// standard error does: the refusal status, naming what could not be written,
/// and no record on standard output that the status contradicts.
///
/// `/dev/full` opens for appending and refuses every write, so the refusal is
/// the first line the wait has to say rather than the opening of the file.
#[cfg(target_os = "linux")]
#[test]
fn a_log_that_stops_taking_writes_ends_the_watch_as_a_broken_stream_does() {
    let world = World::new("watch-log-full");
    world.script("build.wait", "hold");
    let run = running(&world, "watchlogfull", vec![agent("build", &[])]);

    // The wait is ten minutes and the heartbeat one second, so a command that
    // returns at all returned because the heartbeat could not be written.
    let full = world.run(&[
        "watch",
        &run,
        "--timeout",
        "600",
        "--tick-interval",
        "1",
        "--log",
        "/dev/full",
    ]);
    full.exited(REFUSED);
    full.err_has("could not write to /dev/full");
    assert_eq!(
        full.stdout.trim(),
        "",
        "the watch left an outcome on stdout that its exit status contradicts"
    );

    world.release("build.go");
}

/// Raise a surface through the channel's own `surface` verb.
fn surfaced(world: &World, run: &str, kind: &str, message: &str) {
    world
        .run(&["surface", run, "--kind", kind, "--message", message])
        .exited(0);
}

/// Every surface `next` hands out until it has none left, as it handed each out.
fn drained_surfaces(world: &World, run: &str) -> Vec<Value> {
    let mut read = Vec::new();
    for _ in 0..64 {
        let next = world.run(&["next", run]);
        next.exited(0);
        let answer = next.json();
        match answer["surface"].is_object() {
            true => read.push(answer["surface"].clone()),
            false => return read,
        }
    }
    panic!("`next` never ran out of surfaces: {read:?}");
}

/// [`drained_surfaces`], as the messages it handed out.
fn drained(world: &World, run: &str) -> Vec<String> {
    drained_surfaces(world, run)
        .iter()
        .map(|surface| {
            surface["message"]
                .as_str()
                .expect("a surface carries its message")
                .to_string()
        })
        .collect()
}

/// A watch spawned to wait, and the moment it armed on the run.
fn armed_watch(
    world: &World,
    run: &str,
    args: &[&str],
) -> onepipeline_testfakes::profile::process::Child {
    armed_watch_with(world, run, args, &[])
}

/// [`armed_watch`], with `env` set on the watch's own process.
fn armed_watch_with(
    world: &World,
    run: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> onepipeline_testfakes::profile::process::Child {
    let before = armed(world, run);
    let mut argv = vec!["watch", run];
    argv.extend_from_slice(args);
    let mut command = world.cmd(&argv);
    for (key, value) in env {
        command.env(key, value);
    }
    let child = command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the watch starts");
    world.until("the watch to arm", |world| armed(world, run) > before);
    child
}

/// What a spawned watch returned: its status and its last machine record.
fn finished(child: onepipeline_testfakes::profile::process::Child) -> (i32, Value, String) {
    let output = child.wait_with_output().expect("the watch exits");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let last: Value = serde_json::from_str(
        stdout
            .lines()
            .last()
            .unwrap_or_else(|| panic!("the watch wrote nothing:\n{stderr}")),
    )
    .unwrap_or_else(|e| panic!("the watch's last line is not JSON ({e}):\n{stdout}"));
    assert_eq!(last["watch"], json!("return"), "{last}");
    assert_eq!(
        last["exit"],
        json!(output.status.code().expect("the watch exited")),
        "{last}"
    );
    (
        output.status.code().expect("the watch exited"),
        last,
        stderr,
    )
}

/// A default watch ends `surface-waiting` on a planner surface nobody has read —
/// one already unread when it armed, and one raised while it waits — whatever
/// kind it is and whoever raised it, with `blocking` false for a report; with
/// several queued, one return reports them all, and the watch consumes none of
/// them, so `next` still hands out every one. Once `next` has, a watch no longer
/// ends on them.
#[test]
fn a_default_watch_ends_on_every_unread_surface_and_consumes_none_of_them() {
    let world = World::new("watch-wake-unread");
    world.script("build.wait", "hold");
    let run = running(&world, "watchwakeunread", vec![agent("build", &[])]);

    // Already unread when the watch arms.
    surfaced(&world, &run, "finding", "raised before anybody watched");
    let first = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&first, "surface-waiting", SURFACE_WAITING);
    let last = returned(&first);
    assert_eq!(last["blocking"], json!(false), "{last}");
    assert_eq!(last["unread"]["count"], json!(1), "{last}");
    assert!(last.get("summary").is_none(), "{last}");

    // Several, of kinds nothing in the engine knows, all reported by one return.
    for (kind, message) in [
        ("deploy-note", "a kind the engine never raises"),
        ("x9", "another stranger's word"),
    ] {
        surfaced(&world, &run, kind, message);
    }
    let several = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&several, "surface-waiting", SURFACE_WAITING);
    let last = returned(&several);
    assert_eq!(last["unread"]["count"], json!(3), "{last}");
    assert_eq!(last["blocking"], json!(false), "{last}");

    // Two watches later, `next` still hands out every surface either reported.
    let mut read = drained(&world, &run);
    read.sort();
    assert_eq!(
        read,
        vec![
            "a kind the engine never raises",
            "another stranger's word",
            "raised before anybody watched",
        ],
        "a watch consumed or dropped a surface it reported"
    );

    // Consumed, a report no longer ends a wait.
    let quiet = world.run(&["watch", &run, "--timeout", "2", "--tick-interval", "0"]);
    agreed(&quiet, "elapsed", WATCH_ELAPSED);

    // And one raised while a default watch waits ends it.
    let watching = armed_watch(&world, &run, &["--timeout", "60", "--tick-interval", "0"]);
    surfaced(&world, &run, "finding", "raised while the watch waited");
    let (code, last, _) = finished(watching);
    assert_eq!(code, SURFACE_WAITING, "{last}");
    assert_eq!(last["blocking"], json!(false), "{last}");

    world.release("build.go");
}

/// An abandoned blocking surface ends a watch while `next` has not consumed it,
/// with `blocking` true, and stops ending one once it has; an unanswered,
/// non-abandoned blocking surface `next` handed out still ends every watch.
#[test]
fn a_blocking_surface_ends_a_watch_read_or_not_until_it_is_abandoned_and_read() {
    let world = World::new("watch-wake-blocking").on_journey_clock();
    world.script("build.wait", "hold");
    let run = running(&world, "watchwakeblocking", vec![agent("build", &[])]);

    // A question whose asker gave up waiting: raised blocking, and abandoned
    // when its one-second window closed unanswered.
    let mut asking = world.cmd(&["ask", "--timeout", "1", "which base should build use?"]);
    asking.env("ONEPIPELINE_RUN_ID", &run);
    world.run_on(asking, "ask with a one-second window");

    let unread = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&unread, "surface-waiting", SURFACE_WAITING);
    assert_eq!(returned(&unread)["blocking"], json!(true));

    // What `next` hands out is that question, blocking and abandoned — which is
    // the surface the watch above ended on.
    let read = drained_surfaces(&world, &run);
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0]["message"], json!("which base should build use?"));
    assert_eq!(read[0]["blocking"], json!(true), "{}", read[0]);
    assert_eq!(read[0]["abandoned"], json!(true), "{}", read[0]);
    // Its window passes on the journey's clock, which is moved through it: what ends this
    // watch is the window it scheduled, not the question it has read.
    let window = world.clock().passing(&["wait:watch"]);
    let read = world.run(&["watch", &run, "--timeout", "2", "--tick-interval", "0"]);
    drop(window);
    agreed(&read, "elapsed", WATCH_ELAPSED);
    assert_eq!(
        world.clock().last_for("wait:watch").ms,
        2_000,
        "the watch did not wait the two seconds it was given"
    );

    // A blocking question whose asker is still waiting, handed out by `next`
    // and not answered: it still ends a watch, read or not.
    let mut serving = world
        .host_channel(&run)
        // Long enough to outlast the reads below, which is all this question
        // has to do; the journey answers it once they are done.
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "15")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"the gate refused; retry?","blocking":true,"node":"build"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");
    world.until("the question to reach the planner", |world| {
        world
            .queued_surfaces(&run)
            .iter()
            .any(|surface| surface["kind"] == json!("blocker"))
    });
    assert!(
        drained(&world, &run).contains(&"the gate refused; retry?".to_string()),
        "`next` never handed out the question"
    );
    let pending = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&pending, "surface-waiting", SURFACE_WAITING);
    let last = returned(&pending);
    assert_eq!(last["blocking"], json!(true), "{last}");
    assert_eq!(last["unread"]["count"], json!(0), "{last}");

    // Answered, as a planner would, so its asker is not left to sit out its window.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"completion": false, "message": "retry", "reason": "answered"}).to_string(),
        )
        .exited(0);
    drop(stdin);
    ended(serving);
    world.release("build.go");
}

/// A watch given no cursor wakes on a settlement journalled after it armed and
/// on none before; a node that settled before it armed and can settle again is
/// accepted and waited on; a cursored watch still answers a settlement past its
/// cursor at once.
#[test]
fn an_uncursored_watch_counts_only_settlements_after_it_armed() {
    let world = World::new("watch-wake-settled");
    world.script("keep.wait", "hold");
    // Held to the end, so no settlement below is also the run completing —
    // which outranks a settlement and would answer every watch instead.
    world.script("anchor.wait", "hold");
    // `later` holds its turn open and ends when it is asked to, so a cancel
    // settles it `cancelled` — a settlement before any watch armed, of a node a
    // requeue dispatches again under the same id.
    world.script("later.turn-open", "");
    world.script("later.wait", "hold");
    world.script("later.stops-when-interrupted", "");
    let run = "watchwakesettled";
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![
                agent("build", &[]),
                agent("keep", &[]),
                agent("later", &[]),
                agent("anchor", &[]),
            ],
        ),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    let settled = |world: &World, node: &str| {
        world
            .events_of(run, "node-settled")
            .iter()
            .filter(|event| event["labels"]["node"] == json!(node))
            .count()
    };
    world.until("build to settle and later's turn to open", |world| {
        settled(world, "build") == 1
            && world
                .events_of(run, "turn-started")
                .iter()
                .any(|event| event["labels"]["node"] == json!("later"))
    });
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "cancel", "id": "later"}]}).to_string(),
        )
        .exited(0);
    world.until("later to settle cancelled", |world| {
        settled(world, "later") == 1
    });
    // The cancel reached `later` as a redirection its double keeps on disk, and
    // a held dispatch ends on that file as it would on its release. Left there,
    // the requeued dispatch below would pass its hold at once and race `keep`
    // to the default watch; removed, it holds until `later.go`.
    world.unscript("later.redirect");
    // The cancellation's own report, read, so what follows is about
    // settlements alone.
    assert!(
        !drained(&world, run).is_empty(),
        "the cancel reported nothing"
    );

    // The run holds earlier settlements, and a default watch does not end on
    // them — it waits. (It prints the records past the run's checkpoint, which
    // may or may not reach back to them.)
    let bare = world.run(&["watch", run, "--timeout", "2", "--tick-interval", "0"]);
    agreed(&bare, "elapsed", WATCH_ELAPSED);

    // `later` settled before arming, and is accepted and waited on rather than
    // answered by that settlement.
    let named = world.run(&[
        "watch",
        run,
        "--until",
        "node=later",
        "--timeout",
        "2",
        "--tick-interval",
        "0",
    ]);
    agreed(&named, "elapsed", WATCH_ELAPSED);

    // A cursored watch keeps the rule it had: from the journal's start, `build`
    // settled past its cursor, and answers it at once.
    let from_start = format!("1:{run}:0");
    let cursored = world.run(&[
        "watch",
        run,
        "--until",
        "node=build",
        "--cursor",
        &from_start,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&cursored, "node-settled", NODE_SETTLED);
    assert_eq!(returned(&cursored)["node"], json!("build"));

    let for_later = armed_watch(
        &world,
        run,
        &[
            "--until",
            "node=later",
            "--timeout",
            "120",
            "--tick-interval",
            "0",
        ],
    );
    let default = armed_watch(&world, run, &["--timeout", "120", "--tick-interval", "0"]);
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "requeue", "id": "later"}]}).to_string(),
        )
        .exited(0);
    world.release("keep.go");
    // A bare watch wakes on the first settlement after it armed, `keep`'s; the
    // one told to wait for `later` passes over it and wakes on `later`'s own.
    let (code, last, said) = finished(default);
    assert_eq!(code, NODE_SETTLED, "{last}\n{said}");
    assert_eq!(last["node"], json!("keep"), "{last}");
    world.until("later to be dispatched again", |world| {
        world
            .events_of(run, "node-dispatched")
            .iter()
            .filter(|event| event["labels"]["node"] == json!("later"))
            .count()
            == 2
    });
    world.release("later.go");
    let (code, last, said) = finished(for_later);
    assert_eq!(code, NODE_SETTLED, "{last}\n{said}");
    assert_eq!(last["node"], json!("later"), "{last}");
    world.release("anchor.go");
}

/// An explicit `--until` replaces the default set rather than adding to it: a
/// watch told only `node=<ID>` runs past an unread surface and another node
/// settling to its deadline.
#[test]
fn an_explicit_condition_replaces_the_default_set() {
    let world = World::new("watch-wake-explicit");
    world.script("build.wait", "hold");
    world.script("keep.wait", "hold");
    let run = running(
        &world,
        "watchwakeexplicit",
        vec![agent("build", &[]), agent("keep", &[])],
    );
    let watching = armed_watch(
        &world,
        &run,
        &[
            "--until",
            "node=keep",
            "--timeout",
            "4",
            "--tick-interval",
            "0",
        ],
    );
    surfaced(
        &world,
        &run,
        "finding",
        "unread, and not what this watch waits for",
    );
    world.release("build.go");
    world.until("build to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == json!("build"))
    });
    let (code, last, _) = finished(watching);
    assert_eq!(code, WATCH_ELAPSED, "{last}");
    assert_eq!(last["condition"], json!("elapsed"), "{last}");

    // The help names the default set a bare watch gets.
    let help = world.run(&["watch", "--help"]);
    help.exited(0)
        .out_has("Given none, the wait returns on `surface` and `node-settled`");

    world.release("keep.go");
}

/// A run nothing is driving, as the failing lone node leaves one.
fn undriven(world: &World, run: &str) {
    world.script("build.fail", "1");
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the run to stop being driven", |world| {
        world
            .run(&["status", run, "--json"])
            .stdout
            .contains("\"driven\":false")
    });
}

/// The length of one of the run's own files, or nothing for one not there.
fn length(world: &World, run: &str, file: &str) -> u64 {
    std::fs::metadata(world.run_file(run, file)).map_or(0, |meta| meta.len())
}

/// A watch armed on a run nothing is driving waits for somebody to act on it,
/// and ends `run-changed` when the run moves with nothing else firing: a reply
/// landing in its channel's reply queue, a planner edit appended to its journal,
/// and its launch record being rewritten, as `adopt` rewrites it. Each of the
/// three is also held, one file at a time, by the fingerprint's own unit test in
/// `src/watch.rs`, since no verb writes one of them and nothing else. A queued surface is
/// answered as the surface it is. A run whose graph is complete still ends
/// `settled` at once.
#[test]
fn a_watch_armed_on_a_run_nothing_is_driving_ends_when_the_run_moves() {
    let world = World::new("watch-wake-undriven");
    let default = ["--timeout", "120", "--tick-interval", "0"];

    // A driver that died holding a dispatch open, which is a run nothing is
    // driving with work still in flight. A verdict for the next listener lands in
    // the channel's reply queue — a record that is not a surface — and the run
    // journals that it was replied to. A live driver that has merely gone quiet
    // is `PARKED`, still driven, and is
    // `a_driver_that_goes_quiet_during_the_wait_does_not_end_it_nothing_driving`.
    world.script("hold.wait", "hold");
    let orphaned = running(&world, "watchwakeorphaned", vec![agent("hold", &[])]);
    crate::harness::end_driver(&world, &orphaned);
    let replies = length(&world, &orphaned, "channel/replies.jsonl");
    let watching = armed_watch(&world, &orphaned, &default);
    world
        .run_with_stdin(
            &["reply", &orphaned],
            r#"{"message": "carry on when you can"}"#,
        )
        .exited(0);
    let (code, last, said) = finished(watching);
    assert_eq!(code, RUN_CHANGED, "{last}\n{said}");
    assert_eq!(last["condition"], json!("run-changed"), "{last}");
    assert!(last.get("summary").is_none(), "{last}");
    assert!(said.contains("run-changed"), "{said}");
    assert!(
        length(&world, &orphaned, "channel/replies.jsonl") > replies,
        "the reply queue did not move, so this was not the move under test"
    );
    world.release("hold.go");

    // A driver that failed its one node and exited.
    let run = "watchwakeundriven";
    undriven(&world, run);

    // A planner edit applied locally: a record appended to the journal.
    let journal = length(&world, run, "events.jsonl");
    let watching = armed_watch(&world, run, &default);
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                       "task": "## What\nsweep\n\n## Acceptance criteria\n- It is done."}}
            ]})
            .to_string(),
        )
        .exited(0);
    let (code, last, said) = finished(watching);
    assert_eq!(code, RUN_CHANGED, "{last}\n{said}");
    assert!(length(&world, run, "events.jsonl") > journal);

    // A surface is answered as a surface, not as the run changing.
    let watching = armed_watch(&world, run, &default);
    surfaced(&world, run, "finding", "raised on a run nobody drives");
    let (code, last, said) = finished(watching);
    assert_eq!(code, SURFACE_WAITING, "{last}\n{said}");
    assert_eq!(drained(&world, run), vec!["raised on a run nobody drives"]);

    // Adoption rewrites the launch record, and ends the wait the same way. The
    // driver it retains dispatches the node the edit above added, and that node
    // is held until the watch has returned: a settlement outranks the run
    // moving, so one landing before the watch reads the rewrite ends it
    // `node-settled` instead, which is a different journey.
    world.script("extra.wait", "hold");
    let launch = std::fs::read_to_string(world.run_file(run, "launch.json"))
        .expect("the launch record reads");
    let watching = armed_watch(&world, run, &default);
    world.run(&["adopt", run, "--detach"]).exited(0);
    let (code, last, said) = finished(watching);
    world.release("extra.go");
    assert_eq!(code, RUN_CHANGED, "{last}\n{said}");
    assert_ne!(
        std::fs::read_to_string(world.run_file(run, "launch.json")).expect("it reads"),
        launch,
        "adoption did not rewrite the launch record"
    );

    // Complete, a run nothing drives any more ends a watch at once.
    let finished_run = running(&world, "watchwakecomplete", vec![agent("done", &[])]);
    world.until("the run to settle", |world| {
        world.run_file(&finished_run, "result.json").is_file()
    });
    let began = std::time::Instant::now();
    let settled = world.run(&["watch", &finished_run, "--timeout", "120"]);
    agreed(&settled, "settled", 0);
    assert!(began.elapsed() < std::time::Duration::from_secs(60));
}

/// Surfaces of any kind and either source the channel's `surface` verb raises
/// each end a default watch, and each is counted in an elapsed watch's summary
/// of what arrived while it waited; a wait nothing arrived during says so
/// plainly. Nothing here depends on who raised a surface or what it is called.
#[test]
fn every_surface_the_channel_raises_ends_a_default_watch_and_is_counted_while_it_waits() {
    let world = World::new("watch-wake-kinds");
    world.script("build.wait", "hold");
    let run = running(&world, "watchwakekinds", vec![agent("build", &[])]);
    // `check-in` is raised under the check-in source and every other kind under
    // the proposal source; the third is a word no part of the engine knows.
    let raised = [
        ("check-in", "steady, nothing to decide"),
        ("finding", "the base moved under us"),
        ("lantern-7", "a stranger's own kind of news"),
    ];
    for (kind, message) in raised {
        let watching = armed_watch(&world, &run, &["--timeout", "60", "--tick-interval", "0"]);
        surfaced(&world, &run, kind, message);
        let (code, last, said) = finished(watching);
        assert_eq!(code, SURFACE_WAITING, "{kind}: {last}\n{said}");
        assert_eq!(last["unread"]["kinds"][0]["kind"], json!(kind), "{last}");
        assert_eq!(drained(&world, &run), vec![message]);
    }

    // Told to wait for something else, a watch counts all three as they arrive.
    let meeting = world.rendezvous("watch-deadline");
    let address = std::fs::read_to_string(world.fakes.join("watch-deadline.rendezvous"))
        .expect("the deadline gate address");
    // llmlint: ignore-block[tests_mirror_real_usage] the dispatch requires an ordering/clock
    // seam to force the scheduling condition without a delay. The real watch arms before
    // three real channel commands; the peer then advances its existing five-second deadline.
    let watching = armed_watch_with(
        &world,
        &run,
        &[
            "--until",
            "node=build",
            "--timeout",
            "5",
            "--tick-interval",
            "0",
        ],
        &[("ONEPIPELINE_TEST_WATCH_DEADLINE_GATE", &address)],
    );
    let deadline = meeting.arrived();
    // llmlint: ignore-end[tests_mirror_real_usage]
    for (kind, message) in raised {
        surfaced(&world, &run, kind, message);
    }
    // llmlint: ignore-block[tests_mirror_real_usage] this advances the task-required clock
    // only after all three surfaces are durably queued; the count and return assertions stay exact.
    deadline.release();
    // llmlint: ignore-end[tests_mirror_real_usage]
    let (code, last, said) = finished(watching);
    assert_eq!(code, WATCH_ELAPSED, "{last}\n{said}");
    assert_eq!(
        last["summary"]["surfaces_queued_during_wait"],
        json!(raised.len()),
        "{last}"
    );
    assert!(
        said.contains("3 planner surface(s) arrived during this"),
        "{said}"
    );
    drained(&world, &run);

    // And none: the summary says so, in words a person reads without the JSON.
    let quiet = world.run(&[
        "watch",
        &run,
        "--until",
        "node=build",
        "--timeout",
        "1",
        "--tick-interval",
        "0",
    ]);
    agreed(&quiet, "elapsed", WATCH_ELAPSED);
    let summary = returned(&quiet)["summary"].clone();
    assert_eq!(
        summary["surfaces_queued_during_wait"],
        json!(0),
        "{summary}"
    );
    assert_eq!(summary["observer"], json!("none"), "{summary}");
    assert!(summary["last_progress_seconds"].is_u64(), "{summary}");
    assert_eq!(summary["held"], json!([]), "{summary}");
    assert!(
        quiet.stderr.contains(
            "no planner surface arrived during this 1s wait; the run launched no observer graph"
        ),
        "{}",
        quiet.stderr
    );

    world.release("build.go");
}

/// The ordering peer is external input too: malformed and non-loopback
/// addresses refuse through the real watch command before any socket is opened.
#[test]
fn a_watch_refuses_a_malformed_or_non_loopback_ordering_peer() {
    let world = World::new("watch-ordering-refusal");
    world.script("build.wait", "hold");
    let run = running(&world, "watchordering", vec![agent("build", &[])]);
    for address in ["not-a-socket", "192.0.2.1:8080"] {
        // llmlint: ignore-block[tests_mirror_real_usage] the task-required ordering input
        // must reject malformed/non-loopback peers at its trust boundary. This drives
        // that private seam through the real watch CLI, which returns the actual refusal.
        let output = world
            .cmd(&["watch", &run, "--timeout", "5"])
            .env("ONEPIPELINE_TEST_WATCH_DEADLINE_GATE", address)
            .output()
            .expect("the real watch starts");
        // llmlint: ignore-end[tests_mirror_real_usage]
        assert_eq!(output.status.code(), Some(crate::harness::REFUSED));
        assert!(String::from_utf8_lossy(&output.stderr).contains("must name a loopback socket"));
    }
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// A run where no node has dispatched or settled has no progress to date, and
/// its summary says `null` rather than a number.
#[test]
fn a_run_with_no_dispatch_or_settlement_reports_no_last_progress() {
    let world = World::new("watch-wake-no-progress");
    world.script("build.wait", "hold");
    let upstream = running(&world, "watchwakeupstream", vec![agent("build", &[])]);
    // Waiting on a node of another run that is still working, so nothing here
    // dispatches and nothing settles.
    let mut waiting = agent("after", &[]);
    waiting["deps"] = json!([format!("run:{upstream}#build")]);
    let run = "watchwakenoprogress";
    let path = world.plan(run, &plan_of(run, vec![waiting]));
    world.run(&["start", &path, "--detach"]).exited(0);
    // Its driver has nothing to dispatch while the upstream works, and keeps
    // driving the run, waiting on that upstream; the watch below is armed on it
    // once it has read the upstream and found the node blocked on it.
    world.until("the run to be blocked on its upstream", |world| {
        world.run_file(run, "launch.json").is_file()
            && world
                .run(&["status", run, "--json"])
                .stdout
                .contains("\"blocked\"")
    });

    let watched = world.run(&["watch", run, "--timeout", "1", "--tick-interval", "0"]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    let summary = returned(&watched)["summary"].clone();
    assert!(
        world.events_of(run, "node-dispatched").is_empty()
            && world.events_of(run, "node-settled").is_empty(),
        "the premise did not hold: something in the run moved"
    );
    assert_eq!(summary["last_progress_seconds"], Value::Null, "{summary}");
    assert_eq!(summary["settled_since_cursor"], json!([]), "{summary}");
    assert!(
        watched
            .stderr
            .contains("last progress: no node has dispatched or settled"),
        "{}",
        watched.stderr
    );

    world.release("build.go");
}

/// The observer a run's summary names is read by the rules the liveness view
/// already reads it by, however the graph's members are named: a real observer
/// graph of members named by nothing built in reads `running` while its graph
/// run lives and `dead` once it has ended with nothing starting another.
#[test]
fn an_elapsed_summary_names_a_live_observer_running_and_a_killed_one_dead() {
    let world =
        World::new("watch-wake-observer").with_env(crate::dispatch::OBSERVER_RESTARTS_ENV, "0");
    world.write_graphs();
    let graph = world.write_observer_graph_with_clocks(&["zz-lantern", "q-7"]);
    world.script("observer.wait", "hold");
    world.script("turn.hold", "hold");
    let run = "watchwakeobserved";
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach", "--dag-graph", &graph])
        .exited(0);
    world.until("the observer to be watching the run", |world| {
        world.observer_saw().len() == 1
    });
    world.until("the run to hold a dispatch in flight", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let observer = |world: &World| -> Value {
        let watched = world.run_on_agentgraph(&[
            "watch",
            run,
            "--until",
            "settled",
            "--timeout",
            "1",
            "--tick-interval",
            "0",
        ]);
        watched.exited(WATCH_ELAPSED);
        returned(&watched)["summary"]["observer"].clone()
    };
    assert_eq!(observer(&world), json!("running"));

    // The observer's turn ends and its graph run with it; with restarting off,
    // nothing starts another, so what the run has is an observer that is over.
    world.release("observer.go");
    world.until("the observer to read as dead", |world| {
        observer(world) == json!("dead")
    });

    world.release("turn.go");
    world.release("turn.settle");
}

/// A run whose driver has stopped starting its observer again reads
/// `not-restarted`, as the liveness view reads it.
#[test]
fn an_elapsed_summary_names_an_observer_nothing_will_restart() {
    // Two restarts rather than the shipped eight, so the bound is reached inside
    // the journey.
    let world = World::new("watch-wake-not-restarted")
        .with_env(crate::dispatch::OBSERVER_RESTARTS_ENV, "2");
    world.script("build.wait", "hold");
    world.script("observer.wait", "hold");
    let run = "watchwakerestarts";
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ])
        .exited(0);
    for nth in 1..=3 {
        world.until(&format!("observer {nth} to be watching"), |world| {
            world.observer_saw().len() >= nth
        });
        world.release(&format!("observer.go.{nth}"));
    }
    world.until("the driver to spend its restart bound", |world| {
        world.run_json(run, "launch.json")["observer_ending"].is_string()
    });

    let watched = world.run(&[
        "watch",
        run,
        "--until",
        "settled",
        "--timeout",
        "1",
        "--tick-interval",
        "0",
    ]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    assert_eq!(
        returned(&watched)["summary"]["observer"],
        json!("not-restarted")
    );
    assert!(
        watched
            .stderr
            .contains("the run's observer graph has stopped and nothing will restart it"),
        "{}",
        watched.stderr
    );

    world.release("build.go");
}

/// An elapsed watch's summary names every hold the run records, whatever its
/// kind: a node behind a dependency still running, and a node the run's
/// concurrency is keeping back, each with its own reason and with how long the
/// run's own `node-held` record says it has been held.
#[test]
fn an_elapsed_summary_names_every_hold_the_run_records() {
    let world = World::new("watch-wake-holds");
    world.script("build.wait", "hold");
    let run = "watchwakeholds";
    let mut plan = plan_of(
        run,
        vec![
            agent("build", &[]),
            agent("check", &["build"]),
            agent("spare", &[]),
        ],
    );
    plan["concurrency"] = json!(1);
    let path = world.plan(run, &plan);
    world.run(&["start", &path, "--detach"]).exited(0);
    let held_as = |world: &World, node: &str, kind: &str| {
        world.events_of(run, "node-held").iter().any(|event| {
            event["labels"]["node"] == json!(node)
                && event["payload"]["reasons"]
                    .as_array()
                    .is_some_and(|reasons| reasons.iter().any(|reason| reason["kind"] == kind))
        })
    };
    world.until("check and spare to be held", |world| {
        held_as(world, "check", "dependencies") && held_as(world, "spare", "concurrency")
    });

    let watched = world.run(&[
        "watch",
        run,
        "--until",
        "settled",
        "--timeout",
        "1",
        "--tick-interval",
        "0",
    ]);
    agreed(&watched, "elapsed", WATCH_ELAPSED);
    let summary = returned(&watched)["summary"].clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs();
    for (node, kind) in [("check", "dependencies"), ("spare", "concurrency")] {
        let entry = summary["held"]
            .as_array()
            .and_then(|held| {
                held.iter()
                    .find(|entry| entry["node"] == json!(node) && entry["reason"] == json!(kind))
            })
            .unwrap_or_else(|| panic!("the summary does not hold {node} on {kind}: {summary}"));
        let opened = world
            .events_of(run, "node-held")
            .into_iter()
            .find(|event| event["labels"]["node"] == json!(node))
            .expect("the hold is recorded");
        let held_for = now.saturating_sub(epoch_seconds(
            opened["ts"].as_str().expect("a record is stamped"),
        ));
        let waited = entry["waited_seconds"]
            .as_u64()
            .unwrap_or_else(|| panic!("no waited_seconds: {entry}"));
        assert!(
            waited.abs_diff(held_for) <= 2,
            "{node}'s waited_seconds is not how long the run has held it: {entry}"
        );
        assert!(
            watched.stderr.contains(&format!("{node} on {kind} for ")),
            "{}",
            watched.stderr
        );
    }
    assert!(
        !summary["held"]
            .as_array()
            .expect("held is a list")
            .iter()
            .any(|entry| entry["node"] == json!("build")),
        "the running node was reported held: {summary}"
    );

    world.release("build.go");
}

/// A default watch armed with the cursor an earlier watch ended on keeps waiting
/// through what was standing at that cursor — a blocking question `next` handed
/// out and nobody has answered, and a report nobody has read — and ends
/// `surface-waiting` once a surface arrives past that cursor, raised while it
/// waits or before it armed. `status` reports the question throughout.
#[test]
fn a_cursored_watch_waits_through_a_read_question_and_ends_on_a_newer_surface() {
    let world = World::new("watch-cursored-read-question").on_journey_clock();
    world.script("build.wait", "hold");
    let run = running(&world, "watchcursoredquestion", vec![agent("build", &[])]);

    // A blocking question whose asker is still waiting, handed out by `next` and
    // not answered.
    let mut serving = world
        .host_channel(&run)
        // Long enough to outlast every watch below; the journey answers it once
        // they are done.
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "30")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the channel server starts");
    let mut stdin = serving.stdin.take().expect("stdin is piped");
    writeln!(
        stdin,
        r#"{{"kind":"blocker","message":"which base should build use?","blocking":true,"node":"build"}}"#
    )
    .expect("the frame is written");
    stdin.flush().expect("flushed");
    world.until("the question to reach the planner", |world| {
        world
            .queued_surfaces(&run)
            .iter()
            .any(|surface| surface["kind"] == json!("blocker"))
    });
    assert_eq!(
        drained(&world, &run),
        vec!["which base should build use?".to_string()]
    );

    // The watch that reports it, and the cursor it ends on.
    let first = world.run(&["watch", &run, "--timeout", "30", "--tick-interval", "0"]);
    agreed(&first, "surface-waiting", SURFACE_WAITING);
    assert_eq!(returned(&first)["blocking"], json!(true));
    let cursor = returned(&first)["cursor"]
        .as_str()
        .expect("the watch ended on a cursor")
        .to_string();
    let asked = || {
        world
            .run(&["status", &run])
            .exited(0)
            .out_has("waiting for planner decision: blocker — which base should build use?");
    };
    asked();

    // Re-armed from that cursor, the read question is not news: the watch waits
    // out the window it scheduled.
    let window = world.clock().passing(&["wait:watch"]);
    let waited = world.run(&[
        "watch",
        &run,
        "--cursor",
        &cursor,
        "--timeout",
        "2",
        "--tick-interval",
        "0",
    ]);
    drop(window);
    agreed(&waited, "elapsed", WATCH_ELAPSED);
    asked();

    // Armed again from the same cursor, a surface raised while it waits ends it.
    let watching = armed_watch(
        &world,
        &run,
        &[
            "--cursor",
            &cursor,
            "--timeout",
            "30",
            "--tick-interval",
            "0",
        ],
    );
    surfaced(&world, &run, "finding", "the schema moved");
    let (code, last, said) = finished(watching);
    assert_eq!(code, SURFACE_WAITING, "{last}\n{said}");
    assert_eq!(last["condition"], json!("surface-waiting"), "{last}");
    assert_eq!(last["unread"]["count"], json!(1), "{last}");
    asked();
    // Still news from the first cursor; and the watch that says so read the
    // journal after `surface` had recorded the report, so its cursor is past it.
    let again = world.run(&[
        "watch",
        &run,
        "--cursor",
        &cursor,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&again, "surface-waiting", SURFACE_WAITING);
    let after = returned(&again)["cursor"]
        .as_str()
        .expect("the watch ended on a cursor")
        .to_string();

    // From that one's cursor, neither the question nor the report it ended on —
    // still unread — is news: the watch waits out its window again.
    let window = world.clock().passing(&["wait:watch"]);
    let waited = world.run(&[
        "watch",
        &run,
        "--cursor",
        &after,
        "--timeout",
        "2",
        "--tick-interval",
        "0",
    ]);
    drop(window);
    agreed(&waited, "elapsed", WATCH_ELAPSED);
    assert_eq!(returned(&waited)["unread"]["count"], json!(1));
    asked();

    // A surface raised past that cursor before a watch arms from it is news, and
    // the watch ends on it at once.
    surfaced(&world, &run, "finding", "the gate moved");
    let newer = world.run(&[
        "watch",
        &run,
        "--cursor",
        &after,
        "--timeout",
        "30",
        "--tick-interval",
        "0",
    ]);
    agreed(&newer, "surface-waiting", SURFACE_WAITING);
    assert_eq!(returned(&newer)["unread"]["count"], json!(2));
    asked();

    // Answered, as a planner would, so its asker is not left to sit out its window.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"completion": false, "message": "main", "reason": "answered"}).to_string(),
        )
        .exited(0);
    drop(stdin);
    ended(serving);
    world.release("build.go");
}
