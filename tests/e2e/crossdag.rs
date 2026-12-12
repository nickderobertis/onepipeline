//! A `run:<id>#<node>` dependency: how it resolves, what it records when it
//! does, and what it reports when the upstream moves afterwards.
//!
//! The reference is another run's ledger, not this one's graph, so the edge is
//! resolved by reading that run — an unknown run, an unfinished node, or a
//! failed one all leave the consumer blocked rather than failing it, because the
//! upstream may still arrive. Once it does arrive the consumer records how far
//! the upstream had got, and reports later movement past that point without
//! rerunning work.
//!
//! Ported from the cross-DAG halves of `test_tracked_graph_e2e`, whose semantics
//! `ai-orchestrator`'s `docs/orchestration.md` states.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes the two *siblings* at their
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary. The scenario this journey states is one a real sibling would need paid
// model turns to produce, and `dispatch.rs` is where the real `oneagentgraph` binary is
// driven instead. `harness.rs` carries the same suppression and the full rationale.

use crate::harness::{agent, human, plan_of, World, NOTHING_DRIVING};
use serde_json::{json, Value};

/// A node depending on another run's node.
fn consumer(id: &str, upstream: &str) -> Value {
    let mut node = agent(id, &[]);
    node["deps"] = json!([upstream]);
    node
}

/// Run a plan to settlement, attached, and return the run id.
fn settle(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let path = world.plan(name, &plan_of(name, nodes));
    world.run(&["start", &path, "--attach"]).settled();
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    name.to_string()
}

fn status_of(world: &World, run: &str, id: &str) -> Value {
    world.run_json(run, "result.json")["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == id)
        .unwrap_or_else(|| panic!("{id} is missing from {run}'s result"))["status"]
        .clone()
}

#[test]
fn a_dependency_on_a_finished_upstream_node_resolves_and_the_consumer_runs() {
    let world = World::new("crossdag-resolves");
    // The upstream settles first, so its node is genuinely `done` in a ledger
    // the consumer has to go and read.
    settle(&world, "produced", vec![agent("build", &[])]);

    let run = settle(
        &world,
        "consumes",
        vec![consumer("ship", "run:produced#build")],
    );

    assert_eq!(status_of(&world, &run, "ship"), "done");
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");

    // Resolving is recorded, with how far the upstream had got when it was: the
    // consumer has to know where to measure later movement from.
    let satisfied = world.events_of(&run, "cross-dag-satisfied");
    assert_eq!(satisfied.len(), 1, "{satisfied:?}");
    assert_eq!(satisfied[0]["payload"]["dependency"], "run:produced#build");
    assert_eq!(satisfied[0]["labels"]["node"], "ship");
    assert!(
        satisfied[0]["payload"]["last_seq"].as_u64().is_some(),
        "the baseline records no upstream position: {satisfied:?}"
    );
}

#[test]
fn an_upstream_that_failed_leaves_its_consumer_blocked_rather_than_failing_it() {
    let world = World::new("crossdag-failed");
    world.script("build.fail", "1");
    settle(&world, "broke", vec![agent("build", &[])]);

    let run = settle(&world, "waits", vec![consumer("ship", "run:broke#build")]);

    // Blocked, not failed: the upstream may still be retried by its own planner.
    assert_eq!(status_of(&world, &run, "ship"), "blocked");
    assert!(
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .all(|event| event["labels"]["node"] != "ship"),
        "a consumer of a failed upstream was dispatched anyway"
    );
    assert!(
        world.events_of(&run, "cross-dag-satisfied").is_empty(),
        "an unresolved edge recorded a baseline"
    );
}

#[test]
fn an_upstream_that_arrives_later_unblocks_the_consumer_when_a_driver_looks_again() {
    let world = World::new("crossdag-recovers");
    // Nothing named `arrives` exists yet: an unknown run is exactly the case an
    // unresolved edge waits through.
    let run = settle(
        &world,
        "patient",
        vec![consumer("ship", "run:arrives#build")],
    );
    assert_eq!(status_of(&world, &run, "ship"), "blocked");

    // The upstream arrives.
    settle(&world, "arrives", vec![agent("build", &[])]);

    // The edge is re-read on every reconcile pass, so a driver picks the
    // consumer up and runs it. One that could not resolve the edge would find
    // nothing ready and park the run for good — sitting on work that is now
    // perfectly startable.
    world.run(&["adopt", &run]).exited(0);

    assert_eq!(status_of(&world, &run, "ship"), "done");
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");
}

#[test]
fn an_upstream_that_moves_after_it_was_recorded_is_reported_without_rerunning_work() {
    let world = World::new("crossdag-modified");
    // The upstream's own run is not finished — its human action is still
    // outstanding — but the node the consumer names is `done`, which is what
    // the edge is about.
    settle(
        &world,
        "moving",
        vec![agent("build", &[]), human("approve", &[])],
    );

    // The consumer's run is held open by a second node, so the upstream can
    // move while the watch is live.
    world.script("late.wait", "hold");
    let path = world.plan(
        "watcher",
        &plan_of(
            "watcher",
            vec![consumer("ship", "run:moving#build"), agent("late", &[])],
        ),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the edge to resolve", |world| {
        !world.events_of("watcher", "cross-dag-satisfied").is_empty()
    });
    let baseline = world.events_of("watcher", "cross-dag-satisfied")[0]["payload"]["last_seq"]
        .as_u64()
        .expect("a baseline");

    // The upstream moves: a person clears the action it was waiting on.
    world.run(&["attest", "moving", "approve"]).exited(0);

    world.until("the movement to be reported", |world| {
        !world.events_of("watcher", "upstream-modified").is_empty()
    });
    let modified = world.events_of("watcher", "upstream-modified");
    assert_eq!(modified[0]["payload"]["dependency"], "run:moving#build");
    assert_eq!(modified[0]["labels"]["node"], "ship");
    assert_eq!(modified[0]["payload"]["captured_last_seq"], json!(baseline));
    assert!(
        modified[0]["payload"]["observed_last_seq"]
            .as_u64()
            .expect("an observed position")
            > baseline,
        "the report does not say the upstream moved: {modified:?}"
    );

    world.release("late.go");
    world.until("the run to settle", |world| {
        world.run_file("watcher", "result.json").is_file()
    });

    // Reported, not re-run: the consumer keeps the work it already did.
    let dispatched: Vec<Value> = world
        .events_of("watcher", "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "ship")
        .collect();
    assert_eq!(
        dispatched.len(),
        1,
        "the watch re-ran the consumer instead of reporting: {dispatched:?}"
    );
    // And it is reported once, not once per reconcile pass.
    assert_eq!(modified.len(), 1, "{modified:?}");
}

#[test]
fn the_recorded_position_survives_the_driver_that_recorded_it() {
    let world = World::new("crossdag-durable");
    settle(
        &world,
        "steady",
        vec![agent("build", &[]), human("approve", &[])],
    );

    // The consumer fails, so a `retry` brings it back still naming the edge —
    // and the driver that runs the replacement is a different process from the
    // one that recorded where the upstream had got.
    world.script("ship.fail", "1");
    let run = settle(
        &world,
        "durable",
        vec![consumer("ship", "run:steady#build")],
    );
    let baseline = world.events_of(&run, "cross-dag-satisfied")[0]["payload"]["last_seq"]
        .as_u64()
        .expect("a baseline");

    // The upstream moves between the two drivers.
    world.run(&["attest", "steady", "approve"]).exited(0);
    // A fresh driver, in a fresh process, over the same ledger.
    world.run(&["adopt", &run]).exited(NOTHING_DRIVING);

    // A baseline held only in the process that captured it would be re-captured
    // here — at the upstream's *new* position — and the movement would never be
    // reported by anything.
    let modified = world.events_of(&run, "upstream-modified");
    assert_eq!(modified.len(), 1, "{modified:?}");
    assert_eq!(
        modified[0]["payload"]["captured_last_seq"],
        json!(baseline),
        "the second driver measured from a position it captured itself: {modified:?}"
    );
    assert_eq!(
        world.events_of(&run, "cross-dag-satisfied").len(),
        1,
        "the edge recorded a second baseline"
    );
}

/// A complete-looking run planted *outside* the runs root, so reaching it is
/// proof of escape rather than of a plausible-looking string being refused.
///
/// Launched by the real binary into a runs root of its own, so the ledger an
/// escape would reach is one this build actually wrote rather than an imitation
/// of one — and the node the escaping reference names is genuinely `done` there,
/// read back through the product's own view of that root, so an unrefused edge
/// really would resolve against it. Answers with the run id that climbs out of
/// *this* world's runs root to reach it.
fn plant_outside(world: &World) -> String {
    let root = world.root.join("outside");
    std::fs::create_dir_all(&root).expect("a runs root beside this world's");
    let path = world.plan(
        "elsewhere",
        &plan_of("elsewhere", vec![agent("build", &[])]),
    );
    let mut start = world.cmd(&["start", &path, "--attach"]);
    start.env("ONEPIPELINE_RUNS_DIR", &root);
    world
        .run_on(start, "start elsewhere in a runs root of its own")
        .settled();

    let mut results = world.cmd(&["results", "elsewhere"]);
    results.env("ONEPIPELINE_RUNS_DIR", &root);
    let planted = world.run_on(results, "read the planted run's ledger");
    planted.exited(0);
    assert!(
        planted
            .stdout
            .lines()
            .any(|line| line.contains("build") && line.contains("done")),
        "the planted run would not satisfy the edge even if it were read:\n{}",
        planted.stdout
    );
    "../outside/elsewhere".to_string()
}

#[test]
fn a_run_id_that_climbs_out_of_the_runs_root_reaches_nothing() {
    let world = World::new("crossdag-escape");
    let planted = plant_outside(&world);

    // Every verb takes a run id, and it is joined onto the runs root. A run id
    // that navigates would render, drive, or stop a run in a root this process
    // was never pointed at.
    for verb in [
        vec!["status", planted.as_str()],
        vec!["monitor", planted.as_str()],
        vec!["results", planted.as_str()],
        vec!["stop", planted.as_str()],
        vec!["next", planted.as_str()],
        vec!["adopt", planted.as_str()],
    ] {
        let refused = world.run(&verb);
        assert_eq!(
            refused.code,
            crate::harness::REFUSED,
            "`{verb:?}` was not refused: {}{}",
            refused.stdout,
            refused.stderr
        );
        assert!(
            refused.stderr.contains("is not a run id"),
            "`{verb:?}` was refused for the wrong reason: {}",
            refused.stderr
        );
        assert!(
            !refused.stdout.contains("elsewhere") || refused.stdout.is_empty(),
            "`{verb:?}` rendered a run outside the root: {}",
            refused.stdout
        );
    }
}

#[test]
fn a_plan_whose_upstream_climbs_out_of_the_runs_root_is_refused() {
    let world = World::new("crossdag-escape-plan");
    // Planted so it would genuinely satisfy the edge if it were ever read: the
    // node this reference names is `done` in that ledger.
    let outside = plant_outside(&world);

    // A plan file is external input, and this half is joined onto the runs root
    // to find the ledger that answers the edge.
    let path = world.plan(
        "escaping",
        &plan_of(
            "escaping",
            vec![consumer("ship", &format!("run:{outside}#build"))],
        ),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(crate::harness::REFUSED)
        .err_has("run:<run_id>#<node_id>");

    // Refused before a run exists at all, so nothing was scheduled against it.
    assert!(
        !world.runs.join("escaping").exists(),
        "a plan naming a ledger outside the root still started a run"
    );
}

#[test]
fn a_malformed_cross_dag_reference_is_refused_by_name() {
    let world = World::new("crossdag-malformed");
    // `run:` without a node is not a graph node id either, so a loader that
    // only checked membership would refuse it as a missing dependency and send
    // the planner looking for a node they never wrote.
    let path = world.plan(
        "malformed",
        &plan_of("malformed", vec![consumer("ship", "run:produced")]),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(crate::harness::REFUSED)
        .err_has("run:<run_id>#<node_id>");
}

/// The variable asking every process the binary starts to report where it read a
/// run's journal, one line per read; see `loopstats::JOURNAL_READS_ENV`.
const JOURNAL_READS_ENV: &str = "ONEPIPELINE_JOURNAL_READS";

/// How many times the process `pid` has read `run`'s journal, as it reported.
fn reads_of(world: &World, pid: u64, run: &str) -> usize {
    let journal = format!("{run}{}events.jsonl", std::path::MAIN_SEPARATOR);
    std::fs::read_to_string(world.root.join("journal-reads.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|read| {
            read["pid"].as_u64() == Some(pid)
                && read["journal"]
                    .as_str()
                    .is_some_and(|path| path.ends_with(&journal))
        })
        .count()
}

/// The one JSON object `status <RUN> --json` prints.
fn reading(world: &World, run: &str) -> Value {
    let read = world.run(&["status", run, "--json"]);
    read.exited(0);
    serde_json::from_str(read.stdout.trim()).unwrap_or_else(|why| {
        panic!(
            "`status {run} --json` printed no JSON ({why}): {}",
            read.stdout
        )
    })
}

/// The payload of `run`'s `driver-exited` records.
fn exits(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "driver-exited")
        .into_iter()
        .map(|event| event["payload"].clone())
        .collect()
}

/// A consumer whose upstream run has not ended is still driven, through as many of
/// its driver's reads of that upstream as the upstream stays unsettled, and is
/// dispatched — and the run settles — once the upstream node settles `done`.
#[test]
fn a_driver_waits_on_an_upstream_run_that_has_not_ended_and_runs_the_consumer_when_it_arrives() {
    let world = World::new("crossdag-waits");
    let file = world.root.join("journal-reads.jsonl");
    let world = world.with_env(JOURNAL_READS_ENV, &file.to_string_lossy());
    world.script("build.wait", "hold");
    let producing = world.plan(
        "producing",
        &plan_of("producing", vec![agent("build", &[])]),
    );
    world.run(&["start", &producing, "--detach"]).exited(0);
    world.until("the upstream node to be dispatched", |world| {
        !world.events_of("producing", "node-dispatched").is_empty()
    });

    let waiting = world.plan(
        "waiting",
        &plan_of("waiting", vec![consumer("ship", "run:producing#build")]),
    );
    world.run(&["start", &waiting, "--detach"]).exited(0);
    // The driver the record names once it has claimed the run, read again on each
    // look so the retained driver's own pid is the one counted.
    let driver = |world: &World| world.run_json("waiting", "launch.json")["pid"].as_u64();
    world.until(
        "the consumer's driver to read the held upstream several times, or let go",
        |world| {
            !exits(world, "waiting").is_empty()
                || driver(world).is_some_and(|pid| reads_of(world, pid, "producing") >= 5)
        },
    );
    assert!(
        exits(&world, "waiting").is_empty(),
        "the consumer's driver let go of a run whose upstream had not ended: {:?}",
        exits(&world, "waiting")
    );
    let read = reading(&world, "waiting");
    assert_eq!(read["driven"], true, "{read}");
    assert!(read["ending"].is_null(), "{read}");
    assert!(
        world
            .events_of("waiting", "node-dispatched")
            .iter()
            .all(|event| event["labels"]["node"] != "ship"),
        "the consumer was dispatched before its upstream arrived"
    );

    // The upstream arrives: its node settles `done`.
    world.release("build.go");
    world.until("the consumer's run to settle", |world| {
        world.run_file("waiting", "result.json").is_file()
    });
    assert_eq!(status_of(&world, "waiting", "ship"), "done");
    assert_eq!(
        world.run_json("waiting", "result.json")["state"],
        "complete"
    );
    let dispatched = world
        .events_of("waiting", "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "ship")
        .count();
    assert_eq!(dispatched, 1);
    world.until("the consumer's driver to record its ending", |world| {
        !exits(world, "waiting").is_empty()
    });
    let ended = exits(&world, "waiting");
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0]["settlement"], "complete", "{ended:?}");
    assert!(ended[0].get("gave_up_on").is_none(), "{ended:?}");
}

/// A dependency on a run that ended without the node `done`, and one on a run that
/// does not exist, hold no driver: each consumer's run lets go `unattended`, its
/// ending naming the dependency it gave up on and which of the two causes applied —
/// on its `driver-exited` record and on the line the attached launch prints.
#[test]
fn a_driver_gives_up_on_an_upstream_that_ended_or_never_existed_and_says_which() {
    let world = World::new("crossdag-gives-up");
    world.script("build.fail", "1");
    settle(&world, "broke", vec![agent("build", &[])]);
    assert_eq!(reading(&world, "broke")["word"], "ENDED failed");

    for (run, dependency, cause, said) in [
        (
            "after-broke",
            "run:broke#build",
            "upstream-ended",
            "run 'broke' ended without node 'build' done",
        ),
        (
            "after-nothing",
            "run:nowhere#build",
            "no-such-run",
            "no run 'nowhere' exists",
        ),
    ] {
        let path = world.plan(run, &plan_of(run, vec![consumer("ship", dependency)]));
        let launched = world.run(&["start", &path, "--attach"]);
        launched.exited(NOTHING_DRIVING).err_has(&format!(
            "run '{run}' stopped waiting on `{dependency}` for node(s) 'ship': {said}"
        ));
        let line: Value = serde_json::from_str(
            launched
                .stdout
                .lines()
                .last()
                .expect("the launch printed its settlement line"),
        )
        .expect("the settlement line is JSON");
        let gave_up = json!([{"dependency": dependency, "cause": cause, "consumers": ["ship"]}]);
        assert_eq!(
            line,
            json!({"run_id": run, "settlement": "unattended", "gave_up_on": gave_up}),
        );
        let ended = exits(&world, run);
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert_eq!(ended[0]["settlement"], "unattended", "{ended:?}");
        assert_eq!(ended[0]["gave_up_on"], gave_up, "{ended:?}");
        assert_eq!(reading(&world, run)["word"], "ENDED unfinished");
        assert_eq!(status_of(&world, run, "ship"), "blocked");
    }
}
