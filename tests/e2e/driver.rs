//! Who launched a run, who may stop it, what happens when its driver dies, and
//! when an attach returns.
//!
//! Ported from `test_orchestrate_launch_e2e`, `test_attach_settles_e2e`, `test_run_ownership_e2e`, `test_run_adoption_e2e`, `test_relaunch_seed_e2e`, and the driver-liveness half of `test_liveness_e2e`.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes the two *siblings* at their
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary. The scenario this journey states is one a real sibling would need paid
// model turns to produce, and `dispatch.rs` is where the real `oneagentgraph` binary is
// driven instead. `harness.rs` carries the same suppression and the full rationale.

use std::path::{Path, PathBuf};

use crate::dispatch::OBSERVER_RESTARTS_ENV;
use crate::harness::{
    agent, end_driver, end_lock_holder, human, plan_of, process_ended, rows, World,
    NOTHING_DRIVING, REFUSED,
};
// The journeys that end a process, and those that assert against a process table,
// are `#[cfg(unix)]`, so what only they reach for is imported on the same terms.
// Both names have to be: `end_process` is `#[cfg(unix)]` in `harness.rs`, so an
// unconditional import of it does not resolve for a Windows target at all, and
// `reaped_pid` — which is not gated there — is used in this file only from one of
// those journeys, so importing it unconditionally is an unused import under
// `-D warnings`. Each was a Windows-only build failure this host's own gate,
// which compiles the unix half, cannot see.
#[cfg(unix)]
use crate::harness::{end_process, reaped_pid};
use serde_json::{json, Value};

fn start_detached(world: &World, name: &str, nodes: Vec<serde_json::Value>) -> String {
    start_detached_announcing(world, name, nodes).0
}

/// The same launch, with an observer graph attached.
///
/// The shipped default is `--dag-graph off` — a run needs no agent — so a
/// journey about what a launched graph is given asks for one explicitly.
fn start_detached_observed(world: &World, name: &str, nodes: Vec<serde_json::Value>) -> String {
    let path = world.plan(name, &plan_of(name, nodes));
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ])
        .exited(0);
    name.to_string()
}

/// The same launch, with the driver pid it announced.
///
/// A detached launch prints its run and the pid it retained, which is how an
/// operator addresses the driver of a run nobody is attached to — so a journey
/// about what that driver's teardown reaches asks for it the same way.
fn start_detached_announcing(
    world: &World,
    name: &str,
    nodes: Vec<serde_json::Value>,
) -> (String, u32) {
    let path = world.plan(name, &plan_of(name, nodes));
    let started = world.run(&["start", &path, "--detach"]);
    started.exited(0);
    let announced: serde_json::Value = serde_json::from_str(started.stdout.trim())
        .unwrap_or_else(|error| panic!("a detached launch announces itself: {error}"));
    let pid = announced["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the launch announced no driver: {announced}"));
    (name.to_string(), pid)
}

/// The directory every dag-scope launch was given, in launch order.
///
/// Read off the argv the sibling was actually invoked with, because the value
/// under test is the one that *crosses the seam* — it becomes the `--cwd` each
/// member's harness runs in, and a run whose two launch paths disagree about it
/// is a run whose members move when it is adopted.
// llmlint: ignore-block[tests_mirror_real_usage] the argv the double records *is* the
// interface under test: what a launch hands `oneagentgraph` is not something any product
// surface of this crate reports, and it is what decides where a member's harness runs. The
// launch record's own copy is asserted separately, in the same journey; this is the half
// that proves the recorded value is the one that actually crossed.
fn dag_launch_dirs(world: &World) -> Vec<String> {
    world
        .invocations()
        .iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"][0] == "run"
                && call["args"][1]
                    .as_str()
                    .is_some_and(|graph| graph.ends_with("dag-scope.yaml"))
        })
        .filter_map(|call| {
            let args = call["args"].as_array()?;
            let at = args.iter().position(|arg| arg == "--dir")?;
            args.get(at + 1)?.as_str().map(str::to_string)
        })
        .collect()
}

/// The `--task` every dag-scope launch was given, in launch order.
///
/// The same reading as [`dag_launch_dirs`] and for the same reason: this value
/// only exists on the wire, and `oneagentgraph` hands it to every member of the
/// graph carrying none of its own.
fn dag_launch_tasks(world: &World) -> Vec<String> {
    world
        .invocations()
        .iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"][0] == "run"
                && call["args"][1]
                    .as_str()
                    .is_some_and(|graph| graph.ends_with("dag-scope.yaml"))
        })
        .filter_map(crate::harness::task_handed)
        .collect()
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The role prose the launcher's task is free of, whichever way it is composed.
const ROLE_PROSE: &[&str] = &[
    "Drive",
    "to settlement",
    "Observe",
    "nothing else",
    "run state",
];

fn assert_says_only_what_the_run_is(task: &str, run: &str, goal: &str) {
    assert!(
        task.contains(run) && task.contains(goal),
        "the launched graph's task does not name the run and its goal: {task}"
    );
    for prose in ROLE_PROSE {
        assert!(
            !task.contains(prose),
            "the launched graph's task tells a member what to do ({prose:?}): {task}"
        );
    }
}

/// What the dag-scope graph is launched with names the run and its goal, at
/// `start` and again at `adopt`.
///
/// The adoption half is the one a launch cannot state for itself: a fresh driver
/// composes the description from the run's **projected** plan rather than from
/// the project the launch named, because the planner may have edited the graph
/// since and that file may not be there at all.
#[test]
fn the_launched_graphs_task_names_the_run_and_its_goal_at_start_and_at_adoption() {
    let world = World::new("driver-task");
    let run = start_detached_observed(&world, "described", vec![human("approve", &[])]);
    // `plan_of` states this goal, so a task without it is one the plan never
    // reached.
    let goal = "Deliver described";
    // Every launch rather than the first, and no count: a driver starts another
    // observer when the one watching it stops, so how many a run has had is a
    // fact about that driver's watch and not about what a launch is handed.
    let launched = dag_launch_tasks(&world);
    assert!(!launched.is_empty(), "no dag-scope graph was launched");
    for task in &launched {
        assert_says_only_what_the_run_is(task, &run, goal);
    }

    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);
    // Counted with that driver gone, so what follows is the adoption's own.
    let before = dag_launch_tasks(&world).len();
    // A run parked on a person is *awaiting the planner*, not abandoned: the
    // adoption picks it up and returns on the decision it cannot clear.
    world.run(&["adopt", &run]).exited(0);
    let relaunched = dag_launch_tasks(&world);
    assert!(
        relaunched.len() > before,
        "the adoption launched no observer of its own: {relaunched:?}"
    );
    for task in &relaunched[before..] {
        assert_says_only_what_the_run_is(task, &run, goal);
    }
}

/// A goal is optional in the plan schema, and the task's shape is not.
///
/// A member composing `{task}` plus its own prose reads the same document either
/// way, so a plan that states no goal says *that* rather than leaving the line
/// out. The absent field is the only case to answer for: a goal that is present
/// and blank never gets this far, because `start` refuses the plan.
#[test]
fn a_run_whose_plan_states_no_goal_is_launched_saying_so() {
    let world = World::new("driver-task-goalless");
    let mut plan = plan_of("goalless", vec![human("approve", &[])]);
    plan.as_object_mut()
        .expect("a plan object")
        .remove("goal")
        .expect("the shared plan states a goal to remove");
    let path = world.plan("goalless", &plan);
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ])
        .exited(0);

    let launched = dag_launch_tasks(&world);
    assert!(!launched.is_empty(), "no dag-scope graph was launched");
    for task in &launched {
        assert_says_only_what_the_run_is(task, "goalless", "(no goal stated)");
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys prove
// the launch's own override-list resolution and pre-launch refusals — flag, environment
// and config precedence in `src/driver.rs` and the graph checks in `src/graph.rs` — so any
// change under `src/` can move them. `nx.base.json`'s `noteJourneySource`, the one separately
// edged Rust test input, itself begins `{workspaceRoot}/src/**/*`, so no narrower edge
// exists.
#[test]
fn start_launches_the_named_dag_scope_graph_and_records_how_to_relaunch_it() {
    let world = World::new("driver-launch");
    world.script("build.wait", "hold");
    let path = world.plan("launched", &plan_of("launched", vec![agent("build", &[])]));
    let started = world.run(&[
        "start",
        &path,
        "--detach",
        "--dag-graph",
        &world.shipped_dag_graph(),
        "--set",
        "members.monitor.agent.model=first value",
        "--set=members.monitor.agent.model=second=value",
        "--node-set",
        "members.worker.agent.model=node value",
    ]);
    started.exited(0).out_has("\"run_id\"");

    let record = started.json();
    assert_eq!(record["run_id"], "launched");
    assert!(record["commands"]["next"].as_str().is_some());

    // The graph really was launched through the sibling, and it is the shipped
    // dag-scope config. It records itself from its own process, so wait for it.
    world.until("the graph process to record itself", |world| {
        !world.invocations().is_empty()
    });
    assert!(
        world.invocations().iter().any(|invocation| {
            invocation["tool"] == "oneagentgraph"
                && invocation["args"][0] == "run"
                && invocation["args"][1]
                    .as_str()
                    .is_some_and(|graph| graph.ends_with("dag-scope.yaml"))
        }),
        "the dag-scope graph was not launched: {:?}",
        world.invocations()
    );

    // The relaunch record is what `adopt` replays from.
    let launch = world.run_json("launched", "launch.json");
    assert!(
        launch.get("round_budget").is_none(),
        "a retired field survived in the launch record: {launch}"
    );
    assert_eq!(
        launch["dag_sets"],
        json!([
            "members.monitor.agent.model=first value",
            "members.monitor.agent.model=second=value"
        ])
    );
    assert_eq!(
        launch["node_sets"],
        json!(["members.worker.agent.model=node value"])
    );
    assert_eq!(launch["launcher"], "e2e");
    assert!(launch["graph"]
        .as_str()
        .expect("a graph")
        .ends_with("dag-scope.yaml"));
    // The pid recorded is the retained driver's, not this command's: what drives
    // the run is that process, and it is this build rather than any agent.
    assert_ne!(launch["pid"], json!(0));
    world.release("build.go");
}

#[test]
fn launch_override_lists_resolve_file_environment_and_flags_independently() {
    let world = World::new("launch-set-precedence");
    let config = world.root.join("launch-sets.json");
    let config_node = "members.worker.agent.model=config,=one\nline";
    let config_dag = "members.monitor.agent.model=config,=one\nline";
    std::fs::write(
        &config,
        json!({
            "schema_version": onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSION,
            "node_sets": [config_node], "dag_sets": [config_dag]
        })
        .to_string(),
    )
    .expect("launch config written");
    let env_node = "members.worker.agent.model=env,=two\nline";
    let env_dag = "members.monitor.agent.model=env,=two\nline";
    let flag_node = "members.worker.agent.model=flag,=three\nline";
    let flag_dag = "members.monitor.agent.model=flag,=three\nline";
    struct OverrideCase<'a> {
        name: &'a str,
        env_nodes: Option<Vec<&'a str>>,
        env_dags: Option<Vec<&'a str>>,
        expected_nodes: Vec<&'a str>,
        expected_dags: Vec<&'a str>,
    }
    let cases = [
        OverrideCase {
            name: "config",
            env_nodes: None,
            env_dags: None,
            expected_nodes: vec![config_node],
            expected_dags: vec![config_dag],
        },
        OverrideCase {
            name: "environment",
            env_nodes: Some(vec![env_node]),
            env_dags: Some(vec![env_dag]),
            expected_nodes: vec![env_node],
            expected_dags: vec![env_dag],
        },
        OverrideCase {
            name: "flags",
            env_nodes: Some(vec![env_node]),
            env_dags: Some(vec![env_dag]),
            expected_nodes: vec![flag_node],
            expected_dags: vec![flag_dag],
        },
        OverrideCase {
            name: "cleared",
            env_nodes: Some(vec![]),
            env_dags: Some(vec![]),
            expected_nodes: vec![],
            expected_dags: vec![],
        },
    ];
    for OverrideCase {
        name,
        env_nodes,
        env_dags,
        expected_nodes,
        expected_dags,
    } in cases
    {
        let path = world.plan(name, &plan_of(name, vec![agent("build", &[])]));
        let mut args = vec![
            "start",
            path.as_str(),
            "--detach",
            "--launch-config",
            config.to_str().expect("path"),
            "--dag-graph",
        ];
        let dag = world.shipped_dag_graph();
        args.push(&dag);
        if name == "flags" {
            args.extend(["--node-set", flag_node, "--set", flag_dag]);
        }
        let mut command = world.cmd(&args);
        if let Some(nodes) = env_nodes {
            command.env(
                "ONEPIPELINE_NODE_SETS",
                serde_json::to_string(&nodes).expect("JSON"),
            );
        }
        if let Some(dags) = env_dags {
            command.env(
                "ONEPIPELINE_DAG_SETS",
                serde_json::to_string(&dags).expect("JSON"),
            );
        }
        world.run_on(command, "start with layered sets").exited(0);
        let launch = world.run_json(name, "launch.json");
        assert_eq!(
            launch["node_sets"],
            if expected_nodes.is_empty() {
                Value::Null
            } else {
                json!(expected_nodes)
            },
            "{name}: {launch}"
        );
        assert_eq!(
            launch["dag_sets"],
            if expected_dags.is_empty() {
                Value::Null
            } else {
                json!(expected_dags)
            },
            "{name}: {launch}"
        );
        world.until("both graph scopes to launch", |world| {
            ["node-scope.yaml", "dag-scope.yaml"].iter().all(|graph| {
                world.invocations().iter().any(|call| {
                    call["tool"] == "oneagentgraph"
                        && call["args"].as_array().is_some_and(|args| {
                            args.get(1)
                                .and_then(Value::as_str)
                                .is_some_and(|path| path.ends_with(graph))
                                && args
                                    .iter()
                                    .any(|arg| arg == &format!("onepipeline.run_id={name}"))
                        })
                })
            })
        });
        for (graph, expected) in [
            ("node-scope.yaml", &expected_nodes),
            ("dag-scope.yaml", &expected_dags),
        ] {
            let call = world
                .invocations()
                .into_iter()
                .find(|call| {
                    call["tool"] == "oneagentgraph"
                        && call["args"].as_array().is_some_and(|args| {
                            args.get(1)
                                .and_then(Value::as_str)
                                .is_some_and(|path| path.ends_with(graph))
                                && args
                                    .iter()
                                    .any(|arg| arg == &format!("onepipeline.run_id={name}"))
                        })
                })
                .unwrap_or_else(|| panic!("{name}: no {graph} launch: {}", world.dump()));
            let sets: Vec<&str> = call["args"]
                .as_array()
                .expect("argv")
                .windows(2)
                .filter(|pair| pair[0] == "--set")
                .filter_map(|pair| pair[1].as_str())
                .filter(|set| {
                    set.starts_with("members.worker.agent.model=")
                        || set.starts_with("members.monitor.agent.model=")
                })
                .collect();
            assert_eq!(
                sets.as_slice(),
                expected.as_slice(),
                "{name}: {graph} launched with wrong sets: {call}"
            );
        }
    }
    let path = world.plan(
        "malformed",
        &plan_of("malformed", vec![agent("build", &[])]),
    );
    let mut command = world.cmd(&[
        "start",
        &path,
        "--attach",
        "--launch-config",
        config.to_str().expect("path"),
    ]);
    command.env("ONEPIPELINE_NODE_SETS", "members.worker.model=not-json");
    world
        .run_on(command, "malformed node sets")
        .exited(REFUSED)
        .err_has("ONEPIPELINE_NODE_SETS");
    assert!(!world.run_file("malformed", "launch.json").exists());
    let path = world.plan(
        "malformed-dag",
        &plan_of("malformed-dag", vec![agent("build", &[])]),
    );
    let mut command = world.cmd(&[
        "start",
        &path,
        "--attach",
        "--launch-config",
        config.to_str().expect("path"),
    ]);
    command.env("ONEPIPELINE_DAG_SETS", "not-json");
    world
        .run_on(command, "malformed dag sets")
        .exited(REFUSED)
        .err_has("ONEPIPELINE_DAG_SETS");
    assert!(!world.run_file("malformed-dag", "launch.json").exists());
    let older = world.root.join("old-launch-sets.json");
    for key in ["node_sets", "dag_sets"] {
        std::fs::write(&older, format!(r#"{{"schema_version":9,"{key}":[]}}"#))
            .expect("older config written");
        let name = format!("older-{key}");
        let path = world.plan(&name, &plan_of(&name, vec![agent("build", &[])]));
        world
            .run(&[
                "start",
                &path,
                "--attach",
                "--launch-config",
                older.to_str().expect("path"),
            ])
            .exited(REFUSED)
            .err_has(key)
            .err_has("schema 10");
        assert!(!world.run_file(&name, "launch.json").exists());
    }
}

#[test]
fn invalid_run_wide_node_set_is_refused_before_launch() {
    let world = World::new("launch-node-set-refusal");
    let path = world.plan(
        "bad-node-set",
        &plan_of("bad-node-set", vec![agent("build", &[])]),
    );
    world
        .run(&[
            "start",
            &path,
            "--attach",
            "--node-set",
            "members.absent.agent.model=wrong",
        ])
        .exited(REFUSED)
        .err_has("build")
        .err_has("node-scope.yaml")
        .err_has("members.absent.agent.model=wrong");
    assert!(!world.run_file("bad-node-set", "launch.json").exists());
    assert!(!world.was_invoked("oneagentgraph", &["run"]));
}

#[test]
fn dag_override_is_checked_against_its_selected_graph_before_launch() {
    let world = World::new("launch-dag-set-refusal");
    let path = world.plan(
        "bad-dag-set",
        &plan_of("bad-dag-set", vec![agent("build", &[])]),
    );
    world
        .run(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.shipped_dag_graph(),
            "--set",
            "members.absent.agent.model=wrong",
        ])
        .exited(REFUSED)
        .err_has("dag-scope.yaml")
        .err_has("members.absent.agent.model=wrong");
    assert!(!world.run_file("bad-dag-set", "launch.json").exists());
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The headline of the roundless contract: a plan runs with no agent at all.
///
/// Default flags, a dependency chain, and nothing launched but the dispatches
/// themselves — every downstream node started by the settlement of the one
/// before it, with no round anywhere in the record.
#[test]
fn a_dependency_chain_runs_to_completion_under_start_with_no_agent_graph() {
    let world = World::new("driver-continuous");
    let path = world.plan(
        "chained",
        &plan_of(
            "chained",
            vec![
                agent("first", &[]),
                agent("second", &["first"]),
                agent("third", &["second"]),
            ],
        ),
    );
    world
        .run(&["start", &path])
        .exited(0)
        .out_has("\"settlement\":\"complete\"");

    // No agent graph was launched: `--dag-graph` defaults to `off`, so the only
    // thing the sibling was asked for is the three node dispatches.
    let dag_launches = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["args"][1]
                .as_str()
                .is_some_and(|graph| graph.ends_with("dag-scope.yaml"))
        })
        .count();
    assert_eq!(
        dag_launches,
        0,
        "a run with default flags launched an agent graph: {:?}",
        world.invocations()
    );

    // Each node became ready on its dependency settling, and was dispatched from
    // there. The order is the chain's, and there is no round event in it.
    let kinds = world.kinds("chained");
    assert!(
        kinds.iter().all(|kind| !kind.starts_with("round-")),
        "a round event reached the journal: {kinds:?}"
    );
    let ready: Vec<String> = world
        .events_of("chained", "node-ready")
        .iter()
        .map(|event| event["labels"]["node"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(ready, vec!["first", "second", "third"]);

    // Dispatched immediately on settlement, not after any barrier: each node's
    // dispatch follows the previous node's settlement with nothing between them.
    let sequence: Vec<String> = world
        .journal("chained")
        .iter()
        .filter(|event| event["kind"] == "node-dispatched" || event["kind"] == "node-settled")
        .map(|event| {
            format!(
                "{} {}",
                event["kind"].as_str().unwrap_or(""),
                event["labels"]["node"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert_eq!(
        sequence,
        vec![
            "node-dispatched first",
            "node-settled first",
            "node-dispatched second",
            "node-settled second",
            "node-dispatched third",
            "node-settled third",
        ]
    );
    assert_eq!(
        world.run_json("chained", "result.json")["state"],
        "complete"
    );
}

#[test]
fn the_launch_record_exists_before_the_member_the_launcher_starts_reads_the_ledger() {
    let world = World::new("driver-ordering");
    // The observer is held at its first instruction, *after* it has recorded
    // what the ledger held. Holding it there is what makes this about the
    // launcher's ordering and nothing else.
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let path = world.plan("ordered", &plan_of("ordered", vec![agent("build", &[])]));
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ])
        .exited(0);

    world.until("the observer to read the run's ledger", |world| {
        !world.observer_saw().is_empty()
    });
    // A member that opens the run's ledger dies on a file nobody wrote if the
    // record is written second, and the run then sits at `run-started` with
    // nothing driving it: a mysteriously hung run rather than the ordering bug
    // it is.
    let saw = world.observer_saw();
    assert_eq!(saw[0]["run"], "ordered");
    assert_eq!(
        saw[0]["launch_record"],
        json!(true),
        "a launched member was started before the launch record existed: {saw:?}"
    );
    // And the retained driver claimed the run, which `start --detach` waits for
    // and would have refused without.
    assert_ne!(world.run_json("ordered", "launch.json")["pid"], json!(0));
    world.release("observer.go");
    world.release("build.go");
}

/// The observer's own pacemaker dying on an identity the producer could not
/// classify reaches the manager as a finding, from a **detached** driver whose
/// observer logs rather than relays.
///
/// A retained driver's observer writes to the driver log, which nothing else
/// reads, so the driver reads the observer's envelopes out of it for this one
/// thing. No node is involved and none is failed: the observer goes on watching.
#[test]
fn a_detached_observers_unclassified_provider_death_reaches_the_manager_as_a_finding() {
    let world = World::new("driver-observer-unclassified");
    // The pacemaker is single-sided, so its stream names what its chain stepped
    // past and never the candidate that then ran; the finding says so.
    world.script("observer.refused", "- - fake-provider/first auth\n");
    world.script(
        "observer.died-as",
        "provider-failure unclassified the pacemaker's turn produced no usable result\n",
    );
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let run = start_detached_observed(&world, "observed-unclassified", vec![agent("build", &[])]);

    world.until("the observer's death to reach the manager", |world| {
        world
            .events_of(&run, "planner-surface-queued")
            .iter()
            .any(|event| event["payload"]["kind"] == "finding")
    });
    let findings: Vec<serde_json::Value> = world
        .events_of(&run, "planner-surface-queued")
        .into_iter()
        .filter(|event| event["payload"]["kind"] == "finding")
        .collect();
    assert_eq!(findings.len(), 1, "{findings:?}");
    let finding = &findings[0]["payload"];
    assert_eq!(finding["blocking"], false, "{finding}");
    assert!(
        findings[0]["labels"]["node"].is_null(),
        "the observer's finding was attributed to a node: {finding}"
    );
    let message = finding["message"]
        .as_str()
        .expect("a finding says something");
    for named in [
        "the run's observer graph (member 'check-in')",
        "stopped at a candidate the stream did not name",
        "stepped past: fake-provider/first [auth]",
        "detail: the pacemaker's turn produced no usable result",
    ] {
        assert!(
            message.contains(named),
            "the finding does not say {named:?}:\n{message}"
        );
    }
    // The run itself is untouched: its node is still in flight and nothing
    // settled on the observer's death.
    assert!(world.events_of(&run, "node-settled").is_empty());
    world
        .run(&["next", &run])
        .exited(0)
        .out_has("stepped past: fake-provider/first [auth]");

    world.release("observer.go");
    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");
}

/// The same death reaches the manager from an **attached** launch, whose
/// observer relays rather than logs.
///
/// The other of the two ways an observer's stream reaches this crate. What an
/// attach relays into the merged store is read for the same one thing on the
/// way through, so which way a run was launched does not decide whether its
/// supervisor hears about a chain that stopped.
#[test]
fn an_attached_observers_unclassified_provider_death_reaches_the_manager_as_a_finding() {
    let world = World::new("driver-observer-unclassified-attached");
    world.script("observer.refused", "- - fake-provider/first auth\n");
    world.script(
        "observer.died-as",
        "provider-failure unclassified the pacemaker's turn produced no usable result\n",
    );
    let path = world.plan(
        "attached-unclassified",
        &plan_of("attached-unclassified", vec![agent("build", &[])]),
    );
    world
        .run(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ])
        .exited(0);
    let run = "attached-unclassified";
    // This observer exits as soon as it has said its piece, so the launch starts
    // another in its place — which dies the same way — until the run settles.
    // Every one of those is a chain that stopped, and every one is raised: a
    // pacemaker that dies on every restart is exactly the incident.
    let findings: Vec<serde_json::Value> = world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter(|event| event["payload"]["kind"] == "finding")
        .collect();
    let deaths = world.events_of(run, "member-died").len();
    assert!(
        deaths >= 1,
        "the observer's death never reached the merged store"
    );
    assert_eq!(
        findings.len(),
        deaths,
        "one finding per death the observer published: {findings:?}"
    );
    for finding in &findings {
        let message = finding["payload"]["message"]
            .as_str()
            .expect("a finding says something");
        // Each restarted observer's chain is its own: what the one before it
        // stepped past is named once, on that one's finding.
        assert!(
            message.contains("the run's observer graph (member 'check-in')")
                && message.contains("stepped past: fake-provider/first [auth]\n"),
            "{message}"
        );
        assert!(finding["labels"]["node"].is_null(), "{finding}");
    }
    // And the run settled complete beside them: nothing was failed on this.
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

#[test]
fn an_attached_start_returns_when_the_graph_completes() {
    let world = World::new("driver-attach");
    let path = world.plan("attached", &plan_of("attached", vec![agent("build", &[])]));
    let started = world.run(&["start", &path, "--attach"]);
    started.exited(0).out_has("\"settlement\":\"complete\"");
}

#[test]
fn an_attach_returns_exit_three_when_nothing_is_driving_the_run() {
    let world = World::new("driver-unattended");
    let path = world.plan(
        "unattended",
        &plan_of("unattended", vec![agent("build", &[])]),
    );
    // The one node fails, so nothing is ready, nothing is waiting on a person,
    // and no surface is blocking: the run is simply not being driven any more.
    world.script("build.fail", "1");
    world
        .run(&["start", &path, "--attach"])
        .exited(NOTHING_DRIVING)
        .out_has("\"settlement\":\"unattended\"");
}

/// A run parked on a person is *awaiting the planner*, not abandoned.
///
/// The distinction the exit codes draw: exit 3 sends an operator to intervene in
/// a run nothing is driving, and a run waiting for an attestation is doing
/// exactly what it should.
#[test]
fn an_attach_returns_awaiting_planner_when_a_decision_point_is_all_that_is_left() {
    let world = World::new("driver-awaiting");
    let path = world.plan(
        "awaiting",
        &plan_of("awaiting", vec![human("approve", &[])]),
    );
    world
        .run(&["start", &path, "--attach"])
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");
    assert_eq!(
        world.events_of("awaiting", "decision-pending").len(),
        1,
        "the decision point was never reported: {:?}",
        world.kinds("awaiting")
    );
}

/// A live driver that has stopped writing reads `PARKED` — and is still driving.
///
/// The driver is alive with a dispatch held open, so its pid proves nothing about
/// progress, and a quiet journal proves nothing about the driver either: a relay
/// blocked on a slow dispatch reads exactly like this and then writes again. So
/// every reader agrees it is driven — `status`, `runs`, `status --json` — and
/// the advice names the live pid, how long the journal has been quiet and
/// `stop`, never `adopt`, and `adopt` refuses it naming that pid. Offering it to
/// an adoption is what ended live work (onepipeline#526, onepipeline#528).
#[test]
fn a_live_driver_that_has_stopped_writing_reads_parked_driven_and_not_adoptable() {
    let world = World::new("driver-parked");
    world.script("build.wait", "hold");
    let (run, pid) = start_detached_announcing(&world, "quiet", vec![agent("build", &[])]);
    let parked = |argv: &[&str]| {
        let mut command = world.cmd(argv);
        // A second of silence is enough to call it: what is under test is the
        // verdict, not the threshold.
        command.env("ONEPIPELINE_PARKED_AFTER_SECONDS", "1");
        world.run_on(command, &argv.join(" "))
    };

    // An update nobody has read, which is no decision: the run still goes quiet,
    // and its live driver will read the update, so `runs` keeps saying so.
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "the gate is slow",
        ])
        .exited(0);
    world.until("the run to be reported parked", |_| {
        parked(&["status", &run]).stdout.contains("PARKED")
    });

    let alive = format!("driver pid {pid} is alive");
    for rendered in [parked(&["status", &run]), parked(&["runs"])] {
        rendered
            .exited(0)
            .out_has("PARKED")
            .out_has(&alive)
            .out_has("its journal has been quiet for ")
            .out_has("onepipeline stop quiet");
        assert!(!rendered.stdout.contains("adopt"), "{}", rendered.stdout);
        assert!(
            !rendered.stdout.contains("DRIVER DEAD"),
            "{}",
            rendered.stdout
        );
    }

    parked(&["runs"])
        .out_has("1 planner update(s) waiting (1 finding)")
        .out_has("onepipeline next quiet");

    let reading = parked(&["status", &run, "--json"]).json();
    assert_eq!(reading["liveness"], "PARKED", "{reading}");
    assert_eq!(reading["word"], "PARKED", "{reading}");
    assert_eq!(reading["driven"], true, "{reading}");
    assert_eq!(reading["ending"], Value::Null, "{reading}");
    assert_eq!(reading["paused"], Value::Null, "{reading}");

    // Refused the way an `ACTIVE` run is, naming the live driver — and that
    // driver is left driving: nothing was signalled and nothing adopted.
    parked(&["adopt", &run])
        .exited(REFUSED)
        .err_has(&format!("still being driven by driver pid {pid} (PARKED)"))
        .err_has("onepipeline stop quiet");
    assert!(world.events_of(&run, "driver-adopted").is_empty());
    assert_eq!(parked(&["status", &run, "--json"]).json()["driven"], true);

    world.release("build.go");
    world.until(
        "the driver it refused to displace to finish the run",
        |world| world.run(&["status", &run]).stdout.contains("SETTLED"),
    );
}

/// A live, quiet run whose launch record names no pid — the record an older
/// build wrote — is still `PARKED` and driven: its advice says its driver is
/// alive without inventing a pid, and `adopt` refuses it all the same.
#[test]
fn a_parked_run_whose_record_names_no_pid_is_advised_and_refused_without_one() {
    let world = World::new("driver-parked-no-pid");
    world.script("build.wait", "hold");
    let run = start_detached(&world, "unnamed", vec![agent("build", &[])]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    // llmlint: ignore-block[tests_mirror_real_usage] a launch record written by **another
    // build** is the input here, and there is no invocation a user can type that produces
    // one: this build names its driver on every record. What is written is the record as
    // that build left it, and everything then asserted is the real compiled binary reading
    // it — as `writeback_budget.rs` states an older build's launch record.
    let launch = world.run_file(&run, "launch.json");
    let mut older = world.run_json(&run, "launch.json");
    let record = older.as_object_mut().expect("a launch record");
    record.remove("pid").expect("this build names its driver");
    record.remove("started");
    std::fs::write(&launch, older.to_string()).expect("the older record is written");
    // llmlint: ignore-end[tests_mirror_real_usage]

    let parked = |argv: &[&str]| {
        let mut command = world.cmd(argv);
        command.env("ONEPIPELINE_PARKED_AFTER_SECONDS", "1");
        world.run_on(command, &argv.join(" "))
    };
    world.until("the run to be reported parked", |_| {
        parked(&["status", &run]).stdout.contains("PARKED")
    });
    // `status <RUN>` and `adopt` read the record; `runs` reads the summary the
    // live driver keeps writing, which still names it.
    let rendered = parked(&["status", &run]);
    rendered
        .exited(0)
        .out_has("PARKED: its driver is alive and its journal has been quiet for ")
        .out_has("onepipeline stop unnamed");
    assert!(
        !rendered.stdout.contains("driver pid"),
        "{}",
        rendered.stdout
    );
    assert!(!rendered.stdout.contains("adopt"), "{}", rendered.stdout);
    assert_eq!(parked(&["status", &run, "--json"]).json()["driven"], true);
    parked(&["adopt", &run])
        .exited(REFUSED)
        .err_has("run 'unnamed' is still being driven (PARKED)")
        .err_has("onepipeline stop unnamed");
    assert!(world.events_of(&run, "driver-adopted").is_empty());

    world.release("build.go");
    world.until(
        "the driver it refused to displace to finish the run",
        |world| world.run_file(&run, "result.json").is_file(),
    );
}

/// A live driver gone quiet after **every node of its graph settled** is still
/// driving: it has written no ending yet, so the run reads `PARKED`, driven, and
/// neither ended nor paused — the reading a run nothing drives would give that
/// graph is an ending, and calling it one while its driver works is what lets a
/// follow-up race the driver (onepipeline#528).
///
/// What keeps the driver alive and quiet is a real step of its own close-out: it
/// has written its result and waits at the run's handover gate to journal its
/// `driver-exited` and let go, and this journey holds that gate — as
/// `unwatched.rs`'s detached handback journey does. That wait is bounded by the
/// gate's thirty-second patience rather than by the 2.25-second close-out wait
/// on a write-back, which is what a held settlement write-back would give: a
/// window a loaded host spent before the journey's reads were done.
#[test]
fn a_live_driver_quiet_over_a_settled_graph_reads_parked_driven_and_not_ended() {
    let world = World::new("driver-parked-settled");
    world.script("build.wait", "hold");
    let (run, driver) =
        start_detached_announcing(&world, "settledquiet", vec![agent("build", &[])]);
    world.until("the node to be dispatched", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    // llmlint: ignore-block[tests_mirror_real_usage] no verb holds a run's handover gate
    // past its own two file operations, so none can stop a driver between its result and
    // its last append; an entry naming this live test process is a holder the driver
    // cannot show has gone, and it waits for it exactly as it waits for a submitter.
    let gate = world.run_file(&run, "channel/handover");
    std::fs::create_dir_all(&gate).expect("the gate is there");
    let held = gate.join(format!("{:020}", 1));
    std::fs::write(&held, format!("{} e2e-gate-holder", std::process::id()))
        .expect("the gate is held");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("build.go");
    world.until("the driver to write its result", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    let parked = |argv: &[&str]| {
        let mut command = world.cmd(argv);
        command.env("ONEPIPELINE_PARKED_AFTER_SECONDS", "1");
        world.run_on(command, &argv.join(" "))
    };
    world.until("the settled run to be reported parked", |_| {
        parked(&["status", &run, "--json"]).json()["liveness"] == "PARKED"
    });
    let reading = parked(&["status", &run, "--json"]).json();
    assert_eq!(reading["driven"], true, "{reading}");
    assert_eq!(reading["ending"], Value::Null, "{reading}");
    assert_eq!(reading["paused"], Value::Null, "{reading}");
    parked(&["adopt", &run]).exited(REFUSED).err_has(&format!(
        "still being driven by driver pid {driver} (PARKED)"
    ));
    assert!(world.events_of(&run, "driver-adopted").is_empty());
    assert!(
        world.events_of(&run, "driver-exited").is_empty(),
        "the driver let go of the run before the journey read it"
    );

    std::fs::remove_file(&held).expect("the gate is let go");
    world.until("the driver it refused to displace to hand back", |_| {
        crate::harness::process_ended(driver)
    });
    assert_eq!(world.events_of(&run, "driver-exited").len(), 1);
    assert!(world.events_of(&run, "driver-adopted").is_empty());
}

/// The same silence, with a decision point outstanding, is *not* parked.
///
/// The discriminating counterpart to the journey above: identical held dispatch,
/// identical live pid, identical quiet ledger, and the one difference is a human
/// node nobody has attested. A run waiting on a person is doing exactly what it
/// should, so reporting it `PARKED` tells an operator its driver may be wedged
/// and offers them `stop` — which would cost the held dispatch for nothing.
#[test]
fn a_quiet_driver_holding_a_decision_point_reads_as_active_rather_than_parked() {
    let world = World::new("driver-quiet-deciding");
    // The held dispatch keeps the pid alive and the ledger silent; the human node
    // beside it is independent of that dispatch, so it is ready and unattested
    // while the run goes quiet — which is what makes the decision outstanding.
    world.script("build.wait", "hold");
    let run = start_detached(
        &world,
        "deciding",
        vec![agent("build", &[]), human("approve", &[])],
    );

    // Wait for the state the verdict is read against: the dispatch is held open,
    // so from here the ledger has nothing further to write.
    world.until("the held node to be dispatched", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    // Past the threshold the neighbouring journey parks at, so silence alone can
    // no longer be what keeps this verdict `ACTIVE`.
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(2));

    let mut status = world.cmd(&["status", &run]);
    status.env("ONEPIPELINE_PARKED_AFTER_SECONDS", "1");
    let rendered =
        String::from_utf8_lossy(&status.output().expect("the binary runs").stdout).to_string();
    assert!(
        !rendered.contains("PARKED"),
        "a run waiting on a person was reported parked: {rendered}"
    );
    assert!(
        rendered.contains("ACTIVE"),
        "a run waiting on a person is not reported active: {rendered}"
    );
    world.release("build.go");
}

/// A driver that died with a dispatch held open reads `DRIVER DEAD`, and the
/// adoption that status offers takes the run over and finishes the work.
#[test]
fn a_driver_that_died_mid_dispatch_is_adoptable_and_the_fresh_one_finishes_it() {
    let world = World::new("driver-adopt-dead-mid-dispatch");
    world.script("build.wait", "hold");
    let (run, pid) = start_detached_announcing(&world, "idle", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    assert_eq!(end_driver(&world, &run), pid);
    world
        .run(&["status", &run])
        .out_has("DRIVER DEAD: nothing is driving this run; adopt it or stop it");

    // The hint has to be a hint that works. The adoption stays attached until the
    // run settles, so the work it picks up is released from beside it: the node
    // the dead driver left in flight is re-dispatched by the fresh one, and this
    // is that dispatch being let go.
    let adopt = world.cmd(&["adopt", &run]);
    let adopted = std::thread::scope(|scope| {
        scope.spawn(|| {
            world.until("the fresh driver to re-dispatch the held node", |world| {
                world.events_of(&run, "node-dispatched").len() >= 2
            });
            world.release("build.go");
        });
        world.run_on(adopt, "adopt")
    });
    adopted.exited(0);
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 1);
    // And the work the dead driver had in flight was offered to the fresh one: a
    // node left recorded as running is a node nothing runs and nothing settles,
    // which is a loop that spins on it for good.
    assert_eq!(
        world.run_json(&run, "result.json")["state"],
        "complete",
        "the adopted run did not finish the work it took over:\n{}",
        world.dump()
    );
}

#[test]
fn a_dead_driver_reads_as_driver_dead_and_adopt_is_the_way_back() {
    let world = World::new("driver-dead");
    let path = world.plan(
        "orphaned",
        &plan_of("orphaned", vec![human("approve", &[])]),
    );
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
            "--set",
            "members.monitor.agent.model=adopted model",
        ])
        .exited(0);
    let run = "orphaned".to_string();
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);

    // Waiting on a person, so its word is `PAUSED` and its advice is the action;
    // the verdict on its driver is still `DRIVER DEAD`.
    world
        .run(&["runs"])
        .exited(0)
        .out_has("PAUSED")
        .out_has("onepipeline attest orphaned approve");
    assert_eq!(
        world.run(&["status", &run, "--json"]).json()["liveness"],
        "DRIVER DEAD"
    );

    // The ledger is intact, so a fresh driver takes it over.
    let launches_before = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph" && call["args"][0] == "run")
        .count();
    let adopted = world.run(&["adopt", &run]);
    adopted.exited(0);
    // The adoption, and — returning on the decision — its hand-off to a driver that waits on it.
    let adoptions = world.events_of(&run, "driver-adopted");
    assert_eq!(adoptions.len(), 2, "{adoptions:?}");
    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], 2);
    // The dead driver's evidence moves aside rather than being truncated.
    assert!(world.run_file(&run, "launch.pre-adopt-1.json").exists());
    let launches = world.invocations();
    let relaunched = launches
        .iter()
        .filter(|call| call["tool"] == "oneagentgraph" && call["args"][0] == "run")
        .nth(launches_before)
        .expect("adopt relaunched the dag graph");
    let args = relaunched["args"].as_array().expect("recorded argv");
    let set_at = args
        .iter()
        .position(|arg| arg == "--set")
        .expect("the adopted launch retained --set");
    assert_eq!(
        args[set_at + 1],
        "members.monitor.agent.model=adopted model"
    );
}

/// A driver ended and not yet reaped — what a loaded host leaves until `init`
/// gets to the orphan — is not yet a run nothing is driving: the engine reads a
/// zombie as the driver it was, so an adoption made then is refused. This suite's
/// way of ending a driver has to wait that out for the journeys built on it, so
/// the reaping is held back here, by this process standing in for `init`.
#[cfg(target_os = "linux")]
#[test]
fn a_driver_ended_on_a_host_slow_to_reap_it_leaves_a_run_an_adoption_can_take() {
    // SAFETY: sets an attribute of this process, which runs this test alone.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) },
        0,
        "this process could not stand in for init"
    );
    let world = World::new("driver-end-unreaped");
    world.script("build.wait", "hold");
    let (run, displaced) =
        start_detached_announcing(&world, "slow-reap", vec![agent("build", &[])]);
    world.until("the held node to be dispatched", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    let raw = libc::pid_t::try_from(displaced).expect("a pid");
    let reaper = std::thread::spawn(move || {
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(2));
        // SAFETY: a null status asks for no write, and the pid is this process's orphan.
        unsafe { libc::waitpid(raw, std::ptr::null_mut(), 0) }
    });

    assert_eq!(end_driver(&world, &run), displaced);
    world.run(&["adopt", &run, "--detach"]).exited(0);

    assert_eq!(reaper.join().expect("the reaper finished"), raw);
    world.until("the fresh driver to re-dispatch the held node", |world| {
        world.events_of(&run, "node-dispatched").len() >= 2
    });
    world.release("build.go");
    world.until("the adopted run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");
}

/// A detached adoption returns as soon as a driver has the run, and the driver
/// it leaves behind is the one every claim the run records names.
///
/// The case this exists for: a session supervising several runs recovers one of
/// them without blocking on it. Before the pair reached this verb an adoption
/// could only run attached, so taking one run back held the session watching the
/// others, and the only way out was backgrounding the launcher by hand.
///
/// The ordering is the hard half. An adoption checks ownership, refuses a run
/// something is driving, ends a driver holding a run nothing is driving, and
/// takes the ownership lock before it writes — and a detaching one must do none
/// of the writing on behalf of the process that will actually drive. So the
/// three claims are read back here: the record's pid, the lock's, and what the
/// adoption moved aside.
///
/// The driver it takes the run from is ended by pid first: one alive and only
/// quiet is `PARKED`, still driving, and refused.
#[test]
fn a_detached_adoption_leaves_a_driver_holding_the_run_its_record_names() {
    let world = World::new("driver-adopt-detached");
    // A dispatch held open, so the run keeps a driver: a run whose loop returns
    // has nothing left to say who is driving it a moment later.
    world.script("build.wait", "hold");
    let (run, displaced) =
        start_detached_announcing(&world, "handed-over", vec![agent("build", &[])]);
    // Ended only once it has dispatched: a driver ended between `node-ready`
    // and its dispatch would leave the re-dispatch below the only one.
    world.until("the held node to be dispatched", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    let displaced_identity = identity_in(&world.run_json(&run, "launch.json"));
    assert_eq!(end_driver(&world, &run), displaced);

    let adopted = world.run(&["adopt", &run, "--detach"]);
    adopted.exited(0);

    // The launch record a detached launch prints: an operator who detached has
    // to be told what to address.
    let announced: serde_json::Value =
        serde_json::from_str(adopted.stdout.trim()).unwrap_or_else(|error| {
            panic!(
                "a detached adoption announces itself: {error}: {}",
                adopted.stdout
            )
        });
    assert_eq!(announced["run_id"], run.as_str());
    assert_eq!(
        announced["commands"]["next"],
        format!("onepipeline next {run}")
    );
    assert_eq!(
        announced["commands"]["monitor"],
        format!("onepipeline monitor {run}")
    );
    let driver = announced["pid"]
        .as_u64()
        .unwrap_or_else(|| panic!("the adoption announced no driver: {announced}"));
    // Told apart by pid **and** start: a host may hand the displaced driver's
    // freed pid straight to the one retained in its place.
    let retained = identity_in(&world.run_json(&run, "launch.json"));
    assert_eq!(retained.0, driver);
    assert_ne!(
        retained, displaced_identity,
        "the adoption announced the driver it had just displaced"
    );

    // One writer of each: the process the record names is the process holding
    // the lock, and both are the driver the launcher retained rather than the
    // launcher, which has already returned.
    assert_eq!(world.run_json(&run, "launch.json")["pid"], json!(driver));
    assert_eq!(world.run_json(&run, "owner.lock")["pid"], json!(driver));
    // And the launcher claimed nothing on that driver's behalf: what the
    // adoption moved aside is the record as it stood immediately before the
    // adopting write, and it still names the driver the run was taken *from* —
    // which it could not if this process had written itself in first.
    assert_eq!(
        world.run_json(&run, "launch.pre-adopt-1.json")["pid"],
        json!(displaced),
        "the launcher wrote itself into the record it was about to hand over"
    );
    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], json!(1));
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 1);

    // And the driver left behind is driving: the node the displaced one had in
    // flight is dispatched again, and the run it was holding settles.
    world.until("the fresh driver to re-dispatch the held node", |world| {
        world.events_of(&run, "node-dispatched").len() >= 2
    });
    world.release("build.go");
    world.until("the adopted run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(&run, "result.json")["state"],
        "complete",
        "the run the detached adoption left behind did not finish:\n{}",
        world.dump()
    );
}

/// A driver that dies on its way up is the failure it is, carrying its own
/// words — not an exit 0 and a pid for a process that is already gone.
///
/// A detached adoption is the one caller that never waits for what it started,
/// and the driver's refusal goes to a file the launcher is about to walk away
/// from, so without this the run would be left undriven with nothing said.
///
/// The fault is placed where **only the retained driver** can meet it: the
/// launcher's own checks read the launch record and the run's liveness, and both
/// are intact here. What is not is the ownership lock the fresh driver has to
/// take before it may write anything — which is the last thing an adoption does
/// in the process that will drive, and the first thing that can refuse it there.
#[test]
fn a_detached_adoption_whose_driver_dies_is_refused_with_what_that_driver_said() {
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command corrupts a run's
    // own ownership lock. A half-written lock is an external-state fault — a host that
    // died mid-write — so the arrangement mutates that persisted boundary directly;
    // the adoption, its refusal, and every observation still go through the compiled
    // binary. `dispatch::broken_launch_records_refuse_the_adoption_before_direct_or_lifecycle_dispatch`
    // arranges the neighbouring fault the same way.
    let world = World::new("driver-adopt-detached-refused");
    // Its one node fails, leaving its driver nothing it can move, and it lets go.
    world.script("broken.fail", "1");
    let (run, driver) =
        start_detached_announcing(&world, "half-written", vec![agent("broken", &[])]);
    world.until("the driver to let go of the run", |world| {
        world
            .run(&["status", &run, "--json"])
            .stdout
            .contains("\"driven\":false")
    });
    let died = world.run_json(&run, "launch.json")["pid"].clone();
    assert_eq!(died, json!(driver));
    // Undriven is read once the driver has released the lock this journey is
    // about to break; it waits for the process too, so nothing the driver does
    // on its way out lands after the break.
    world.until("the driver to exit", |_| {
        crate::harness::process_ended(driver)
    });

    std::fs::write(world.run_file(&run, "owner.lock"), "not json")
        .expect("the ownership lock is half-written");

    let adopted = world.run(&["adopt", &run, "--detach"]);
    adopted.exited(REFUSED);
    adopted.err_has("did not claim it");
    // Its own words, out of the log the launcher is walking away from, and the
    // log named so the rest of them can be read.
    adopted.err_has("an unreadable lock");
    adopted.err_has("driver.log");
    assert!(
        adopted.stdout.trim().is_empty(),
        "a refused adoption printed a launch record anyway: {}",
        adopted.stdout
    );

    // And nothing claimed the run on that driver's behalf: the record still
    // names the driver that died rather than the one that never came up, so the
    // run reads as what it is — undriven, and adoptable once the lock is dealt
    // with.
    let record = world.run_json(&run, "launch.json");
    assert_eq!(
        record["pid"], died,
        "the record names a driver that never ran"
    );
    assert_eq!(record["adoptions"], json!(0));
    assert!(
        world
            .run(&["status", &run, "--json"])
            .stdout
            .contains("\"driven\":false"),
        "a run whose adoption was refused is not reported as one nothing is driving:\n{}",
        world.dump()
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

#[test]
fn a_detached_adoption_reports_an_observer_that_refuses_to_relaunch() {
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command edits a run's
    // durable launch record after its launcher has gone. An unavailable recorded
    // working directory is an external-state fault, so only that premise is arranged
    // at the persisted boundary; the detached adoption, child-process failure, and
    // every observation still go through the compiled binary.
    let world = World::new("driver-adopt-observer-refused");
    let run = start_detached_observed(&world, "observer-refused", vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);
    let mut record = world.run_json(&run, "launch.json");
    record["dir"] = json!(world.run_file(&run, "missing-observer-directory"));
    std::fs::write(world.run_file(&run, "launch.json"), record.to_string())
        .expect("the launch record names an unavailable observer directory");

    let adopted = world.run(&["adopt", &run, "--detach"]);
    adopted.exited(REFUSED);
    adopted.err_has("did not claim it");
    adopted.err_has("not a directory");
    assert!(adopted.stdout.trim().is_empty(), "{}", adopted.stdout);

    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], json!(0));
    assert!(world.run_file(&run, "launch.pre-adopt-1.json").exists());
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 1);
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A driver as a record names it: the pid, and the start that says which
/// process at that pid it is. A pid alone is not one — a host hands a freed pid
/// on, and Windows does so within moments.
type Identity = (u64, String);

/// The driver a record — the launch record or the ownership lock — names.
fn identity_in(record: &Value) -> Identity {
    (
        record["pid"].as_u64().expect("the record names a pid"),
        record["started"]
            .as_str()
            .filter(|started| !started.is_empty())
            .expect("the record stamps its pid's start")
            .to_owned(),
    )
}

/// An observed run paused on a person's approval, read once its first driver has
/// let go of it: the run each ordering below adopts, and the driver it was taken
/// from.
///
/// `PAUSED` is the word for a paused run nothing drives, so it is read only once
/// that driver has released the run's lock — see
/// [`a_run_reads_let_go_only_once_its_driver_has_released_it`].
fn paused_and_observed(world: &World, name: &str) -> (String, Identity) {
    let run = start_detached_observed(world, name, vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it.
    crate::harness::end_driver(world, &run);
    let displaced = identity_in(&world.run_json(&run, "launch.json"));
    (run, displaced)
}

/// A run reads as let go — nothing driving it, and so `PAUSED` — only once its
/// driver has released the run's lock, not once it has written its last word.
///
/// A driver journals its scratch record and its `driver-exited` inside its final
/// handover, *before* it releases the lock. Read as let go there, the run told
/// an operator to adopt it while its lock was still held: the adoption's own
/// driver was then refused by that lock, and a fault arranged on the lock was
/// removed by the release that followed. The failpoint holds the driver inside
/// that window, so the run is read there every time rather than once in a while.
#[test]
fn a_run_reads_let_go_only_once_its_driver_has_released_it() {
    let world = World::new("driver-let-go-once-released");
    let run = "releasing";
    // Its one node fails, leaving its driver nothing it can move: it lets go of the run.
    world.script("build.fail", "1");
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    // llmlint: ignore-block[tests_mirror_real_usage] an ordering failpoint holds the real
    // driver between its last record and its release, which no user-facing input can place.
    // The launch, the run, every reading of it and the adoption are the real CLI's own.
    let release = crate::harness::Rendezvous::failpoint();
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_TEST_RELEASE_GATE", release.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.run_on(start, "start --detach").exited(0);
    let held = release.arrived();

    // Its last word is written and its lock is still held: the run is driven.
    assert_eq!(world.events_of(run, "driver-exited").len(), 1);
    assert_eq!(
        world.run_json(run, "owner.lock")["pid"],
        world.run_json(run, "launch.json")["pid"],
        "the held driver no longer holds the run"
    );
    let status = world.run(&["status", run, "--json"]);
    status.exited(0).out_has("\"driven\":true");
    assert!(
        !status.stdout.contains("ENDED"),
        "the run read as ended while its driver held its lock:\n{}",
        status.stdout
    );
    world
        .run(&["adopt", run, "--detach"])
        .exited(REFUSED)
        .err_has("still being driven");

    let foreign = world.as_session("foreign-label-session");
    foreign
        .run(&["label", run, "--label", "kind=spikes"])
        .exited(REFUSED)
        .err_has("belongs to");

    // Released, it is let go of — while the driver is still running, on its way out.
    held.release();
    world.until("the driver to release the run", |world| {
        world.run(&["status", run]).stdout.contains("ENDED")
    });
    world
        .run(&["status", run, "--json"])
        .exited(0)
        .out_has("\"driven\":false");
    foreign
        .run(&["label", run, "--label", "kind=spikes"])
        .exited(0);
}

/// The run a refused or dead adoption leaves: the record still names the driver
/// it was to be taken from, counts no adoption, and the launcher printed nothing.
fn left_as_it_was(world: &World, run: &str, adopted: &crate::harness::Run, displaced: &Identity) {
    assert!(
        adopted.stdout.trim().is_empty(),
        "a refused adoption printed a launch record anyway: {}",
        adopted.stdout
    );
    let record = world.run_json(run, "launch.json");
    assert_eq!(
        &identity_in(&record),
        displaced,
        "the record names a driver that never ran"
    );
    assert_eq!(record["adoptions"], json!(0));
}

/// Which side of the launcher's first reading of the launch record the retained
/// driver's outcome lands on.
#[derive(Debug, Clone, Copy)]
enum Side {
    /// Held before it reads the record at all, the outcome is already there to
    /// be read the first time it looks.
    BeforeTheFirstReading,
    /// Held once its first reading has found no claim and before it asks whether
    /// the driver has exited — the one place a claim and an exit can land
    /// between the launcher's two questions.
    AfterTheFirstReading,
}

impl Side {
    /// The launcher's own failpoint for this side.
    fn gate(self) -> &'static str {
        match self {
            Self::BeforeTheFirstReading => "ONEPIPELINE_TEST_HANDOVER_UNREAD_GATE",
            Self::AfterTheFirstReading => "ONEPIPELINE_TEST_HANDOVER_READ_GATE",
        }
    }
}

/// What the retained driver does while the launcher is held.
#[derive(Debug, Clone, Copy)]
enum Outcome {
    /// Its observer graph refuses, so it gives up with that graph's words.
    Refuses,
    /// It is killed holding the run's lock, before it has claimed the run.
    Dies,
    /// It claims the run and — the run still paused on its approval, which it waits on —
    /// is ended, as a host going down would end it.
    ClaimsAndExits,
}

/// `adopt --detach` with the launcher held at `side` while its retained driver
/// reaches `outcome` and exits, then let go: what the launcher answers is then
/// decided by an outcome that is provably on that side of its first reading.
///
/// Both processes are the real ones. The launcher meets its own ordering
/// failpoint; the retained driver is held where it starts the run's observer
/// graph, which it does holding the run's lock and before it writes its claim,
/// until the journey lets it go. Answers what the launcher did and the driver it
/// retained, as the lock it took names it.
fn adopt_held(
    world: &World,
    run: &str,
    side: Side,
    outcome: Outcome,
) -> (crate::harness::Run, Identity) {
    world.script("run.hold", "");
    if matches!(outcome, Outcome::Refuses) {
        world.script("run.refuse-after", "0");
    }
    // llmlint: ignore-block[tests_mirror_real_usage] which side of the launcher's first reading
    // a retained driver's outcome lands on is the property, and no user-facing input can place
    // it. The failpoint only orders the real binary; the adoption, the retained driver, and
    // every outcome asserted are the binary's own.
    let launcher = crate::harness::Rendezvous::failpoint();
    let mut adopt = world.cmd(&["adopt", run, "--detach"]);
    adopt.env(side.gate(), launcher.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    // The lock the ended driver left behind, which names a process that is gone: the retained
    // driver is the one whose lock names anybody else.
    let left = std::fs::read_to_string(world.run_file(run, "owner.lock"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|lock| identity_in(&lock));
    std::thread::scope(|scope| {
        let adopting = scope.spawn(|| world.run_on(adopt, "adopt --detach"));
        let held = launcher.arrived();
        world.until("the retained driver to take the run's lock", |world| {
            std::fs::read_to_string(world.run_file(run, "owner.lock"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .is_some_and(|lock| Some(identity_in(&lock)) != left)
        });
        let driver = identity_in(&world.run_json(run, "owner.lock"));
        let pid = u32::try_from(driver.0).expect("a pid");
        match outcome {
            Outcome::Refuses | Outcome::ClaimsAndExits => world.release("run.go"),
            Outcome::Dies => {
                end_lock_holder(world, run);
            }
        }
        if matches!(outcome, Outcome::ClaimsAndExits) {
            world.until("the retained driver to claim the run", |world| {
                identity_in(&world.run_json(run, "launch.json")) == driver
            });
            end_lock_holder(world, run);
        }
        // Ended, not gone: the held launcher is its parent and has not reaped
        // it, so its pid cannot have been handed on and a zombie is all that is
        // left of it.
        world.until("the retained driver to exit", |_| process_ended(pid));
        held.release();
        (adopting.join().expect("the adoption returns"), driver)
    })
}

/// A retained driver that refuses is reported with its words, whether its
/// refusal is already there at the launcher's first reading or lands after it.
#[test]
fn a_detached_adoption_reports_its_driver_refusing_on_either_side_of_its_first_reading() {
    for side in [Side::BeforeTheFirstReading, Side::AfterTheFirstReading] {
        let world = World::new(&format!("driver-adopt-refuses-{side:?}"));
        let (run, displaced) = paused_and_observed(&world, "refuses");
        let (adopted, _) = adopt_held(&world, &run, side, Outcome::Refuses);
        adopted.exited(REFUSED);
        adopted.err_has("did not claim it");
        adopted.err_has("a member that does not exist");
        left_as_it_was(&world, &run, &adopted, &displaced);
    }
}

/// A retained driver that dies holding the run's lock is a refusal naming its
/// log, not a pid for a process that is gone — on either side of the
/// launcher's first reading.
#[test]
fn a_detached_adoption_reports_its_driver_dying_on_either_side_of_its_first_reading() {
    for side in [Side::BeforeTheFirstReading, Side::AfterTheFirstReading] {
        let world = World::new(&format!("driver-adopt-dies-{side:?}"));
        let (run, displaced) = paused_and_observed(&world, "dies");
        let (adopted, _) = adopt_held(&world, &run, side, Outcome::Dies);
        adopted.exited(REFUSED);
        adopted.err_has("did not claim it");
        adopted.err_has("driver.log");
        left_as_it_was(&world, &run, &adopted, &displaced);
    }
}

/// A retained driver that claims the run is announced, even when it has
/// already exited by the time the launcher looks — and when its
/// claim and its exit both land between the launcher's first reading and its
/// asking whether the driver had exited, which a launcher deciding on that
/// exit alone reported as a driver that never claimed the run.
///
/// The driver is told apart from the one it displaced by its pid **and** its
/// start: a host may hand the displaced driver's freed pid straight on. Held
/// before its first reading, the launcher reads that start only once the driver
/// has exited, so it is stamped through the child it holds rather than by a pid
/// a host may no longer describe.
#[test]
fn a_detached_adoption_announces_its_driver_claiming_on_either_side_of_its_first_reading() {
    for side in [Side::BeforeTheFirstReading, Side::AfterTheFirstReading] {
        let world = World::new(&format!("driver-adopt-claims-{side:?}"));
        let (run, displaced) = paused_and_observed(&world, "claims");
        let (adopted, driver) = adopt_held(&world, &run, side, Outcome::ClaimsAndExits);
        adopted.exited(0);
        let announced: Value =
            serde_json::from_str(adopted.stdout.trim()).unwrap_or_else(|error| {
                panic!("{side:?}: no launch record: {error}: {}", adopted.stdout)
            });
        assert_eq!(announced["pid"], json!(driver.0), "{side:?}");
        assert_ne!(
            driver, displaced,
            "{side:?}: the adoption announced the driver it displaced"
        );
        let record = world.run_json(&run, "launch.json");
        assert_eq!(identity_in(&record), driver, "{side:?}");
        assert_eq!(record["adoptions"], json!(1), "{side:?}");
    }
}

/// A run whose observer restart is stopped inside its launch, and the driver
/// that started it.
///
/// The watch restarting an observer runs beside the driver's loop, so this is
/// the state a driver lets go of the run in when a restart is under way. Held
/// rather than raced, so what happens next is the journey's order and not the
/// host's.
struct HeldRestart {
    run: String,
    driver: u32,
    restart: crate::harness::Arrival,
}

/// [`HeldRestart`], with the run's `build` dispatch held inside its own hold
/// beside it: releasing that is what moves the driver on to letting go.
fn a_restart_held_inside_its_launch(
    world: &World,
    name: &str,
    nodes: Vec<Value>,
) -> (HeldRestart, crate::harness::Arrival) {
    // The node's dispatch meets the journey inside its hold, so it is past the
    // point the launch hold below would catch it.
    let build = world.rendezvous("build");
    world.script("observer.wait", "hold");
    let run = start_detached_observed(world, name, nodes);
    let dispatch = build.arrived();
    world.until("the observer to watch", |world| {
        !world.observer_saw().is_empty()
    });
    let driver = world.run_json(&run, "launch.json")["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the record names no driver:\n{}", world.dump()));
    let launches = world.rendezvous("run");
    world.release("observer.go.1");
    let restart = launches.arrived();
    world.unscript("run.rendezvous");
    (
        HeldRestart {
            run,
            driver,
            restart,
        },
        dispatch,
    )
}

/// Correct the run's launch record once its driver has let go, let the held
/// restart finish, and prove the departed driver wrote nothing over the
/// correction and left no observer behind. The corrected record names a
/// directory that is not there; it is returned for the caller to read.
fn the_departed_driver_writes_nothing(world: &World, held: HeldRestart) -> PathBuf {
    let HeldRestart {
        run,
        driver,
        restart,
    } = held;
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command edits a run's
    // durable launch record after its driver has let go. The corrected record is
    // the premise `a_detached_adoption_reports_an_observer_that_refuses_to_relaunch`
    // arranges the same way, at the persisted boundary; the departed driver, its held
    // restart, and every observation still go through the compiled binary.
    let missing = world.run_file(&run, "missing-observer-directory");
    let mut record = world.run_json(&run, "launch.json");
    record["dir"] = json!(missing);
    std::fs::write(world.run_file(&run, "launch.json"), record.to_string())
        .expect("the launch record names an unavailable observer directory");
    // llmlint: ignore-end[tests_mirror_real_usage]

    let observer = restart.pid;
    restart.release();
    world.until("the driver that let go to exit", |_| {
        crate::harness::process_ended(driver)
    });
    assert_eq!(
        world.run_json(&run, "launch.json")["dir"],
        json!(missing),
        "the driver that let go put its own record back over the run's:\n{}",
        world.dump()
    );
    assert!(
        !std::fs::read_to_string(world.run_file(&run, "driver.log"))
            .expect("the driver's log")
            .contains("started another observer graph"),
        "a driver that had let go of the run claimed another observer for it"
    );
    world.until("the observer the restart launched to be ended", |_| {
        crate::harness::process_ended(observer)
    });
    missing
}

/// A driver that lets go of its run writes nothing more to it — not even the
/// observer it was in the middle of restarting — so a record corrected after
/// the run reads as let go is the record the next adoption meets.
#[test]
fn a_restart_finishing_after_its_driver_let_go_writes_nothing_to_the_run() {
    let world = World::new("driver-let-go-restart");
    let (held, dispatch) = a_restart_held_inside_its_launch(
        &world,
        "let-go-restart",
        vec![agent("build", &[]), agent("after", &["build"])],
    );
    let run = held.run.clone();
    // The run's last node fails, leaving its driver nothing it can move, and it lets go.
    world.script("after.fail", "1");
    dispatch.release();
    world.until("the driver to let go of the run", |world| {
        world
            .run(&["status", &run, "--json"])
            .stdout
            .contains("\"driven\":false")
    });
    the_departed_driver_writes_nothing(&world, held);

    let adopted = world.run(&["adopt", &run, "--detach"]);
    adopted.exited(REFUSED);
    adopted.err_has("did not claim it");
    adopted.err_has("not a directory");
}

/// The same of a driver that lets go of its run over an error it reports: the
/// run is free the moment its `driver-exited` is written, so the restart under
/// way then writes nothing either.
#[test]
fn a_restart_finishing_after_its_driver_let_go_over_an_error_writes_nothing_to_the_run() {
    let world = World::new("driver-let-go-restart-error");
    let (held, dispatch) =
        a_restart_held_inside_its_launch(&world, "let-go-error", vec![agent("build", &[])]);
    let run = held.run.clone();
    // llmlint: ignore-block[tests_mirror_real_usage] a queue log that stops being a file
    // under a live driver is a storage fault no verb writes, and is how
    // `driver_exit::a_driver_that_reports_an_error_records_it_while_it_still_holds_the_run`
    // makes the compiled driver's own pass fail; the driver, its held restart, and every
    // observation are the real ones.
    std::fs::create_dir_all(world.run_file(&run, "channel/commands.jsonl"))
        .expect("the queue log is replaced by a directory");
    // llmlint: ignore-end[tests_mirror_real_usage]
    dispatch.release();
    world.until("the driver to record its error", |world| {
        world
            .events_of(&run, "driver-exited")
            .iter()
            .any(|exited| exited["payload"]["settlement"] == "error")
    });
    the_departed_driver_writes_nothing(&world, held);
}

/// A stop that meets a restart already under way waits for it, says so, and
/// then ends the run with the observer that restart started — which is
/// recorded on the run before the stop reads which observer to cancel, rather
/// than started behind it.
#[cfg(unix)]
#[test]
fn a_stop_waits_out_an_observer_restart_under_way_and_ends_what_it_started() {
    let world = World::new("driver-stop-waits-restart");
    let (held, dispatch) =
        a_restart_held_inside_its_launch(&world, "stop-waits", vec![agent("build", &[])]);
    let HeldRestart {
        run,
        driver,
        restart,
    } = held;
    let observer = restart.pid;
    let said = world.root.join("stop.err");
    let mut stop = world.cmd(&["stop", &run]);
    stop.stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&said).expect("the stop's log is made"));
    let mut stopping = stop.spawn().expect("the stop starts");
    world.until("the stop to wait for the restart under way", |_| {
        std::fs::read_to_string(&said)
            .unwrap_or_default()
            .contains("waiting up to")
    });
    restart.release();
    let status = stopping.wait().expect("the stop returns");
    let said = std::fs::read_to_string(&said).expect("the stop's log");
    assert!(status.success(), "the stop was not clean: {status}\n{said}");
    assert!(
        said.contains("for the observer its driver is restarting before the driver is stopped"),
        "{said}"
    );
    assert_eq!(
        world.run_json(&run, "launch.json")["observer_runs"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "the stop answered before the restart it waited for was recorded:\n{}",
        world.dump()
    );
    world.until("the driver to be ended", |_| process_ended(driver));
    world.until("the observer the restart started to be ended", |_| {
        process_ended(observer)
    });
    drop(dispatch);
}

/// A stop that refused lets go of its run's observer restarts. The observer
/// that stopped while it held them is not replaced under it; once it has
/// refused, the run it left running is still being driven, and is watched
/// again.
///
/// Linux only: the refusal is a stop with no `ps` to list the tree with, which
/// reaches the hold only where the driver is proved without one, as Linux proves
/// it from `/proc`. A stop that cannot prove its driver holds nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_stop_that_refused_leaves_its_runs_observer_restarted() {
    let world = World::new("driver-stop-refused-restart");
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let run = start_detached_observed(&world, "refused-restart", vec![agent("build", &[])]);
    world.until("the observer to watch", |world| {
        !world.observer_saw().is_empty()
    });
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    let log = world.run_file(&run, "driver.log");
    let said = |needle: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(needle)
    };
    // llmlint: ignore-block[tests_mirror_real_usage] that the observer stops while the stop
    // holds its restarts is the property, and no user-facing input can place it there. The
    // failpoint only orders the real binary; the run, its driver, the refused stop and every
    // outcome asserted are the binary's own.
    let cancelled = crate::harness::Rendezvous::failpoint();
    let mut stop = world.cmd(&["stop", &run]);
    stop.env("PATH", world.empty_path()).env(
        "ONEPIPELINE_TEST_STOP_OBSERVER_CANCELLED_GATE",
        cancelled.address(),
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    let refused = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop with no ps to spawn"));
        let held = cancelled.arrived();
        world.release("observer.go.1");
        world.until("the driver to start no observer under the stop", |_| {
            said("while the run is being stopped; no other is started")
        });
        assert!(
            !said("started another observer graph"),
            "the driver restarted its observer under a stop holding its restarts"
        );
        held.release();
        stopping.join().expect("the stop returns")
    });
    refused.exited(REFUSED).err_has("was not stopped");
    world.until("the driver to watch the run again", |_| {
        said("started another observer graph")
    });
    assert_eq!(
        world.run_json(&run, "launch.json")["observer_runs"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{}",
        world.dump()
    );
    world.run(&["stop", &run]).exited(0);
}

/// Make the run's observer restart lock a directory, which no process can open
/// as the file it locks.
fn the_restart_lock_cannot_be_opened(world: &World, run: &str) -> PathBuf {
    let lock = world.run_file(run, "observer-restart.lock");
    // The driver opens its watch only after its observer is running, so an
    // observer that has already watched is no sign the lock is made yet.
    world.until("the driver to make its restart lock", |_| lock.is_file());
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command makes a run's lock
    // unopenable; a filesystem fault is the failure these journeys must report, so only that
    // premise is arranged directly, the way
    // `a_detached_adoption_refuses_when_the_prior_launch_record_cannot_be_preserved` arranges
    // its own. The driver, the stop and every outcome asserted are the binary's.
    // The driver made the lock as it opened its watch.
    std::fs::remove_file(&lock).expect("the driver made its restart lock");
    std::fs::create_dir(&lock).expect("the restart lock is replaced by a directory");
    // llmlint: ignore-end[tests_mirror_real_usage]
    lock
}

/// A stop that cannot hold its run's observer restarts signals nothing and
/// refuses, naming the lock: going on unheld is the race the lock closes. The
/// run is untouched, so the same stop works once the lock can be opened.
#[test]
fn a_stop_that_cannot_hold_its_runs_observer_restarts_refuses_and_signals_nothing() {
    let world = World::new("driver-stop-restart-lock-unopenable");
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let run = start_detached_observed(&world, "lock-unopenable", vec![agent("build", &[])]);
    world.until(
        "the observer to watch and a node to be in flight",
        |world| {
            !world.observer_saw().is_empty() && !world.events_of(&run, "node-dispatched").is_empty()
        },
    );
    let driver = world.run_json(&run, "launch.json")["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the record names no driver:\n{}", world.dump()));
    let lock = the_restart_lock_cannot_be_opened(&world, &run);

    let refused = world.run(&["stop", &run]);
    refused
        .exited(REFUSED)
        .err_has("was not stopped")
        .err_has("observer-restart.lock")
        .err_has("nothing was signalled");
    assert!(
        !process_ended(driver),
        "a stop that held nothing signalled the driver anyway"
    );
    assert!(
        world.events_of(&run, "run-stopped").is_empty(),
        "a stop that signalled nothing recorded a stop"
    );

    std::fs::remove_dir(&lock).expect("the lock's directory is removed");
    world.run(&["stop", &run]).exited(0);
    world.until("the driver to be ended", |_| process_ended(driver));
}

/// A stop whose wait for a restart under way runs out refuses rather than
/// stopping the driver unheld, and leaves it running: the restart is still
/// the driver's, and a stop asked once it is recorded ends the run and the
/// observer that restart started.
#[cfg(unix)]
#[test]
fn a_stop_that_outwaits_its_bound_for_a_restart_refuses_and_signals_nothing() {
    let world = World::new("driver-stop-restart-outwaited");
    let (held, dispatch) =
        a_restart_held_inside_its_launch(&world, "restart-outwaited", vec![agent("build", &[])]);
    let HeldRestart {
        run,
        driver,
        restart,
    } = held;
    let observer = restart.pid;
    // The bound is the graph's startup backstop and five seconds; one second of
    // backstop is this stop's alone, so the driver's restart outlasts it.
    let mut stop = world.cmd(&["stop", &run]);
    stop.env(crate::harness::STARTUP_TIMEOUT_ENV, "1");
    let refused = world.run_on(stop, "stop with a one-second startup backstop");
    refused
        .exited(REFUSED)
        .err_has("was not stopped")
        .err_has("observer restart still holds it after 6 seconds")
        .err_has("nothing was signalled");
    assert!(
        !process_ended(driver),
        "a stop that held nothing signalled the driver anyway"
    );
    assert!(world.events_of(&run, "run-stopped").is_empty());

    restart.release();
    world.until("the restart to be recorded", |world| {
        world.run_json(&run, "launch.json")["observer_runs"]
            .as_array()
            .map(Vec::len)
            == Some(2)
    });
    world.run(&["stop", &run]).exited(0);
    world.until("the driver to be ended", |_| process_ended(driver));
    world.until("the observer the restart started to be ended", |_| {
        process_ended(observer)
    });
    drop(dispatch);
}

/// A driver that cannot take its run's restart lock restarts no observer —
/// nothing then says a stop is not under way — says why once, and restarts it
/// once the lock can be taken again.
#[test]
fn a_driver_that_cannot_take_its_restart_lock_restarts_no_observer_until_it_can() {
    let world = World::new("driver-restart-lock-unopenable");
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let run = start_detached_observed(&world, "restart-unopenable", vec![agent("build", &[])]);
    world.until("the observer to watch", |world| {
        !world.observer_saw().is_empty()
    });
    let lock = the_restart_lock_cannot_be_opened(&world, &run);
    let log = world.run_file(&run, "driver.log");
    let said = |needle: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .matches(needle)
            .count()
    };

    world.release("observer.go.1");
    world.until("the driver to say it restarts nothing", |_| {
        said("cannot be taken") > 0
    });
    // Long enough for the watch to look again many times over.
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(said("cannot be taken"), 1, "the reason was not said once");
    assert_eq!(
        said("started another observer graph"),
        0,
        "the driver restarted its observer without its restart lock"
    );

    std::fs::remove_dir(&lock).expect("the lock's directory is removed");
    world.until("the driver to watch the run again", |_| {
        said("started another observer graph") > 0
    });
    assert_eq!(
        world.run_json(&run, "launch.json")["observer_runs"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{}",
        world.dump()
    );
    world.run(&["stop", &run]).exited(0);
}

/// A driver that cannot make its run's restart lock as it starts watching says
/// so and drives the run all the same; the observer that then stops is not
/// restarted while the lock cannot be taken, and is once it can.
///
/// Met through an adoption, which is what starts a fresh driver's watch over a
/// run that already exists: the run's first driver is ended mid-flight, the
/// state an adoption recovers from.
#[test]
fn a_driver_that_cannot_make_its_restart_lock_drives_on_and_restarts_once_it_can() {
    let world = World::new("driver-restart-lock-unmade");
    world.script("observer.wait", "hold");
    world.script("build.wait", "hold");
    let run = start_detached_observed(&world, "restart-unmade", vec![agent("build", &[])]);
    world.until(
        "the observer to watch and a node to be in flight",
        |world| {
            !world.observer_saw().is_empty() && !world.events_of(&run, "node-dispatched").is_empty()
        },
    );
    end_driver(&world, &run);
    let lock = the_restart_lock_cannot_be_opened(&world, &run);
    let log = world.run_file(&run, "driver.log");
    let said = |needle: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .matches(needle)
            .count()
    };

    world.run(&["adopt", &run, "--detach"]).exited(0);
    world.until("the adopted driver to say it cannot make its lock", |_| {
        said("observer-restart.lock cannot be made") > 0
    });
    // Every observer of this world stops once released, the adopted driver's
    // own among them.
    world.release("observer.go");
    world.until("the driver to say it restarts nothing", |_| {
        said("cannot be taken") > 0
    });
    assert_eq!(
        said("started another observer graph"),
        0,
        "the driver restarted its observer without its restart lock"
    );

    std::fs::remove_dir(&lock).expect("the lock's directory is removed");
    world.until("the driver to watch the run again", |_| {
        said("started another observer graph") > 0
    });
    world.run(&["stop", &run]).exited(0);
}

#[test]
fn a_detached_adoption_refuses_when_the_prior_launch_record_cannot_be_preserved() {
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command occupies the
    // adoption backup's private destination. A filesystem collision is the failure
    // this boundary must report, so only that premise is arranged directly; the
    // detached adoption, retained driver's refusal, and every assertion drive the
    // compiled binary over its real run root.
    let world = World::new("driver-adopt-backup-refused");
    let run = start_detached(&world, "backup-refused", vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);
    std::fs::create_dir(world.run_file(&run, "launch.pre-adopt-1.json"))
        .expect("the backup destination is occupied by a directory");

    let adopted = world.run(&["adopt", &run, "--detach"]);
    adopted.exited(REFUSED);
    adopted.err_has("did not claim it");
    adopted.err_has("launch.pre-adopt-1.json");
    adopted.err_has("driver.log");
    assert!(adopted.stdout.trim().is_empty(), "{}", adopted.stdout);

    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], json!(0));
    assert!(world.events_of(&run, "driver-adopted").is_empty());
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The pair means on `adopt` what it means on `start`, refusals included.
///
/// `--attach` is the default either way, so naming it is the adoption the bare
/// verb performs — and naming both is the usage error `start` answers with,
/// because they are alternatives rather than a pair.
#[test]
fn adopt_takes_the_attach_detach_pair_start_takes() {
    let world = World::new("driver-adopt-flags");
    let run = start_detached(&world, "either-way", vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);

    let both = world.run(&["adopt", &run, "--attach", "--detach"]);
    assert_eq!(
        both.code,
        crate::harness::USAGE_ERROR,
        "the two flags were accepted together:\n{}",
        both.stderr
    );
    both.err_has("--detach");

    // The default, named: this process is the fresh driver, and everything the
    // bare verb records is recorded by it.
    let adopted = world.run(&["adopt", &run, "--attach"]);
    adopted.exited(0);
    // The attached adoption returns on the decision and hands the run to a driver that waits on
    // it: a second adoption.
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 2);
    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], json!(2));
    assert!(world.run_file(&run, "launch.pre-adopt-1.json").exists());
    // The lock is the driver's it handed the run to, never the returned adoption's own.
    let last = world.events_of(&run, "driver-adopted");
    assert_eq!(
        world.run_json(&run, "owner.lock")["pid"],
        last[last.len() - 1]["payload"]["pid"],
        "an attached adoption returned still holding the run's lock"
    );
}

/// One run, one directory — whichever launch path started the driver.
///
/// The two paths used to disagree. Neither passed a directory at all, and the
/// two backends defaulted an absent one differently: the retained-process path
/// inherited `oneagentgraph`'s own CLI default of `.`, resolved against whatever
/// process ends up spawning the graph, and the library path fell back to the
/// launcher's working directory. Both consequences are silent. That directory
/// becomes the `--cwd` every member's harness runs in, so a member can start
/// refusing — or stop refusing — purely because the run was adopted; and
/// `oneharness` derives its history project from it, so one run's records split
/// across two project directories with neither holding the whole run.
///
/// So the two are driven here and compared at the seam, and the adoption is run
/// from **another directory** on purpose: the answer must be the directory the
/// run was launched in, replayed out of the launch record, and not wherever the
/// operator happened to be standing when they typed `adopt`.
#[test]
fn start_and_adopt_give_the_sibling_the_same_directory_for_one_run() {
    let world = World::new("driver-launch-dir");
    // A human action nothing can clear: the loop has nowhere to go and returns,
    // which is what leaves the run adoptable.
    let path = world.plan(
        "relocated",
        &plan_of("relocated", vec![human("approve", &[])]),
    );
    let launched_from = world.project.clone();
    let mut start = world.cmd(&[
        "start",
        &path,
        "--detach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    start.current_dir(&launched_from);
    world.run_on(start, "start relocated").exited(0);
    let run = "relocated".to_string();
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);

    // Somewhere else entirely, which is the ordinary case: an operator adopts a
    // run from whatever shell noticed it was undriven.
    let adopted_from = world.root.clone();
    assert_ne!(adopted_from, launched_from);
    let mut adopt = world.cmd(&["adopt", &run]);
    adopt.current_dir(&adopted_from);
    world.run_on(adopt, "adopt relocated").exited(0);
    // The attached adoption returns on the decision and hands the run to a driver that waits on
    // it: a second adoption.
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 2);

    let dirs = dag_launch_dirs(&world);
    // At least the two this journey is about — one from `start`, one from
    // `adopt` — and however many more each driver started when the graph
    // watching its run stopped. Every one of them names the same place, which is
    // the claim: the run's members do not move with whoever typed the verb.
    assert!(
        dirs.len() >= 2,
        "expected a launch from `start` and one from `adopt`: {dirs:?}"
    );
    assert!(
        dirs.iter().all(|dir| dir == &dirs[0]),
        "one run's launches went to more than one directory: {dirs:?}"
    );
    assert_eq!(
        Path::new(&dirs[0]),
        launched_from,
        "the run moved to the directory the adoption was typed in"
    );

    // And a reader of the run's own records can tell which directory it used
    // without inferring it from whichever process launched the driver.
    assert_eq!(
        world.run_json(&run, "launch.json")["dir"],
        json!(launched_from)
    );
    let started = world.events_of(&run, "run-started");
    assert_eq!(started[0]["payload"]["dir"], json!(launched_from));
}

/// A second spelling of one directory: a symlinked route to it.
///
/// The shape macOS ships by default — `/var` is a link to `/private/var`, so
/// every temporary directory there is reached through one — built here because
/// a symlink is a symlink on Linux too. What matters is only that it is a route
/// to the directory rather than the directory's own name, and that a process
/// changed into it reports the directory.
#[cfg(unix)]
fn another_spelling_of(dir: &Path) -> PathBuf {
    let route = dir.with_file_name("routed-through");
    std::os::unix::fs::symlink(dir, &route).expect("a symlinked route to the directory");
    route
}

/// A second spelling of one directory: a detour out through its parent.
///
/// Where a directory symlink needs a privilege no CI account is guaranteed to
/// hold, this is the route every platform offers instead — `SetCurrentDirectory`
/// resolves it away exactly as `chdir` does, so the process still reports the
/// directory rather than the way it was reached.
#[cfg(not(unix))]
fn another_spelling_of(dir: &Path) -> PathBuf {
    let leaf = dir.file_name().expect("the directory has a name");
    dir.join("..").join(leaf)
}

/// A launch records the directory the process resolves, not the route to it.
///
/// One directory has more than one spelling on every platform, and the record
/// has to carry the one every process agrees on: it is read by a *different*
/// process at every `adopt`, and it reaches each member's harness as its
/// `--cwd`, from which `oneharness` derives the project its history is kept
/// under. Two spellings of one directory is two projects, and a run whose
/// records do not add up.
///
/// So what is recorded is the kernel's own answer — [`std::env::current_dir`],
/// read once by the process the operator ran — and never the argument that
/// process was handed. This is the journey that says so: the launch is typed
/// through a route to the directory, and every place the value lands names the
/// directory instead.
#[test]
fn a_launch_records_the_directory_the_process_resolves_not_the_route_to_it() {
    let world = World::new("driver-launch-dir-route");
    let route = another_spelling_of(&world.project);
    assert_ne!(
        route, world.project,
        "the route is not a second spelling, so this journey proves nothing"
    );

    let path = world.plan("routed", &plan_of("routed", vec![human("approve", &[])]));
    let mut start = world.cmd(&[
        "start",
        &path,
        "--detach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    start.current_dir(&route);
    world.run_on(start, "start routed").exited(0);
    let run = "routed".to_string();
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });

    assert_eq!(
        world.run_json(&run, "launch.json")["dir"],
        json!(world.project),
        "the record kept the route the launch was typed through"
    );
    assert_eq!(
        world.events_of(&run, "run-started")[0]["payload"]["dir"],
        json!(world.project)
    );
    assert_eq!(
        Path::new(dag_launch_dirs(&world).first().expect("the launch")),
        world.project,
        "the sibling was sent the route rather than the directory"
    );
}

/// A driver that has let go of its run writes nothing more to the run's record.
///
/// A driver releases the run while the watch that restarts its observer is still
/// polling beside it, and a restart writes the launch record. So an observer that
/// stopped in that window had the departing driver's copy of the record written
/// over the run's next writer's: here an adoption's claim, which every view then
/// read as the departed driver's — and so as a run nothing was driving. The gate
/// holds the departing driver in that window, so the observer stops inside it
/// every time rather than once in a while.
#[test]
fn a_driver_that_let_go_of_its_run_writes_its_record_no_more() {
    let world = World::new("driver-let-go-record");
    let listener = let_go_peer();
    let world = held_at_let_go(world, &listener);
    world.script("observer.wait", "hold");
    // Its one node fails, leaving its driver nothing it can move: a detached driver lets go of
    // such a run, where one paused on a decision waits on it instead.
    world.script("build.fail", "1");
    let run = start_detached_observed(&world, "letgo", vec![agent("build", &[])]);
    let log = world.run_file(&run, "driver.log");
    leaves_the_record_to_the_adoption(&world, &run, &listener, &log);
}

/// The same window on the attached path, whose watch is the launching process's
/// own loop rather than a thread beside a retained driver's.
#[test]
fn an_attached_driver_that_let_go_of_its_run_writes_its_record_no_more() {
    let world = World::new("driver-let-go-attached");
    let listener = let_go_peer();
    let world = held_at_let_go(world, &listener);
    world.script("observer.wait", "hold");
    let run = "attached-letgo";
    let path = world.plan(run, &plan_of(run, vec![human("approve", &[])]));
    let log = world.root.join("attached-driver.stderr");
    let mut start = world.cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    let mut attached = start
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log).expect("the attached driver's log"))
        .spawn()
        .expect("the attached launch starts");
    leaves_the_record_to_the_adoption(&world, run, &listener, &log);
    let status = attached.wait().expect("the attached launch ends");
    assert!(
        status.code().is_some(),
        "the attached launch did not exit: {status:?}"
    );
}

/// Where a departing driver meets this journey: a loopback peer it is held at.
fn let_go_peer() -> std::net::TcpListener {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the let-go peer listens");
    listener
        .set_nonblocking(true)
        .expect("the gate can be checked");
    listener
}

/// The world, with every driver it launches held at the let-go peer.
fn held_at_let_go(world: World, listener: &std::net::TcpListener) -> World {
    // llmlint: ignore-block[tests_mirror_real_usage] an ordering hook holds the real driver in
    // the window between letting go of the run and stopping its watch, without a sleep. The
    // run, the observer, the adoption and the record are all the real CLI's own.
    world.with_env(
        "ONEPIPELINE_TEST_LET_GO_GATE",
        &listener.local_addr().expect("the gate address").to_string(),
    )
    // llmlint: ignore-end[tests_mirror_real_usage]
}

/// Hold the run's driver where it has let go, adopt the run, stop the departing
/// driver's observer, and prove the adoption's claim is what the record keeps.
///
/// `log` is where the departing driver says what it did about its observer: a
/// retained driver's own log, or an attached launch's stderr.
fn leaves_the_record_to_the_adoption(
    world: &World,
    run: &str,
    listener: &std::net::TcpListener,
    log: &Path,
) {
    use std::io::Write;
    // llmlint: ignore-block[tests_mirror_real_usage] the peer's half of the ordering hook: the
    // accepted connection is the real driver, held after its release and before its watch ends.
    let mut leaving = None;
    world.until("the driver to let go of the run", |_| {
        match listener.accept() {
            Ok((stream, _)) => {
                leaving = Some(stream);
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("the let-go peer cannot accept the driver: {error}"),
        }
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    world
        .run(&["status", run, "--json"])
        .exited(0)
        .out_has("\"driven\":false");
    let departed = world.run_json(run, "launch.json")["pid"].clone();

    // The run reads as undriven, so it is anyone's to take over — and the
    // adoption's driver names itself on the record before the verb returns.
    world.run(&["adopt", run, "--detach"]).exited(0);
    let adopter = world.run_json(run, "launch.json")["pid"].clone();
    assert_ne!(adopter, departed, "the adoption did not claim the run");

    // And the departing driver's observer stops inside the window. Either answer
    // is said on its log once it is final — a restart after it has written the
    // record — so the wait ends on the one that happened.
    world.release("observer.go.1");
    let said = || std::fs::read_to_string(log).unwrap_or_default();
    world.until(
        "the departing driver to answer its stopped observer",
        |_| {
            let said = said();
            said.contains("started another observer graph")
                || said.contains("as this driver let go")
        },
    );
    assert!(
        said().contains("as this driver let go"),
        "a driver that had let go of the run started another observer:\n{}",
        said()
    );
    // Not restarted, and still reported: an observer that stops as its driver
    // lets go has stopped watching all the same.
    assert!(
        said().contains("has stopped watching"),
        "the departing driver's observer stopped unreported:\n{}",
        said()
    );
    assert_eq!(
        world.run_json(run, "launch.json")["pid"],
        adopter,
        "the departing driver wrote its claim over the adoption's"
    );
    // llmlint: ignore-block[tests_mirror_real_usage] the peer releases the held driver, which
    // then ends as it would have without the hook.
    leaving
        .expect("the driver is held")
        .write_all(b"go")
        .expect("the driver is released");
    // llmlint: ignore-end[tests_mirror_real_usage]
}

/// A run recorded by a build that had no directory field keeps the reading it
/// had, and one that records an unusable directory is refused by name.
///
/// The first is the whole compatibility promise: a record written before the
/// field existed carries none, and the driver such a run had ran in its own
/// working directory — so that is what an adoption of it still gives the
/// sibling, rather than a directory this build invented for it. The second is
/// what stops the field from being trusted just because it is there: it is a
/// file on disk, and it decides where every member of the run works.
// llmlint: ignore-block[tests_mirror_real_usage] neither state has an engine-side
// constructor: `start` resolves an absolute launch directory and `adopt` replays it, so no
// verb writes a launch record with **no `dir`**, nor one whose **`dir` is relative or is
// not a directory**. Nothing here is assembled by hand — what is mutated is the record
// `start` itself wrote, one field at a time, and the removal asserts it removed something
// so a renamed field cannot leave this journey arranging nothing. Every other step —
// `start`, `status`, `adopt` — is the real binary.
#[test]
fn a_launch_record_without_a_directory_is_replayed_from_the_adopting_process() {
    let world = World::new("driver-legacy-dir");
    let run = start_detached_observed(&world, "legacy", vec![human("approve", &[])]);
    // Undriven, not merely paused: the run reads `PAUSED` while its driver waits on the
    // decision, and that driver's observer watch writes the record on each restart — `dir`
    // included — so a rewrite made then can be written over. The waiting driver is ended, as a
    // host going down would end it, and nothing writes the record any more.
    world.paused_and_ended(&run);

    let rewrite = |record: &mut serde_json::Value| {
        let path = world.run_file(&run, "launch.json");
        std::fs::write(&path, record.to_string()).expect("the record is rewritten");
    };

    // A record from before the field: no `dir` at all. Taking away a field this
    // build no longer writes would arrange nothing, and every assertion below
    // would then be made against an ordinary record — so the removal has to have
    // removed something.
    let mut record = world.run_json(&run, "launch.json");
    assert!(
        record
            .as_object_mut()
            .expect("the record is an object")
            .remove("dir")
            .is_some(),
        "the record this build wrote carries no `dir` to take away: {record}"
    );
    rewrite(&mut record);

    let adopted_from = world.project.clone();
    let mut adopt = world.cmd(&["adopt", &run]);
    adopt.current_dir(&adopted_from);
    world.run_on(adopt, "adopt legacy").exited(0);
    let dirs = dag_launch_dirs(&world);
    assert_eq!(
        Path::new(dirs.last().expect("the adoption relaunched the graph")),
        adopted_from,
        "a record with no directory was not replayed from the adopting process: {dirs:?}"
    );

    // And a record that carries one it cannot honour is refused by name rather
    // than handed on for each member to fail against separately. One case per
    // guard, and each spelled so it means the same thing wherever this runs:
    // whether a path is absolute is a platform's own rule, so a fixture that
    // reads as absolute here and relative there reaches a different guard on
    // each and proves neither. `/no/such/place/here` is exactly that — absolute
    // on Unix, and relative on Windows, where an absolute path carries a drive.
    // The adoption above returned on the decision and handed the run to a driver that waits on
    // it; that driver is ended, so each adoption below is refused for its record alone.
    world.paused_and_ended(&run);
    let occupied = world.root.join("not-a-directory");
    std::fs::write(
        &occupied,
        "a file, so the record names something that is not a directory",
    )
    .expect("a file for the record to point at");
    for (dir, absolute, reason) in [
        (
            PathBuf::from("relative/place"),
            false,
            "relative working directory",
        ),
        (occupied, true, "which is not a directory"),
    ] {
        assert_eq!(
            dir.is_absolute(),
            absolute,
            "'{}' does not reach the guard this case is written for on this platform",
            dir.display()
        );
        let mut record = world.run_json(&run, "launch.json");
        record["dir"] = json!(dir);
        rewrite(&mut record);
        world
            .run(&["adopt", &run])
            .exited(REFUSED)
            .err_has(reason)
            .err_has(&dir.to_string_lossy());
    }
}

#[test]
fn a_legacy_unqualified_project_does_not_prevent_adoption() {
    let world = World::new("driver-legacy-project").on_journey_clock_with_backstops();
    let run = start_detached_observed(&world, "legacy-project", vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);

    let mut record = world.run_json(&run, "launch.json");
    record["project"] = json!("legacy-project");
    std::fs::write(world.run_file(&run, "launch.json"), record.to_string())
        .expect("the legacy launch record is rewritten");

    // A launch record naming no project the store can resolve projects nothing, so the adopting
    // driver's wait for its write-back's first attempt runs to its bound — a backstop, measured
    // on the journey's clock and passed there rather than sat out.
    let first_attempts = world
        .clock()
        .passing(&["deadline:write-back-first-attempt"]);
    world.run(&["adopt", &run]).exited(0);
    drop(first_attempts);
    // The attached adoption returns on the decision and hands the run to a driver that waits on
    // it: a second adoption.
    assert_eq!(world.run_json(&run, "launch.json")["adoptions"], 2);
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 2);
}
// llmlint: ignore-end[tests_mirror_real_usage]

#[test]
fn adopt_refuses_another_sessions_run_and_has_no_force() {
    let world = World::new("driver-adopt-owner");
    let run = start_detached(&world, "someone-elses", vec![human("approve", &[])]);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });

    let stranger = world.as_session("session-other");
    stranger
        .run(&["adopt", &run, "--detach"])
        .exited(REFUSED)
        .err_has("belongs to")
        .err_has("not to this session");

    // There is no `--force`: adopting takes over ongoing work, which is exactly
    // where a second opinion beats an override.
    let output = stranger.run(&["adopt", &run, "--force"]);
    assert_eq!(output.code, crate::harness::USAGE_ERROR);
}

#[test]
fn adopt_refuses_a_run_something_is_still_driving() {
    let world = World::new("driver-adopt-live");
    world.script("build.wait", "hold");
    let run = start_detached(&world, "still-live", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    let pid = world.run_json(&run, "launch.json")["pid"].clone();
    world
        .run(&["adopt", &run, "--detach"])
        .exited(REFUSED)
        .err_has(&format!("still being driven by driver pid {pid} (ACTIVE)"))
        .err_has("onepipeline stop still-live");
    world.release("build.go");
}

#[test]
fn a_run_belongs_to_the_session_that_launched_it() {
    let world = World::new("driver-ownership");
    let run = start_detached(&world, "owned", vec![human("approve", &[])]);
    world.until("the run to be recorded", |world| {
        world.run_file(&run, "launch.json").exists()
    });

    world.run(&["runs"]).exited(0).out_has("[mine]");
    world.run(&["runs", "--mine"]).exited(0).out_has("owned");

    let stranger = world.as_session("session-other");
    let listed = stranger.run(&["runs"]);
    listed.exited(0).out_has("owned");
    assert!(!listed.stdout.contains("[mine]"), "{}", listed.stdout);
    assert!(
        !listed.stdout.contains("session-driver-ownership"),
        "the session id leaked into a view:\n{}",
        listed.stdout
    );
    stranger
        .run(&["runs", "--mine"])
        .exited(0)
        .out_has("no runs recorded");
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey proves
// the order `start` in `src/driver.rs` writes the launch record and the journal's first
// append in, so any change under `src/` can move it. `nx.base.json`'s `noteJourneySource`, the
// one separately edged Rust test input, itself begins `{workspaceRoot}/src/**/*`, so no
// narrower edge exists. Its one second wait is the observer startup bound the refusal
// needs, overridden down from the default.
/// The owner a run's first summary document names, with nothing appended after
/// it to write a second.
///
/// A launch whose observer never starts refuses after `run-started` and appends
/// nothing more, so the listing reads the document that one append wrote. That
/// document is written from the launch record, and a launch that wrote the
/// record after its first append left its own run reading `[unknown]` — the
/// window a detached run holding a human node sits in until its driver appends.
#[test]
fn a_launch_that_refuses_after_its_first_append_still_belongs_to_its_session() {
    let world = World::new("driver-first-summary");
    world.script("run.hang", "hold");
    let path = world.plan("refused", &plan_of("refused", vec![agent("build", &[])]));
    let mut launch = world.cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    launch.env(crate::harness::STARTUP_TIMEOUT_ENV, "1");
    world
        .run_on(launch, "start")
        .exited(REFUSED)
        .err_has("neither started nor exited");

    world.run(&["runs"]).exited(0).out_has("[mine]");
    world.run(&["runs", "--mine"]).exited(0).out_has("refused");
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

#[test]
fn stop_refuses_another_sessions_run_and_force_names_the_owner() {
    let world = World::new("driver-stop");
    world.script("build.wait", "hold");
    let run = start_detached(&world, "stoppable", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    let stranger = world.as_session("session-other");
    stranger
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has("belongs to");
    assert!(
        world.events_of(&run, "run-stopped").is_empty(),
        "a refused stop still ended the run"
    );

    stranger
        .run(&["stop", &run, "--force"])
        .exited(0)
        .err_has("belongs to")
        .out_has("\"stopped\":true");
    assert_eq!(world.events_of(&run, "run-stopped").len(), 1);
    world.release("build.go");
}

#[test]
fn the_owner_stops_its_own_run_without_force() {
    let world = World::new("driver-stop-mine");
    world.script("build.wait", "hold");
    let run = start_detached(&world, "mine", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    world.run(&["stop", &run]).exited(0).out_has("[mine]");
    assert_eq!(world.events_of(&run, "run-stopped").len(), 1);

    // Recording the stop is not stopping it. The ledger says stopped either
    // way — `status` reads `run-stopped` and reports the run undriven without
    // ever looking at a process — so the ledger cannot be the evidence here.
    let status = world.run(&["status", &run]);
    status.exited(0).out_has(&format!("{run}  ENDED stopped"));

    // And what became of the work in flight is said, in both views that report
    // it. A stop ends the run's whole dispatch tree, and the process that would
    // have settled this node was in that tree — so the last thing the record
    // holds for it is that it started, and a reader with nothing else to go on
    // takes a worker that was *ended mid-edit* for one that produced nothing.
    status.out_has("build: worker ended when the run was stopped");
    assert!(
        !status.stdout.contains("build: running for"),
        "a node whose worker the stop ended is still reported as working:\n{}",
        status.stdout
    );
    world
        .run(&["results", &run])
        .exited(0)
        .out_has("worker ended when the run was stopped");

    // The process itself, where this host can see one. Asserted under `cfg`
    // rather than through a path that simply does not exist elsewhere: a probe
    // that is vacuously true off Linux would read as coverage and prove
    // nothing.
    #[cfg(target_os = "linux")]
    {
        let driver = world.run_json(&run, "launch.json")["pid"]
            .as_u64()
            .expect("a recorded driver");
        world.until("the driver process to end", |_| {
            !Path::new(&format!("/proc/{driver}")).exists()
        });
    }
    world.release("build.go");
}

#[test]
fn a_run_nobody_can_attribute_is_nobodys() {
    let world = World::new("driver-unknown");
    let path = world.plan("anon", &plan_of("anon", vec![human("approve", &[])]));
    let mut command = world.cmd(&["start", &path, "--detach"]);
    command.env_remove("ONEPIPELINE_LAUNCHER_SESSION");
    command.output().expect("the binary runs");

    world.until("the run to be recorded", |world| {
        world.run_file("anon", "launch.json").exists()
    });
    world.run(&["runs"]).exited(0).out_has("[unknown]");
    // A provenance-less run never displays as the caller's, and never accepts a
    // command that ownership guards.
    world
        .run(&["stop", "anon"])
        .exited(REFUSED)
        .err_has("[unknown]");
}

#[test]
fn the_driving_process_is_a_single_writer() {
    let world = World::new("driver-lock");
    world.script("build.wait", "hold");
    let run = start_detached(&world, "locked", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    // The driving process holds the run's ownership lock for as long as it is
    // driving, and `adopt` is the only documented way to point a second loop at
    // a run that already has one. It refuses, rather than interleaving.
    world
        .run(&["adopt", &run])
        .exited(REFUSED)
        .err_has("still being driven");
    // And the run really was still being written while it refused: the graph is
    // where a second writer would have shown up, and it holds exactly the one
    // dispatch this driver started.
    assert_eq!(
        world.events_of(&run, "node-dispatched").len(),
        1,
        "something wrote to the run beside its driver: {:?}",
        world.kinds(&run)
    );
    world.release("build.go");
}

/// The driver a detached adoption retains outlives the process that adopted,
/// and the interrupt that process's group takes.
///
/// What an API server restarting or a person pressing Ctrl-C in the shell that
/// adopted looks like: the launcher is a shell that adopts detached and then
/// stays, in a process group of its own, and once the retained driver has
/// claimed the run that whole group is sent `SIGINT`. The shell dies of it; the
/// driver, in a group of its own, does not — the run is still being driven, the
/// held dispatch is still its, and releasing that dispatch settles the run under
/// the driver that survived.
///
/// `#[cfg(unix)]` because it ends the first driver by pid and signals a group.
#[cfg(unix)]
#[test]
fn a_detached_adoptions_driver_outlives_its_launcher_and_the_interrupt_its_group_takes() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Stdio;

    let world = World::new("driver-adopt-survives");
    world.script("work.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "survives", vec![agent("work", &[])]);
    world.until("the run to dispatch something", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    end_process(driver);
    world.until("the dead driver to be proved gone", |world| {
        world.run(&["status", &run]).stdout.contains("DRIVER DEAD")
    });

    // The launcher: this build adopting detached, from a shell that then stays
    // so there is a group to interrupt. `$0` is the binary, so the shell's own
    // words never carry the path. The shell says it has stayed only once the
    // adopting verb has returned to it: a shell still waiting on a child that
    // exits `0` after the interrupt reads that child as having handled it, as
    // bash — macOS's `sh` — does, and goes on to its `sleep`. It stays in
    // one-second sleeps because dash, Linux's `sh`, catches an interrupt that
    // lands between two commands and acts on it only once the next one ends.
    let announced = world.root.join("adopt.announced");
    let stayed = world.root.join("launcher.stayed");
    let mut launcher = world.cmd_on(
        Path::new("sh"),
        &[
            "-c",
            "\"$0\" adopt \"$1\" --detach > \"$2\" && : > \"$3\" && i=0 && \
             while [ $i -lt 120 ]; do sleep 1; i=$((i + 1)); done",
            &crate::harness::binary().display().to_string(),
            &run,
            &announced.display().to_string(),
            &stayed.display().to_string(),
        ],
    );
    launcher.process_group(0);
    let mut launcher = launcher
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the launching shell starts");
    world.own_group(launcher.id());
    let group = i32::try_from(launcher.id()).expect("a pid is a group id");
    // Announced only once the driver has claimed the run, which is what the
    // adopting verb waits for before it says anything.
    world.until("the adoption to announce the driver it retained", |_| {
        std::fs::read_to_string(&announced).is_ok_and(|said| said.trim_end().ends_with('}'))
    });
    let retained: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&announced)
            .expect("the adoption announced itself")
            .trim(),
    )
    .expect("the announcement is one object");
    let retained = retained["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .expect("the adoption announced the driver it retained");
    assert_eq!(
        world.run_json(&run, "launch.json")["pid"],
        json!(retained),
        "the run names a driver other than the one the adoption announced"
    );
    world.until("the launcher to have stayed past its adoption", |_| {
        stayed.is_file()
    });

    // The interrupt a terminal sends its foreground group, to the launcher's.
    // SAFETY: `killpg` takes a group id and a signal and reports failure in its
    // return value; the group is the launching shell's own, which this journey
    // started in a group of its own so the signal reaches nothing else.
    assert_eq!(unsafe { libc::killpg(group, libc::SIGINT) }, 0);
    let ended = launcher.wait().expect("the launching shell exits");
    assert_eq!(
        ended.signal(),
        Some(libc::SIGINT),
        "the launcher was not ended by the interrupt: {ended:?}"
    );

    // The driver is still there, and still driving: the run reads as driven and
    // its held dispatch is still its own.
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(2));
    let alive = onepipeline_testfakes::profile::process::Command::new("kill")
        .args(["-0", &retained.to_string()])
        .stderr(Stdio::null())
        .status()
        .expect("this host answers about a process")
        .success();
    assert!(
        alive,
        "the retained driver {retained} died with its launcher"
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("ACTIVE")
        .out_lacks("DRIVER DEAD");

    // And it finishes the work: the dispatch it inherited is released, and the
    // run settles under it.
    world.release("work.go");
    world.until("the run to settle under the surviving driver", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(&run, "result.json")["nodes"][0]["status"],
        json!("done"),
        "{}",
        world.dump()
    );
    world.until("the surviving driver to let go", |world| {
        !world.run_file(&run, "owner.lock").exists()
    });
}

/// Two takeovers of one dead driver's run leave one of them driving it, and the
/// other refused **naming that one**.
///
/// A driver killed while it holds a run leaves its lock behind naming a process
/// that is gone, and every process arriving to take the run over proves that and
/// contends to replace it. `drive-run --adopt` is the driver an adoption retains,
/// and the ownership lock is the first thing it takes, so two of them started
/// together are two takeovers meeting at the lock and nowhere else. The one that
/// loses is told who won: a refusal naming nobody — a lock read before its record
/// was whole, reported as pid 0 — sends whoever reads it looking for a process
/// that never existed.
///
/// `#[cfg(unix)]` because it ends the driver by pid.
#[cfg(unix)]
#[test]
fn two_takeovers_of_a_dead_drivers_run_leave_one_driving_and_name_it_to_the_other() {
    let world = World::new("driver-takeover-race");
    world.script("work.wait", "hold");
    let (run, driver) =
        start_detached_announcing(&world, "takeover-race", vec![agent("work", &[])]);
    world.until("the run to dispatch something", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    end_process(driver);
    assert_eq!(
        world.run_json(&run, "owner.lock")["pid"],
        json!(driver),
        "the lock the takeovers contend for is not the dead driver's"
    );

    // Both streams go to files rather than pipes: the takeover still driving is
    // read only after it ends, and a pipe nothing drains would stop it first.
    let output = |which: &str, stream: &str| world.root.join(format!("takeover-{which}.{stream}"));
    let takeover = |which: &str| {
        let file = |stream: &str| {
            std::fs::File::create(output(which, stream)).expect("a file for the takeover's output")
        };
        world
            .cmd(&["drive-run", &run, "--adopt"])
            .stdout(file("stdout"))
            .stderr(file("stderr"))
            .spawn()
            .expect("the takeover starts")
    };
    let names = ["a", "b"];
    let mut takeovers = [takeover(names[0]), takeover(names[1])];

    let mut ended = None;
    world.until("one of the two takeovers to end", |_| {
        ended = takeovers.iter_mut().position(|child| {
            child
                .try_wait()
                .expect("a takeover answers whether it has ended")
                .is_some()
        });
        ended.is_some()
    });
    let loser = ended.expect("a takeover ended");
    let winner = 1 - loser;
    let said = std::fs::read_to_string(output(names[loser], "stderr")).unwrap_or_default();
    let lost = takeovers[loser]
        .try_wait()
        .expect("a takeover answers whether it has ended")
        .expect("the takeover that ended has a status");
    assert_eq!(
        lost.code(),
        Some(REFUSED),
        "the takeover that ended was not refused: {said}"
    );
    assert!(
        takeovers[winner]
            .try_wait()
            .expect("a takeover answers whether it has ended")
            .is_none(),
        "neither takeover is still driving the run: {said}"
    );
    let won_by = takeovers[winner].id();
    assert!(
        said.contains(&format!("pid {won_by} on")) && said.contains("(drive)"),
        "the refusal did not name the takeover driving the run, pid {won_by}: {said}"
    );
    assert!(
        !said.contains("unreadable"),
        "the loser read a lock nobody could be named as holding: {said}"
    );
    assert_eq!(
        world.run_json(&run, "owner.lock")["pid"],
        json!(won_by),
        "the lock does not name the takeover driving the run"
    );

    // And the takeover that won is the run's one driver to the end: its held
    // node is let go, the run completes, and one adoption is what it records.
    world.release("work.go");
    let finished = takeovers[winner].wait().expect("the winning takeover ends");
    assert!(
        finished.success(),
        "the winning takeover did not drive the run to its end: {}",
        std::fs::read_to_string(output(names[winner], "stderr")).unwrap_or_default()
    );
    assert_eq!(
        world.events_of(&run, "driver-adopted").len(),
        1,
        "the run records other than one takeover: {:?}",
        world.kinds(&run)
    );
}

#[test]
fn a_detached_launch_drives_the_whole_chain_and_records_one_result() {
    let world = World::new("driver-detached-drive");
    let run = start_detached(
        &world,
        "unattendedchain",
        vec![agent("first", &[]), agent("second", &["first"])],
    );

    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    assert_eq!(result["state"], "complete");
    assert_eq!(result["ok"], json!(true));
    // One document for the run, not one per round: there are no rounds, and
    // nothing beside it claims to be the frontier.
    assert!(
        !world.run_file(&run, "round-01").exists(),
        "a round directory was written"
    );
    let ids: Vec<&str> = result["nodes"]
        .as_array()
        .expect("the result names every node")
        .iter()
        .map(|node| node["id"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(ids, vec!["first", "second"]);
}

#[test]
fn a_detached_run_settles_and_its_driver_is_left_a_log_to_write_to() {
    let world = World::new("driver-detached-output");
    let path = world.plan(
        "detachedlog",
        &plan_of("detachedlog", vec![agent("build", &[])]),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    let run = "detachedlog".to_string();

    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");

    let log = world.run_file(&run, "driver.log");
    assert!(
        log.exists(),
        "the detached driver was given no log to write"
    );
}

#[test]
fn a_detached_start_returns_while_the_run_it_launched_is_still_in_flight() {
    let world = World::new("driver-detach-returns");
    // The one dispatch this run has is held, so the run cannot settle until
    // this test releases it.
    world.script("build.wait", "hold");
    let run = start_detached(&world, "inflight", vec![agent("build", &[])]);

    // `start --detach` has already returned. A launcher that returns only once
    // the run has finished has not detached from it at all — which is what a
    // launcher does when the driver it starts inherits, and holds open, the
    // streams its own caller is reading.
    assert!(
        !world.run_file(&run, "result.json").is_file(),
        "the launch did not return until the run had settled: {:?}",
        world.kinds(&run)
    );

    world.release("build.go");
    world.until("the run to settle once it is released", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// A refusal that takes its time is still a refusal.
///
/// This is the shape a launcher gets wrong most easily. A graph validates before
/// it announces itself, and how long that takes is the host's business — a
/// config fetched over the network, a machine under load, a process the
/// scheduler has not run yet. A launcher that waited a fixed moment and then
/// called a still-running process started would report exactly this refusal as a
/// running driver, print its pid, and leave the run undriven with the reason in
/// a file nobody opens.
///
/// So the launch is held until the graph *answers* — and the answer here comes
/// well after any window a launcher might have waited instead.
#[test]
fn a_refusal_slower_than_any_launch_window_still_fails_the_launch() {
    let world = World::new("driver-slow-refusal");
    world.script("run.refuse-after", "1500");
    let path = world.plan("stalled", &plan_of("stalled", vec![agent("build", &[])]));

    // Both launch forms: the graph's own words are in a different place for
    // each, and a launcher that reported this one as started would do it for
    // whichever form it did not wait on.
    for form in ["--detach", "--attach"] {
        let started = world.run(&[
            "start",
            &path,
            form,
            "--dag-graph",
            &world.shipped_dag_graph(),
        ]);

        started.exited(REFUSED);
        started.err_has("oneagentgraph");
        started.err_has("a member that does not exist");
        assert!(
            !started.stdout.contains("\"pid\""),
            "`start {form}` reported a pid for a graph that went on to refuse:\n{}",
            started.stdout
        );
    }

    // An unusable bound falls back to the default rather than to nothing. Read
    // as zero, the wait would end before any graph could answer and every launch
    // would fail as unanswered — so this refusal, which arrives long after a
    // zero bound would have given up, has to come back as the graph's own words
    // and not as a launch that waited no time at all.
    //
    // Both ways a value is unusable, because they are unusable for different
    // reasons and only one of them is caught by reading it: `0` is a perfectly
    // good number, and the only thing standing between it and a wait that ends
    // before it starts is the crate declining to take it.
    for unusable in ["however long it takes", "0"] {
        let mut launch = world.cmd(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
        ]);
        launch.env(crate::harness::STARTUP_TIMEOUT_ENV, unusable);
        let started = world.run_on(launch, "start --detach");
        started.exited(REFUSED);
        assert!(
            !started.stderr.contains("neither started nor exited"),
            "`{unusable}` was taken as the bound, so the launch gave up before \
             the graph answered:\n{}",
            started.stderr
        );
        started.err_has("a member that does not exist");
    }
}

/// A graph that says nothing and does not exit is not a driver either.
///
/// The third answer to the startup handshake, and the only one that is not an
/// answer at all. A launch cannot wait on it forever, so the wait is bounded —
/// and reaching that bound fails the launch rather than passing it, which is the
/// difference between this and the fixed window it replaced. The process is
/// ended with it: nothing would ever collect one the launcher has just disowned.
///
/// Both launch forms wait on different things — a file one launcher polls, a
/// pipe the other reads — so a silence that only one of them gave up on would
/// hang the other for as long as the graph did.
#[test]
fn a_graph_that_neither_starts_nor_exits_fails_the_launch_rather_than_outlasting_it() {
    let world = World::new("driver-silent-graph");
    world.script("run.hang", "hold");
    let path = world.plan("silent", &plan_of("silent", vec![agent("build", &[])]));

    // The second launch mints a run of its own beside the first.
    for (form, run) in [("--detach", "silent"), ("--attach", "silent-2")] {
        let mut launch = world.cmd(&[
            "start",
            &path,
            form,
            "--dag-graph",
            &world.shipped_dag_graph(),
        ]);
        launch.env(crate::harness::STARTUP_TIMEOUT_ENV, "1");
        let began = std::time::Instant::now();
        let started = world.run_on(launch, form);
        let took = began.elapsed();

        started.exited(REFUSED);
        started.err_has("neither started nor exited");
        // And it gave up on *this* bound rather than on the default. The suite
        // keeps its own copy of the variable's name, so this is what stands
        // between that copy and a rename: an inert override leaves the launch
        // waiting out a backstop many times longer than the one it asked for.
        assert!(
            took < crate::harness::OVERRIDE_TOOK_EFFECT,
            "`start {form}` was given a 1s backstop and took {took:?}, so it \
             waited out the default instead — is `{}` still the name the binary \
             reads?",
            crate::harness::STARTUP_TIMEOUT_ENV
        );
        assert!(
            !started.stdout.contains("\"pid\""),
            "`start {form}` never got an answer and still printed a pid:\n{}",
            started.stdout
        );
        // The launch refused, so nothing recorded a driver for the run at all:
        // the ledger is what an `adopt` is offered from.
        world.run(&["status", run]).out_has("DRIVER DEAD");
    }
}

/// A graph that finished before it announced anything still launched.
///
/// The other end of the handshake: the answer came as an exit rather than as an
/// envelope, and it was a *clean* one. The graph ran whatever it was given and
/// stopped, and the run settles either way — the observer it launched never
/// drove it. Reporting that exit as a refusal would fail the launch over a
/// verdict the observer was never asked for.
#[test]
fn a_graph_that_finished_before_announcing_anything_is_a_launch_that_worked() {
    let world = World::new("driver-quiet-exit");
    world.script("run.exit-quietly", "hold");
    let path = world.plan("quiet", &plan_of("quiet", vec![agent("build", &[])]));

    // Detached: the launch reports the run it started, because starting it is
    // all it promised — and the observer having stopped watching costs the run
    // nothing, because the observer never drove it.
    let started = world.run(&[
        "start",
        &path,
        "--detach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    started.exited(0).out_has("\"run_id\"");
    world.until("the run to settle", |world| {
        world.run_file("quiet", "result.json").is_file()
    });
    assert_eq!(world.run_json("quiet", "result.json")["state"], "complete");

    // Attached: the launch stays, drives the run itself, and settles it — the
    // observer's clean exit is reported and changes nothing.
    let attached = world.run(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    attached.exited(0).out_has("\"settlement\":\"complete\"");
    attached.err_has("has stopped watching");
}

/// An attached launch whose observer graph has stopped still drives the run to
/// settlement, and still returns.
///
/// The third of the launch's three return conditions, on the run state that
/// hides a wedge best: every view goes on reporting a run being driven. The plan
/// has work left when the observer goes, and that work is readied by a
/// dependency that settled without a dispatch — so the frontier has to keep
/// moving with nothing left to report it.
#[test]
fn an_attached_launch_returns_once_its_observer_graph_has_stopped_and_the_run_advances() {
    let world = World::new("driver-observer-outlived");
    // The observing graph exits as soon as it has announced itself, which is the
    // second of the two ways an observer stops: it finished, and the run it was
    // watching had not.
    let path = world.plan(
        "outlasted",
        &plan_of(
            "outlasted",
            vec![
                json!({
                    "id": "record",
                    "task": "## What\nRecord that nothing changes.\n\n## Acceptance criteria\n- It is done.",
                    "expects_no_diff": true,
                }),
                agent("build", &["record"]),
            ],
        ),
    );

    let attached = world.run(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.shipped_dag_graph(),
    ]);
    attached.exited(0).out_has("\"settlement\":\"complete\"");
    attached.err_has("has stopped watching");

    assert!(
        world.was_invoked(
            "oneagentgraph",
            &["run", "--label", "onepipeline.node=build"]
        ),
        "the run stopped dispatching once its observer graph had stopped watching"
    );
    let result = world.run_json("outlasted", "result.json");
    assert_eq!(result["state"], "complete");
}

/// An observer that stops watching a run that is still being driven is started
/// again, and the restarting is **bounded**.
///
/// The observer here is one that will not stay up: it records what it saw and
/// exits at once, every time. That is the case the bound exists for — a relaunch
/// loop against a graph that cannot run spends a whole agent-graph launch per
/// turn of the driver's watch — so this drives it to the bound and reads what
/// the bound did off the run, which is where an operator looks.
#[test]
fn an_observer_that_stops_watching_a_driven_run_is_started_again_within_a_bound() {
    // Two rather than the shipped eight, so the bound is reached inside a
    // journey: what is under test is that the count is a bound and that the run
    // says what it did, neither of which is a fact about the default.
    let world = World::new("driver-observer-restarted").with_env(OBSERVER_RESTARTS_ENV, "2");
    // The node's dispatch is held for the whole journey, so the run is being
    // driven throughout: an observer is restarted for a run that is still
    // working, and a run whose loop had finished would need none.
    world.script("build.wait", "hold");
    // Every observer is held until this journey lets that one go, which is what
    // makes the sequence its own rather than the scheduler's: each graph is
    // watching until it is released, and it is released one at a time.
    world.script("observer.wait", "hold");
    let run = start_detached_observed(&world, "restarted", vec![agent("build", &[])]);

    for nth in 1..=3 {
        world.until(&format!("observer {nth} to be watching"), |world| {
            world.observer_saw().len() >= nth
        });
        world.release(&format!("observer.go.{nth}"));
    }
    world.until("the driver to spend its restart bound", |world| {
        world.run_json(&run, "launch.json")["observer_ending"].is_string()
    });
    let record = world.run_json(&run, "launch.json");
    // Three graphs watched this run: the one the driver opened with, and the two
    // restarts the bound allowed. A fourth would be a bound that is not one.
    let saw = world.observer_saw();
    assert_eq!(
        saw.len(),
        3,
        "the driver did not restart its observer exactly twice: {saw:?}\n{}",
        world.dump()
    );
    assert!(
        saw.iter().all(|seen| seen["run"] == json!("restarted")),
        "a restart watched some other run: {saw:?}"
    );
    // And the run's own record names each of them, so a reader meeting one of
    // their records in the merged store can still tell whose observer wrote it
    // once `graph_run` has moved past it.
    let observed = record["observer_runs"]
        .as_array()
        .unwrap_or_else(|| panic!("the record names the graphs that watched: {record}"));
    assert_eq!(observed.len(), 3, "{record}");
    assert_eq!(
        observed.last(),
        Some(&record["graph_run"]),
        "the run addresses a graph that is not the last one it started: {record}"
    );
    let mut distinct: Vec<&serde_json::Value> = observed.iter().collect();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        3,
        "a restart was recorded as the graph run it replaced: {record}"
    );

    // What the bound did, where a supervisory read of the run sees it: not
    // watching, and the reason it will not be watched again.
    let ending = record["observer_ending"]
        .as_str()
        .unwrap_or_else(|| panic!("the record says why nothing is watching: {record}"));
    assert!(
        ending.contains("bound of 2 restart(s) is spent") && ending.contains("adopt restarted"),
        "the record does not say what the bound did, or what to do about it: {ending}"
    );
    for view in [vec!["runs"], vec!["status"]] {
        let rendered = world.run(&view);
        rendered.exited(0);
        let line = rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains(&run))
            .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout));
        assert!(
            line.contains("ACTIVE") && line.contains("OBSERVER NOT RESTARTED"),
            "a run nothing will watch again reads as one being quietly retried: {line}"
        );
        assert!(
            line.contains(ending),
            "the view says nothing about why: {line}"
        );
    }
    // The driver said it on its own log too, which is where an operator
    // following a detached run reads everything else.
    world.until_run_file_holds(&run, "driver.log", "started another observer graph");

    world.release("build.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(world.run_json(&run, "result.json")["state"], "complete");
}

/// A restart the observer's graph refuses is reported once, and not retried.
///
/// The other half of the bound, and the reason the bound alone is not the whole
/// answer: the launcher already refuses a graph that would not start, so a
/// refusal is an answer rather than a guess. Asking again would spend the rest of
/// the budget learning the same thing and would bury the reason under the last
/// attempt's.
#[test]
fn a_restart_the_observers_graph_refuses_is_reported_and_not_asked_again() {
    let world = World::new("driver-observer-restart-refused");
    // Both held, so the observer is watching and the node is genuinely in flight
    // before the graph becomes unrunnable: what is under test is a *restart*
    // being refused, not a launch being refused.
    //
    // The node is held at a rendezvous rather than seen in the invocation log,
    // because the double records an invocation before it reads its refusal
    // script: a dispatch merely *invoked* can still take the refusal scripted
    // below for its own, fail all its attempts, and settle the run before the
    // observer is ever restarted. Arrived, it is past that read.
    world.script("observer.wait", "hold");
    let build = world.rendezvous("build");
    let run = start_detached_observed(&world, "refused-restart", vec![agent("build", &[])]);
    let held = build.arrived();
    world.until("the observer to be watching", |world| {
        !world.observer_saw().is_empty()
    });

    // From here the graph will not start at all — a config that no longer
    // resolves, a directory that has gone — and then the observer goes.
    world.script("run.refuse-after", "0");
    world.release("observer.go");

    world.until("the driver to report the refusal", |world| {
        world.run_json(&run, "launch.json")["observer_ending"].is_string()
    });
    let record = world.run_json(&run, "launch.json");
    let ending = record["observer_ending"]
        .as_str()
        .unwrap_or_else(|| panic!("the record says why nothing is watching: {record}"));
    assert!(
        ending.contains("would not start again"),
        "the refusal is not what the record says ended the watch: {ending}"
    );
    // One graph watched this run and no other: the refusal was not asked again.
    assert_eq!(
        world.observer_saw().len(),
        1,
        "a graph that refused a restart was asked again\n{}",
        world.dump()
    );
    assert_eq!(
        record["observer_runs"].as_array().map(Vec::len),
        Some(1),
        "{record}"
    );
    let rendered = world.run(&["status"]);
    rendered.exited(0);
    assert!(
        rendered.stdout.contains("OBSERVER NOT RESTARTED"),
        "a run whose observer would not start again reads as watched: {}",
        rendered.stdout
    );
    // The refusal was the observer's alone: the node went on in the one dispatch
    // it started with, rather than spending its attempts on the same answer.
    assert_eq!(
        world.events_of(&run, "node-dispatched").len(),
        1,
        "the node's own dispatch took the observer's refusal\n{}",
        world.dump()
    );
    assert!(
        world.events_of(&run, "node-settled").is_empty(),
        "the node settled while its dispatch was held\n{}",
        world.dump()
    );

    held.release();
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// The shipped bound, unset and unreadable, is eight restarts.
///
/// The number an operator gets without choosing one, and the number they get
/// when what they chose cannot be read: an unreadable value is a value nobody
/// stated, so it falls back rather than becoming the `0` that would leave a run
/// unwatched on a typo. Both are driven to exhaustion, because the count is only
/// a bound if a ninth restart does not happen.
#[test]
fn the_shipped_bound_is_eight_restarts_and_an_unreadable_one_falls_back_to_it() {
    for stated in [None, Some("eight please")] {
        let mut world = World::new(match stated {
            None => "driver-observer-shipped-bound",
            Some(_) => "driver-observer-unreadable-bound",
        });
        if let Some(value) = stated {
            world = world.with_env(OBSERVER_RESTARTS_ENV, value);
        }
        // The node's dispatch is held for the whole journey, so the run is being
        // driven throughout; the observer is not held at all, so it records what
        // it saw and stops, which is what makes the driver spend its bound.
        world.script("build.wait", "hold");
        let run = start_detached_observed(&world, "bounded", vec![agent("build", &[])]);

        world.until("the driver to spend its bound", |world| {
            world.run_json(&run, "launch.json")["observer_ending"].is_string()
        });
        let record = world.run_json(&run, "launch.json");
        let ending = record["observer_ending"]
            .as_str()
            .unwrap_or_else(|| panic!("the record says why nothing is watching: {record}"));
        assert!(
            ending.contains("bound of 8 restart(s) is spent"),
            "the shipped bound was not the one this driver spent ({stated:?}): {ending}"
        );
        // Nine graphs watched: the one the driver opened with, and the eight
        // restarts. Read after the bound was recorded, so a ninth would have had
        // to happen before this and would be counted here.
        assert_eq!(
            world.observer_saw().len(),
            9,
            "the driver did not restart its observer exactly eight times ({stated:?})\n{}",
            world.dump()
        );
        assert_eq!(record["observer_runs"].as_array().map(Vec::len), Some(9));

        world.release("build.go");
        world.until("the run to settle", |world| {
            world.run_file(&run, "result.json").is_file()
        });
    }
}

/// A launch record the driver cannot write does not end a working observer.
///
/// The record is best effort on this path and the observer is not: a run whose
/// directory has gone read-only — a full disk, a permission that changed under
/// it — still has an observer started for it, and the driver says on its own log
/// that what it started is not on the record. The alternative is a run that
/// stops being watched because a file could not be written.
#[cfg(unix)]
#[test]
fn a_launch_record_the_driver_cannot_write_does_not_end_a_working_observer() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("driver-observer-record-unwritable");
    // The node's dispatch is held throughout, so the run is being driven. Every
    // observer is held too, until this journey lets the first one go after the
    // run's directory is closed: an unheld one stops at once, so the driver's
    // restarts could all land before the close and none would meet it.
    world.script("build.wait", "hold");
    world.script("observer.wait", "hold");
    let run = start_detached_observed(&world, "unwritable", vec![agent("build", &[])]);
    // llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this diff changes only how an existing
    // journey waits, not where it lives. It drives the driver's dispatch registry and observer restarts under `src/`, and
    // `nx.base.json`'s `noteJourneySource` — the one separately edged test project's input —
    // itself begins `{workspaceRoot}/src/**/*`, so a narrower edge would drop it out of
    // `nx affected` for the changes it exists to catch.
    // In flight **on the record**, and not only invoked: the dispatch's registry
    // entry is written through a temporary in the run's directory once the launch
    // has returned, so a double that has recorded its invocation can be a moment
    // ahead of it — and a directory closed in that moment refuses the dispatch
    // itself, which settles the only node and ends the run before any observer is
    // restarted.
    world.until(
        "the observer to be watching and the node to be in flight",
        |world| {
            !world.observer_saw().is_empty()
                && world.was_invoked(
                    "oneagentgraph",
                    &["run", "--label", "onepipeline.node=build"],
                )
                && !world.dispatch_records(&run).is_empty()
        },
    );
    // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

    // The run's own directory, closed to new files: `ledger::write_atomic` writes
    // its temporary beside the target, so this is the write failing at the
    // syscall rather than anything intercepted. The files already in it stay
    // readable and appendable, which is what the rest of the run needs.
    let dir = world.run_file(&run, "");
    let opened = std::fs::metadata(&dir)
        .expect("the run directory")
        .permissions();
    let mut closed = opened.clone();
    closed.set_mode(0o555);
    std::fs::set_permissions(&dir, closed).expect("the run directory closes");

    let watching = world.observer_saw().len();
    world.release("observer.go.1");
    world.until("another observer to be watching", |world| {
        world.observer_saw().len() > watching
    });
    world.until_run_file_holds(&run, "driver.log", "could not record what is watching");
    world.until_run_file_holds(&run, "driver.log", "started another observer graph");

    std::fs::set_permissions(&dir, opened).expect("the run directory opens again");
    world.release("observer.go");
    world.release("build.go");
}

/// The `(pid, parent pid)` pairs this host reports.
///
/// The test's own oracle, deliberately not the crate's: asking the teardown to
/// describe the tree it reached would be asking the answer of the thing under
/// test. Strict where the crate's reader degrades, because an oracle that
/// silently returned a short table would report a survivor as gone.
#[cfg(unix)]
fn process_table() -> Vec<(u32, u32)> {
    let listed = onepipeline_testfakes::profile::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output()
        .expect("this host lists its processes");
    assert!(
        listed.status.success(),
        "`ps` refused to list this host's processes: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let text = String::from_utf8(listed.stdout).expect("`ps` wrote a listing this host can decode");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut columns = line.split_whitespace();
            let mut id = |what: &str| {
                columns
                    .next()
                    .unwrap_or_else(|| panic!("`ps` wrote a row with no {what}: {line:?}"))
                    .parse::<u32>()
                    .unwrap_or_else(|_| panic!("`ps` wrote an unreadable {what}: {line:?}"))
            };
            let pair = (id("pid"), id("parent pid"));
            assert!(
                columns.next().is_none(),
                "`ps` wrote a row with more than the two ids it was asked for: {line:?}"
            );
            pair
        })
        .collect()
}

#[cfg(unix)]
fn descendants(pid: u32) -> Vec<u32> {
    let table = process_table();
    let mut found: Vec<u32> = Vec::new();
    let mut frontier = vec![pid];
    while let Some(parent) = frontier.pop() {
        for (child, _) in table.iter().filter(|(_, ppid)| *ppid == parent) {
            if *child != pid && !found.contains(child) {
                found.push(*child);
                frontier.push(*child);
            }
        }
    }
    found
}

#[cfg(unix)]
fn dispatches(driver: u32) -> Vec<u32> {
    descendants(driver)
        .into_iter()
        .filter(|pid| process_name(*pid).starts_with("fake-oneagentgr"))
        .collect()
}

#[cfg(unix)]
fn process_name(pid: u32) -> String {
    let output = onepipeline_testfakes::profile::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
        .expect("ps is available to the process-tree journeys");
    let command = String::from_utf8_lossy(&output.stdout);
    std::path::Path::new(command.trim())
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

#[cfg(unix)]
fn still_listed(pid: u32) -> bool {
    process_table().iter().any(|(listed, _)| *listed == pid)
}

/// When this host says a process started, asked the way the crate asks it.
///
/// The test's own oracle again, and the environment matters: `lstart` is a
/// rendering, so a reading taken in another zone or locale is a different string
/// for the same process, and a journey comparing one against a stamp the crate
/// recorded would be comparing two renderings rather than two processes.
#[cfg(unix)]
fn started_at_of(pid: u32) -> String {
    let listed = onepipeline_testfakes::profile::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .output()
        .expect("this host says when a process started");
    assert!(
        listed.status.success(),
        "`ps` refused to describe pid {pid}"
    );
    String::from_utf8(listed.stdout)
        .expect("`ps` wrote a start this host can decode")
        .trim()
        .to_string()
}

/// When this host says a process started, spelled the way a run's records spell
/// it, so it can be compared with a stamp one of them carries.
///
/// Linux records field 22 of `/proc/<pid>/stat`, the start in clock ticks since
/// boot, as `linux-proc-stat:<ticks>`: read here from procfs directly rather than
/// through the crate, which is the reader under test. Compared against the
/// `lstart` rendering instead, no stamp could ever match and a stand-in started
/// in the dispatch's own tick would pass for a stranger. Elsewhere a record
/// carries `lstart` — on macOS followed by the kernel's microseconds of it — and
/// that is what is compared.
#[cfg(target_os = "linux")]
fn recorded_start_of(pid: u32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .expect("this host describes a process it just started");
    let ticks = stat
        .rsplit_once(')')
        .and_then(|(_, fields)| fields.split_whitespace().nth(19))
        .expect("`/proc/<pid>/stat` carries a start time");
    format!("linux-proc-stat:{ticks}")
}

#[cfg(all(unix, not(target_os = "linux")))]
fn recorded_start_of(pid: u32) -> String {
    crate::harness::start_stamp(pid).expect("this host describes a process it just started")
}

/// The Windows stand-in for the stranger below.
///
/// No oracle is needed here: the crate reads a process's start on Windows as its
/// creation `FILETIME`, at hundred-nanosecond resolution, so any process this
/// test starts after the one a stamp names is a stranger by construction. `ping`
/// against loopback is what the crate's own process-tree tests hold open, and it
/// outlives every assertion made about it.
#[cfg(windows)]
pub(crate) fn stranger_started_after(
    _stamps: &[String],
) -> onepipeline_testfakes::profile::process::Child {
    onepipeline_testfakes::profile::process::Command::new("ping")
        .args(["-n", "300", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("this host starts a process of its own")
}

/// A live process this run never started, standing in for whatever the host gave
/// a reissued pid to — and one this host describes differently from **every**
/// `stamp` a record it is about to be planted into carries.
///
/// A start is recorded at the host's resolution — a kernel clock tick on Linux,
/// a second of `lstart` elsewhere — so a process started inside the same tick as
/// a recorded one carries that record's own stamp and would be a pid the record
/// still proves rather than a stranger. Every stamp is passed rather than the
/// launch record's alone, because a dispatch runs in a process of its own: its
/// registry entry carries that child's start, the child was started moments
/// before the stand-in, and the two can share a tick. Each candidate is read in
/// the spelling the stamps are written in ([`recorded_start_of`]) and retried
/// until the host's clock has left every one of them behind, so the stand-in is a
/// stranger by construction rather than by luck.
#[cfg(unix)]
pub(crate) fn stranger_started_after(
    stamps: &[String],
) -> onepipeline_testfakes::profile::process::Child {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let mut child = onepipeline_testfakes::profile::process::Command::new("sleep")
            .arg("300")
            .spawn()
            .expect("this host starts a process of its own");
        let started = recorded_start_of(child.id());
        if !stamps.contains(&started) {
            return child;
        }
        child.kill().expect("this test ends its own process");
        child.wait().expect("it is reaped");
        assert!(
            std::time::Instant::now() < deadline,
            "this host kept starting processes inside a second one of {stamps:?} names"
        );
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Ending a run ends everything it started, and nothing beside it.
///
/// Both halves, because a teardown can be wrong in either direction: the
/// expensive process is levels below the pid the ledger holds, and the run
/// beside this one is nobody's descendant.
///
/// Unix-only; the Windows arm hands the same boundary to `taskkill /T`, and
/// `the_owner_stops_its_own_run_without_force` holds the ledger half everywhere.
#[cfg(unix)]
#[test]
fn stopping_a_run_ends_its_whole_dispatch_tree_and_leaves_the_run_beside_it_alone() {
    let world = World::new("driver-stop-tree");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "treed", vec![agent("build", &[])]);
    let (beside, untouched) =
        start_detached_announcing(&world, "untouched", vec![agent("build", &[])]);
    for run in [&run, &beside] {
        world.until("a node to be in flight", |world| {
            !world.events_of(run, "node-dispatched").is_empty()
        });
    }

    // Read before the stop, and only once the dispatch has actually started: a
    // tree of one process is a journey that would pass without the fix, because
    // the expensive process is a level below the pid the ledger holds.
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();
    assert!(
        !tree.contains(&untouched),
        "the run beside it is inside the tree, so this journey proves nothing: {tree:?}"
    );

    world.run(&["stop", &run]).exited(0);

    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    assert!(
        still_listed(untouched),
        "stopping one run ended the driver of another: pid {untouched}"
    );

    world.run(&["stop", &beside]).exited(0);
    world.release("build.go");
}

/// A **forced** stop reaches the tree too.
///
/// `--force` is the other way an operator ends a run: it overrides ownership, so
/// it is the one a person reaches for when the session that launched the run is
/// gone — which is exactly when nobody is left watching what the run started.
/// The ownership half is held by
/// `stop_refuses_another_sessions_run_and_force_names_the_owner`; this is the
/// half that says the override ends the same tree the owner's own stop does,
/// rather than only the pid the ledger holds.
#[cfg(unix)]
#[test]
fn a_forced_stop_ends_the_whole_dispatch_tree_of_another_sessions_run() {
    let world = World::new("driver-stop-tree-forced");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "forced", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    let stranger = world.as_session("session-forcing");
    stranger
        .run(&["stop", &run, "--force"])
        .exited(0)
        .err_has("belongs to");

    world.until("every process the forced stop was aimed at to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}

/// A stop ends a process its run's dispatch starts **after** the stop has
/// listed the tree, and leaves the run beside it running.
///
/// The race a stop run under load meets: its listing is a moment old by the
/// time its signals go out, and a dispatch that starts its next provider turn
/// inside that moment starts a process no walk found. The dispatch dies of its
/// signal, the turn is handed to `init`, and it runs on, spending what the stop
/// was asked to stop. Held rather than raced: the stop at the point it has
/// listed the tree, and the dispatch's turn released to start its child only
/// then, so the child falls on the far side of the listing on any host.
///
/// The run beside it is held mid-turn through the whole stop and then finishes,
/// so it was neither ended nor left frozen by a teardown aimed elsewhere.
#[cfg(unix)]
#[test]
fn a_stop_ends_a_process_its_dispatch_starts_after_the_stop_has_listed_the_tree() {
    let world = World::new("driver-stop-late-child");
    world.write_graphs();
    world.script("turn.hold", "hold");
    world.script("turn.late-child", "Do late.");
    let (run, beside) = ("latechild", "besidelate");
    for (name, node) in [(run, "late"), (beside, "beside")] {
        let path = world.plan(name, &plan_of(name, vec![agent(node, &[])]));
        world
            .run_on_agentgraph(&["start", &path, "--detach"])
            .exited(0);
        world.until("the run's worker turn to open", |world| {
            !world.events_of(name, "turn-started").is_empty()
        });
    }
    let late_child = world.fakes.join("turn.late-child.pid");
    // llmlint: ignore-block[tests_mirror_real_usage] which side of the stop's listing the
    // dispatch starts its process on is the property, and no user-facing input can place
    // it. The failpoint only orders the real binaries; the launch, the stop, the dispatch
    // and every outcome asserted are the binaries' own.
    let listed = crate::harness::Rendezvous::failpoint();
    let mut stop = world.agentgraph_cmd(&["stop", run]);
    stop.env("ONEPIPELINE_TEST_STOP_LISTED_GATE", listed.address());
    let stopped = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop latechild"));
        let at_the_listing = listed.arrived();
        world.release("turn.go");
        world.until("the dispatch to start a process after the listing", |_| {
            late_child.is_file()
        });
        at_the_listing.release();
        stopping.join().expect("the stop returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    let child: u32 = std::fs::read_to_string(&late_child)
        .expect("the late child recorded its pid")
        .trim()
        .parse()
        .expect("a pid");
    // Read the instant the stop has answered, and only then cleaned up: this is
    // the process the stop missed, by the pid it recorded itself, and nothing
    // reaches it once its parents are gone.
    let survived = !process_ended(child);
    if survived {
        end_process(child);
    }
    stopped.exited(0);
    assert!(
        !survived,
        "pid {child}, started by the run's dispatch after the stop listed the tree, was still \
         running once the stop reported success"
    );

    world.release("turn.settle");
    world.until("the run beside it to settle", |world| {
        world.run_file(beside, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(beside, "result.json")["state"],
        "complete",
        "{}",
        world.dump()
    );
}

/// A stop ends what a member of its run starts after the stop has listed the
/// tree, even where that member's parent exited in between and handed it to
/// `init`.
///
/// The member is in the tree the stop listed, so it is aimed at; but by the
/// time the stop lists again, no walk from the run's roots reaches it any more,
/// and a teardown that walked only from the roots would miss what it started.
/// Held rather than raced, at the stop's listing, so the parent's exit and the
/// member's new process both fall between the listing and the signals on any
/// host.
#[cfg(unix)]
#[test]
fn a_stop_ends_what_a_member_starts_after_its_parent_exits_mid_stop() {
    let world = World::new("driver-stop-late-orphan");
    world.write_graphs();
    world.script("turn.hold", "hold");
    world.script("turn.late-orphan", "Do late.");
    let run = "lateorphan";
    let path = world.plan(run, &plan_of(run, vec![agent("late", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    let pid_in = |name: &str| -> u32 {
        std::fs::read_to_string(world.fakes.join(name))
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .trim()
            .parse()
            .unwrap_or_else(|error| panic!("{name} holds no pid: {error}"))
    };
    world.until("the member to be running under its parent", |world| {
        world.fakes.join("turn.late-spawner.pid").is_file()
    });
    let (parent, member) = (
        pid_in("turn.late-parent.pid"),
        pid_in("turn.late-spawner.pid"),
    );
    let late_child = world.fakes.join("turn.late-child.pid");
    // llmlint: ignore-block[tests_mirror_real_usage] which side of the stop's listing the
    // parent exits and the member starts its process on is the property, and no user-facing
    // input can place it. The failpoint only orders the real binaries; the launch, the stop,
    // the dispatch and every outcome asserted are the binaries' own.
    let listed = crate::harness::Rendezvous::failpoint();
    let mut stop = world.agentgraph_cmd(&["stop", run]);
    stop.env("ONEPIPELINE_TEST_STOP_LISTED_GATE", listed.address());
    let stopped = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop lateorphan"));
        let at_the_listing = listed.arrived();
        world.release("turn.late-parent.exit");
        world.until("the member's parent to exit", |_| process_ended(parent));
        world.release("turn.late-spawn");
        world.until("the member to start a process after the listing", |_| {
            late_child.is_file()
        });
        at_the_listing.release();
        stopping.join().expect("the stop returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    let started = [member, pid_in("turn.late-child.pid")];
    let left: Vec<u32> = started
        .iter()
        .copied()
        .filter(|pid| !process_ended(*pid))
        .collect();
    // Ended here by the pids they recorded, before anything is asserted: once
    // their parents are gone nothing else on this host reaches them.
    for pid in &left {
        end_process(*pid);
    }
    stopped.exited(0);
    assert!(
        left.is_empty(),
        "pids {left:?} of {started:?} — the member handed to `init` and what it started after \
         the stop listed the tree — were still running once the stop reported success"
    );
}

/// A stop whose host stops listing once it has frozen the tree still ends that
/// tree and leaves none of it frozen — and refuses to call that a clean stop.
///
/// The teardown freezes what its first listing found before it lists again,
/// so a listing refused after that is met with a frozen tree in hand: it is
/// signalled and let go as it stands. A teardown that gave up there would leave
/// every process of the run stopped, which reads as running to every view and
/// ends nothing. What it cannot say is that the tree it signalled was all of
/// the run, so the answer is the partial one.
#[cfg(unix)]
#[test]
fn a_stop_whose_host_stops_listing_once_the_tree_is_frozen_still_ends_it() {
    let world = World::new("driver-stop-relist-fails");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "relistfails", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    let mut command = world.cmd(&["stop", &run]);
    command.env("PATH", world.path_whose_ps_fails_after_its_first_listing());
    let stopped = world.run_on(command, "stop with a ps that lists once");
    let left: Vec<u32> = tree
        .iter()
        .copied()
        .filter(|pid| !process_ended(*pid))
        .collect();
    // Ended here, by the pids read before the stop, before anything is
    // asserted: a tree left frozen is one nothing else on this host ends.
    for pid in &left {
        end_process(*pid);
    }
    stopped.exited(REFUSED).err_has("only partly stopped");
    assert!(
        left.is_empty(),
        "pids {left:?} of the run's tree {tree:?} were still there once the stop answered"
    );
    world.release("build.go");
}

/// A stop whose host will not show the tree it froze as stopped still ends that
/// tree and leaves none of it frozen — and refuses to call that a clean stop.
///
/// A listing is complete only once every process it descends from is shown
/// stopped, so each answer here that is not that — a failed `ps`, bytes that are
/// not text, a row that is not a pid and a state, an answer that leaves a live
/// target out — keeps the teardown asking until its bound, where it signals what
/// it found and says its discovery did not finish. A teardown that took any of
/// them as settled would call the stop clean. Every answer but the last also
/// shows each target stopped, and the last shows all of them but the first, so
/// the one fault in it is all that stands between the teardown and that.
#[cfg(unix)]
#[test]
fn a_stop_whose_host_never_shows_its_frozen_tree_stopped_still_ends_it() {
    // The targets are the comma-separated ids of `ps`'s last argument, split by
    // the shell alone: the `PATH` this stop is given holds nothing but `ps`.
    let shown_stopped = |skipped: &str| {
        format!(
            "for last; do :; done; IFS=,; set -- $last; {skipped}for id; do echo \"$id T\"; done"
        )
    };
    let all = shown_stopped("");
    for (fault, answer) in [
        ("fails", format!("{all}; exit 1")),
        ("undecodable", format!("{all}; printf '\\377\\n'; exit 0")),
        ("malformed", format!("{all}; echo 'not a row'; exit 0")),
        ("omits", format!("{}; exit 0", shown_stopped("shift; "))),
    ] {
        let world = World::new(&format!("driver-stop-unshown-{fault}"));
        world.script("build.wait", "hold");
        let (run, driver) = start_detached_announcing(
            &world,
            &format!("unshown{fault}"),
            vec![agent("build", &[])],
        );
        world.until("a node to be in flight", |world| {
            !world.events_of(&run, "node-dispatched").is_empty()
        });
        world.until("the dispatch to be a process below the driver", |_| {
            !dispatches(driver).is_empty()
        });
        let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

        let mut command = world.cmd(&["stop", &run]);
        command.env(
            "PATH",
            world.path_whose_ps_answers_whether_stopped_with(&format!("{fault}-ps"), &answer),
        );
        let stopped = world.run_on(command, &format!("stop with a ps whose answer {fault}"));
        let left: Vec<u32> = tree
            .iter()
            .copied()
            .filter(|pid| !process_ended(*pid))
            .collect();
        // Ended here, by the pids read before the stop, before anything is
        // asserted: a tree left frozen is one nothing else on this host ends.
        for pid in &left {
            end_process(*pid);
        }
        assert_eq!(stopped.code, REFUSED, "{fault}: {}", stopped.stderr);
        stopped.err_has("only partly stopped");
        assert!(
            left.is_empty(),
            "{fault}: pids {left:?} of the run's tree {tree:?} were still there once the stop \
             answered"
        );
        world.release("build.go");
    }
}

/// A stop whose host refuses the listing that would have found a process the
/// run's dispatch started after the first one never reports success while that
/// process is running — and leaves the run beside it running.
///
/// The two faults together: the stop's first listing is read, the dispatch
/// starts a child after it, and every listing after that is refused. What the
/// stop found is signalled and gone within its patience, so a confirmation that
/// watched only that would call the stop clean beside a child nobody found.
/// Held at the stop's listing, so the child falls after it on any host.
#[cfg(unix)]
#[test]
fn a_stop_whose_relisting_fails_never_reports_success_beside_a_child_it_missed() {
    let world = World::new("driver-stop-relist-late-child");
    world.write_graphs();
    world.script("turn.hold", "hold");
    world.script("turn.late-child", "Do late.");
    let (run, beside) = ("relistlate", "besiderelist");
    for (name, node) in [(run, "late"), (beside, "beside")] {
        let path = world.plan(name, &plan_of(name, vec![agent(node, &[])]));
        world
            .run_on_agentgraph(&["start", &path, "--detach"])
            .exited(0);
        world.until("the run's worker turn to open", |world| {
            !world.events_of(name, "turn-started").is_empty()
        });
    }
    let late_child = world.fakes.join("turn.late-child.pid");
    // llmlint: ignore-block[tests_mirror_real_usage] which side of the stop's listing the
    // dispatch starts its process on is the property, and no user-facing input can place
    // it. The failpoint only orders the real binaries; the launch, the stop, the dispatch
    // and every outcome asserted are the binaries' own.
    let listed = crate::harness::Rendezvous::failpoint();
    let mut stop = world.agentgraph_cmd(&["stop", run]);
    // Ahead of the `PATH` the stop is otherwise given, so only `ps` is replaced.
    let inherited = stop
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
        .unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(world.path_whose_ps_fails_after_its_first_listing())
            .chain(std::env::split_paths(&inherited)),
    )
    .expect("a PATH");
    stop.env("PATH", path)
        .env("ONEPIPELINE_TEST_STOP_LISTED_GATE", listed.address());
    let stopped = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop relistlate"));
        let at_the_listing = listed.arrived();
        world.release("turn.go");
        world.until("the dispatch to start a process after the listing", |_| {
            late_child.is_file()
        });
        at_the_listing.release();
        stopping.join().expect("the stop returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    let child: u32 = std::fs::read_to_string(&late_child)
        .expect("the late child recorded its pid")
        .trim()
        .parse()
        .expect("a pid");
    // Read the instant the stop has answered, and only then cleaned up, by the
    // pid the child recorded itself.
    let survived = !process_ended(child);
    if survived {
        end_process(child);
    }
    assert!(
        !(stopped.code == 0 && survived),
        "the stop reported success while pid {child}, started by the run's dispatch after the \
         stop listed the tree, was still running:\n{}",
        stopped.stdout
    );
    stopped.exited(REFUSED).err_has("only partly stopped");
    let recorded = world.events_of(run, "run-stopped");
    assert_eq!(
        recorded
            .last()
            .map(|stopped| stopped["payload"]["teardown"].clone()),
        Some(json!("partly-signalled")),
        "{recorded:?}"
    );

    world.release("turn.settle");
    world.until("the run beside it to settle", |world| {
        world.run_file(beside, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(beside, "result.json")["state"],
        "complete",
        "{}",
        world.dump()
    );
}

/// A stop never reports success while a child is running that was started by a
/// process its stop signal reached and did not stop — and leaves the run beside
/// it running.
///
/// A stop signal that was delivered is not a stopped process: it takes effect
/// when its target next runs, and until then the target can start another. A
/// teardown that took the delivery as the stop would list a tree that was still
/// growing and call it settled. The turn here is traced by this test, which
/// swallows every stop signal it is sent, so the turn takes the signal and runs
/// on for as long as the journey needs; the stop is held once its discovery has
/// answered, and the turn starts its child only then, after the last listing on
/// any host.
#[cfg(target_os = "linux")]
#[test]
fn a_stop_never_reports_success_beside_a_child_of_a_process_its_stop_signal_did_not_stop() {
    let world = World::new("driver-stop-unstopped");
    world.write_graphs();
    world.script("turn.hold", "hold");
    world.script("turn.late-child", "Do late.");
    world.script("turn.ptracer", &std::process::id().to_string());
    let (run, beside) = ("unstopped", "besideunstopped");
    for (name, node) in [(run, "late"), (beside, "beside")] {
        let path = world.plan(name, &plan_of(name, vec![agent(node, &[])]));
        world
            .run_on_agentgraph(&["start", &path, "--detach"])
            .exited(0);
        world.until("the run's worker turn to open", |world| {
            !world.events_of(name, "turn-started").is_empty()
        });
    }
    let traceable = world.fakes.join("turn.traceable.pid");
    world.until("the turn to name its tracer", |_| traceable.is_file());
    let turn: u32 = std::fs::read_to_string(&traceable)
        .expect("the turn recorded its pid")
        .trim()
        .parse()
        .expect("a pid");
    let swallowed = world.fakes.join("turn.stop-swallowed");
    let late_child = world.fakes.join("turn.late-child.pid");
    // llmlint: ignore-block[tests_mirror_real_usage] a process that takes a stop signal and
    // runs on is the property, and only a tracer can keep one running on demand; which side
    // of the stop's last listing it starts its child on cannot be placed by any user-facing
    // input either. The tracer and the failpoint only order the real binaries; the launch,
    // the stop, the dispatch and every outcome asserted are the binaries' own.
    let tracer = {
        let (swallowed, attached) = (swallowed.clone(), world.fakes.join("turn.traced"));
        std::thread::spawn(move || keep_running_through_stops(turn, &swallowed, &attached))
    };
    let discovered = crate::harness::Rendezvous::failpoint();
    let mut stop = world.agentgraph_cmd(&["stop", run]);
    stop.env(
        "ONEPIPELINE_TEST_STOP_DISCOVERED_GATE",
        discovered.address(),
    );
    let stopped = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop unstopped"));
        let at_the_signals = discovered.arrived_within_a_step(&world, "the stop's discovery");
        assert!(
            swallowed.is_file(),
            "the stop's discovery answered without sending the turn a stop signal"
        );
        world.release("turn.go");
        world.until(
            "the turn to start a process after the stop's last listing",
            |_| late_child.is_file(),
        );
        at_the_signals.release();
        stopping.join().expect("the stop returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    let child: u32 = std::fs::read_to_string(&late_child)
        .expect("the late child recorded its pid")
        .trim()
        .parse()
        .expect("a pid");
    // Read the instant the stop has answered, and only then cleaned up, by the
    // pids the processes recorded themselves.
    let survived = !process_ended(child);
    for pid in [child, turn] {
        if !process_ended(pid) {
            end_process(pid);
        }
    }
    tracer.join().expect("the tracer lets the turn go");
    assert!(
        !(stopped.code == 0 && survived),
        "the stop reported success while pid {child}, started by a turn its stop signal did \
         not stop, was still running:\n{}",
        stopped.stdout
    );
    stopped.exited(REFUSED).err_has("only partly stopped");

    world.release("turn.settle");
    world.until("the run beside it to settle", |world| {
        world.run_file(beside, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(beside, "result.json")["state"],
        "complete",
        "{}",
        world.dump()
    );
}

/// Trace `pid` from this thread and keep it running through every stop signal
/// it is sent, writing `swallowed` the first time one is; every other signal is
/// passed on as it came. `attached` is written once the trace has begun.
///
/// What a stop is at its target's end — a signal it acts on when it next runs
/// — held open for as long as the target lives. Returns once it has ended.
#[cfg(target_os = "linux")]
fn keep_running_through_stops(pid: u32, swallowed: &std::path::Path, attached: &std::path::Path) {
    let raw = libc::pid_t::try_from(pid).expect("a pid");
    let none = std::ptr::null_mut::<libc::c_void>();
    // SAFETY: `PTRACE_SEIZE` takes a pid and two unused pointers, and the turn
    // has named this process as its tracer.
    let seized = unsafe { libc::ptrace(libc::PTRACE_SEIZE, raw, none, none) };
    assert_eq!(
        seized,
        0,
        "cannot trace the turn, pid {pid}: {}",
        std::io::Error::last_os_error()
    );
    std::fs::write(attached, "go").expect("the turn is told it is traced");
    loop {
        let mut status = 0;
        // SAFETY: `status` is a live integer this call writes once.
        if unsafe { libc::waitpid(raw, &mut status, libc::__WALL) } != raw
            || libc::WIFEXITED(status)
            || libc::WIFSIGNALED(status)
        {
            return;
        }
        if !libc::WIFSTOPPED(status) {
            continue;
        }
        // Only a signal on its way in is the tracer's to pass on or swallow;
        // any other stop of the trace is resumed with nothing.
        let signal = libc::WSTOPSIG(status);
        let passed = if status >> 16 != 0 {
            0
        } else if signal == libc::SIGSTOP {
            std::fs::write(swallowed, "swallowed").expect("the swallowed stop is recorded");
            0
        } else {
            signal
        };
        // SAFETY: `PTRACE_CONT` takes the tracee and the signal to deliver in the
        // data argument, and touches no memory this call owns.
        unsafe {
            libc::ptrace(
                libc::PTRACE_CONT,
                raw,
                none,
                passed as usize as *mut libc::c_void,
            )
        };
    }
}

/// A stop run from **inside** the run it ends — an agent of the run stopping
/// its own run — ends the run and answers, rather than freezing or ending
/// itself on the way.
///
/// The stop is a descendant of the tree it aims at, so a teardown that aimed at
/// every descendant would aim at the stop too: freezing it leaves the stop and
/// the whole run stopped for good, and ending it leaves the rest of the tree
/// unsignalled with nobody told.
#[cfg(unix)]
#[test]
fn a_stop_run_from_inside_its_own_run_ends_the_run_and_answers() {
    let world = World::new("driver-stop-from-inside");
    world.script("build.stops-its-run", "");
    world.script("build.wait", "hold");
    let (_, driver) = start_detached_announcing(&world, "frominside", vec![agent("build", &[])]);
    let recorded = world.fakes.join("build.stopper.pid");
    world.until("the dispatch to start a stop of its own run", |_| {
        recorded.is_file()
    });
    let stopper: u32 = std::fs::read_to_string(&recorded)
        .expect("the stop recorded its pid")
        .trim()
        .parse()
        .expect("a pid");
    // Read now, while a stop that froze itself would still hold the dispatch
    // under the driver, so a failure can end what it left by these pids.
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();
    let deadline = std::time::Instant::now() + crate::harness::ONE_STEP;
    while !process_ended(stopper) && std::time::Instant::now() < deadline {
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
    }
    let answered = process_ended(stopper);
    if !answered {
        for pid in std::iter::once(stopper).chain(tree.iter().copied()) {
            end_process(pid);
        }
    }
    assert!(
        answered,
        "a stop run from inside its own run had not answered within {:?}",
        crate::harness::ONE_STEP
    );
    let said =
        std::fs::read_to_string(world.fakes.join("build.stopper.out")).expect("what the stop said");
    assert!(said.contains("\"stopped\":true"), "{said}");
    assert!(
        process_ended(driver),
        "the run's driver, pid {driver}, outlived a stop that answered:\n{said}"
    );
}

/// A stop run from inside its own run still answers when the run's process
/// group is orphaned while the stop holds that run frozen.
///
/// A dispatch's stop inherits the driver's process group, and the teardown
/// freezes the driver and the dispatch before it signals them. If the group
/// is orphaned while one of its members is stopped, POSIX has the kernel send
/// `SIGHUP` and then `SIGCONT` to every member, and so to a stop still in the
/// group. The group is orphaned when the last process outside it with a
/// child inside it exits. Here that process is the `start --detach` launcher,
/// the driver's parent, which exits once it has read the driver's claim. A
/// stop killed that way has ended without printing anything, which is the
/// empty answer the macOS leg once read.
///
/// The launcher is held before it reads the claim and the stop is held with
/// the tree frozen, so the launcher's exit lands inside the freeze every time,
/// whatever this host's timing.
#[cfg(unix)]
#[test]
fn a_stop_from_inside_its_run_answers_when_its_frozen_group_is_orphaned() {
    let world = World::new("driver-stop-orphaned-group");
    world.script("build.stops-its-run", "");
    world.script("build.wait", "hold");
    let path = world.plan("orphaned", &plan_of("orphaned", vec![agent("build", &[])]));
    // llmlint: ignore-block[tests_mirror_real_usage] the property is the order of two
    // processes: the launcher exits while the stop holds the run frozen. No user-facing input
    // can set that order. The two failpoints only hold the real binaries in place. The launch,
    // the stop the dispatch runs, and every outcome asserted come from the binaries themselves.
    let launcher = crate::harness::Rendezvous::failpoint();
    let discovered = crate::harness::Rendezvous::failpoint();
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_TEST_HANDOVER_UNREAD_GATE", launcher.address());
    // Inherited by the driver and then by the dispatch, so the stop the dispatch
    // starts meets it. Nothing else in the run tears a tree down.
    start.env(
        "ONEPIPELINE_TEST_STOP_DISCOVERED_GATE",
        discovered.address(),
    );
    let (started, stop, driver) = std::thread::scope(|scope| {
        let starting = scope.spawn(|| world.run_on(start, "start --detach"));
        let held = launcher.arrived_within_a_step(&world, "the launcher's first reading");
        let frozen = discovered.arrived_within_a_step(&world, "the stop's discovery");
        let driver = identity_in(&world.run_json("orphaned", "launch.json"));
        let driver = u32::try_from(driver.0).expect("a pid");
        assert!(
            process_state(driver).starts_with('T'),
            "the stop's discovery answered with the driver, pid {driver}, not stopped: {:?}",
            process_state(driver)
        );
        // The launcher reads the claim, answers and exits. Its exit is what
        // orphans the driver's group, and it lands while the group is frozen.
        held.release();
        let started = starting.join().expect("the launch returns");
        let stop = frozen.pid;
        frozen.release();
        (started, stop, driver)
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    started.exited(0);
    world.until("the stop to answer", |_| process_ended(stop));
    let said =
        std::fs::read_to_string(world.fakes.join("build.stopper.out")).expect("what the stop said");
    assert!(
        said.contains("\"stopped\":true"),
        "a stop whose run's group was orphaned under its freeze ended without answering: {said:?}"
    );
    world.until("the run's driver to end", |_| process_ended(driver));
}

/// What this host says a process is doing, as `ps` leads its state with.
#[cfg(unix)]
fn process_state(pid: u32) -> String {
    let output = onepipeline_testfakes::profile::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .output()
        .expect("ps is available to the process-tree journeys");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A stop that cannot see what it must end refuses, changes nothing, and works
/// on the retry.
///
/// All three ways this host can fail to say what the run is running: a `ps` that
/// cannot be spawned, one that runs and exits non-zero, and one that answers with
/// a listing holding a row nobody can read. The third is the subtle one — the
/// rows around it look fine, and reading them as the whole tree would signal
/// some of it and call that done.
///
/// The refusal is the whole point. Reporting a clean stop here would be the
/// original defect wearing a success code — the expensive processes left running
/// and writing, with the run's own record saying they were ended. And nothing is
/// signalled, so the tree is intact and the same ask works once the host answers:
/// killing the driver alone would have orphaned everything under it permanently,
/// since descent is the only handle a later stop has on them.
#[cfg(unix)]
#[test]
fn a_stop_that_cannot_read_the_process_table_refuses_and_leaves_the_run_retryable() {
    for (fault, path) in [
        ("no ps to spawn", World::empty_path as fn(&World) -> PathBuf),
        ("a ps that fails", World::path_whose_ps_fails),
        (
            "a ps whose listing has a row nobody can read",
            World::path_whose_ps_garbles_a_row,
        ),
    ] {
        let world = World::new(&format!("driver-stop-blind-{}", fault.replace(' ', "-")));
        world.script("build.wait", "hold");
        let (run, driver) = start_detached_announcing(&world, "blind", vec![agent("build", &[])]);
        world.until("a node to be in flight", |world| {
            !world.events_of(&run, "node-dispatched").is_empty()
        });
        world.until("the dispatch to be a process below the driver", |_| {
            !dispatches(driver).is_empty()
        });
        // A projection copy is deliberately asynchronous and may naturally exit
        // between this observation and the refusal assertion. It is not part of
        // the run's execution tree that stop owns; retain the driver and the real
        // dispatch double whose survival proves the refused stop changed nothing.
        let tree: Vec<u32> = std::iter::once(driver)
            .chain(
                descendants(driver)
                    .into_iter()
                    .filter(|pid| process_name(*pid).starts_with("fake-oneagentgr")),
            )
            .collect();

        let mut command = world.cmd(&["stop", &run]);
        command.env("PATH", path(&world));
        let refused = world.run_on(command, &format!("stop with {fault}"));

        // Not a success, and not a claim to have stopped anything.
        refused.exited(REFUSED).err_has("was not stopped");
        assert!(
            !refused.stdout.contains("\"stopped\":true"),
            "a stop that reached nothing still announced a clean stop:\n{}",
            refused.stdout
        );

        // And it really did leave the run alone — every process, driver
        // included. This is what makes the refusal honest rather than merely
        // pessimistic, and what makes the retry below possible at all.
        for pid in &tree {
            assert!(
                still_listed(*pid),
                "a refused stop signalled pid {pid} anyway, orphaning what it could not find"
            );
        }

        // The run's own record says a stop happened and says it was not a clean
        // one, so no reader takes this for a run whose work was ended.
        let stopped = world.events_of(&run, "run-stopped");
        assert_eq!(stopped.len(), 1, "the attempt went unrecorded");
        assert_eq!(
            stopped[0]["payload"]["teardown"],
            json!("not-attempted"),
            "a stop that established nothing was recorded as a clean one: {}",
            stopped[0]
        );

        // Neither view claims the worker was ended, because it is still running.
        let status = world.run(&["status", &run]);
        status.exited(0).out_has("worker may still be running");
        assert!(
            !status
                .stdout
                .contains("worker ended when the run was stopped"),
            "a view reported a worker as ended while it was still running:\n{}",
            status.stdout
        );
        world
            .run(&["results", &run])
            .exited(0)
            .out_has("worker may still be running");

        // The recovery: the same ask, on a host that answers, ends the whole
        // tree and reports the clean stop it actually made.
        world
            .run(&["stop", &run])
            .exited(0)
            .out_has("\"stopped\":true")
            .out_has("\"teardown\":\"signalled\"");
        world.until("every process the run started to end", |_| {
            tree.iter().all(|pid| !still_listed(*pid))
        });
        world
            .run(&["status", &run])
            .exited(0)
            .out_has("worker ended when the run was stopped");
        world.release("build.go");
    }
}

/// A host that says more than it was asked is a host that has not answered, and
/// a stop says so rather than reading it as somebody else's pid.
///
/// The fourth way this host can fail a teardown, and the one that hides. A start
/// token is one process and one line, so an answer carrying anything beside it is
/// a different string from the one the driver recorded for that very process — and
/// read as a token, a *different* string is not "this host is unwell", it is "the
/// pid was handed on". That reading is silent by design: a pid the host reissued
/// is nobody's to signal and nothing to report, so the stop would walk past the
/// run's own driver, find nothing else it could prove, and answer
/// `{"stopped":true,"teardown":"nothing-to-stop"}` over a tree that is still
/// running.
///
/// So the answer is refused instead: nothing is signalled, the run is left exactly
/// as it was, and the same ask works once the host answers what it was asked. The
/// listing this stand-in gives is the real one throughout, which is what keeps the
/// fault to the one question under test.
///
/// Held wherever a start token is still asked of `ps`. On the Unix targets other
/// than Linux and macOS that is every token. Linux asks procfs, and asks `ps` only
/// to read a record in the older `ps lstart` spelling, so there every claim the
/// run holds is given that spelling first, the edit
/// `a_linux_stop_accepts_an_active_runs_legacy_ps_identity` makes to one. macOS asks
/// the kernel and never `ps`, so a `ps` there has no start to over-answer.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_stop_whose_host_says_more_than_it_was_asked_about_a_pid_refuses_and_signals_nothing() {
    let world = World::new("driver-stop-talkative-ps");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "talkative", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();
    #[cfg(target_os = "linux")]
    spell_every_claim_as_ps_lstart(&world, &run, &tree);

    let mut command = world.cmd(&["stop", &run]);
    command.env("PATH", world.path_whose_ps_says_more_than_it_was_asked());
    let refused = world.run_on(command, "stop with a ps that says more than it was asked");
    // Linux names the record it could not read again; the others, the host.
    #[cfg(target_os = "linux")]
    let unread = "older `ps` spelling and no longer reads the same";
    #[cfg(not(target_os = "linux"))]
    let unread = "will not say when it started";
    refused
        .exited(REFUSED)
        .err_has("was not stopped")
        .err_has(unread);
    assert!(
        !refused.stdout.contains("\"stopped\":true"),
        "a stop that could not place a single pid still announced a clean stop:\n{}",
        refused.stdout
    );
    for pid in &tree {
        assert!(
            still_listed(*pid),
            "a refused stop signalled pid {pid} anyway, orphaning what it could not find"
        );
    }
    let stopped = world.events_of(&run, "run-stopped");
    assert_eq!(stopped.len(), 1, "the attempt went unrecorded");
    assert_eq!(
        stopped[0]["payload"]["teardown"],
        json!("not-attempted"),
        "a stop that established nothing was recorded as a clean one: {}",
        stopped[0]
    );

    // And the same ask, on a host that answers what it was asked, ends the tree.
    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}

/// Give every claim run `run` holds on its processes the `ps lstart` spelling an
/// earlier Linux build recorded, so each is read again by asking `ps`.
///
/// The launch record and the dispatch registry carry one claim per process in
/// `tree`; the ownership lock names the driver again and is judged with it.
// llmlint: ignore-block[tests_mirror_real_usage] installing an older binary merely to
// create its records would test packaging rather than this compatibility boundary;
// replacing only each serialized token with the exact value that binary wrote is the
// persisted pre-upgrade input the current public `stop` command must read.
#[cfg(target_os = "linux")]
fn spell_every_claim_as_ps_lstart(world: &World, run: &str, tree: &[u32]) {
    world.until(
        "every dispatch below the driver to be registered",
        |world| tree[1..].iter().all(|pid| world.registered(run, *pid)),
    );
    let record = world.run_file(run, "launch.json");
    let mut launch = world.run_json(run, "launch.json");
    let driver = u32::try_from(
        launch["pid"]
            .as_u64()
            .expect("a launch record names its driver"),
    )
    .expect("a pid");
    launch["started"] = json!(started_at_of(driver));
    std::fs::write(&record, launch.to_string()).expect("the legacy launch record is installed");
    for path in world.dispatch_records(run) {
        let mut entry: Value = serde_json::from_str(
            &std::fs::read_to_string(&path).expect("a registry entry is readable"),
        )
        .expect("a registry entry is JSON");
        let pid =
            u32::try_from(entry["pid"].as_u64().expect("an entry names its pid")).expect("a pid");
        entry["started"] = json!(started_at_of(pid));
        std::fs::write(&path, entry.to_string()).expect("the legacy entry is installed");
    }
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop aimed at another host's driver says it reached nothing.
///
/// A pid means nothing across machines, so this host will not signal one it did
/// not start. The ledger record is still written — that is what stops a run
/// across hosts — but the teardown says `elsewhere`, and no view claims the
/// worker was ended, because nothing here established that.
///
/// The same run then stops properly from the host its driver is recorded on,
/// which is both the contrast and this journey's cleanup.
#[cfg(unix)]
#[test]
fn a_stop_aimed_at_another_hosts_driver_reports_that_it_reached_nothing() {
    const ELSEWHERE: &str = "a-host-this-is-not";
    let world = World::new("driver-stop-elsewhere");
    world.script("build.wait", "hold");

    let path = world.plan("afar", &plan_of("afar", vec![agent("build", &[])]));
    let mut launch = world.cmd(&["start", &path, "--detach"]);
    launch.env("HOSTNAME", ELSEWHERE);
    let started = world.run_on(launch, "start recorded on another host");
    started.exited(0);
    let driver = u32::try_from(
        serde_json::from_str::<serde_json::Value>(started.stdout.trim())
            .expect("a detached launch announces itself")["pid"]
            .as_u64()
            .expect("a driver pid"),
    )
    .expect("a pid");
    world.until("a node to be in flight", |world| {
        !world.events_of("afar", "node-dispatched").is_empty()
    });

    // From this host, which is not the one the driver is recorded on.
    world
        .run(&["stop", "afar"])
        .exited(0)
        .out_has("\"teardown\":\"elsewhere\"");
    assert!(
        still_listed(driver),
        "a stop signalled a pid recorded on another host, where it means nothing"
    );
    let status = world.run(&["status", "afar"]);
    status.exited(0).out_has("worker may still be running");
    assert!(
        !status
            .stdout
            .contains("worker ended when the run was stopped"),
        "a view claimed a worker on another host was ended:\n{}",
        status.stdout
    );

    // And from the host it *is* recorded on, which ends it for real.
    let mut here = world.cmd(&["stop", "afar"]);
    here.env("HOSTNAME", ELSEWHERE);
    world
        .run_on(here, "stop from the recorded host")
        .exited(0)
        .out_has("\"teardown\":\"signalled\"");
    world.until("the driver to end", |_| !still_listed(driver));
    world.release("build.go");
}

/// A stop finds the run's tree through the ownership lock, not through a
/// recorded pid that has died.
///
/// The launch record names the driver a run was launched or last adopted with,
/// which is a claim about the past: a driver that died leaves that pid behind
/// it, and a stop aimed there alone signals nothing, finds nothing, and reports
/// a clean teardown over a dispatch tree that is still running and still
/// spending. The **lock** is the claim made now, and its start token is what
/// makes acting on it safe — so the stop reaches the tree the run is actually
/// made of.
///
/// The record is edited rather than arranged, because no verb produces this
/// state on demand: a driver that has died and been taken over rewrites the
/// record as it takes the lock, and the window where the two disagree is one a
/// journey cannot stand in. What is edited is the one fact under test — the pid
/// the record names — and everything else about the run is real: a live driver
/// holding the lock it took, with a dispatch genuinely in flight below it.
// llmlint: ignore-block[tests_mirror_real_usage] the one value set by hand is the pid the
// launch record names, and no product surface sets it: the verbs that write that field —
// `start`, `drive-run`, `adopt` — all write their *own* pid as they take the lock, so a run
// whose record has fallen behind its lock is a state a user reaches by having a driver die,
// not by typing anything. The rest of the journey is the real binary end to end, and the
// assertion is about processes on this host rather than about the file that was edited.
#[cfg(unix)]
#[test]
fn stopping_a_run_ends_the_tree_its_lock_names_when_the_record_names_a_dead_driver() {
    let world = World::new("driver-stop-stale-record");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "stale", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    let record = world.run_file(&run, "launch.json");
    let mut named = world.run_json(&run, "launch.json");
    let dead = reaped_pid();
    named["pid"] = json!(dead);
    std::fs::write(&record, named.to_string()).expect("the launch record is rewritten");
    assert!(
        !still_listed(dead),
        "the record now names pid {dead}, which is live, so this journey proves nothing"
    );

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop never signals a pid the host has since given to another process.
///
/// The other thing a stale launch record can be, and the dangerous one. The
/// record above named a pid nothing answers to, which costs a signal and nothing
/// else; here the host has reissued that pid, so the record names a **live**
/// process that this run never started — somebody else's editor, somebody else's
/// build — and a teardown taking the record at its word ends it. That is not a
/// hypothetical for a record that outlives every driver it names: it is the
/// oldest claim a run holds, a driver that dies leaves its pid sitting in it, and
/// nothing rewrites it until an adoption does.
///
/// So the stranger stands in for whatever the host handed that pid to. It is
/// this test's own process, deliberately started outside the run's tree, and the
/// journey holds both halves at once: it is still running afterwards, and the
/// run's real tree — found through the claims that *can* prove themselves — is
/// gone.
///
/// The record is edited for the reason the journey above edits one: no verb
/// produces this state on demand, and what is edited is the one fact under test.
/// The stamp beside the pid is left exactly as the driver wrote it, which is what
/// makes this a reissued pid rather than a rewritten record.
// llmlint: ignore-block[tests_mirror_real_usage] the one value set by hand is the pid the
// launch record names, and no product surface sets it: the verbs that write that field —
// `start`, `drive-run`, `adopt` — write their own pid and their own stamp together, so a
// record whose pid the host has reissued is a state a user reaches by having a driver die and
// the host reuse its pid, not by typing anything. The rest of the journey is the real binary
// end to end, and the assertions are about processes on this host.
#[cfg(unix)]
#[test]
fn a_stop_never_signals_a_pid_the_host_has_given_to_another_process() {
    let world = World::new("driver-stop-reissued-pid");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "reissued", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    // The stranger the host handed the pid to: a real process, started by this
    // test rather than by the run, so it is nobody's descendant in the tree a
    // teardown walks — and one this host describes differently from the stamp
    // the driver recorded, which is what makes it a stranger and not the driver.
    let record = world.run_file(&run, "launch.json");
    let mut named = world.run_json(&run, "launch.json");
    let recorded = named["started"]
        .as_str()
        .expect("a driver records the stamp that proves its pid")
        .to_string();
    let mut stranger = stranger_started_after(std::slice::from_ref(&recorded));
    let taken = stranger.id();
    assert!(
        !tree.contains(&taken),
        "the stranger {taken} is part of the run's own tree, so this journey proves nothing"
    );

    named["pid"] = json!(taken);
    std::fs::write(&record, named.to_string()).expect("the launch record is rewritten");

    let stopped = world.run(&["stop", &run]);
    // The half this journey exists for, asked of the process itself rather than
    // of a listing: a signalled process is still *listed* while nobody has
    // reaped it, and this test is what would reap this one.
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about this test's own process")
            .is_none(),
        "a stop ended pid {taken}, which the host had given to a process this run never started"
    );
    // And the run itself was stopped, through the claims that can prove
    // themselves — the stale record cost it nothing but a sentence on stderr.
    stopped
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"")
        .err_has("since given to another process");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("it is reaped");
    world.release("build.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Linux does not let an old identity decay with `ps`'s wall-clock rendering.
///
/// The stand-in moves `lstart` from the real process's 2026-era value to 1970,
/// vastly more than the 33-second drift observed after 68 minutes. The real
/// stop command still identifies and ends its real driver and dispatch because
/// Linux records the kernel's clock-tick start value instead.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_process_identity_survives_wall_clock_start_time_drift() {
    let world = World::new("driver-stop-drifted-start");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "drifted", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    let mut command = world.cmd(&["stop", &run]);
    command.env("PATH", world.path_whose_ps_start_time_has_drifted());
    world
        .run_on(command, "stop after ps start-time drift")
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}

/// A pid the host has given to another process is not a driver: a run whose
/// record still names it reads as undriven — its liveness `DRIVER DEAD` — is
/// adoptable, and the stranger is left alone.
///
/// The other readers of the launch record's pid — the run's own view, the
/// bounded listing, and the adoption, whose displacement of a driver it has
/// decided is not working would signal the stranger if aimed on the pid alone.
/// The state is the one `sys::claim_on` documents, and the one the Windows gate
/// met: `adopt` refusing a run `start --attach` had already settled.
///
/// The run is left open on a human action nobody has taken, because a settled
/// run renders `SETTLED` in place of any liveness word: the driver exits either
/// way, and this is the shape in which the two views have a verdict to show. The
/// record is edited for the reason the stop journey above edits one, and the
/// stamp is left exactly as the driver wrote it.
// llmlint: ignore-block[tests_mirror_real_usage] the one value set by hand is the pid the
// launch record names, and no product surface sets it: the verbs that write that field —
// `start`, `drive-run`, `adopt` — write their own pid and their own stamp together, so a
// record whose pid the host has reissued is a state a user reaches by having a driver exit
// and the host reuse its pid, not by typing anything. The rest of the journey is the real
// binary end to end, and the assertions are about processes on this host.
#[test]
fn a_pid_the_host_has_given_to_another_process_is_never_read_as_the_driver() {
    let world = World::new("driver-reissued-pid");
    let plan = world.plan(
        "reissued",
        &plan_of("reissued", vec![human("approve", &[])]),
    );
    let run = "reissued".to_string();
    world.run(&["start", &plan, "--detach"]).exited(0);
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, &run);

    // The stranger the host handed the pid to: a real process, started by this
    // test after the driver exited, so it is one this host describes
    // differently from the stamp the driver recorded. The pid is handed on in
    // both documents the driver wrote it to — the launch record the run's own
    // view reads, and the summary the bounded listing reads instead of it —
    // because a reissue changes nothing on disk: the same pid stays written in
    // both, and it is the host that changes what answers to it.
    let mut stranger = None;
    for document in ["launch.json", "summary.json"] {
        let path = world.run_file(&run, document);
        let mut named = world.run_json(&run, document);
        let recorded = named["started"]
            .as_str()
            .expect("a driver records the stamp that proves its pid")
            .to_string();
        let taken = stranger
            .get_or_insert_with(|| stranger_started_after(std::slice::from_ref(&recorded)))
            .id();
        named["pid"] = json!(taken);
        std::fs::write(&path, named.to_string()).expect("the document is rewritten");
    }
    let mut stranger = stranger.expect("the stranger was started");
    let taken = stranger.id();

    // Both views read the stamp: the driver that exited is dead, whoever holds
    // its pid now — where the pid alone said a live driver was waiting on the
    // person.
    world.run(&["runs"]).exited(0).out_has("PAUSED");
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("PAUSED")
        .out_lacks("ACTIVE");
    assert_eq!(
        world.run(&["status", &run, "--json"]).json()["liveness"],
        "DRIVER DEAD"
    );

    // And the way back a dead driver offers is open: the run is adopted rather
    // than refused, and nothing was signalled to make it so.
    let adopted = world.run(&["adopt", &run]);
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about this test's own process")
            .is_none(),
        "an adoption ended pid {taken}, which the host had given to a process this run never \
         started"
    );
    adopted
        .exited(0)
        .err_lacks("still being driven")
        .err_lacks("ending it to adopt the run");
    // The attached adoption returns on the decision and hands the run to a driver that waits on
    // it: a second adoption.
    assert_eq!(world.events_of(&run, "driver-adopted").len(), 2);
    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("it is reaped");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A Linux run launched by the former `ps lstart` implementation remains
/// stoppable after upgrading to procfs tokens.
// llmlint: ignore-block[tests_mirror_real_usage] installing an older binary merely to
// create its launch record would test packaging rather than this compatibility boundary;
// replacing only the serialized token with the exact value that binary wrote is the
// persisted pre-upgrade input the current public `stop` command must accept.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_stop_accepts_an_active_runs_legacy_ps_identity() {
    let world = World::new("driver-stop-legacy-start-token");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "legacy", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    let record = world.run_file(&run, "launch.json");
    let mut launch = world.run_json(&run, "launch.json");
    launch["started"] = json!(started_at_of(driver));
    std::fs::write(record, launch.to_string()).expect("the legacy launch record is installed");

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("the legacy-recorded driver to end", |_| {
        !still_listed(driver)
    });
    world.release("build.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A macOS run launched by a build whose start tokens were `ps lstart` alone,
/// spelled to the second, remains stoppable once tokens carry the kernel's
/// microseconds after that second.
// llmlint: ignore-block[tests_mirror_real_usage] installing an older binary merely to
// create its launch record would test packaging rather than this compatibility boundary;
// replacing only the serialized token with the exact value that binary wrote is the
// persisted pre-upgrade input the current public `stop` command must accept.
#[cfg(target_os = "macos")]
#[test]
fn a_macos_stop_accepts_an_active_runs_lstart_identity() {
    let world = World::new("driver-stop-lstart-start-token");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "lstart", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    let record = world.run_file(&run, "launch.json");
    let mut launch = world.run_json(&run, "launch.json");
    let legacy = started_at_of(driver);
    assert_eq!(
        launch["started"].as_str(),
        Some(recorded_start_of(driver).as_str()),
        "this build's launch record carries the second and its microseconds"
    );
    assert_ne!(launch["started"].as_str(), Some(legacy.as_str()));
    launch["started"] = json!(legacy);
    std::fs::write(record, launch.to_string()).expect("the legacy launch record is installed");

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("the legacy-recorded driver to end", |_| {
        !still_listed(driver)
    });
    world.release("build.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A live driver whose launch record carries the former `ps lstart` spelling is
/// never read as dead when that spelling no longer reads the same: Linux computes
/// it from a boot time it recomputes off the wall clock, so a stepped clock moves
/// it for a process that never ended. `status` reads such a run as active, and a
/// `stop` leaves that driver alone and says why, refusing rather than reporting a
/// stop it did not make, as for any pid nothing proves is still this run's.
// llmlint: ignore-block[tests_mirror_real_usage] a stepped wall clock is a host transition
// no test may make; replacing only the serialized token with the spelling the former engine
// wrote, twelve hours off, is the persisted input a drifted host leaves, and the real
// `status` and `stop` then read the real run root and ask the host about the real driver.
#[cfg(target_os = "linux")]
#[test]
fn a_live_driver_whose_legacy_ps_identity_drifted_is_never_read_as_dead() {
    let world = World::new("driver-legacy-start-token-drifted");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "drifted", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    let legacy = started_at_of(driver);
    let fields: Vec<&str> = legacy.split_whitespace().collect();
    let [weekday, month, day, time, year] = fields.as_slice() else {
        panic!("an lstart answer: {legacy}");
    };
    let (hours, rest) = time.split_once(':').expect("a clock");
    let hours: u32 = hours.parse().expect("hours");
    let drifted = format!(
        "{weekday} {month} {day} {:02}:{rest} {year}",
        (hours + 12) % 24
    );
    let record = world.run_file(&run, "launch.json");
    let mut launch = world.run_json(&run, "launch.json");
    launch["started"] = json!(drifted);
    std::fs::write(record, launch.to_string()).expect("the drifted launch record is installed");

    let status = world.run(&["status", &run]);
    status.exited(0).out_has("ACTIVE");
    assert!(
        !status.stdout.contains("DRIVER DEAD"),
        "a live driver read as dead:\n{}",
        status.stdout
    );
    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has(&format!("the launch record names pid {driver}"))
        .err_has("older `ps` spelling and no longer reads the same")
        .err_has("was only partly stopped");
    assert!(
        still_listed(driver),
        "the stop signalled a driver it could not prove"
    );
    world.release("build.go");
    world.until("the driver to finish once its dispatch is released", |_| {
        !still_listed(driver)
    });
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Finding live pids but declining every recorded identity is a refusal, not an
/// idle run. The stranger is a real process owned by this test and survives.
// llmlint: ignore-block[tests_mirror_real_usage] PID reuse is a host transition, not a
// product operation, and waiting for this particular stale pid to be recycled is unbounded.
// The fixture changes only that historical pid; the real `stop` command then reads the real
// run root, asks the host about a real independently-started process, and must leave it alive.
#[cfg(unix)]
#[test]
fn a_stop_that_declines_every_live_identity_does_not_report_success() {
    let world = World::new("driver-stop-all-identities-declined");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "declined", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until(
        "the in-flight node to record its live dispatch claim",
        |world| {
            std::fs::read_dir(world.run_file(&run, "dispatches")).is_ok_and(|entries| {
                entries.filter_map(Result::ok).any(|entry| {
                    entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "json")
                })
            })
        },
    );

    let mut paths = vec![
        world.run_file(&run, "launch.json"),
        world.run_file(&run, "owner.lock"),
    ];
    let dispatches: Vec<_> = std::fs::read_dir(world.run_file(&run, "dispatches"))
        .expect("the live dispatch registry exists")
        .filter_map(|entry| {
            let path = entry.expect("a dispatch registry entry").path();
            path.extension()
                .is_some_and(|extension| extension == "json")
                .then_some(path)
        })
        .collect();
    assert!(
        !dispatches.is_empty(),
        "the in-flight node recorded no live dispatch claim"
    );
    paths.extend(dispatches);
    // Each claim proves its pid against the stamp beside it, and the three are
    // not one stamp: the driver wrote the first two and the dispatch's own
    // process wrote the third. So the stand-in has to be a stranger to all of
    // them, and every stamp is read before it is started.
    let mut claims: Vec<(PathBuf, serde_json::Value)> = paths
        .into_iter()
        .map(|path| {
            let claim: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(&path).expect("the live process claim is readable"),
            )
            .expect("the live process claim is JSON");
            (path, claim)
        })
        .collect();
    let stamps: Vec<String> = claims
        .iter()
        .map(|(path, claim)| {
            claim["started"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("{} carries the stamp that proves its pid", path.display())
                })
                .to_string()
        })
        .collect();
    // The stand-in is told apart from these stamps by reading its own start in
    // their spelling, so that spelling is held here against the one process every
    // stamp's author is known to be: a reading that could never match a stamp
    // would let a stand-in started in the dispatch's own tick pass for a stranger.
    assert!(
        stamps.contains(&recorded_start_of(driver)),
        "the driver's start, read as a record spells it, matches none of {stamps:?}"
    );
    let mut stranger = stranger_started_after(&stamps);
    let stranger_pid = stranger.id();
    for (path, claim) in &mut claims {
        claim["pid"] = json!(stranger_pid);
        std::fs::write(path, claim.to_string()).expect("the reissued pid is planted");
    }

    let refused = world.run(&["stop", &run]);
    refused
        .exited(REFUSED)
        .err_has("was not stopped")
        .err_has("every recorded identity disagreed")
        .err_has("distinct from a run with nothing left to stop");
    assert!(
        !refused.stdout.contains("\"stopped\":true") && !refused.stdout.contains("nothing-to-stop"),
        "an all-declined stop reported success or idleness:\n{}",
        refused.stdout
    );
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "the declined stranger was signalled"
    );
    let stopped = world.events_of(&run, "run-stopped");
    assert_eq!(stopped.len(), 1, "the declined attempt went unrecorded");
    assert_eq!(
        stopped[0]["payload"]["teardown"],
        json!("identity-declined")
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("build: worker may still be running: the stop could not reach it");

    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("the stranger is reaped");
    world.release("build.go");
    world.until(
        "the driver to finish after its dispatch is released",
        |_| !still_listed(driver),
    );
}
// llmlint: ignore-end[tests_mirror_real_usage]
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this asks for
// does not exist here, on the grounds the directive before the handover journeys below
// states: `noteJourneySource`, the one separately edged Rust test project's input, begins
// `{workspaceRoot}/src/**/*`. These journeys drive the real `stop` and `runs` over
// `driver`'s teardown, `ledger`'s ended record, `summary` and `sys`'s process table, which
// any change under `src/` can move, so a narrower project would drop them out of
// `nx affected` for the very changes they exist to catch.

/// A dispatch an earlier stop of this run ended is over, even once the host
/// has given its pid to a stranger — and a stranger on a pid this run never
/// ended is still declined. A stop ends the driver that would have taken the
/// dispatch's registry entry back, so the entry outlives its process.
// llmlint: ignore-block[tests_mirror_real_usage] PID reuse is a host transition, not a
// product operation, and waiting for this particular pid to be recycled is unbounded. The
// fixture moves the pid the dispatch's registry entry names onto a real process this test
// started, everywhere the run wrote it — that entry and the record of what the first stop ended,
// through `ended_follows_the_pid` — with every stamp untouched, and adds one entry for the second
// half. The record of what the first stop ended is otherwise replaced by hand only to stand for a host
// that will not read it and for lines a newer writer or a torn append leaves, which no verb of
// this build writes. The real `stop` command reads the real run root each time and must leave
// the stranger alive.
#[cfg(unix)]
#[test]
fn a_dispatch_an_earlier_stop_ended_is_over_once_its_pid_is_reissued() {
    let world = World::new("driver-stop-reissued-after-kill");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "reissue", vec![agent("build", &[])]);
    world.until("the dispatch to be registered", |world| {
        !world.dispatch_records(&run).is_empty()
    });
    let entry = world.dispatch_records(&run).remove(0);
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&entry).expect("the entry reads"))
            .expect("the entry is JSON");
    let dispatch =
        u32::try_from(recorded["pid"].as_u64().expect("the entry names a pid")).expect("a pid");
    let stamp = recorded["started"]
        .as_str()
        .expect("the entry carries its stamp")
        .to_string();

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"teardown\":\"signalled\"");
    world.until("the run's processes to end", |_| {
        !still_listed(driver) && !still_listed(dispatch)
    });

    // The host hands the dispatch's pid on. What the registry is left holding is
    // the entry the dispatch wrote, stamp and all, now naming the stranger.
    let mut stranger = stranger_started_after(std::slice::from_ref(&stamp));
    let taken = stranger.id();
    let mut reissued = recorded.clone();
    reissued["pid"] = json!(taken);
    std::fs::write(&entry, reissued.to_string()).expect("the reissued pid is planted");
    ended_follows_the_pid(
        &world.run_file(&run, "ended.jsonl"),
        u64::from(dispatch),
        u64::from(taken),
    );

    // What the first stop ended is the run's own record of it. One this host
    // will not read is said where it is met and costs only what it adds: the
    // claim is judged on its stamp alone, and declined as it always was.
    let ended = world.run_file(&run, "ended.jsonl");
    let kept = std::fs::read_to_string(&ended).expect("the first stop recorded what it ended");
    assert!(
        kept.contains(&stamp),
        "the first stop did not record the dispatch it ended:\n{kept}"
    );
    // And the driver, under both records that named it: the launch record and
    // the ownership lock each claimed one process, under one stamp, and ending
    // it ended both claims.
    let lines: Vec<serde_json::Value> = kept
        .lines()
        .map(|line| serde_json::from_str(line).expect("the first stop wrote JSON lines"))
        .collect();
    let driver_stamps: Vec<&serde_json::Value> = ["launch-record", "ownership-lock"]
        .iter()
        .map(|claim| {
            lines
                .iter()
                .find(|line| line["claim"][claim]["pid"] == json!(driver))
                .map(|line| &line["started"])
                .unwrap_or_else(|| {
                    panic!("the first stop did not record the driver's {claim} claim:\n{kept}")
                })
        })
        .collect();
    assert_eq!(
        driver_stamps[0], driver_stamps[1],
        "the driver's two claims were recorded under two stamps:\n{kept}"
    );
    std::fs::remove_file(&ended).expect("the record is moved aside");
    std::fs::create_dir(&ended).expect("a directory where the record belongs");
    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has("ended.jsonl could not be read")
        .err_has("judged on its stamp alone")
        .err_has("every recorded identity disagreed");
    std::fs::remove_dir(&ended).expect("the directory is taken away");
    // A line this build does not know — a newer writer's field beside the very
    // claim and stamp the first stop recorded — is not read as the process
    // having ended.
    let foreign: Vec<String> = kept
        .lines()
        .map(|line| {
            let mut known: serde_json::Value =
                serde_json::from_str(line).expect("the first stop wrote JSON lines");
            known["by"] = json!("a newer writer");
            known.to_string()
        })
        .collect();
    std::fs::write(&ended, format!("{}\n", foreign.join("\n"))).expect("lines from a newer writer");
    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has("every recorded identity disagreed");
    // A dispatch line an earlier build of this record wrote, naming the dispatch
    // by its node and instant alone. Read as naming any pid, it would place the
    // stranger as surely as a line naming every dispatch of that node in that
    // millisecond, which is what the pid was added to stop; so it is not read, the
    // claim is judged on its stamp alone, and the stranger is declined as it was
    // before this record existed.
    let legacy: Vec<String> = kept
        .lines()
        .map(|line| {
            let mut line: serde_json::Value =
                serde_json::from_str(line).expect("the first stop wrote JSON lines");
            if let Some(dispatch) = line["claim"]["dispatch"].as_object_mut() {
                dispatch.remove("pid");
            }
            line.to_string()
        })
        .collect();
    assert!(
        legacy.iter().any(|line| line.contains("\"dispatch\"")),
        "the first stop recorded no dispatch line to stand for the earlier build's:\n{kept}"
    );
    std::fs::write(&ended, format!("{}\n", legacy.join("\n"))).expect("the earlier build's lines");
    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has(&format!(
            "the dispatch registry names pid {taken}, which this host has since given to another process"
        ))
        .err_has("every recorded identity disagreed");
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "a stop signalled pid {taken} on an earlier build's record"
    );
    // And one that does not parse at all is passed over, while the lines around
    // it still say what they say.
    std::fs::write(&ended, format!("not json at all\n{kept}")).expect("the record is restored");

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"nothing-to-stop\"")
        .err_lacks("since given to another process");
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "a stop signalled pid {taken}, which the host had reissued"
    );

    // The same stranger under a stamp no teardown of this run ever ended is a
    // claim nothing places, and is declined exactly as it always was.
    let mut stray = recorded;
    stray["pid"] = json!(taken);
    stray["started"] = json!("a process no teardown of this run ended");
    std::fs::write(
        entry.with_file_name(format!("{taken}-stray.json")),
        stray.to_string(),
    )
    .expect("the stray claim is planted");
    let refused = world.run(&["stop", &run]);
    refused
        .exited(REFUSED)
        .err_has("since given to another process")
        .err_has("every recorded identity disagreed");
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "a declined stranger was signalled"
    );
    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("the stranger is reaped");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Ending one dispatch does not end another that shares its start stamp: a
/// stranger on the other's pid is still declined.
///
/// A start stamp names when a process started, not which dispatch it was — two
/// processes can start in one clock tick. So what a stop records as ended is the
/// claim that named the process as well as its stamp — a dispatch by the pid its
/// entry was written for, its node and the instant it was recorded, the launch
/// record by the pid it was written for —
/// and a second dispatch carrying the same stamp, or a later driver at another
/// pid under the ended driver's stamp, is a claim no stop of this run ended.
// llmlint: ignore-block[tests_mirror_real_usage] the second entry and the later driver's record
// are written by hand, because no verb can make two processes start in one clock tick; each names
// a real process this test started, and every `stop` is the real binary over the real run root.
#[cfg(target_os = "linux")]
#[test]
fn a_dispatch_sharing_a_stamp_with_one_a_stop_ended_is_still_declined() {
    let world = World::new("driver-stop-shared-stamp");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "shared", vec![agent("build", &[])]);
    world.until("the dispatch to be registered", |world| {
        !world.dispatch_records(&run).is_empty()
    });
    let entry = world.dispatch_records(&run).remove(0);
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&entry).expect("the entry reads"))
            .expect("the entry is JSON");
    let dispatch =
        u32::try_from(recorded["pid"].as_u64().expect("the entry names a pid")).expect("a pid");
    let stamp = recorded["started"]
        .as_str()
        .expect("the entry carries its stamp")
        .to_string();

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"teardown\":\"signalled\"");
    world.until("the run's processes to end", |_| {
        !still_listed(driver) && !still_listed(dispatch)
    });

    // Another dispatch of the same node, recorded in the same millisecond and
    // started in the same tick as the one the stop ended — differing from it in
    // nothing but its pid, which the host has since handed to a stranger.
    let mut stranger = stranger_started_after(std::slice::from_ref(&stamp));
    let taken = stranger.id();
    let mut other = recorded;
    other["pid"] = json!(taken);
    let planted = entry.with_file_name(format!("{taken}-1.json"));
    std::fs::write(&planted, other.to_string()).expect("the other dispatch's entry is planted");

    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .out_lacks("\"stopped\":true")
        .err_has(&format!(
            "the dispatch registry names pid {taken}, which this host has since given to another process"
        ))
        .err_has("every recorded identity disagreed");

    // And a later driver of the run, at another pid, under the stamp of the
    // driver the stop ended: the launch record names a process no stop ended.
    std::fs::remove_file(&planted).expect("the other dispatch's entry is taken back");
    let record = world.run_file(&run, "launch.json");
    let mut relaunched = world.run_json(&run, "launch.json");
    assert_ne!(relaunched["pid"], json!(taken));
    relaunched["pid"] = json!(taken);
    std::fs::write(&record, relaunched.to_string()).expect("the later driver's record");
    world
        .run(&["stop", &run])
        .exited(REFUSED)
        .err_has(&format!(
            "the launch record names pid {taken}, which this host has since given to another process"
        ))
        .err_has("every recorded identity disagreed");
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "a stop signalled pid {taken}, which the host had reissued"
    );
    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("the stranger is reaped");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop that cannot record what it ended still stops the run, and says what
/// that record will not be there to answer.
///
/// The record is only ever an answer to a later teardown, so failing to write it
/// changes nothing about this one.
// llmlint: ignore-block[tests_mirror_real_usage] a directory where the run keeps its record of
// what a teardown ended stands in for a host that refuses the write, which no verb of this build
// arranges; the run, its driver and dispatch, and the `stop` are all real.
#[cfg(unix)]
#[test]
fn a_stop_that_cannot_record_what_it_ended_still_stops_the_run_and_says_so() {
    let world = World::new("driver-stop-unrecorded-end");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "unrecorded", vec![agent("build", &[])]);
    world.until("the dispatch to be registered", |world| {
        !world.dispatch_records(&run).is_empty()
    });
    std::fs::create_dir(world.run_file(&run, "ended.jsonl"))
        .expect("a directory where the record belongs");

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"")
        .err_has("which processes this teardown ended could not be recorded")
        .err_has("will decline it rather than read it as over");
    world.until("the driver to end", |_| !still_listed(driver));
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop that signalled nothing ended nothing, whatever went while it tried: a
/// stranger later found on that process's pid is still declined.
///
/// The host's process listing ends the dispatch and then fails, so the stop
/// proves the dispatch, signals nobody, and finds it gone afterwards.
// llmlint: ignore-block[tests_mirror_real_usage] a `ps` that ends a process and then
// fails stands in for a host whose listing broke while one of the run's processes exited
// by itself, and the reissued pid is planted for the reason
// `a_dispatch_an_earlier_stop_ended_is_over_once_its_pid_is_reissued` gives; both `stop`s
// are the real binary over the real run root.
#[cfg(target_os = "linux")]
#[test]
fn a_stop_that_signalled_nothing_leaves_a_reissued_pid_declined() {
    let world = World::new("driver-stop-signalled-nothing");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "unsignalled", vec![agent("build", &[])]);
    world.until("the dispatch to be registered", |world| {
        !world.dispatch_records(&run).is_empty()
    });
    let entry = world.dispatch_records(&run).remove(0);
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&entry).expect("the entry reads"))
            .expect("the entry is JSON");
    let dispatch = recorded["pid"].as_u64().expect("the entry names a pid");
    let stamp = recorded["started"]
        .as_str()
        .expect("the entry carries its stamp")
        .to_string();

    let mut command = world.cmd(&["stop", &run]);
    let inherited = env_of(&command, "PATH");
    let listing = world.root.join("listing-ends-the-dispatch");
    std::fs::create_dir_all(&listing).expect("a directory for the ps stand-in");
    onepipeline_testfakes::executable(
        &listing.join("ps"),
        format!(
            "#!/bin/sh\ncase \" $* \" in\n  *\" -A \"*)\n    kill -9 {dispatch}\n    while kill -0 {dispatch} 2>/dev/null; do sleep 0.02; done\n    exit 1 ;;\nesac\nexec '{}' \"$@\"\n",
            found_on(&inherited, "ps").display()
        ),
    );
    command.env("PATH", leading(&listing, &inherited));
    world
        .run_on(command, "stop while the listing fails")
        .exited(REFUSED)
        .err_has("was not stopped");
    assert!(
        still_listed(driver),
        "a stop that signalled nothing ended the driver"
    );

    let mut stranger = stranger_started_after(std::slice::from_ref(&stamp));
    let taken = stranger.id();
    let mut reissued = recorded;
    reissued["pid"] = json!(taken);
    std::fs::write(&entry, reissued.to_string()).expect("the reissued pid is planted");
    ended_follows_the_pid(
        &world.run_file(&run, "ended.jsonl"),
        dispatch,
        u64::from(taken),
    );
    world.run(&["stop", &run]).exited(0).err_has(&format!(
        "names pid {taken}, which this host has since given to another process"
    ));
    assert!(
        stranger
            .try_wait()
            .expect("this host answers about the stranger")
            .is_none(),
        "a stop signalled pid {taken}, which the host had reissued"
    );
    stranger.kill().expect("this test ends its own process");
    stranger.wait().expect("the stranger is reaped");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The run's record of what its teardowns ended, following a pid the host has
/// handed on: every claim in it naming `from` is made to name `to`, and every
/// stamp is left as it was.
///
/// Each claim is named by the pid its record was written for, so a journey that
/// stages a reissue by moving that pid onto a stranger it started moves it here
/// too, and the record says what it would have said had the host given `from`
/// away. An absent record is left absent, so a teardown that recorded nothing
/// is refused by the command rather than by the fixture.
#[cfg(unix)]
pub(crate) fn ended_follows_the_pid(ended: &Path, from: u64, to: u64) {
    let kept = std::fs::read_to_string(ended).unwrap_or_default();
    let lines: Vec<String> = kept
        .lines()
        .map(|line| {
            let mut line: serde_json::Value =
                serde_json::from_str(line).expect("a stop writes JSON lines");
            // Whichever record the claim names: every claim carries the pid it
            // was written for, and one that did not could not follow it.
            let claim = line["claim"]
                .as_object_mut()
                .expect("every line names the claim it ended");
            for (named_by, body) in claim.iter_mut() {
                let pid = body
                    .get_mut("pid")
                    .unwrap_or_else(|| panic!("a {named_by} claim carries no pid to follow"));
                if *pid == json!(from) {
                    *pid = json!(to);
                }
            }
            line.to_string()
        })
        .collect();
    if !lines.is_empty() {
        std::fs::write(ended, format!("{}\n", lines.join("\n")))
            .expect("the record follows the pid");
    }
}

#[cfg(target_os = "linux")]
fn env_of(
    command: &onepipeline_testfakes::profile::process::Command,
    name: &str,
) -> std::ffi::OsString {
    command
        .get_envs()
        .find(|(each, _)| *each == name)
        .and_then(|(_, value)| value.map(ToOwned::to_owned))
        .unwrap_or_else(|| panic!("the world wires no {name}"))
}

#[cfg(target_os = "linux")]
fn found_on(path: &std::ffi::OsStr, name: &str) -> PathBuf {
    std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("no {name} on {path:?}"))
}

#[cfg(target_os = "linux")]
fn leading(dir: &Path, path: &std::ffi::OsStr) -> std::ffi::OsString {
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(path)))
        .expect("a PATH")
}

/// A run listed while its driver is on its way up belongs to the session that
/// launched it.
///
/// The launcher appends the run's first record before it writes the launch
/// record, and its driver claims the run before it appends anything of its own
/// — so between the two the run's journal holds the launcher's record alone.
/// The driver is held there, at the claim it projects onto its store before its
/// first pass does anything, which is the state a slow host leaves a reader in.
// llmlint: ignore-block[tests_mirror_real_usage] a store whose first write a journey holds
// stands in for a host slow to start a driver, the only way to keep a driver where a Windows
// runner left it; everything else is the real binary and the real store behind the source.
#[cfg(target_os = "linux")]
#[test]
fn a_run_listed_while_its_driver_is_on_its_way_up_is_the_launching_sessions() {
    let world = World::new("driver-ownership-rising").through_scripted_source();
    // A node waiting on another run's DAG, which nothing will release: the driver's first
    // pass has nothing to announce about it, so the claim it projects onto its board is the
    // first thing it does, before it records anything of its own.
    let plan = world.plan(
        "rising",
        &plan_of("rising", vec![agent("work", &["run:elsewhere#nothing"])]),
    );
    let claim = world.store_holds("update_task");
    world.run(&["start", &plan, "--detach"]).exited(0);
    let held = claim.arrived();
    assert_eq!(
        world.journal("rising").len(),
        1,
        "the driver appended before it was held, so this journey proves nothing: {:?}",
        world.journal("rising")
    );

    world
        .run(&["runs"])
        .exited(0)
        .out_has("[mine]")
        .out_lacks("[unknown]");

    world.store_stops_holding("update_task");
    held.release();
    world.until("the driver to append", |world| {
        world.journal("rising").len() > 1
    });
    world.run(&["stop", "rising"]).exited(0);
}
// llmlint: ignore-end[tests_mirror_real_usage]
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A stop reaches a dispatch whose driver is gone.
///
/// The launch record and the ownership lock name a driver, and a dispatch
/// outlives the driver that started it — so before the registry this state
/// answered `{"stopped":true,"teardown":"nothing-to-stop"}` with an exit 0 while
/// the dispatch went on running. The driver here is ended the way a host ends one
/// it has run out of memory for, and what it started is left behind.
#[cfg(unix)]
#[test]
fn stopping_a_run_reaches_a_dispatch_whose_driver_and_lock_holder_are_dead() {
    let world = World::new("driver-stop-orphaned-dispatch");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "orphaned", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let dispatch = dispatches(driver);
    // Recorded, and not only running: the driver writes the entry once the launch
    // has returned, so a driver ended before then leaves a dispatch the registry
    // never named — which no stop can reach, and a stop that answered
    // `nothing-to-stop` for it was this journey ending the driver too soon.
    world.until("the dispatch to be recorded in the registry", |world| {
        dispatch.iter().all(|pid| world.registered(&run, *pid))
    });

    // The driver goes the way a host ends a process it has run out of memory
    // for, and what it started does not go with it.
    end_process(driver);
    assert!(
        dispatch.iter().all(|pid| still_listed(*pid)),
        "the driver took its dispatch {dispatch:?} with it, so this journey proves nothing"
    );
    // Both of the run's records named that driver, so the run reads as undriven
    // — and the dispatch is still running, which the registry is what knows. The
    // two facts are different and the views say both: nothing is driving the
    // run, and a row here still claims the dispatch, because there is one. It is
    // the same dispatch the stop below goes on to reach.
    world.until("the run to read as undriven", |world| {
        world.run(&["status", &run]).stdout.contains("DRIVER DEAD")
    });
    let rendered = world.run(&["host"]);
    rendered.exited(0).out_has(&run).out_has("build");
    assert!(
        !rendered.stdout.contains("no live dispatches")
            && !rendered.stdout.contains("stale registry"),
        "a dispatch that outlived its driver — and that the stop below reaches — was \
         reported as one that had ended:\n{}",
        rendered.stdout
    );

    let stopped = world.run(&["stop", &run]);
    stopped.exited(0).out_has("\"stopped\":true");
    assert_eq!(
        stopped.json()["teardown"],
        json!("signalled"),
        "a stop that reached a live dispatch did not report reaching one:\n{}",
        stopped.stdout
    );
    let surviving: Vec<u32> = dispatch
        .iter()
        .copied()
        .filter(|pid| still_listed(*pid))
        .collect();
    assert!(
        surviving.is_empty(),
        "the stop left {surviving:?} of the dispatch {dispatch:?} running"
    );
    // Reported as reached because it *was* reached: the teardown watched it go
    // rather than reporting on the signal it sent.
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("worker ended when the run was stopped");
    world.release("build.go");
}

/// A node settles when its **dispatch** ends, not when everything that inherited
/// its output has gone.
///
/// The two were one condition. A dispatch's envelopes come back over a pipe, and
/// a pipe reaches its end when every handle that may write to it is closed — so
/// the relay read to the end of the stream and the node settled when the *last*
/// holder of that handle exited. A process the dispatch left behind is one of
/// those holders, and on Windows so is a `conhost` or a `cmd` the host attaches
/// to a console process, neither of which this run started and neither of which
/// it can wait for. A run whose nodes settle only once those are reaped is a run
/// whose settlement is a fact about how quickly this host reaps a process, which
/// is not the same on two platforms and is not what settling a node means.
///
/// So the journey leaves one behind on purpose and holds it there: the dispatch
/// exits, the process it started keeps the dispatch's stdout and stderr open, and
/// nothing releases it until after the run has settled. What is asserted is the
/// order — the node settled and the run recorded its result while that process
/// was still running — rather than how long either took, which is the one thing
/// a slow host could disagree about.
#[test]
fn a_node_settles_when_its_dispatch_ends_and_not_when_what_outlived_it_does() {
    let world = World::new("driver-outlived");
    // Presence is the whole script: the double leaves a process behind holding
    // the streams it was given, waiting on a rendezvous only this journey writes.
    world.script("build.outlived-by", "");
    let gone = world.fakes.join("build.outlived-by.gone");
    let run = start_detached(&world, "outlived", vec![agent("build", &[])]);

    world.until("the node to settle", |world| {
        !world.events_of(&run, "node-settled").is_empty()
    });
    world.until("the run to record its result", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert!(
        !gone.is_file(),
        "the process that outlived the dispatch had already gone, so this proved nothing \
         about what the run waited for"
    );
    let settled = world.events_of(&run, "node-settled");
    assert_eq!(
        settled[0]["payload"]["status"],
        json!("done"),
        "a dispatch that exited cleanly settled as something else:\n{}",
        settled[0]
    );

    // Released here, so what held the run's stream open goes with the journey
    // rather than being left on the host — its parent is gone, so no teardown of
    // this run's tree can still reach it.
    world.release("build.outlived-by.go");
    world.until("the process that outlived the dispatch to go", |_| {
        gone.is_file()
    });
}

/// And what the dispatch **said** survives the same condition: a node that failed
/// carries its graph's own words even while a process is still holding the pipe
/// they came over.
///
/// The other half of the stream, and it broke the same way. A launch's stderr was
/// read to the end of its pipe, so a failure's message was only available once
/// every holder of that handle had gone — which is the very thing the settlement
/// above no longer waits for. Read that way with a process still holding it, the
/// node either never settled or settled saying nothing about why, and "why" is
/// the whole of what a failed node is for.
///
/// So the dispatch here fails *and* leaves a holder behind, and the journey reads
/// the settled node the way an operator does: the outcome, the detail, and the
/// rendered result. All three while that holder is still running.
#[test]
fn a_failed_dispatch_says_why_while_something_still_holds_the_stream_it_said_it_on() {
    let world = World::new("driver-outlived-failure");
    // It speaks, then fails its gate on stderr, and leaves a process holding both
    // of the streams it did that on.
    world.script("build.fail", "3");
    world.script("build.outlived-by", "");
    let gone = world.fakes.join("build.outlived-by.gone");
    let run = start_detached(&world, "outlivedfail", vec![agent("build", &[])]);

    world.until("the node to settle", |world| {
        !world.events_of(&run, "node-settled").is_empty()
    });
    assert!(
        !gone.is_file(),
        "the process that outlived the dispatch had already gone, so this proved nothing \
         about what the failure was read past"
    );
    let settled = world.events_of(&run, "node-settled");
    assert_eq!(
        settled[0]["payload"]["outcome"],
        json!("task-failed"),
        "a dispatch that failed its gate settled as something else:\n{}",
        settled[0]
    );
    let said = settled[0]["payload"]["detail"].as_str().unwrap_or_default();
    assert!(
        said.contains("failed its gate"),
        "the settlement does not carry what the graph said on the stream something \
         was still holding:\n{}",
        settled[0]
    );
    // And where an operator reads it, not only in the store.
    world
        .run(&["results", &run])
        .exited(0)
        .out_has("failed its gate");

    world.release("build.outlived-by.go");
    world.until("the process that outlived the dispatch to go", |_| {
        gone.is_file()
    });
}

/// A stop that found nothing running says that, rather than claiming it reached
/// a tree.
///
/// The two are opposite answers to what an operator is asking, and they were one
/// value: `ESRCH` — no such process — counted as a process reached, so `stop`
/// answered `signalled` for a run whose work had ended hours earlier and for one
/// it had genuinely just ended. The run is stopped either way, which is why this
/// is a success and not a refusal: the ledger record is what stops a run.
#[test]
fn stopping_a_run_whose_work_is_over_says_there_was_nothing_to_stop() {
    let world = World::new("driver-stop-nothing");
    let run = "finished";
    let plan = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &plan, "--attach"]).settled();

    let stopped = world.run(&["stop", run]);
    stopped.exited(0).out_has("\"stopped\":true");
    assert_eq!(
        stopped.json()["teardown"],
        json!("nothing-to-stop"),
        "a stop that signalled nothing reported what a stop that ended a run reports:\n{}",
        stopped.stdout
    );
    // And the run's own record says the same, so a later reader is not left to
    // take this for a run whose workers were ended by it.
    let recorded = world.events_of(run, "run-stopped");
    assert_eq!(recorded.len(), 1, "the stop went unrecorded");
    assert_eq!(recorded[0]["payload"]["teardown"], json!("nothing-to-stop"));
}

/// And a stop that found nothing running never reports the run's workers as
/// ended by it.
///
/// The node here is recorded in flight and its worker is genuinely gone — the
/// driver died and took its dispatch with it, which is the state a run is left
/// in when a host reboots under it. Nothing was signalled, so "worker ended when
/// the run was stopped" would be a claim about a signal nobody sent; the view
/// says what this stop actually established about that worker, which is nothing.
#[cfg(unix)]
#[test]
fn a_stop_that_found_nothing_running_never_reports_its_workers_as_ended() {
    let world = World::new("driver-stop-nothing-inflight");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "vanished", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    for pid in std::iter::once(driver).chain(descendants(driver)) {
        end_process(pid);
    }

    let stopped = world.run(&["stop", &run]);
    stopped.exited(0).out_has("\"stopped\":true");
    assert_eq!(
        stopped.json()["teardown"],
        json!("nothing-to-stop"),
        "a stop with nothing left to aim at reported reaching a tree:\n{}",
        stopped.stdout
    );

    let status = world.run(&["status", &run]);
    status.exited(0).out_has("worker may still be running");
    assert!(
        !status
            .stdout
            .contains("worker ended when the run was stopped"),
        "a view reported a worker as ended by a stop that signalled nothing:\n{}",
        status.stdout
    );
    world.release("build.go");
}

/// A dispatch this run cannot record does not run.
///
/// The registry is a trust boundary rather than bookkeeping around one: an entry
/// that was not written is a process no view will show and no `stop` will reach,
/// on a run whose own records say it has nothing running. So a dispatch that
/// cannot be registered is taken back down and the node settles as an
/// infrastructure failure naming what could not be written — the same ending a
/// dispatch that could not start at all takes, and the same one the loop retries.
///
/// Nothing races. One node is held open, which keeps the driver in its loop with
/// nothing to do, and the node under test waits on a person — so the registry is
/// broken while the run is idle and the attestation is what releases the dispatch
/// into it. The held dispatch beside it is the control: it was registered before
/// the fault and it is still running afterwards, so what disappears is the
/// dispatch that was refused and nothing else.
#[cfg(unix)]
// llmlint: ignore-block[tests_mirror_real_usage] a run whose registry cannot be written is a
// filesystem condition, not something a user types: the directory is created with the run and
// the only writers under it are its own dispatches. What it stands for — a full disk, a
// revoked permission, a volume that went read-only under a live run — is reachable only by
// arranging the filesystem, so the fixture removes exactly that one thing and everything else
// in the journey is the real binary end to end.
#[test]
fn a_dispatch_this_run_cannot_record_is_refused_and_does_not_run() {
    let world = World::new("driver-dispatch-unrecordable");
    world.script("held.wait", "hold");
    let (run, driver) = start_detached_announcing(
        &world,
        "unrecordable",
        vec![
            agent("held", &[]),
            human("approve", &[]),
            agent("build", &["approve"]),
        ],
    );
    world.until(
        "the run to ask the person and hold a dispatch open",
        |world| {
            world
                .events_of(&run, "node-settled")
                .iter()
                .any(|event| event["labels"]["node"] == json!("approve"))
                && !world.events_of(&run, "node-dispatched").is_empty()
        },
    );
    world.until("the held dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let held = descendants(driver)
        .into_iter()
        .filter(|pid| process_name(*pid).starts_with("fake-oneagentgr"))
        .collect::<std::collections::BTreeSet<_>>();
    // Recorded, and not only running: the entry is written once the launch has
    // returned, so the double can be at its hold a moment before its entry is in
    // place — and a registry broken in that moment refuses the control too, which
    // is then taken down like the dispatch under test and the two are
    // indistinguishable.
    world.until(
        "the held dispatch to be recorded in the registry",
        |world| held.iter().all(|pid| world.registered(&run, *pid)),
    );

    // The registry cannot be written: a file where its directory has to be, which
    // no host will create a directory under.
    //
    // This is also why this journey is the one the world's teardown cannot end —
    // `stop` refuses a run whose registry it cannot read, so the driver below
    // outlives the test. See `harness::World::stop_the_runs_it_can`.
    let registry = world.run_file(&run, "dispatches");
    std::fs::remove_dir_all(&registry).expect("the registry is taken away");
    std::fs::write(&registry, "not a directory").expect("something in the way");

    world.run(&["attest", &run, "approve"]).exited(0);

    // The dispatch is made, refused, and taken back down — and the node says so
    // where an operator reads it.
    world.until("the node to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == json!("build"))
    });
    let settled = world.events_of(&run, "node-settled");
    let build = settled
        .iter()
        .find(|event| event["labels"]["node"] == json!("build"))
        .expect("the node settles");
    assert_eq!(
        build["payload"]["outcome"],
        json!("infrastructure-failure"),
        "a dispatch nothing could record settled as something else: {build}"
    );
    let said = build["payload"]["detail"].as_str().unwrap_or_default();
    assert!(
        said.contains("dispatches"),
        "the settlement does not say what could not be recorded: {build}"
    );
    world
        .run(&["results", &run])
        .exited(0)
        .out_has("build")
        .out_has("failed");

    // And the work it started really is gone. The refused dispatch was held open
    // by its double like the control beside it, so a process still under the
    // driver would be one this run cannot find and nobody asked for.
    world.until(
        "the refused dispatch to be gone from under the driver",
        |_| {
            descendants(driver)
                .into_iter()
                .filter(|pid| process_name(*pid).starts_with("fake-oneagentgr"))
                .collect::<std::collections::BTreeSet<_>>()
                == held
        },
    );
    world.release("held.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop whose run holds a **lock** this build cannot read says so, and still
/// ends the tree it can find.
///
/// An unreadable lock names nobody, so it adds no root — but it is not the same
/// as a run nothing holds, and a stop that swallowed the difference would leave
/// an operator reading a narrower teardown than they asked for with nothing
/// saying why. It is not refused either: the lock can only *widen* what a
/// teardown reaches, so losing it costs reach, and refusing over it would leave a
/// live run running. The registry below is the opposite case, and the journey
/// after this one is where the difference is stated.
#[cfg(unix)]
// llmlint: ignore-block[tests_mirror_real_usage] a held lock this build cannot read is not a
// state any command produces: the only writer of that file is a live driver taking the run,
// and it writes a record of its own schema. What it stands for — a lock written by a build
// this one does not understand — is reachable only across versions, so the fixture writes the
// one fact under test and everything else in the journey is the real binary end to end.
#[test]
fn stopping_a_run_whose_lock_cannot_be_read_says_so_and_still_ends_what_it_finds() {
    let world = World::new("driver-stop-unreadable-lock");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "unreadable", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    std::fs::write(
        world.run_file(&run, "owner.lock"),
        "not a lock this build knows",
    )
    .expect("the lock is rewritten");

    let stopped = world.run(&["stop", &run]);
    stopped
        .exited(0)
        .out_has("\"teardown\":\"signalled\"")
        .err_has("ownership lock")
        .err_has("cannot be read");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}

// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop whose run holds a **registry** this build cannot read refuses, signals
/// nothing, and works on the retry.
///
/// The other half of the pair, and the opposite answer. Every other record a stop
/// consults can only add a root, so one it cannot read costs reach. The registry
/// is what says whether the run has work running at all — so a reader that met an
/// entry it could not parse and carried on would report `nothing-to-stop` about a
/// run it never managed to ask, which is the false completion this verb exists to
/// refuse, one layer further in.
///
/// Every shape an *unreadable* entry takes: one that is not a record at all, one
/// missing the stamp that says its pid is still the process it was written for,
/// and a registry that has been taken away. Nothing is signalled for any of
/// them, so the run is intact and the same ask works once what could not be read
/// is put right.
///
/// A field this build does not know is **not** one of those shapes, and the
/// journey below this one is where that entry is read and reached: it names a
/// live process, and refusing the registry over a key it carries would leave
/// that process running under a run nobody could stop.
#[cfg(unix)]
// llmlint: ignore-block[tests_mirror_real_usage] the only writer of a registry entry is a
// live dispatch recording the process it is in, and it writes a record of its own schema, so
// neither shape below is a state a command produces. What they stand for — an entry from a
// build this one does not understand, and one a crash left half-written — is reachable only
// across versions or across a power cut, so the fixture writes the one fact under test and
// everything else in the journey is the real binary end to end.
#[test]
fn stopping_a_run_whose_registry_cannot_be_read_refuses_and_leaves_the_run_retryable() {
    for (shape, entry) in [
        (
            "a record that is not one",
            Some("not an entry this build knows".to_string()),
        ),
        (
            "a record whose stamp proves nothing",
            Some(
                json!({
                    "node": "build",
                    "pid": 4_242,
                    "host": "this-host",
                    "dispatched_at": "2026-08-17T00:00:00.000Z",
                    "started": "",
                })
                .to_string(),
            ),
        ),
        // And the registry gone altogether. Every run this build creates has
        // one, so this is not "a run with nothing running" — it is a run whose
        // record of what it is running has been taken away.
        ("no registry at all", None),
    ] {
        let world = World::new(&format!(
            "driver-stop-unreadable-registry-{}",
            shape.replace(' ', "-")
        ));
        world.script("build.wait", "hold");
        let (run, driver) =
            start_detached_announcing(&world, "unreadable", vec![agent("build", &[])]);
        world.until("a node to be in flight", |world| {
            !world.events_of(&run, "node-dispatched").is_empty()
        });
        world.until("the dispatch to be a process below the driver", |_| {
            !dispatches(driver).is_empty()
        });
        let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

        let planted = world.run_file(&run, "dispatches/planted.json");
        match &entry {
            Some(entry) => std::fs::write(&planted, entry).expect("an entry nobody can read"),
            None => std::fs::remove_dir_all(world.run_file(&run, "dispatches"))
                .expect("the registry is taken away"),
        }

        let refused = world.run(&["stop", &run]);
        refused
            .exited(REFUSED)
            .err_has("was not stopped")
            .err_has("cannot establish what it is running");
        assert!(
            !refused.stdout.contains("\"stopped\":true"),
            "a stop that established nothing announced a clean stop with {shape}:\n{}",
            refused.stdout
        );
        assert!(
            !refused.stdout.contains("nothing-to-stop"),
            "a stop that could not read the registry reported the run as idle:\n{}",
            refused.stdout
        );

        // And it really did leave the run alone, which is what makes the refusal
        // honest rather than merely pessimistic — and the retry below possible.
        for pid in &tree {
            assert!(
                still_listed(*pid),
                "a refused stop signalled pid {pid} anyway, with {shape} in the registry"
            );
        }
        assert!(
            world.events_of(&run, "run-stopped").is_empty(),
            "a stop that refused recorded one anyway:\n{}",
            world.dump()
        );

        // The recovery: with what it could not read put right, the same ask ends
        // the run and says what it reached.
        match &entry {
            Some(_) => std::fs::remove_file(&planted).expect("the entry is removed"),
            None => std::fs::create_dir_all(world.run_file(&run, "dispatches"))
                .expect("the registry is put back"),
        }
        world
            .run(&["stop", &run])
            .exited(0)
            .out_has("\"stopped\":true")
            .out_has("\"teardown\":\"signalled\"");
        world.until("every process the run started to end", |_| {
            tree.iter().all(|pid| !still_listed(*pid))
        });
        world.release("build.go");
    }
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A registry entry carrying a field this build does not know is **read**, and
/// the stop reaches the live process it names.
///
/// The other half of the pair above, and the cost of getting it wrong is the
/// larger one. A record here is written by some build of this crate and read
/// back by another, so a key one of them does not know is a fact about versions
/// rather than a typo to catch — and refusing the registry over it makes the
/// verb that ends a run answer `cannot establish what it is running` about a
/// dispatch it can see perfectly well.
///
/// The entry is the one the **live dispatch itself wrote**, with a stranger's key
/// put on it, so what is proved is an otherwise entirely ordinary record — which
/// is what a record from a neighbouring build is.
#[cfg(unix)]
// llmlint: ignore-block[tests_mirror_real_usage] no verb of this build writes a key this
// build does not have, so the only way to hold a record another build wrote is to put the
// key on the record this one wrote. Everything else — the launch, the dispatch, the stop,
// and what it reached — is the real binary end to end.
#[test]
fn a_registry_entry_from_another_build_is_read_and_its_work_is_still_stopped() {
    let world = World::new("driver-stop-newer-registry");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "newer", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();
    // llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this diff changes only how an existing
    // journey waits, not where it lives. It drives the driver's dispatch registry and `stop` under `src/`, and
    // `nx.base.json`'s `noteJourneySource` — the one separately edged test project's input —
    // itself begins `{workspaceRoot}/src/**/*`, so a narrower edge would drop it out of
    // `nx affected` for the changes it exists to catch.
    // Recorded, and not only running: the entry is written once the launch has
    // returned, so the dispatch can be below the driver a moment before its entry
    // is in place — and an entry read in that moment is no entry at all.
    world.until("the dispatch to be recorded in the registry", |world| {
        tree[1..].iter().all(|pid| world.registered(&run, *pid))
    });
    // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

    let registry = world.run_file(&run, "dispatches");
    let entries: Vec<std::path::PathBuf> = std::fs::read_dir(&registry)
        .expect("the registry the run created")
        .map(|entry| entry.expect("a registry entry").path())
        .collect();
    assert!(
        !entries.is_empty(),
        "the run recorded no dispatch, so there is no entry for another build to have written"
    );
    for entry in &entries {
        let mut written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(entry).expect("a registry entry"))
                .expect("a registry entry this build wrote");
        written["reaped_by"] = json!("a build that came later");
        std::fs::write(entry, written.to_string()).expect("an entry from another build");
    }

    world
        .run(&["stop", &run])
        .exited(0)
        .out_has("\"stopped\":true")
        .out_has("\"teardown\":\"signalled\"");
    world.until("every process the run started to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A stop watches the tree it signalled and refuses when it is still there.
///
/// `Signalled` was never a process that had exited — `kill` reports a delivered
/// signal and nothing more — and the type said so, deferring the liveness probe
/// to a caller that never performed it. So a worker that took the ask and stayed
/// was reported as a clean stop, which is how an operator walks away from a run
/// still burning a CPU.
///
/// The worker that stays is the run's own dispatch, scripted to keep working
/// through the polite ask: a real process, started by the driver, inside the
/// tree the teardown walks for itself. The `SIGTERM` it ignores is the one the
/// stop actually sent it, and the forceful ask this journey ends with is the one
/// no process can ignore.
#[cfg(unix)]
#[test]
fn a_stop_whose_tree_takes_the_ask_and_stays_refuses_rather_than_reporting_a_clean_stop() {
    let world = World::new("driver-stop-deaf");
    world.script("build.wait", "hold");
    world.script("build.ignores-the-ask", "yes");
    let (run, driver) = start_detached_announcing(&world, "deaf", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let worker = dispatches(driver);

    let refused = world.run(&["stop", &run]);
    refused.exited(REFUSED).err_has("only partly stopped");
    assert!(
        !refused.stdout.contains("\"stopped\":true"),
        "a run with a process still running was announced as a clean stop:\n{}",
        refused.stdout
    );
    let surviving: Vec<u32> = worker
        .iter()
        .copied()
        .filter(|pid| still_listed(*pid))
        .collect();
    assert_eq!(
        surviving, worker,
        "the dispatch {worker:?} ended on the polite ask, so the refusal above proves nothing"
    );

    // The record says which of the answers it was, so no reader takes this for a
    // run whose work was ended.
    let stopped = world.events_of(&run, "run-stopped");
    assert_eq!(stopped.len(), 1);
    assert_eq!(
        stopped[0]["payload"]["teardown"],
        json!("partly-signalled"),
        "a stop that left a process running was recorded as something else: {}",
        stopped[0]
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("worker may still be running");

    // The ask no worker can ignore, which is also this journey's cleanup: the
    // dispatch it left running is the one thing a `World` going out of scope
    // cannot take with it.
    for pid in &surviving {
        end_process(*pid);
    }
    world.release("build.go");
}

/// A stop that reaches part of a tree says so, and does not call it clean.
///
/// The third answer a teardown can give, and the one that is neither of the
/// others: the tree *was* listed, so this is not a run left untouched, and part
/// of it was signalled, so it is not a clean stop either. Something in it could
/// not be signalled and is still running — a process belonging to somebody else,
/// in the case this stands in for — and no retry of `stop` will change that.
///
/// The stand-in adds one child to the real listing under an id no signal can be
/// sent to, so the case is produced without this suite ever signalling a process
/// it does not own.
#[cfg(unix)]
#[test]
fn a_stop_that_reaches_part_of_the_tree_refuses_and_names_what_it_left() {
    let world = World::new("driver-stop-partial");
    world.script("build.wait", "hold");
    let (run, driver) = start_detached_announcing(&world, "partial", vec![agent("build", &[])]);
    world.until("a node to be in flight", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    world.until("the dispatch to be a process below the driver", |_| {
        !dispatches(driver).is_empty()
    });
    let tree: Vec<u32> = std::iter::once(driver).chain(dispatches(driver)).collect();

    let mut command = world.cmd(&["stop", &run]);
    command.env(
        "PATH",
        world.path_whose_ps_invents_an_unreachable_child(driver),
    );
    let refused = world.run_on(command, "stop with an unreachable child in the listing");
    refused.exited(REFUSED).err_has("only partly stopped");
    assert!(
        !refused.stdout.contains("\"stopped\":true"),
        "a partly stopped run was announced as a clean stop:\n{}",
        refused.stdout
    );

    // The record says which of the three it was, so a reader is not left to
    // guess between "untouched" and "ended".
    let stopped = world.events_of(&run, "run-stopped");
    assert_eq!(stopped.len(), 1);
    assert_eq!(
        stopped[0]["payload"]["teardown"],
        json!("partly-signalled"),
        "a partial teardown was recorded as something else: {}",
        stopped[0]
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("worker may still be running");

    // The processes it *could* reach were still reached: this is a report about
    // what was left, not a teardown that gave up.
    world.until("the processes it could reach to end", |_| {
        tree.iter().all(|pid| !still_listed(*pid))
    });
    world.release("build.go");
}

/// A worker of a **detached** run can put a question to its manager, with no
/// observer graph to have named the run for it.
///
/// The whole of what makes that direction open is the run id arriving *at the
/// dispatched process*: the operator's `ask-manager` wrapper reads it out of its
/// own environment, is told none and infers none, and refuses without one — so a
/// worker that carried nothing is a worker that cannot ask. The doubles ask
/// exactly that way, and what each journey below states is that the question
/// reached the channel its manager reads.
///
/// This is the shape that had no run id at all: a detached driver launches its
/// observer as a subprocess, so the pair reached that child and never the
/// driver's own environment — and with no dag-scope graph, the shipped default,
/// nothing exported anything anywhere.
#[test]
fn a_detached_runs_worker_can_ask_its_manager() {
    let world = World::new("driver-detached-run-id");
    world.script(
        "first.asks",
        "first: the origin refuses me. Do I wait or fail?",
    );
    world.script(
        "second.asks",
        "second: first left no branch. Do I open one?",
    );
    let run = start_detached(
        &world,
        "askabledetached",
        vec![agent("first", &[]), agent("second", &["first"])],
    );

    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    // Both dispatches asked, and both questions are on the stream the manager
    // watches. A dispatch that carried no run id refuses its own ask, which fails
    // the node — so a run that settled complete with both questions on it is two
    // workers that each reached this run and no other.
    assert_eq!(
        world.questions_on_the_stream(&run),
        vec![
            "first: the origin refuses me. Do I wait or fail?".to_string(),
            "second: first left no branch. Do I open one?".to_string(),
        ],
        "a worker of a detached run could not ask its manager: {}",
        world.dump()
    );
    assert_eq!(
        world.run_json(&run, "result.json")["state"],
        "complete",
        "the run did not settle: {}",
        world.dump()
    );

    // And the manager reads one: the newest, because a check-in replaces the
    // queued one at the channel rather than queueing behind it.
    assert_eq!(
        world.question_for_the_manager(&run),
        "second: first left no branch. Do I open one?"
    );
}

/// The same of an **attached** launch, which is the shape every other journey
/// here takes.
#[test]
fn an_attached_runs_worker_can_ask_its_manager() {
    let world = World::new("driver-attached-run-id");
    world.script(
        "build.asks",
        "build: the gate is red on main. Do I fix it here?",
    );
    let path = world.plan(
        "askableattached",
        &plan_of("askableattached", vec![agent("build", &[])]),
    );
    world.run(&["start", &path, "--attach"]).exited(0).settled();

    assert_eq!(
        world.question_for_the_manager("askableattached"),
        "build: the gate is red on main. Do I fix it here?"
    );
}

/// And of an **adoption**, the third process a run can be driven in. It reaches
/// one the way a run does: a human gate attested, leaving work to do and nobody
/// driving it.
#[test]
fn an_adopted_runs_worker_can_ask_its_manager() {
    let world = World::new("driver-adopted-run-id");
    world.script(
        "build.asks",
        "build: the approval says nothing about the schema. Which one?",
    );
    let path = world.plan(
        "askableadopted",
        &plan_of(
            "askableadopted",
            vec![human("approve", &[]), agent("build", &["approve"])],
        ),
    );
    world.run(&["start", &path, "--attach"]).exited(0);
    // The driver the paused launch handed its run to is ended, as a host going down would end
    // it: the attestation then leaves work to do and nobody driving it, for the adoption.
    world.paused_and_ended("askableadopted");
    world
        .run(&["attest", "askableadopted", "approve"])
        .exited(0);
    assert!(
        world.questions_on_the_stream("askableadopted").is_empty(),
        "something asked before the adopted run dispatched anything: {}",
        world.dump()
    );

    world.run(&["adopt", "askableadopted"]).exited(0).settled();
    assert_eq!(
        world.question_for_the_manager("askableadopted"),
        "build: the approval says nothing about the schema. Which one?"
    );
}

// Reached only from the in-flight adoption journey below, which is `#[cfg(unix)]`
// for the reason stated there.

/// The prefix every branch those records name carries.
///
/// One prefix, so the journey can tell what it wrote from what the run did
/// without knowing which malformation is which — and so a line of `results`
/// carrying any of them fails the assertion that reads it.
#[cfg(unix)]
const FORGED: &str = "onevcs/forged";

/// A branch name carrying what reads as another node's line in `results`.
///
/// The forgery is the point: `results` is read line by line, so a value that
/// carries a newline would put a record about a node nobody dispatched into a
/// view a manager reads.
#[cfg(unix)]
const FORGED_LINE: &str = "onevcs/forged-line\n  audit                    running";

/// The branch a record about a *different* session names.
#[cfg(unix)]
const FORGED_ELSEWHERE: &str = "onevcs/forged-elsewhere";

/// What the dispatch puts on its session's own stream: records the merged
/// store's reader cannot act on, one per refusal it makes.
///
/// A session's stream is **a file any process holding the token appends to** —
/// `src/vcs.rs` says so where it reads a change request off one — and the
/// dispatch is a process holding the token, so these arrive the way every
/// session record does. Each is written after the real record, so a reader that
/// took any of them would take it over the real one and every assertion in the
/// journey would then be about the wrong session.
#[cfg(unix)]
fn unusable_session_records() -> String {
    json!([
        {"branch": FORGED_LINE},
        // The bound read off the reader's own declaration of it: a build that
        // lowered the bound and left a number here would stop testing anything.
        {
            "branch": format!(
                "{FORGED}-long{}",
                "g".repeat(onepipeline::event::MAX_PAYLOAD_TEXT_BYTES),
            ),
        },
        // Half a record is worse than none — the branch says where work is and
        // the token is how the worktree holding it is found — so a branch a
        // manager could act on under a token nothing can be addressed by is
        // refused as whole as the others.
        {"token": "  ", "branch": format!("{FORGED}-token")},
        {"token": "s-elsewhere", "branch": FORGED_ELSEWHERE},
        // Named, and named nothing: a value a producer wrote as empty is not the
        // same record as one that names no field at all, and neither is a
        // pointer at work.
        {"token": "", "branch": format!("{FORGED}-empty")},
        // A token that walks somewhere: both libraries name a file by one, so a
        // handle carrying a path is no handle.
        {"token": "../elsewhere", "branch": format!("{FORGED}-path")},
        {"branch": ""},
        // `null` is how a record says a field is *absent*, which is a different
        // record from one naming it empty.
        {"branch": null},
    ])
    .to_string()
}

/// Adopting a run that had a dispatch in flight, which is what `adopt` is for.
///
/// The driver dies mid-dispatch and the work does not: `onevcs` commits the
/// worktree onto the session's branch before it pushes, so the branch holds what
/// the worker had done and the session is the only thing that knows where.
/// Adoption used to drop the record and nothing else, which left that branch
/// unreferenced and unnamed anywhere a manager looks — so the branch is named
/// where the adoption is recorded and where an operator reads results, and the
/// node is pinned to it, which makes `onevcs` take that session up rather than
/// cut a second one on the same work.
///
/// The second half is the reader's boundary: the same run's stream carries
/// records nothing can be acted on, and none of them may take the real one's
/// place. See [`unusable_session_records`].
///
/// **Unix-only for what it asserts on:** catching a dispatch in flight means
/// killing the driver mid-push with `harness::end_process`, which is `SIGKILL`
/// and has no Windows spelling here — and what the journey then reads is what
/// that kill left behind. The hold is
/// [`harness::abandonable_hook_script`](crate::harness::abandonable_hook_script)
/// rather than the releasing one for the same reason: a release on drop would let
/// the push through before the adoption has read the work the killed dispatch
/// stranded. Windows gives up this journey alone; `main` ran it there over
/// `onevcs`'s *gate*, a direct child of the killed process that never reached a
/// push.
#[cfg(unix)]
#[test]
fn adopting_a_run_whose_dispatch_was_in_flight_leaves_that_dispatchs_work_reachable() {
    let world = World::new("driver-adopt-inflight");
    // A `pre-push` hook this journey holds, which is how a dispatch is caught in
    // flight with its work already committed.
    let go = world.fakes.join("push.go");
    let held = crate::harness::abandonable_hook_script(&world, &go);
    let repo = world.repository(
        "local-direct",
        &held.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    world.script("service.work", "the worker wrote this\n");
    // The other half of this journey: the dispatch puts records on its own
    // session's stream that no producer writes — see
    // [`unusable_session_records`] — so what the adoption folds is a store that
    // carries them beside the real one.
    world.script("service.session-records", &unusable_session_records());

    // No branch pin at all — the measured case. The session names the branch, so
    // nothing in the plan says where the dispatch's work is.
    let run = "inflight".to_string();
    let path = world.plan(
        &run,
        &plan_of(&run, vec![crate::harness::lifecycle("service", &[])]),
    );
    let mut owner = world
        .cmd(&["start", &path, "--attach"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the run's first driver starts");
    world.until("the dispatch to reach its merge path", |world| {
        world
            .journal(&run)
            .iter()
            .any(|event| event["source"] == "vcs" && event["kind"] == "merge-queued")
    });
    let abandoned = world
        .events_of(&run, "session-opened")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("the dispatch opened no session:\n{}", world.dump()));
    let token = abandoned["payload"]["token"]
        .as_str()
        .expect("the session names its token")
        .to_owned();
    let branch = abandoned["payload"]["branch"]
        .as_str()
        .expect("the session names its branch")
        .to_owned();

    owner.kill().expect("the run's first driver is terminated");
    owner.wait().expect("the run's first driver exits");
    world.until("the driver to exit", |world| {
        world.run(&["status", &run]).stdout.contains("DRIVER DEAD")
    });

    // The merge path the dead driver was held at, released so the adoption's own
    // publication can finish.
    world.release("push.go");

    let adopted = world.run(&["adopt", &run]);
    adopted.exited(0);
    // The operator who typed `adopt` is told at the moment it happens, because
    // this is when they can still act on it.
    adopted
        .err_has("had a dispatch in flight")
        .err_has(&branch)
        .err_has(&token);

    let recorded = world.events_of(&run, "driver-adopted");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(
        recorded[0]["payload"]["abandoned"],
        json!([{"node": "service", "session": token, "branch": branch}]),
        "the adoption did not name the dispatch it cleared, or named a session \
         nothing in this stack opened: {}",
        recorded[0]
    );
    let results = world.run(&["results", &run]);
    results.exited(0).out_has(&branch).out_has(&token);
    for line in results.stdout.lines() {
        assert!(
            !line.contains("audit") && !line.contains(FORGED) && !line.contains("s-elsewhere"),
            "a record the store was handed put a line of its own into results:\n{}",
            results.stdout
        );
    }

    // The re-dispatch continued that session rather than cutting a second one on
    // the same work. Both halves are asserted, because either alone passes for
    // the wrong reason: every session this run ever opened is the one the
    // abandoned dispatch was working in, and `onevcs` — which is what decides
    // whether a session is taken up — says it took one up.
    let recorded_openings = world.events_of(&run, "session-opened");
    let branch_of = |event: &serde_json::Value| event["payload"]["branch"].clone();
    let forged = |event: &serde_json::Value| {
        branch_of(event)
            .as_str()
            .is_none_or(|branch| branch.is_empty() || branch.starts_with(FORGED))
    };
    // The scripted records reached the merged store the ordinary way — through
    // the session's own stream and this crate's follow of it — so what the
    // assertions below are about is a reader that met them and refused them,
    // rather than a producer path that quietly dropped them on the way.
    let arrived: std::collections::BTreeSet<String> = recorded_openings
        .iter()
        .filter(|event| forged(event))
        .map(|event| branch_of(event).to_string())
        .collect();
    assert_eq!(
        arrived.len(),
        8,
        "the records the dispatch put on its session's stream did not all reach the \
         merged store — one per refusal, each arriving at least once — so nothing \
         here is about what a reader does with them: {arrived:?}"
    );
    let openings: Vec<serde_json::Value> = recorded_openings
        .into_iter()
        .filter(|event| !forged(event))
        .collect();
    let tokens: Vec<String> = openings
        .iter()
        .map(|event| {
            event["payload"]["token"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert!(
        tokens.len() > 1,
        "the adopted run's own dispatch opened no session at all: {tokens:?}"
    );
    assert!(
        tokens.iter().all(|opened| *opened == token),
        "the adopted run cut a session beside the one holding the work: {tokens:?}"
    );
    assert!(
        openings
            .iter()
            .any(|event| event["payload"]["reused"] == json!(true)),
        "the sibling never recorded taking a session up, so the re-dispatch reached \
         that branch some other way: {openings:?}"
    );
    // Which is the only thing an operator cares about: the work the dead driver
    // left on that branch reached the base.
    assert_eq!(
        repo.base_file("service.md").as_deref().map(str::trim),
        Some("the worker wrote this"),
        "the abandoned dispatch's work never reached the base"
    );
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this asks for
// does not exist here. `nx.base.json`'s `noteJourneySource` — the input of the one separately
// edged Rust test project — itself begins `{workspaceRoot}/src/**/*`, so a journey moved
// behind it is invalidated by exactly the unrelated source changes the rule is about. And
// these journeys are of the crate's own ownership lock, handover gate and command queue,
// which any change under `src/` can move, so they would be run anyway. `live_edit.rs` and
// `store.rs` carry the same directive.
/// An edit that reaches a run whose driver is **on its way out** is applied by
/// that driver, before it lets go of the run.
///
/// The lock-holder is the only party that can apply a queued edit, so a `reply`
/// landing after the loop's last pass used to sit queued until something adopted
/// the run — on exactly the runs a `retry` or a `requeue` is typed at, which are
/// the ones with nothing left to dispatch.
///
/// The window is the run's write-back close-out, a bounded wait this driver owes
/// the store before it settles, held open by a capture path the store cannot
/// write. What proves the driver rather than the reply applied the edit is the
/// run's own answer on the command queue, which only the lock-holder writes.
#[test]
fn an_edit_that_arrives_while_the_driver_is_leaving_is_applied_before_it_lets_go() {
    let world = World::new("driver-drain-on-exit");
    world.script("work.wait", "hold");
    let project = world.plan(
        "drain-on-exit",
        &plan_of("drain-on-exit", vec![agent("work", &[])]),
    );
    let run = "drain-on-exit";
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to dispatch something", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });

    // llmlint: ignore-block[tests_mirror_real_usage] a write-back shadow store that cannot
    // be written is a state a host produces on its own — a full disk, a permission change —
    // and `store.rs`'s `an_unwritable_shadow_store_is_reported_retried_and_recovered` states
    // the same fixture the same way. It is here because the close-out has to stay open long
    // enough for a planner to type a reply into it, and how long a store takes to refuse is
    // not something the CLI exposes an input for.
    unwritable_shadow_store(&world, run);
    // llmlint: ignore-end[tests_mirror_real_usage]

    // The run's only node settles, so the loop has nothing left to do and starts
    // closing the run out.
    world.release("work.go");
    world.until("the only node to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // And the edit arrives there: after the last pass, while the driver still
    // holds the run.
    let submitted = world.run_with_stdin(
        &["reply", run],
        &json!({"version": 2, "commands": [
            {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                   "task": "## What\nthe work the edit asked for\n\n## Acceptance criteria\n- It is done."}}
        ]})
        .to_string(),
    );
    submitted.exited(0).out_has("\"applied\"");

    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

    // The run's own answer on the command queue: the envelope reached the durable
    // queue — so it was not applied in the replying process, which never submits
    // one — and a reconciler answered it applied. Only the driver holding the run
    // writes that.
    let answered = world.command_outcomes(run);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["applied"], json!(true), "{answered:?}");

    // And the run's own record of what became of the edit, written by that driver
    // before it released the run: the node the edit added is in the result, and
    // this driver dispatched it rather than leaving it for whoever adopted the
    // run next.
    let result: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file(run, "result.json")).expect("a result"),
    )
    .expect("the result is JSON");
    let added = result["nodes"]
        .as_array()
        .expect("the result lists its nodes")
        .iter()
        .find(|node| node["id"] == "extra")
        .unwrap_or_else(|| panic!("the result does not carry the node the edit added: {result}"));
    assert_eq!(added["status"], "done", "{result}");
    assert!(
        world
            .events_of(run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "extra"),
        "the node the edit added was never dispatched by the driver that applied it"
    );
    // No second driver: nothing adopted this run to finish what the first left.
    assert!(
        world.events_of(run, "driver-adopted").is_empty(),
        "a second driver took the run over, so the first one's claim proves nothing"
    );
}

/// A run held in the one window where its driver owns it and claims nothing.
///
/// The run's only node has settled and the driver is inside its write-back
/// close-out — a bounded wait it owes the store before it settles the run — held
/// open by a capture path the store cannot write. It holds the ownership lock
/// throughout, so an edit typed here is accepted onto the durable queue, and it
/// claims nothing from that queue while it waits.
///
/// Returns the run and the pid of the driver holding it.
#[cfg(unix)]
fn a_driver_that_owns_a_run_and_claims_nothing(world: &World, name: &str) -> (String, u32) {
    world.script("work.wait", "hold");
    let (run, driver) = start_detached_announcing(world, name, vec![agent("work", &[])]);
    world.until("the run to dispatch something", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });

    // llmlint: ignore-block[tests_mirror_real_usage] a write-back shadow store that cannot
    // be written is a state a host produces on its own — a full disk, a permission change —
    // and `store.rs`'s `an_unwritable_shadow_store_is_reported_retried_and_recovered` states
    // the same fixture the same way. It is here because the driver has to hold the run
    // without claiming its queue for long enough for a planner to type a reply into that
    // window, and how long a store takes to refuse is not an input the CLI exposes.
    unwritable_shadow_store(world, &run);
    // llmlint: ignore-end[tests_mirror_real_usage]

    world.release("work.go");
    world.until("the only node to settle", |world| {
        !world.events_of(&run, "node-settled").is_empty()
    });
    (run, driver)
}

/// Make the run's write-back shadow store unwritable once its first projection has opened
/// it: a file where its root belongs, which every later attempt — each of which opens its store
/// with the shadow source declared over that root — fails on and retries: the failing
/// projection that holds a close-out open.
pub(crate) fn unwritable_shadow_store(world: &World, run: &str) {
    unwritable_shadow_store_with(world, run, |path| std::fs::remove_dir_all(path));
}

/// The removal boundary can impose Windows sharing-mode refusals on Linux.
pub(crate) fn unwritable_shadow_store_with(
    world: &World,
    run: &str,
    mut remove: impl FnMut(&std::path::Path) -> std::io::Result<()>,
) {
    let shadow = world.run_file(run, "writeback");
    world.until("the first projection to open its shadow store", |_| {
        shadow.is_dir()
    });
    // llmlint: ignore-block[tests_mirror_real_usage] a shadow store the worker cannot write is
    // a state a host produces on its own — a full disk, a permission change — and not one any
    // verb of this CLI can be asked to make; `store.rs`'s
    // `an_unwritable_shadow_store_is_reported_retried_and_recovered` states it the same way.
    world.until("the shadow store's open handles to release it", |_| {
        match remove(&shadow) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::DirectoryNotEmpty
                ) =>
            {
                return false
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("the shadow store cannot be taken away: {error}"),
        }
        match std::fs::write(&shadow, "not a folder") {
            Ok(()) => true,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::IsADirectory
                ) =>
            {
                false
            }
            Err(error) => panic!("the shadow store cannot be made unwritable: {error}"),
        }
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
}

/// Type one reply into that window and wait until the run's queue holds it.
///
/// The wait is what makes the journeys below orderings rather than races: the
/// envelope is proven onto the durable queue, so what happens to the driver next
/// happens to a driver that has not claimed it.
#[cfg(unix)]
fn queued_behind_the_driver(
    world: &World,
    run: &str,
    envelope: &serde_json::Value,
    behind: usize,
) -> onepipeline_testfakes::profile::process::Child {
    use std::io::Write;

    let mut replying = world
        .cmd(&["reply", run])
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "3")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the reply starts");
    let mut stdin = replying.stdin.take().expect("stdin is piped");
    write!(stdin, "{envelope}").expect("the envelope is written");
    drop(stdin);
    world.until("the envelope to reach the run's command queue", |world| {
        queue_of(world, run).len() == behind + 1
    });
    replying
}

#[cfg(unix)]
fn queue_of(world: &World, run: &str) -> Vec<String> {
    std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(unix)]
fn adding_a_node() -> serde_json::Value {
    json!({"version": 2, "commands": [
        {"op": "add", "node": {"id": "extra", "persona": "engineer",
                               "task": "## What\nthe work the edit asked for\n\n## Acceptance criteria\n- It is done."}}
    ]})
}

/// A gate this host will not take at all: where its entries belong there is
/// something that is not a directory.
// llmlint: ignore-block[tests_mirror_real_usage] the state is real and a user reaches it
// without typing anything: a run store an operator has been in, or a filesystem that has
// run out, leaves exactly this. The whole point of the two journeys below is that neither
// party may act on a gate it does not hold, which cannot be observed without a gate that
// cannot be taken, and there is no invocation that produces one — for the same reason
// there is none that makes a store's capture path unwritable, which `store.rs` states the
// same way.
#[cfg(unix)]
fn a_gate_this_host_cannot_take(world: &World, run: &str) {
    std::fs::write(world.run_file(run, "channel/handover"), "not a directory")
        .expect("the gate's place is taken by something else");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// An edit that cannot be **gated** is refused rather than accepted.
///
/// Accepting a command and letting go of a run are one order or the other, and
/// the gate is what makes them so. A `reply` that cannot take it cannot know
/// which side of a departing owner its envelope would land on — so it does not
/// queue one, and says the edit was not accepted rather than reporting a
/// durability it cannot promise.
#[cfg(unix)]
#[test]
fn an_edit_that_cannot_be_gated_is_refused_and_nothing_reaches_the_queue() {
    let world = World::new("driver-gate-refused");
    world.script("work.wait", "hold");
    let (run, _) = start_detached_announcing(&world, "gate-refused", vec![agent("work", &[])]);
    world.until("the run to dispatch something", |world| {
        !world.events_of(&run, "node-dispatched").is_empty()
    });
    a_gate_this_host_cannot_take(&world, &run);

    let refused = world.run_with_stdin(&["reply", &run], &adding_a_node().to_string());
    refused
        .exited(REFUSED)
        .err_has("nothing was accepted onto its command queue");
    assert!(
        !world.run_file(&run, "channel/commands.jsonl").is_file(),
        "an edit reached the queue without the gate that orders accepting one"
    );
    assert!(
        world.events_of(&run, "edit-committed").is_empty(),
        "an edit was applied by a process that could not be told what was driving the run"
    );

    world.release("work.go");
}

/// A driver that cannot be **gated** on its way out leaves the run claimed.
///
/// Releasing it there is the one move that would let an edit be accepted by a run
/// whose owner has gone — the submitter would ask, be told the run is driven, and
/// queue behind a driver that is already leaving. So the claim stays, over a
/// process that is ending, and the next writer reclaims it exactly as it reclaims
/// a run whose driver died.
#[cfg(unix)]
#[test]
fn a_driver_that_cannot_be_gated_on_its_way_out_leaves_the_run_claimed() {
    let world = World::new("driver-gate-refused-exit");
    let (run, driver) = a_driver_that_owns_a_run_and_claims_nothing(&world, "gate-exit");
    a_gate_this_host_cannot_take(&world, &run);

    world.until("the driver to end", |_| !still_listed(driver));
    assert!(
        world.run_file(&run, "owner.lock").is_file(),
        "the run was released by a driver that could not hand it over"
    );
    world.until_run_file_holds(&run, "driver.log", "left claimed rather than released");

    // And what that leaves is a state a writer recovers from rather than a wedge.
    // The claim names a process that is gone, so once the gate is takeable again
    // the next writer reclaims the run and applies what it is given — the same
    // path that recovers a run whose driver died.
    std::fs::remove_file(world.run_file(&run, "channel/handover"))
        .expect("the gate's place is its own again");
    world
        .run_with_stdin(&["reply", &run], &adding_a_node().to_string())
        .exited(0)
        .out_has("\"applied\"");
}

/// An edit accepted by a run whose driver then **dies holding it** is applied by
/// the process that accepted it, rather than left on the queue.
///
/// The lock-holder is the only party that can apply a queued edit, and a driver
/// that dies releases nothing — so the commands it never claimed used to wait for
/// an `adopt` somebody had to think to type. The `reply` that accepted them is
/// the process that is still there, so when its wait runs out it asks again
/// whether anything is driving the run, takes the run over when nothing is, and
/// reconciles the queue it already put its envelope on.
///
/// `#[cfg(unix)]` because it ends a process by pid and because its fixture
/// depends on POSIX `File::create` refusing a path a directory occupies, which
/// `store.rs`'s own capture-outage journey says the same of.
#[cfg(unix)]
#[test]
fn an_edit_the_dead_drivers_queue_still_holds_is_applied_by_the_reply_that_accepted_it() {
    let world = World::new("driver-queue-recovery");
    let (run, driver) = a_driver_that_owns_a_run_and_claims_nothing(&world, "queue-recovery");
    let replying = queued_behind_the_driver(&world, &run, &adding_a_node(), 0);

    // The driver dies holding the run, the way a host ends a process it has run
    // out of memory for: the lock it never released still names it, and the
    // envelope on the queue is one it never claimed.
    end_process(driver);

    let answered = replying.wait_with_output().expect("the reply answers");
    let said = String::from_utf8_lossy(&answered.stdout);
    assert!(
        answered.status.success(),
        "the reply did not answer as accepted: {said}{}",
        String::from_utf8_lossy(&answered.stderr)
    );
    assert!(
        said.contains("\"applied\""),
        "the accepted edit was left on the dead driver's queue: {said}"
    );

    // The run's own record of it: one envelope on the queue, answered once and
    // applied once. Nothing was sent again, and nothing was applied twice.
    let queued = queue_of(&world, &run);
    assert_eq!(
        queued.len(),
        1,
        "the envelope was submitted again: {queued:?}"
    );
    let answers = world.command_outcomes(&run);
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["applied"], json!(true), "{answers:?}");
    let committed = world.events_of(&run, "edit-committed");
    assert_eq!(
        committed.len(),
        1,
        "the edit was applied more than once: {committed:?}"
    );
    assert!(
        world.events_of(&run, "driver-adopted").is_empty(),
        "something adopted the run, so this journey proves nothing about the reply"
    );
}

/// What the takeover reconciles is the **queue**, so an envelope the run refuses
/// is refused to the process that submitted it.
///
/// Two edits are typed into that window and both are accepted onto the queue,
/// because neither validating process can see the other's: each is judged against
/// the graph the journal holds, and a queued envelope has changed nothing. The
/// reconciler is where they meet, and it judges the second against what the first
/// committed — which is what makes this the takeover's other answer, and the one
/// that shows it applying a queue rather than replaying an envelope it holds.
#[cfg(unix)]
#[test]
fn a_queued_edit_the_run_refuses_is_refused_to_the_reply_that_took_the_run_over() {
    let world = World::new("driver-queue-recovery-refusal");
    let (run, driver) =
        a_driver_that_owns_a_run_and_claims_nothing(&world, "queue-recovery-refused");
    let first = queued_behind_the_driver(&world, &run, &adding_a_node(), 0);
    let second = queued_behind_the_driver(&world, &run, &adding_a_node(), 1);

    end_process(driver);

    let applied = first.wait_with_output().expect("the first reply answers");
    let refused = second.wait_with_output().expect("the second reply answers");
    assert!(
        applied.status.success() && String::from_utf8_lossy(&applied.stdout).contains("applied"),
        "the first of the two queued edits was not applied: {}{}",
        String::from_utf8_lossy(&applied.stdout),
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(
        refused.status.code(),
        Some(REFUSED),
        "the edit the run refuses was not refused to its author: {}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("already exists"),
        "the refusal did not say what the run refused: {}",
        String::from_utf8_lossy(&refused.stderr)
    );

    // One of each in the run's own record: the node was added once, and the
    // second ask for it is recorded as the refusal it got.
    assert_eq!(world.events_of(&run, "edit-committed").len(), 1);
    assert_eq!(world.events_of(&run, "edit-rejected").len(), 1);
    let answers = world.command_outcomes(&run);
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[0]["applied"], json!(true), "{answers:?}");
    assert_eq!(answers[1]["applied"], json!(false), "{answers:?}");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey proves
// what `attach` in `src/driver.rs` prints of the records a whole run journals, so any
// change under `src/` can move it. `nx.base.json`'s `noteJourneySource`, the one separately
// edged Rust test input, itself begins `{workspaceRoot}/src/**/*`, so no narrower edge
// exists.
/// An attached launch streams each record of its run exactly once: the records the run
/// journals after the stream has already printed some — a held dispatch let go, and every
/// record its settlement brings — reach the operator one line each, none skipped and none
/// repeated, in whatever order the merged store interleaves them.
#[test]
fn an_attached_launch_streams_every_record_of_its_run_once() {
    use std::io::BufRead;
    use std::process::Stdio;

    let world = World::new("attach-every-record");
    let meeting = world.rendezvous("build");
    let run = "streamed";
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("ship", &["build"])]),
    );
    let mut attached = world
        .cmd(&["start", &path, "--attach"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the attached launch starts");
    let (said, heard) = std::sync::mpsc::channel();
    let stderr = attached.stderr.take().expect("the launch's stderr");
    let reader = std::thread::spawn(move || {
        let mut lines = Vec::new();
        for line in std::io::BufReader::new(stderr).lines() {
            let line = line.expect("the launch's stderr reads");
            let _ = said.send(line.clone());
            lines.push(line);
        }
        lines
    });
    let held = meeting.arrived();
    let mut streamed_dispatch = false;
    world.until("the stream to print the held dispatch", |_| {
        streamed_dispatch |= heard
            .try_iter()
            .any(|line| line.contains("graph:build") && line.contains("node-dispatched"));
        streamed_dispatch
    });
    held.release();
    let status = attached.wait().expect("the launch ends");
    let lines = reader.join().expect("the launch's stderr was read");
    assert!(status.success(), "{status:?}\n{}", lines.join("\n"));

    // The header once, as the stream's first line, and the run's trailer after the read that
    // printed it and after each read that printed a record since — never after a read that
    // printed nothing, so never twice in a row, and the last one the run as it ended.
    let header = "Concise graph events; ask the producing library for full detail by stream id.";
    assert_eq!(
        lines.iter().filter(|line| line.as_str() == header).count(),
        1,
        "the header was not printed exactly once:\n{}",
        lines.join("\n")
    );
    assert_eq!(
        lines.first().map(String::as_str),
        Some(header),
        "the stream did not open with its header:\n{}",
        lines.join("\n")
    );
    let trailer = format!("-- {run}  ");
    let trailers: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with(&trailer))
        .map(|(at, _)| at)
        .collect();
    assert!(
        trailers.len() >= 2,
        "the run's trailer was not printed after the reads either side of the held dispatch:\n{}",
        lines.join("\n")
    );
    assert!(
        trailers.windows(2).all(|pair| pair[1] > pair[0] + 1),
        "a trailer was printed after a read that printed no record:\n{}",
        lines.join("\n")
    );
    let last = &lines[*trailers.last().expect("counted above")];
    assert!(
        last.contains("2/2 done"),
        "the last trailer is not the run as it ended: {last}\n{}",
        lines.join("\n")
    );

    // Each record as the stream begins its line: its time, then who said it.
    let begins = |event: &Value| -> String {
        let ts = event["ts"].as_str().expect("a record's time");
        let stream = event["stream"].as_str().expect("a record's stream");
        let who = match event["source"].as_str().expect("a record's source") {
            "pipeline" => format!("graph:{}", event["labels"]["node"].as_str().unwrap_or("-")),
            "agentgraph" => format!("agent:{stream}"),
            "vcs" => format!("vcs:{stream}"),
            other => panic!("a record from {other}"),
        };
        let kind = event["kind"].as_str().expect("a record's kind");
        format!("{ts}  {who:<28} {kind}")
    };
    let mut journalled: Vec<String> = world.journal(run).iter().map(begins).collect();
    let mut printed: Vec<String> = lines
        .iter()
        .filter(|line| {
            journalled
                .iter()
                .any(|record| line.starts_with(record.as_str()))
        })
        .map(|line| {
            journalled
                .iter()
                .filter(|record| line.starts_with(record.as_str()))
                .max_by_key(|record| record.len())
                .expect("matched above")
                .clone()
        })
        .collect();
    journalled.sort();
    printed.sort();
    assert_eq!(
        printed,
        journalled,
        "the stream did not print each record of the run once:\n{}",
        lines.join("\n")
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
