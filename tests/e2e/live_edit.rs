//! The version-1 edit envelope: all nine ops, each op's required fields, its
//! refusal cases, and the exit codes this build answers with — `0` applied, `0`
//! accepted-not-yet-reconciled, `2` refused or malformed. The contract gives the
//! middle one `1`; divergence 67 is why an accepted envelope answers as accepted.
//!
//! Every edit is **applied or rejected with a reason**. There is no round for an
//! edit to need: a run being driven queues it for the loop, and one nothing is
//! driving takes the ownership lock and applies it there.
//!
//! Ported from `test_live_edit_e2e`.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary; `onevcs` is not substituted at all, and the two lifecycle journeys here
// open real sessions on a real git origin. The scenario the double states is one a real
// sibling would need paid model turns to produce, and `dispatch.rs` is where the real
// `oneagentgraph` binary is driven instead. `harness.rs` carries the same suppression and
// the full rationale.

use crate::harness::{agent, human, plan_of, World, REFUSED, SURFACE_WAITING, WATCH_ELAPSED};

use crate::harness::lifecycle;
use onevcs::provenance::SUBJECT_LIMIT;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Start a run whose nodes are held open, so edits land against a live loop.
fn live(world: &World, name: &str, nodes: Vec<Value>, hold: &[&str]) -> String {
    for node in hold {
        world.script(&format!("{node}.wait"), "hold");
    }
    let path = world.plan(name, &plan_of(name, nodes));
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("a node to be in flight", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    name.to_string()
}

fn relative_graph(world: &World, name: &str) -> String {
    std::fs::copy(
        crate::harness::repo_file("graphs/node-scope.yaml"),
        world.root.join(name),
    )
    .expect("the relative graph is written in the launch directory");
    format!("./{name}")
}

fn envelope(commands: Value) -> String {
    json!({"version": 2, "commands": commands}).to_string()
}

/// The commands the reconciler committed, in order.
fn committed(world: &World, run: &str) -> Vec<String> {
    world
        .events_of(run, "edit-committed")
        .iter()
        .filter_map(|event| {
            event["payload"]["command"]["op"]
                .as_str()
                .map(str::to_string)
        })
        .collect()
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys live
// beside the other live-edit journeys in this file, for the reason the settle journey
// below states: what they exercise is the crate's own edit vocabulary, reconciler and node
// dispatch, which any change under `src/` can move, so no project edged narrower than the
// crate could honestly run them.
#[test]
fn commands_only_set_replacements_replay_into_the_next_node_dispatch() {
    let world = World::new("edit-node-sets");
    let run = live(
        &world,
        "sets-edited",
        vec![
            agent("held", &[]),
            agent("specific", &["held"]),
            agent("general", &["held"]),
        ],
        &["held"],
    );
    let edited = json!({"version":3,"commands":[
        {"op":"set-run-node-sets","sets":["members.worker.agent.model=run,wide"]},
        {"op":"set-node-sets","id":"specific","sets":["members.worker.agent.model=node=value"]}
    ]});
    world
        .run_with_stdin(&["reply", &run], &edited.to_string())
        .exited(0);
    world.until("both list edits to commit", |world| {
        committed(world, &run)
            .iter()
            .filter(|op| op.starts_with("set-"))
            .count()
            == 2
    });
    let refused = json!({"version":3,"commands":[
        {"op":"set-node-sets","id":"specific","sets":["members.absent.model=wrong"]}
    ]});
    world
        .run_with_stdin(&["reply", &run], &refused.to_string())
        .exited(REFUSED)
        .err_has("members.absent.model=wrong");
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version":3,"commands":[{"op":"set-run-node-sets","sets":["members.absent.agent.model=wrong"]}]}).to_string(),
        )
        .exited(REFUSED)
        .err_has("members.absent.agent.model=wrong");
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version":3,"commands":[{"op":"set-run-node-sets","sets":["missing-equals"]}]})
                .to_string(),
        )
        .exited(REFUSED)
        .err_has("missing-equals")
        .err_has("PATH=VALUE");
    world.release("held.go");
    world.until("both dependent nodes to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let sets_of = |id: &str| -> Vec<String> {
        let call = world
            .invocations()
            .into_iter()
            .find(|call| {
                call["tool"] == "oneagentgraph"
                    && call["args"].as_array().is_some_and(|args| {
                        args.iter()
                            .any(|value| value == &format!("onepipeline.node={id}"))
                    })
            })
            .unwrap_or_else(|| panic!("no graph launch for {id}: {}", world.dump()));
        let args = call["args"].as_array().expect("argv");
        args.windows(2)
            .filter(|pair| pair[0] == "--set")
            .filter_map(|pair| pair[1].as_str().map(str::to_string))
            .collect()
    };
    let specific = sets_of("specific");
    let general = sets_of("general");
    let held = sets_of("held");
    assert!(
        !held.iter().any(|set| set.contains("model=run,wide")),
        "the running conversation changed its launch: {held:?}"
    );
    assert_eq!(
        specific.last().map(String::as_str),
        Some("members.worker.agent.model=node=value")
    );
    assert_eq!(
        general.first().map(String::as_str),
        Some("members.worker.agent.model=run,wide")
    );
    assert!(!specific.iter().any(|set| set.contains("absent")));
    assert!(operations(&world, &run)
        .iter()
        .any(|op| op["kind"] == "run-node-sets-replaced"));
    assert!(operations(&world, &run)
        .iter()
        .any(|op| op["kind"] == "node-sets-replaced"));
}

#[test]
fn run_wide_edit_refuses_a_future_steps_effective_graph() {
    let world = World::new("edit-run-set-step-refusal");
    world.repository("local-direct", &[]);
    world.script("service.work", "the worker wrote this");
    let other = world.root.join("step-oneharness.yaml");
    std::fs::write(
        &other,
        "version: 1\nname: other\nmembers:\n  worker:\n    kind: oneharness\n    oneharness_config: ./oneharness.toml\n",
    )
    .expect("step graph written");
    let lifecycle = json!({
        "id":"service", "repo":"service", "title":"feat: service",
        "deps":["held"],
        "steps":[
            {"id":"build", "persona":"engineer", "task":"## What\nbuild\n\n## Acceptance criteria\n- It is done."},
            {"id":"review", "persona":"reviewer", "task":"## What\nreview\n\n## Acceptance criteria\n- It is done.",
             "deps":["build"], "agent_graph":other.to_string_lossy()}
        ]
    });
    let run = live(
        &world,
        "step-edit-refused",
        vec![agent("held", &[]), lifecycle],
        &["held"],
    );
    let entry = "members.worker.agent.model=invalid-for-review";
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version":3,"commands":[{"op":"set-run-node-sets","sets":[entry]}]})
                .to_string(),
        )
        .exited(REFUSED)
        .err_has("service")
        .err_has("review")
        .err_has("step-oneharness.yaml")
        .err_has(entry);
    assert!(!committed(&world, &run).contains(&"set-run-node-sets".to_string()));
    world.release("held.go");
    world.until("the unchanged lifecycle to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert!(world.invocations().iter().all(|call| {
        !call["args"]
            .as_array()
            .is_some_and(|args| args.iter().any(|arg| arg == entry))
    }));
}

/// Both lists are edited while a lifecycle node's first step is in flight: that step keeps the
/// overrides it launched with, and the node's next step dispatches with the replacements.
#[test]
fn set_edits_during_a_running_step_reach_the_lifecycle_nodes_next_step() {
    let world = World::new("edit-sets-between-steps");
    world.repository("local-direct", &[]);
    world.script("service.work", "the worker wrote this");
    world.script("service.build.wait", "hold");
    let service = json!({
        "id":"service", "repo":"service", "title":"feat: service",
        "sets":["members.worker.agent.model=planned"],
        "steps":[
            {"id":"build", "persona":"engineer", "task":"## What\nbuild\n\n## Acceptance criteria\n- It is done."},
            {"id":"review", "persona":"reviewer", "task":"## What\nreview\n\n## Acceptance criteria\n- It is done.", "deps":["build"]}
        ]
    });
    let run = "sets-between-steps";
    let path = world.plan(run, &plan_of(run, vec![service]));
    world.run(&["start", &path, "--detach"]).exited(0);
    let step_sets = |world: &World, step: &str| -> Option<Vec<String>> {
        let call = world.invocations().into_iter().find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter().any(|arg| arg == "onepipeline.node=service")
                        && args
                            .iter()
                            .any(|arg| arg == &format!("onepipeline.step={step}"))
                })
        })?;
        Some(
            call["args"]
                .as_array()
                .expect("argv")
                .windows(2)
                .filter(|pair| pair[0] == "--set")
                .filter_map(|pair| pair[1].as_str().map(str::to_string))
                .collect(),
        )
    };
    world.until("the first step to dispatch", |world| {
        step_sets(world, "build").is_some()
    });
    let edited = json!({"version":3,"commands":[
        {"op":"set-run-node-sets","sets":["members.worker.agent.model=run=wide"]},
        {"op":"set-node-sets","id":"service","sets":["members.worker.agent.model=edited,node"]}
    ]});
    world
        .run_with_stdin(&["reply", run], &edited.to_string())
        .exited(0);
    world.until("both list edits to commit", |world| {
        committed(world, run)
            .iter()
            .filter(|op| op.starts_with("set-"))
            .count()
            == 2
    });
    world.release("service.build.go");
    world.until("the lifecycle node to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

    let build = step_sets(&world, "build").expect("the first step dispatched");
    assert_eq!(
        build.last().map(String::as_str),
        Some("members.worker.agent.model=planned"),
        "the running step did not launch with the plan's list: {build:?}"
    );
    assert!(
        !build
            .iter()
            .any(|set| set.ends_with("run=wide") || set.ends_with("edited,node")),
        "the running step changed its launch: {build:?}"
    );
    let review = step_sets(&world, "review")
        .unwrap_or_else(|| panic!("the next step never dispatched: {}", world.dump()));
    let run_wide = review
        .iter()
        .position(|set| set == "members.worker.agent.model=run=wide")
        .unwrap_or_else(|| panic!("the next step lost the run-wide edit: {review:?}"));
    assert_eq!(
        review.last().map(String::as_str),
        Some("members.worker.agent.model=edited,node"),
        "the next step did not end with the node's replacement: {review:?}"
    );
    assert!(run_wide < review.len() - 1, "{review:?}");
    assert!(
        !review.iter().any(|set| set.ends_with("=planned")),
        "the replaced node list still reached the next step: {review:?}"
    );
}

#[test]
fn a_run_wide_set_edit_is_replayed_when_a_driver_adopts() {
    let world = World::new("edit-sets-adopt");
    world.script("held.wait", "hold");
    let path = world.plan(
        "sets-adopted",
        &plan_of(
            "sets-adopted",
            vec![
                human("approve", &[]),
                agent("held", &[]),
                agent("build", &["approve", "held"]),
            ],
        ),
    );
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.shipped_dag_graph(),
            "--set",
            "members.monitor.agent.model=observer",
        ])
        .exited(0);
    world.until("the held node to start", |world| {
        world
            .events_of("sets-adopted", "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "held")
    });
    let edited = json!({"version":3,"commands":[
        {"op":"set-run-node-sets","sets":["members.worker.agent.model=adopted=value"]}
    ]});
    world
        .run_with_stdin(&["reply", "sets-adopted"], &edited.to_string())
        .exited(0);
    world.until("the live driver to commit the edit", |world| {
        committed(world, "sets-adopted").contains(&"set-run-node-sets".to_string())
    });
    world.release("held.go");
    world.until("the blocked driver to exit", |world| {
        world
            .run(&["status", "sets-adopted"])
            .stdout
            .contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, "sets-adopted");
    world.run(&["status", "sets-adopted"]).exited(0);
    let checkpoint = world.run_json("sets-adopted", "checkpoint.json");
    assert_eq!(
        checkpoint["state"]["run_node_sets"],
        json!(["members.worker.agent.model=adopted=value"]),
        "the usable checkpoint did not fold the edit: {checkpoint}"
    );
    assert!(
        checkpoint["coverage"]["records"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "the checkpoint covers no journal records: {checkpoint}"
    );
    world.run(&["attest", "sets-adopted", "approve"]).exited(0);
    world.run(&["adopt", "sets-adopted"]).exited(0);
    let launch = world.run_json("sets-adopted", "launch.json");
    assert!(
        launch["node_sets"].is_null(),
        "launch remains the baseline: {launch}"
    );
    assert_eq!(
        launch["dag_sets"],
        json!(["members.monitor.agent.model=observer"])
    );
    let dags: Vec<_> = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter()
                        .any(|arg| arg.as_str().is_some_and(|s| s.ends_with("dag-scope.yaml")))
                })
        })
        .collect();
    assert!(
        dags.len() >= 2,
        "start and adopt launched the dag observer: {dags:?}"
    );
    for dag in dags {
        assert!(
            dag["args"]
                .as_array()
                .expect("argv")
                .windows(2)
                .any(|pair| {
                    pair[0] == "--set" && pair[1] == "members.monitor.agent.model=observer"
                }),
            "a dag observer lost its original overrides: {dag}"
        );
    }
    let call = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=build"))
        })
        .expect("adoption dispatched build");
    assert!(
        call["args"]
            .as_array()
            .expect("argv")
            .windows(2)
            .any(|pair| {
                pair[0] == "--set" && pair[1] == "members.worker.agent.model=adopted=value"
            }),
        "the adopted dispatch lost the edit: {call}"
    );
}

#[test]
fn empty_set_replacements_clear_both_scopes_and_settled_targets_refuse() {
    let world = World::new("edit-sets-clear");
    let run = live(
        &world,
        "sets-cleared",
        vec![
            agent("done", &[]),
            agent("held", &[]),
            agent("next", &["held"]),
        ],
        &["held"],
    );
    world.until("the independent node to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "done")
    });
    for (id, expected) in [("missing", "no node"), ("done", "settled")] {
        world
            .run_with_stdin(
                &["reply", &run],
                &json!({"version":3,"commands":[{"op":"set-node-sets","id":id,"sets":["members.worker.agent.model=wrong"]}]}).to_string(),
            )
            .exited(REFUSED)
            .err_has(expected);
    }
    for commands in [
        json!([{"op":"set-run-node-sets","sets":["members.worker.agent.model=run"]},
               {"op":"set-node-sets","id":"next","sets":["members.worker.agent.model=node"]}]),
        json!([{"op":"set-node-sets","id":"next","sets":[]},
               {"op":"set-run-node-sets","sets":[]}]),
    ] {
        world
            .run_with_stdin(
                &["reply", &run],
                &json!({"version":3,"commands":commands}).to_string(),
            )
            .exited(0);
    }
    world.release("held.go");
    world.until("the cleared node to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let call = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=next"))
        })
        .expect("next was dispatched");
    assert!(
        !call["args"].as_array().expect("argv").iter().any(|arg| {
            arg.as_str()
                .is_some_and(|set| set.starts_with("members.worker.agent.model="))
        }),
        "cleared overrides reached the next dispatch: {call}"
    );
    assert_eq!(
        world.run_json(&run, "launch.json")["node_sets"],
        Value::Null
    );
}

#[test]
fn node_set_edits_refuse_nodes_without_dispatch_and_preserve_the_graph() {
    let world = World::new("edit-sets-no-dispatch");
    let mut target = agent("target", &["held"]);
    target["sets"] = json!(["members.worker.agent.model=original"]);
    let mut no_diff = agent("no-diff", &["held"]);
    no_diff["expects_no_diff"] = json!(true);
    no_diff.as_object_mut().expect("node").remove("persona");
    let run = live(
        &world,
        "sets-no-dispatch",
        vec![
            agent("held", &[]),
            target,
            human("approve", &["held"]),
            no_diff,
        ],
        &["held"],
    );
    for id in ["approve", "no-diff"] {
        world
            .run_with_stdin(
                &["reply", &run],
                &json!({"version":3,"commands":[{"op":"set-node-sets","id":id,"sets":["members.worker.agent.model=wrong"]}]}).to_string(),
            )
            .exited(REFUSED)
            .err_has(id)
            .err_has("needs an agent dispatch");
    }
    world.release("held.go");
    world.until("the target to dispatch", |world| {
        world.invocations().iter().any(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=target"))
        })
    });
    let target = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=target"))
        })
        .expect("the target dispatched");
    assert!(
        target["args"]
            .as_array()
            .expect("argv")
            .windows(2)
            .any(|pair| { pair[0] == "--set" && pair[1] == "members.worker.agent.model=original" }),
        "a rejected edit changed the target: {target}"
    );
}

#[test]
fn add_and_retry_resolve_relative_graphs_before_dispatch() {
    let world = World::new("edit-relative-add-retry");
    let relative = relative_graph(&world, "relative-node.yaml");
    world.script("slow.wait", "hold");
    world.script("retried.wait", "hold");
    let path = world.plan(
        "relative-add-retry",
        &plan_of(
            "relative-add-retry",
            vec![agent("slow", &[]), agent("retried", &[])],
        ),
    );
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.current_dir(&world.root);
    world
        .run_on(start, "start from the graph directory")
        .exited(0);
    world.until("both original nodes to start", |world| {
        ["slow", "retried"].iter().all(|id| {
            world
                .events_of("relative-add-retry", "node-dispatched")
                .iter()
                .any(|event| event["labels"]["node"] == *id)
        })
    });
    world
        .run_with_stdin(
            &["reply", "relative-add-retry"],
            &json!({"version":3,"commands":[{"op":"add","node":{
                "id":"missing", "persona":"engineer", "task":"## What\nmissing\n\n## Acceptance criteria\n- It is done.",
                "agent_graph":"./missing-node.yaml", "sets":["members.worker.agent.model=wrong"]
            }}]})
            .to_string(),
        )
        .exited(REFUSED)
        .err_has("missing")
        .err_has("missing-node.yaml");
    for command in [
        json!({"op":"add","node":{
            "id":"extra", "persona":"engineer", "task":"## What\nextra\n\n## Acceptance criteria\n- It is done.",
            "deps":["slow"], "agent_graph":relative,
            "sets":["members.worker.agent.model=added"]
        }}),
        json!({"op":"retry","id":"retried","node":{
            "id":"replacement", "persona":"engineer", "task":"## What\nretry\n\n## Acceptance criteria\n- It is done.",
            "agent_graph":relative,
            "sets":["members.worker.agent.model=retried"]
        }}),
    ] {
        world
            .run_with_stdin(
                &["reply", "relative-add-retry"],
                &json!({"version":3,"commands":[command]}).to_string(),
            )
            .exited(0);
    }
    world.release("slow.go");
    world.release("retried.go");
    let expected = world
        .root
        .join("relative-node.yaml")
        .canonicalize()
        .expect("graph resolves");
    world.until("both edited nodes to dispatch", |world| {
        ["extra", "replacement"].iter().all(|id| {
            world.invocations().iter().any(|call| {
                call["tool"] == "oneagentgraph"
                    && call["args"].as_array().is_some_and(|args| {
                        args.iter()
                            .any(|arg| arg == &format!("onepipeline.node={id}"))
                    })
            })
        })
    });
    for id in ["extra", "replacement"] {
        let call = world
            .invocations()
            .into_iter()
            .find(|call| {
                call["tool"] == "oneagentgraph"
                    && call["args"].as_array().is_some_and(|args| {
                        args.iter()
                            .any(|arg| arg == &format!("onepipeline.node={id}"))
                    })
            })
            .expect("edited node launched");
        let launched = std::path::Path::new(call["args"][1].as_str().expect("graph path"))
            .canonicalize()
            .expect("launched graph resolves");
        assert_eq!(launched, expected, "{id}: {call}");
    }
}

#[test]
fn requeue_resolves_relative_node_and_step_graph_amendments() {
    let world = World::new("edit-relative-requeue");
    let relative_node = relative_graph(&world, "relative-node.yaml");
    let relative_step = relative_graph(&world, "relative-step.yaml");
    world.repository("local-direct", &[]);
    world.script("slow.wait", "hold");
    world.script("service.work", "the worker wrote this");
    let node = json!({
        "id":"service", "repo":"service", "title":"feat: ship service", "deps":["slow"],
        "steps":[{"id":"build", "persona":"engineer", "task":"## What\nbuild\n\n## Acceptance criteria\n- It is done."}]
    });
    let path = world.plan(
        "relative-requeue",
        &plan_of("relative-requeue", vec![agent("slow", &[]), node]),
    );
    let mut start = world.cmd(&["start", &path, "--detach"]);
    start.current_dir(&world.root);
    world
        .run_on(start, "start from the graph directory")
        .exited(0);
    world.until("the slow node to start", |world| {
        world
            .events_of("relative-requeue", "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "slow")
    });
    world
        .run_with_stdin(
            &["reply", "relative-requeue"],
            &json!({"version":3,"commands":[{"op":"cancel","id":"service"}]}).to_string(),
        )
        .exited(0);
    world.until("the service to be parked", |world| {
        committed(world, "relative-requeue").contains(&"cancel".to_string())
    });
    world
        .run_with_stdin(
            &["reply", "relative-requeue"],
            &json!({"version":3,"commands":[{"op":"requeue","id":"service","amend":{
                "agent_graph":relative_node,
                "steps":[
                    {"id":"build", "persona":"engineer", "task":"## What\nbuild\n\n## Acceptance criteria\n- It is done."},
                    {"id":"review", "persona":"reviewer", "task":"## What\nreview\n\n## Acceptance criteria\n- It is done.",
                     "deps":["build"], "agent_graph":relative_step}
                ],
                "sets":["members.worker.agent.model=chosen"]
            }}]})
            .to_string(),
        )
        .exited(0);
    world.until("the requeue to commit", |world| {
        committed(world, "relative-requeue").contains(&"requeue".to_string())
    });
    let operation = operations(&world, "relative-requeue")
        .into_iter()
        .find(|op| op["kind"] == "node-requeued")
        .expect("the requeue was journalled");
    for (actual, file) in [
        (&operation["amend"]["agent_graph"], "relative-node.yaml"),
        (
            &operation["amend"]["steps"][1]["agent_graph"],
            "relative-step.yaml",
        ),
    ] {
        let actual = std::path::Path::new(actual.as_str().expect("graph reference"))
            .canonicalize()
            .expect("the journalled graph resolves");
        let expected = world
            .root
            .join(file)
            .canonicalize()
            .expect("the graph exists");
        assert_eq!(actual, expected, "{operation}");
    }
    world.release("slow.go");
    world.until("both requeued steps to dispatch", |world| {
        ["build", "review"].iter().all(|step| {
            world.invocations().iter().any(|call| {
                call["tool"] == "oneagentgraph"
                    && call["args"].as_array().is_some_and(|args| {
                        args.iter().any(|arg| arg == "onepipeline.node=service")
                            && args
                                .iter()
                                .any(|arg| arg == &format!("onepipeline.step={step}"))
                    })
            })
        })
    });
    for (step, file) in [
        ("build", "relative-node.yaml"),
        ("review", "relative-step.yaml"),
    ] {
        let call = world
            .invocations()
            .into_iter()
            .find(|call| {
                call["tool"] == "oneagentgraph"
                    && call["args"].as_array().is_some_and(|args| {
                        args.iter().any(|arg| arg == "onepipeline.node=service")
                            && args
                                .iter()
                                .any(|arg| arg == &format!("onepipeline.step={step}"))
                    })
            })
            .expect("the requeued step dispatched");
        let actual = std::path::Path::new(call["args"][1].as_str().expect("graph path"))
            .canonicalize()
            .expect("the launched graph resolves");
        let expected = world
            .root
            .join(file)
            .canonicalize()
            .expect("the graph exists");
        assert_eq!(actual, expected, "{step}: {call}");
    }
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The `edge-added` operations a run recorded, as `(from, to, target)`.
///
/// Read out of the journal rather than off the graph because this record is what
/// a replay of the run rebuilds `deps` from: a target the reconciler moved and
/// the record did not carry would leave a projected run consuming a dependency at
/// a different artifact than the executing one.
fn added_edges(world: &World, run: &str) -> Vec<(String, String, Option<String>)> {
    operations(world, run)
        .into_iter()
        .filter(|operation| operation["kind"] == "edge-added")
        .map(|operation| {
            (
                end(&operation, "from"),
                end(&operation, "to"),
                operation["target"].as_str().map(str::to_string),
            )
        })
        .collect()
}

fn removed_edges(world: &World, run: &str) -> Vec<(String, String)> {
    operations(world, run)
        .into_iter()
        .filter(|operation| operation["kind"] == "edge-removed")
        .map(|operation| (end(&operation, "from"), end(&operation, "to")))
        .collect()
}

/// One end of a recorded edge, which the record must name.
///
/// Read rather than defaulted: an edge operation missing an end is a record this
/// build could not have written, and a journey that turned it into an empty id
/// would compare two things neither of which happened.
fn end(operation: &Value, which: &str) -> String {
    operation[which]
        .as_str()
        .unwrap_or_else(|| panic!("a recorded edge names its `{which}`: {operation}"))
        .to_string()
}

fn operations(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "edit-committed")
        .into_iter()
        .flat_map(|event| {
            event["payload"]["operations"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!("an `edit-committed` carries the operations it compiled: {event}")
                })
                .clone()
        })
        .collect()
}

/// One node's reserved metadata, as the plan store holds it after the run has
/// projected its graph.
///
/// The one place the *replayed* graph reaches a reader: the writeback publishes
/// from the state this crate folds out of the journal, so a target a live edit
/// moved and replay did not is a target the board disagrees with the run about.
/// `None` is a node the board does not hold at all, which is never the same
/// answer as one it holds with no targets.
fn board_metadata(world: &World, run: &str, node: &str) -> Option<Value> {
    world
        .store_tasks(&format!("plans:{}", crate::harness::project_id(run)))
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .map(|task| task["item"]["metadata"].clone())
}

/// The targets one node consumes its deps at, as the board holds them.
fn consumes_on_the_board(world: &World, run: &str, node: &str) -> Option<Value> {
    board_metadata(world, run, node).map(|metadata| metadata["onepipeline.consumes"].clone())
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys live
// beside the other live-edit journeys in this file, for the reason the settle journey
// below states: what they exercise is the crate's own edit vocabulary, reconciler and node
// dispatch, which any change under `src/` can move, so no project edged narrower than the
// crate could honestly run them.
#[test]
fn add_reparent_and_note_are_applied_and_reported_applied() {
    let world = World::new("edit-apply");
    let run = live(&world, "applied", vec![agent("slow", &[])], &["slow"]);

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": {"id": "extra", "persona": "engineer", "task": "## What\nextra\n\n## Acceptance criteria\n- It is done.", "max_turns": 2, "branch": "topic/extra", "sets": ["members.worker.agent.model=added"]}},
                {"op": "reparent", "id": "extra", "deps": ["slow"]},
                {"op": "note", "id": "extra", "addressee": "worker",
                 "text": "the fixture moved", "deliver": "next"},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");

    assert_eq!(committed(&world, &run), vec!["add", "reparent", "note"]);
    // `deliver: next` reaches for no turn at all, and `persist` defaults on, so
    // the note is carried to the node's next dispatch — which is the disposition
    // the record has to name rather than leave to inference.
    let note = world
        .events_of(&run, "edit-committed")
        .into_iter()
        .find(|event| event["payload"]["command"]["op"] == "note")
        .expect("the note was committed");
    assert_eq!(note["payload"]["operations"][0]["reached"], "carried");
    assert!(
        world.events_of(&run, "turn-interrupted").is_empty(),
        "a node with no dispatch had its turn reached for"
    );

    world.until_store("the accepted graph edit to reach the project", |world| {
        world.store_tasks("plans:applied-board").iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "extra"
                && task["item"]["metadata"]["onepipeline.context"] == "the fixture moved"
                && task["item"]["metadata"]["onepipeline.max_turns"] == 2
                && task["item"]["metadata"]["onepipeline.sets"] == json!(["members.worker.agent.model=added"])
                && task["item"]["metadata"]["onepipeline.branch"] == "topic/extra"
                // Added while the run is driven, so claimed and not yet started.
                && task["item"]["status"]["category"] == "queued"
        })
    });
    let extra = world
        .store_tasks("plans:applied-board")
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "extra")
        .expect("the added task is in the store");
    let edges = world.store_deps(extra["id"].as_str().expect("a qualified task id"));
    assert_eq!(
        edges.len(),
        1,
        "the accepted reparent did not write its edge: {edges:?}"
    );

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let launched = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=extra"))
        })
        .expect("the added node dispatched");
    assert!(
        launched["args"]
            .as_array()
            .expect("argv")
            .windows(2)
            .any(|pair| { pair[0] == "--set" && pair[1] == "members.worker.agent.model=added" }),
        "the added node lost its overrides: {launched}"
    );

    // The note reached the dispatch it was aimed at, as its own section.
    let relayed = world
        .journal(&run)
        .into_iter()
        .rfind(|event| {
            event["labels"]["node"] == "extra"
                && event["source"] == "agentgraph"
                && event["kind"] == "turn-activity"
        })
        .expect("the added node dispatched");
    let task = relayed["payload"]["task"].as_str().expect("task prose");
    assert!(task.contains("## Planner context"), "{task}");
    assert!(task.contains("the fixture moved"), "{task}");
    assert!(task.contains("adds no acceptance criteria"), "{task}");

    world.until("settlement to reach the project", |world| {
        world.store_tasks("plans:applied-board").iter().all(|task| {
            task["item"]["status"]["category"] == "done"
                && task["item"]["metadata"]["onepipeline.settlement"].is_object()
        })
    });
}

/// Each ruling reaches the board on the item the node already has, and a retry reaches it on
/// the **same** item rather than a new one: after the `retry`, the destination holds one item
/// for the lineage, at the destination id it held before, reading the replacement's body,
/// branch and word, with `onepipeline.id` the root, `onepipeline.node` the replacement and
/// `onepipeline.supersedes` the superseded id — and no item whose `onepipeline.id` is the
/// replacement's. The cancelled-then-requeued node keeps its one item, and the dropped one
/// reads `cancelled`.
#[test]
fn retry_cancel_requeue_and_drop_are_projected_after_their_rulings() {
    let world = World::new("edit-writeback-remaining");
    let run = live(
        &world,
        "remaining",
        vec![
            agent("root", &[]),
            agent("cancelled", &["root"]),
            agent("dropped", &["root"]),
            agent("retried", &[]),
        ],
        &["root", "retried"],
    );
    let project = "plans:remaining-board";
    let item_of = |tasks: &[Value], node: &str| -> Vec<Value> {
        tasks
            .iter()
            .filter(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .cloned()
            .collect()
    };
    // The item the retried node holds before the retry, which is the one the retry has to
    // write onto.
    world.until_store("the retried node to reach the board", |world| {
        !item_of(&world.store_tasks(project), "retried").is_empty()
    });
    let held_before = item_of(&world.store_tasks(project), "retried")[0]["id"]
        .as_str()
        .expect("an item id")
        .to_owned();

    for command in [
        json!({"op": "cancel", "id": "cancelled"}),
        json!({"op": "requeue", "id": "cancelled", "amend": {"branch": "topic/resumed"}}),
        json!({"op": "drop", "id": "dropped", "dependents": "detach"}),
        json!({"op": "retry", "id": "retried", "node": {
            "id": "replacement", "persona": "engineer", "task": "## What\nRetry it.\n\n## Acceptance criteria\n- It is done.",
            "branch": "topic/replacement", "sets": ["members.worker.agent.model=retried"]
        }}),
    ] {
        world
            .run_with_stdin(&["reply", &run], &envelope(json!([command])))
            .exited(0);
    }

    world.until_store(
        "the remaining accepted edits to reach the project",
        |world| {
            let tasks = world.store_tasks(project);
            let one = |id: &str| {
                let items = item_of(&tasks, id);
                (items.len() == 1).then(|| items[0].clone())
            };
            one("cancelled").is_some_and(|task| {
                task["item"]["status"]["category"] == "queued"
                    && task["item"]["metadata"]["onepipeline.branch"] == "topic/resumed"
            }) && one("dropped")
                .is_some_and(|task| task["item"]["status"]["category"] == "cancelled")
                && one("retried").is_some_and(|task| {
                    matches!(
                        task["item"]["status"]["category"].as_str(),
                        Some("queued" | "in-progress" | "done")
                    ) && task["item"]["metadata"]["onepipeline.node"] == "replacement"
                })
        },
    );
    let tasks = world.store_tasks(project);
    let lineage = item_of(&tasks, "retried");
    assert_eq!(
        lineage.len(),
        1,
        "the lineage holds other than one item: {tasks:?}"
    );
    let lineage = &lineage[0];
    assert_eq!(
        lineage["id"],
        json!(held_before),
        "the retry was projected onto an item other than the one the node held: {lineage}"
    );
    assert_eq!(
        lineage["item"]["content"], "## What\nRetry it.\n\n## Acceptance criteria\n- It is done.",
        "{lineage}"
    );
    assert_eq!(lineage["item"]["metadata"]["onepipeline.id"], "retried");
    assert_eq!(
        lineage["item"]["metadata"]["onepipeline.node"],
        "replacement"
    );
    assert_eq!(
        lineage["item"]["metadata"]["onepipeline.supersedes"],
        json!(["retried"])
    );
    assert_eq!(
        lineage["item"]["metadata"]["onepipeline.branch"],
        "topic/replacement"
    );
    assert_eq!(
        lineage["item"]["metadata"]["onepipeline.sets"],
        json!(["members.worker.agent.model=retried"])
    );
    assert!(
        item_of(&tasks, "replacement").is_empty(),
        "the retry minted an item of its own for the replacement: {tasks:?}"
    );
    world.release("retried.go");
    world.release("root.go");
    world.until("the replacement to dispatch", |world| {
        world.invocations().iter().any(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter().any(|arg| arg == "onepipeline.node=replacement")
                })
        })
    });
    let launched = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter().any(|arg| arg == "onepipeline.node=replacement")
                })
        })
        .expect("the replacement dispatched");
    assert!(
        launched["args"]
            .as_array()
            .expect("argv")
            .windows(2)
            .any(|pair| { pair[0] == "--set" && pair[1] == "members.worker.agent.model=retried" }),
        "the retried node lost its overrides: {launched}"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A node a `retry` superseded reads as **superseded**, everywhere the run is
/// read — and a node that failed and was never retried still reads as the
/// failure it is.
///
/// The reading this replaces. A supersession takes the node out of the graph in
/// the same edit that adds its replacement, so every view built from the graph
/// lost it entirely — while the `node-settled` that failed it stayed in the
/// store, which is the only account a reader who went looking could find. On one
/// run eleven entries read `failed` and not one was a node anybody could retry;
/// three of them had had their work merged, by the replacement that superseded
/// them. The run's own monitor twice began composing a retry for work that had
/// already been redone.
///
/// So the node is reported, with what became of it, and the run still says
/// plainly which of its failures is a real one.
#[test]
fn a_node_a_retry_superseded_reads_as_superseded_and_one_that_was_not_still_reads_failed() {
    let world = World::new("edit-superseded");
    // Two nodes that fail the same way. One is retried and one is not, which is
    // the whole comparison.
    world.script("lost.fail", "1");
    world.script("kept.fail", "1");
    let run = "superseded";
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("lost", &[]), agent("kept", &[])]),
    );
    world.run(&["start", &path, "--attach"]).settled();

    // Both failed, which is the state the supersession is applied to.
    let mut failed: Vec<String> = world
        .events_of(run, "node-settled")
        .iter()
        .filter(|event| event["payload"]["status"] == "failed")
        .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
        .collect();
    failed.sort();
    assert_eq!(
        failed,
        vec!["kept".to_string(), "lost".to_string()],
        "the run did not settle two failed nodes, so there is nothing to tell apart: {}",
        world.dump()
    );

    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "retry", "id": "lost", "node": {
                "id": "lost-2", "persona": "engineer", "task": "## What\nRedo it.\n\n## Acceptance criteria\n- It is done."
            }}])),
        )
        .exited(0);
    // A fresh driver runs the replacement, so the run settles with the
    // supersession's work done and the untouched failure still standing.
    world.run(&["adopt", run]).settled();

    // The per-node view: the superseded node is named, it says what became of
    // it, and it is not one of the run's failures.
    let results = world.run(&["results", run]);
    results
        .exited(0)
        .out_has("lost                     superseded — retried as lost-2")
        .out_has("kept                     failed");
    assert!(
        !results
            .stdout
            .lines()
            .any(|line| line.trim_start().starts_with("lost ") && line.contains("failed")),
        "a node whose work was redone and whose replacement settled was reported as a \
         failure:\n{}",
        results.stdout
    );

    // The run's own report, which is what a consumer parses.
    let nodes = world.run_json(run, "result.json")["nodes"]
        .as_array()
        .expect("the run's result names its nodes")
        .clone();
    let node = |id: &str| {
        nodes
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("the run's result has no node {id:?}: {nodes:?}"))
            .clone()
    };
    assert_eq!(node("lost")["status"], json!("cancelled"), "{nodes:?}");
    assert_eq!(node("lost")["superseded_by"], json!("lost-2"), "{nodes:?}");
    assert_eq!(node("kept")["status"], json!("failed"), "{nodes:?}");
    assert!(
        node("kept").get("superseded_by").is_none(),
        "a node nothing superseded carries a replacement: {}",
        node("kept")
    );

    // And the stream a monitor reads, which is where the settlement that failed
    // the node still is and where the retry proposal came from.
    let stream = world.run(&["monitor", run, "--all"]);
    stream.exited(0);
    assert!(
        stream
            .stdout
            .lines()
            .filter(|line| line.contains("graph:lost ") && line.contains("node-settled"))
            .all(|line| line.contains("superseded, retried as lost-2")),
        "a settlement of a superseded node reads on the stream as a live failure:\n{}",
        stream.stdout
    );

    // The other half of the reading: what a planner may still retry. The node
    // whose work was redone is not offered — there is nothing left of it to ask
    // for — and the one that failed and was never retried is.
    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "retry", "id": "lost", "node": {
                "id": "lost-3", "persona": "engineer", "task": "## What\nAgain.\n\n## Acceptance criteria\n- It is done."
            }}])),
        )
        .exited(REFUSED);
    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "retry", "id": "kept", "node": {
                "id": "kept-2", "persona": "engineer", "task": "## What\nRedo it.\n\n## Acceptance criteria\n- It is done."
            }}])),
        )
        .exited(0);
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] these journeys live
// beside the other live-edit journeys in this file, for the reason the settle journey
// below states: what they exercise is the crate's own edit vocabulary, reconciler and node
// dispatch, which any change under `src/` can move, so no project edged narrower than the
// crate could honestly run them.
#[test]
fn cancel_parks_a_node_and_requeue_returns_it_to_the_frontier() {
    let world = World::new("edit-park");
    let run = live(
        &world,
        "parked",
        vec![agent("slow", &[]), agent("sweep", &["slow"])],
        &["slow"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(0);
    // Parked is a held state, not a failed one: the flag lives on the node
    // definition, so the plan of record carries it.
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });
    // A `cancel` stating no reason — every one written before the field existed —
    // still parks, and records the planner as having made it and no reason.
    assert_eq!(
        operations(&world, &run)
            .into_iter()
            .find(|operation| operation["kind"] == "node-parked"),
        Some(json!({"kind": "node-parked", "node": "sweep", "by": "planner"})),
        "a park stating no reason gained one, or lost its author"
    );
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(REFUSED)
        .err_has("already parked");

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "requeue", "id": "sweep", "amend": {"sets": ["members.absent.agent.model=wrong"]}}])),
        )
        .exited(REFUSED)
        .err_has("sweep")
        .err_has("members.absent.agent.model=wrong");

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "requeue", "id": "sweep", "amend": {"max_turns": 32, "sets": ["members.worker.agent.model=requeued"]}}])),
        )
        .exited(0);
    world.until("the requeue to commit", |world| {
        committed(world, &run).contains(&"requeue".to_string())
    });

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    let sweep = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == "sweep")
        .expect("sweep");
    assert_eq!(
        sweep["status"], "done",
        "a requeued node was not dispatched"
    );
    let call = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=sweep"))
        })
        .expect("sweep graph launched");
    assert!(
        call["args"]
            .as_array()
            .expect("argv")
            .windows(2)
            .any(|pair| { pair[0] == "--set" && pair[1] == "members.worker.agent.model=requeued" }),
        "the requeued list did not reach its dispatch: {call}"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A parked node stays parked for as long as the run lasts, and `requeue` is
/// the only way back.
///
/// `cancel` is documented as the way to idle a node, and `requeue` as what
/// resumes it — so a park the loop forgot would make `cancel` a pause wearing
/// the name of a stop, and there would be no way at all to say "stop working on
/// this". A planner who cancelled a node because they were taking the
/// deliverable over themselves would find a second execution path opened
/// against it, which is the one thing the one-path rule exists to prevent.
///
/// Both halves are asserted, because a re-dispatch has two possible causes and
/// they need different fixes: the graph the run is executing is checked for the
/// flag — that is the state *surviving the fold* — and the dispatch record is
/// checked for the node — that is the scheduler *reading* it.
#[test]
fn a_parked_node_is_never_dispatched_however_long_the_run_goes_on() {
    let world = World::new("edit-park-durable");
    // `sweep` waits on `flaky`, so it is pending rather than running when it is
    // cancelled — the state a planner reaches for `cancel` in.
    world.script("flaky.wait", "hold");
    let run = live(
        &world,
        "held-back",
        vec![agent("flaky", &[]), agent("sweep", &["flaky"])],
        &[],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });

    // Its dependency settles, which is exactly when an unparked node would be
    // dispatched — the loop starts what became ready on that same pass.
    world.release("flaky.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    // The flag lives on the node definition, so the run's own result is where a
    // park that did not survive the fold shows up.
    let result = world.run_json(&run, "result.json");
    let sweep = result["nodes"]
        .as_array()
        .expect("the result lists every node")
        .iter()
        .find(|node| node["id"] == "sweep")
        .expect("the parked node is still in the graph, not dropped");
    assert_eq!(
        sweep["status"], "parked",
        "the park did not survive the fold: {sweep}"
    );

    // And nothing dispatched it.
    let dispatched: Vec<Value> = world
        .events_of(&run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "sweep")
        .collect();
    assert!(
        dispatched.is_empty(),
        "a parked node was dispatched anyway: {dispatched:?}"
    );
}

/// The same, for a node that was **in flight** when it was cancelled.
///
/// The other half of `cancel`'s stated range, and the one a planner reaches for
/// under pressure: the node is already running, and stopping it is the point.
/// Parking a running node also settles its dispatch, so there is a second write
/// to the node's recorded state after the park — which is exactly where a park
/// could be overwritten and the node handed back to the loop as ordinary work.
#[test]
fn a_node_parked_while_it_was_running_stays_parked_and_holds_its_dependents() {
    let world = World::new("edit-park-inflight");
    // `slow` is held open so the cancel lands on a dispatch that is genuinely in
    // flight, and `keep` holds the run open past the park so the loop has every
    // chance to dispatch what it should not.
    let run = live(
        &world,
        "stopped-mid-flight",
        vec![
            agent("keep", &[]),
            agent("slow", &[]),
            agent("after", &["slow"]),
        ],
        &["slow", "keep"],
    );
    world.until("the held node to be in flight", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "slow")
    });

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "slow"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });

    world.release("slow.go");
    world.until("the parked node to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "slow")
    });
    world.release("keep.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    let result = world.run_json(&run, "result.json");
    let slow = result["nodes"]
        .as_array()
        .expect("the result lists every node")
        .iter()
        .find(|node| node["id"] == "slow")
        .expect("the parked node is still in the graph, not dropped");
    assert_eq!(
        slow["status"], "parked",
        "the park did not survive the settlement that followed it: {slow}"
    );
    // The `cancelled` its stopped dispatch settled is the park's own effect and
    // not an outcome: a park is a decision the node idles under until a manager
    // requeues or drops it, so a run holding one is waiting on that decision
    // rather than complete — unlike a park a `done` or `failed` ends, which
    // `a_settled_node_is_no_longer_parked_and_the_run_reports_itself_complete`
    // holds.
    assert_eq!(
        result["state"], "waiting",
        "a run holding a deliberately parked node reported itself complete: {result}"
    );

    let redispatched: Vec<Value> = world
        .events_of(&run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "slow")
        .collect();
    assert_eq!(
        redispatched.len(),
        1,
        "a node parked mid-flight was dispatched again: {redispatched:?}"
    );
    // And its dependent stayed behind the gate rather than being freed by the
    // park, which would be the same second execution path by another route.
    let dependents: Vec<Value> = world
        .events_of(&run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "after")
        .collect();
    assert!(
        dependents.is_empty(),
        "a parked node's dependent was dispatched: {dependents:?}"
    );
}

#[test]
fn requeue_refuses_to_rewrite_what_add_and_reparent_own() {
    let world = World::new("edit-requeue-refuse");
    let run = live(
        &world,
        "amend",
        vec![agent("slow", &[]), agent("sweep", &[])],
        &["slow", "sweep"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });

    for key in ["id", "deps"] {
        world
            .run_with_stdin(
                &["reply", &run],
                &envelope(json!([{"op": "requeue", "id": "sweep", "amend": {key: "other"}}])),
            )
            .exited(REFUSED)
            .err_has("cannot amend");
    }
    world.release("slow.go");
    world.release("sweep.go");
}

#[test]
fn retry_supersedes_a_running_node_and_redirects_its_dependents() {
    let world = World::new("edit-retry");
    let run = live(
        &world,
        "retried",
        vec![agent("flaky", &[]), agent("after", &["flaky"])],
        &["flaky"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry",
                "id": "flaky",
                "node": {"id": "flaky-2", "persona": "engineer", "task": "## What\nagain\n\n## Acceptance criteria\n- It is done."},
            }])),
        )
        .exited(0);
    world.until("the retry to commit", |world| {
        committed(world, &run).contains(&"retry".to_string())
    });
    world.release("flaky.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });

    let result = world.run_json(&run, "result.json");
    let ids: Vec<&str> = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"flaky-2"),
        "the replacement is missing: {ids:?}"
    );

    // The superseded node left the graph with the same edit that replaced it,
    // exactly as a `drop` would take it — and nothing dispatched it again. It is
    // still *reported*, because a node the run has an account of and does not
    // name at all is one a reader has to go and reconstruct: what it says is
    // that the node was replaced, and by which node.
    let superseded = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == "flaky")
        .expect("the run's result says what became of the node it superseded");
    assert_eq!(superseded["status"], "cancelled", "{superseded}");
    assert_eq!(superseded["superseded_by"], "flaky-2", "{superseded}");
    // And it is not one of the run's outstanding nodes: the graph settled
    // without it, which is the whole reason it had to leave.
    assert_eq!(result["state"], "complete", "{result}");
    let dispatched: Vec<Value> = world
        .events_of(&run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "flaky")
        .collect();
    assert_eq!(
        dispatched.len(),
        1,
        "the superseded node was dispatched again: {dispatched:?}"
    );
}

/// A node another node `consumes` can be retried, and the release target the
/// dependent stated follows the edge onto the replacement.
///
/// The deadlock this journey exists for: `consumes` is keyed by **dependency node
/// id**, a retry necessarily gives the replacement a new id, and the dependent's
/// key was left naming the superseded one — so the candidate graph failed
/// validation and the whole edit was refused. There was no order an operator
/// could get out of it in, because correcting the key first is refused for naming
/// something that is not yet a dep, and `requeue` refuses `deps` by name. A run
/// that lost a consumed node to a provider failure had to be relaunched whole.
///
/// The target is read back out of the `edit-committed` record rather than off the
/// live graph, because that record is what a replay of this run reconstructs the
/// graph from: a rekey the reconciler made and the record did not carry would
/// leave a projected run building against a different artifact than the executing
/// one.
#[test]
fn a_node_another_node_consumes_is_retried_and_its_target_follows_the_edge() {
    let world = World::new("edit-consumes");
    let mut adopt = agent("adopt", &["engine"]);
    adopt["consumes"] = json!({"engine": "crate"});
    let run = live(
        &world,
        "consumed",
        vec![agent("engine", &[]), adopt],
        &["engine"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry",
                "id": "engine",
                "node": {"id": "engine-2", "persona": "engineer", "task": "## What\nagain\n\n## Acceptance criteria\n- It is done."},
            }])),
        )
        .exited(0);
    world.until("the retry to commit", |world| {
        committed(world, &run).contains(&"retry".to_string())
    });

    let rewired: Vec<_> = added_edges(&world, &run)
        .into_iter()
        .filter(|(_, to, _)| to == "adopt")
        .collect();
    assert_eq!(
        rewired,
        vec![(
            "engine-2".to_string(),
            "adopt".to_string(),
            Some("crate".to_string())
        )],
        "the target the dependent stated did not follow the edge onto the replacement"
    );
    assert!(
        removed_edges(&world, &run).contains(&("engine".to_string(), "adopt".to_string())),
        "the superseded node's edge was not recorded as removed"
    );

    // The project stores the dependent keyed by the producer's lineage root, the
    // same stable id its stored dependency names, while the live graph above
    // follows the replacement: a stored `engine-2` key beside an `engine`
    // dependency is a plan the loader refuses.
    world.until_store(
        "the target to reach the project at the lineage root",
        |world| consumes_on_the_board(world, &run, "adopt") == Some(json!({"engine": "crate"})),
    );

    world.release("engine.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    let ids: Vec<&str> = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"engine-2") && ids.contains(&"adopt"),
        "the replacement and its dependent did not both settle: {ids:?}"
    );
}

/// A replacement that states no dependencies of its own inherits the superseded
/// node's — and inherits the targets it consumes them at on the same condition —
/// while one that states its own is answered with what it stated.
///
/// The half the rewiring journey above cannot show: there the superseded node had
/// no dependencies of its own, so nothing was inherited. Here the node being
/// retried is the *consumer*, and what has to survive the supersession is the
/// pair of targets its plan stated. Both halves in one run, because the
/// distinction between them is that the inheritance is a default rather than an
/// override, and one retry alone cannot show a default being overridden.
#[test]
fn a_replacement_inherits_the_targets_it_inherits_deps_with_or_states_its_own() {
    let world = World::new("edit-consumes-inherit");
    let mut build = agent("build", &["engine", "packager"]);
    build["consumes"] = json!({"engine": "crate", "packager": "wheel"});
    let run = live(
        &world,
        "inherited",
        vec![agent("engine", &[]), agent("packager", &[]), build],
        &["build"],
    );
    world.until("the consuming node to be in flight", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "build")
    });
    // The replacement is held too, so the second retry below has a live node to
    // supersede rather than one that has already settled.
    world.script("build-2.wait", "hold");

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry",
                "id": "build",
                "node": {"id": "build-2", "persona": "engineer", "task": "## What\nagain\n\n## Acceptance criteria\n- It is done."},
            }])),
        )
        .exited(0);
    world.until("the retry to commit", |world| {
        committed(world, &run).contains(&"retry".to_string())
    });

    let inherited: Vec<_> = added_edges(&world, &run)
        .into_iter()
        .filter(|(_, to, _)| to == "build-2")
        .collect();
    assert_eq!(
        inherited,
        vec![
            (
                "engine".to_string(),
                "build-2".to_string(),
                Some("crate".to_string())
            ),
            (
                "packager".to_string(),
                "build-2".to_string(),
                Some("wheel".to_string())
            ),
        ],
        "the replacement did not inherit the targets it inherited its deps with"
    );

    // And a replacement that states its own deps and targets is answered with
    // what it stated: `packager` at a different target than the plan named, and
    // `engine` not consumed at all.
    world.until("the replacement to be in flight", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "build-2")
    });
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry",
                "id": "build-2",
                "node": {
                    "id": "build-3",
                    "persona": "engineer",
                    "task": "## What\nonce more\n\n## Acceptance criteria\n- It is done.",
                    "deps": ["packager"],
                    "consumes": {"packager": "crate"},
                },
            }])),
        )
        .exited(0);
    world.until("the second retry to commit", |world| {
        committed(world, &run).len() == 2
    });

    let stated: Vec<_> = added_edges(&world, &run)
        .into_iter()
        .filter(|(_, to, _)| to == "build-3")
        .collect();
    assert_eq!(
        stated,
        vec![(
            "packager".to_string(),
            "build-3".to_string(),
            Some("crate".to_string())
        )],
        "the replacement was answered with the superseded node's targets over its own"
    );

    world.release("build.go");
    world.release("build-2.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
}

/// A `reparent` may state the release target of each dependency it leaves the node
/// with: a stated one is recorded on its edge and on the `reparent` record, a retained
/// dependency it names none for keeps the target it had, one it does name takes the new
/// target, and a `consumes` key naming a dependency outside the result is refused with
/// nothing applied.
#[test]
fn a_reparent_states_the_targets_of_its_new_dependencies_and_keeps_the_retained_ones() {
    let world = World::new("edit-reparent-consumes");
    let mut ship = agent("ship", &["slow", "packager"]);
    ship["consumes"] = json!({"slow": "crate", "packager": "wheel"});
    let run = live(
        &world,
        "retargeted",
        vec![
            agent("slow", &[]),
            agent("packager", &[]),
            agent("repair", &[]),
            ship,
        ],
        &["slow", "packager", "repair"],
    );

    let ship_now = |world: &World| {
        world.run(&["status", &run, "--json"]).json()["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["id"] == "ship").cloned())
            .expect("ship is on the run")
    };
    let before = ship_now(&world);
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "reparent", "id": "ship", "deps": ["packager", "repair"],
                 "consumes": {"slow": "crate"}},
            ])),
        )
        .exited(REFUSED)
        .err_has("`consumes` names 'slow', which is not one of the dependencies");
    assert!(
        committed(&world, &run).is_empty(),
        "a refused reparent committed"
    );
    assert_eq!(
        ship_now(&world),
        before,
        "a refused reparent changed the node"
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "reparent", "id": "ship", "deps": ["packager", "repair"],
                 "consumes": {"repair": "crate"}},
            ])),
        )
        .exited(0);
    world.until("the reparent to commit", |world| {
        committed(world, &run) == vec!["reparent".to_string()]
    });
    let added = added_edges(&world, &run);
    assert!(
        added.contains(&("repair".into(), "ship".into(), Some("crate".into()))),
        "the stated target is not on the new edge: {added:?}"
    );
    assert!(
        added.contains(&("packager".into(), "ship".into(), Some("wheel".into()))),
        "the retained dep's target did not survive the reparent: {added:?}"
    );
    let reparented = operations(&world, &run)
        .into_iter()
        .find(|operation| operation["kind"] == "reparent")
        .expect("the reparent is on the record");
    assert_eq!(
        reparented["consumes"],
        json!({"packager": "wheel", "repair": "crate"}),
        "{reparented}"
    );
    world.until_store("the reparent to reach the project", |world| {
        consumes_on_the_board(world, &run, "ship")
            == Some(json!({"packager": "wheel", "repair": "crate"}))
    });

    // A target stated for a retained dependency replaces the one its edge had, and
    // the other retained one's stands.
    let overridden = json!({"packager": "sdist", "repair": "crate"});
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "reparent", "id": "ship", "deps": ["packager", "repair"],
                 "consumes": {"packager": "sdist"}},
            ])),
        )
        .exited(0);
    world.until("the second reparent to commit", |world| {
        committed(world, &run).len() == 2
    });
    let last = operations(&world, &run)
        .into_iter()
        .rfind(|operation| operation["kind"] == "reparent")
        .expect("the second reparent is on the record");
    assert_eq!(last["consumes"], overridden, "{last}");
    world.until_store("the replaced target to reach the project", |world| {
        consumes_on_the_board(world, &run, "ship").as_ref() == Some(&overridden)
    });
}

/// `engine` releases `crate` and names no default target, so a `published` consumer
/// of it has to say which target it waits on.
fn releasing_crate_with_no_default(script: &str) -> String {
    format!(
        "version: 1\n\
         repositories:\n\
         \x20 - match: {{host: github.com, owner: owner, name: engine}}\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {script}, timeout_seconds: 30}}\n\
         default:\n\x20 adoption: fast\n"
    )
}

/// A held release consumer reparented onto a repair producer in another repository:
/// stating no target for it is refused as onevcs refuses a wait that can never
/// complete, with nothing applied, and stating one applies and the node then waits
/// on that target's release.
#[test]
fn a_held_consumer_reparented_onto_a_producer_waits_on_the_target_it_names() {
    let world = World::new("edit-reparent-release");
    world.write_graphs();
    // Published straight to its base, so the producer settles `done` and what holds
    // the consumer is the release alone.
    world.repository("local-direct", &[]);
    let engine = world.extra_repository("engine");
    let (script, _no_release) = world.probe_in(&engine, "engine");
    world.releases(&releasing_crate_with_no_default(&script));
    world.script("engine.work", "the repair\n");
    let mut producer = lifecycle("engine", &[]);
    producer["repo"] = json!("engine");
    let mut held = lifecycle("held", &["gate"]);
    held["adoption"] = json!("published");
    let run = live(
        &world,
        "repaired",
        vec![producer, agent("gate", &[]), held],
        &["gate"],
    );

    let before = world.run(&["status", &run, "--json"]).json();
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "reparent", "id": "held", "deps": ["gate", "engine"]},
            ])),
        )
        .exited(REFUSED)
        .err_has("onevcs: node 'held': `adoption`: dependency 'engine': published-no-target");
    assert!(
        committed(&world, &run).is_empty(),
        "a refused reparent committed"
    );
    assert_eq!(
        world.run(&["status", &run, "--json"]).json()["nodes"],
        before["nodes"],
        "a refused reparent changed the run"
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "reparent", "id": "held", "deps": ["gate", "engine"],
                 "consumes": {"engine": "crate"}},
            ])),
        )
        .exited(0)
        .err_lacks("onevcs:");
    world.until("the reparent to commit", |world| {
        committed(world, &run) == vec!["reparent".to_string()]
    });

    world.release("gate.go");
    world.until("the held node to wait on the crate release", |world| {
        crate::harness::awaiting(world, &run, "held")
            .first()
            .is_some_and(|entry| entry["target"] == "crate")
    });
    let entries = crate::harness::awaiting(&world, &run, "held");
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["identity"], json!("github.com/owner/engine"));
    assert!(
        !world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "held"),
        "the held node was dispatched with its producer unreleased"
    );
}

/// An `add` states its own targets, and a `reparent` keeps the ones whose dep
/// survives and drops the one whose dep it discarded.
///
/// The reparent is the assertion that carries: `validate_node` refuses a
/// `consumes` key that is not a dep, so an edit that discarded the dep and kept
/// the key would be refused outright — and the run would still be waiting on the
/// node it was reparented away from.
#[test]
fn an_add_and_a_reparent_carry_the_targets_of_the_edges_they_move() {
    let world = World::new("edit-consumes-edges");
    let mut ship = agent("ship", &["slow", "packager"]);
    ship["consumes"] = json!({"slow": "crate", "packager": "wheel"});
    let run = live(
        &world,
        "moved",
        vec![
            agent("slow", &[]),
            agent("packager", &[]),
            agent("docs", &[]),
            ship,
        ],
        &["slow"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": {"id": "extra", "persona": "engineer", "task": "## What\nextra\n\n## Acceptance criteria\n- It is done.", "deps": ["packager"], "consumes": {"packager": "crate"}}},
                {"op": "reparent", "id": "ship", "deps": ["packager", "docs"]},
            ])),
        )
        .exited(0);
    world.until("both edits to commit", |world| {
        committed(world, &run) == vec!["add".to_string(), "reparent".to_string()]
    });

    let added = added_edges(&world, &run);
    assert!(
        added.contains(&(
            "packager".to_string(),
            "extra".to_string(),
            Some("crate".to_string())
        )),
        "the added node's own target is not on the edge it added: {added:?}"
    );
    assert!(
        added.contains(&(
            "packager".to_string(),
            "ship".to_string(),
            Some("wheel".to_string())
        )),
        "the surviving dep's target did not survive the reparent: {added:?}"
    );
    assert!(
        added.contains(&("docs".to_string(), "ship".to_string(), None)),
        "a dep the plan states no target for was given one: {added:?}"
    );
    assert!(
        !added
            .iter()
            .any(|(from, to, _)| from == "slow" && to == "ship"),
        "the discarded dep's edge was re-added: {added:?}"
    );
    assert!(
        removed_edges(&world, &run).contains(&("slow".to_string(), "ship".to_string())),
        "the discarded dep's edge was not recorded as removed"
    );

    // The graph the run projects out of those records agrees: the discarded
    // dep's target is gone and the survivor's is untouched, and the added node
    // carries what it stated.
    world.until_store("both edits to reach the project", |world| {
        consumes_on_the_board(world, &run, "ship") == Some(json!({"packager": "wheel"}))
            && consumes_on_the_board(world, &run, "extra") == Some(json!({"packager": "crate"}))
    });

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
}

/// Detaching takes the dependency away, so the dependent's target for it goes
/// with the edge — there is nothing left for one to name.
#[test]
fn a_detaching_drop_takes_its_dependents_target_with_the_edge() {
    let world = World::new("edit-consumes-drop");
    let mut dependent = agent("dependent", &["victim"]);
    dependent["consumes"] = json!({"victim": "crate"});
    let run = live(
        &world,
        "detached",
        vec![agent("slow", &[]), agent("victim", &[]), dependent],
        &["slow", "victim"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "drop", "id": "victim", "dependents": "detach"}])),
        )
        .exited(0);
    world.until("the drop to commit", |world| {
        committed(world, &run).contains(&"drop".to_string())
    });

    assert!(
        removed_edges(&world, &run).contains(&("victim".to_string(), "dependent".to_string())),
        "the dropped dependency's edge was not recorded as removed"
    );
    assert!(
        added_edges(&world, &run).is_empty(),
        "a detaching drop re-added an edge, and with it a target"
    );

    // And the projected graph holds the dependent with no target at all — which
    // is a different answer from not holding it, so the board is asked for the
    // node first and for its targets second.
    world.until_store("the detach to reach the project", |world| {
        board_metadata(world, &run, "dependent")
            .is_some_and(|metadata| metadata["onepipeline.consumes"].is_null())
    });

    world.release("slow.go");
    world.release("victim.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    let ids: Vec<&str> = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert!(
        !ids.contains(&"victim"),
        "the dropped node survived: {ids:?}"
    );
    assert!(
        ids.contains(&"dependent"),
        "the node that consumed it was dropped too: {ids:?}"
    );
    assert_eq!(result["state"], "complete", "{result}");
}

#[test]
fn a_retry_may_name_only_one_branch() {
    let world = World::new("edit-branch");
    world.repository("local-direct", &[]);
    let run = live(
        &world,
        "branchy",
        vec![lifecycle("service", &[])],
        &["service"],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry",
                "id": "service",
                "node": {
                    "id": "service-2",
                    "repo": "owner/service",
                    "persona": "engineer",
                    "task": "## What\nagain\n\n## Acceptance criteria\n- again is done",
                    "branch": "pinned",
                    "resume": {"branch": "preserved"},
                },
            }])),
        )
        .exited(REFUSED)
        .err_has("only one branch");

    world.release("service.go");
}
/// A planner who writes a review bar into an edit is told where it goes.
///
/// Both halves of the retired field's story reach this crate through the
/// channel: an `add` carrying it never parses into a command at all, and a
/// `requeue` carrying it parses and is refused by the reconciler. Neither may
/// answer with the schema's bare `unknown field`, because a planner reading that
/// learns only that the field is gone.
#[test]
fn an_edit_carrying_the_retired_bar_is_refused_by_name_at_both_boundaries() {
    let world = World::new("edit-donewhen");
    let run = live(
        &world,
        "retired",
        vec![agent("slow", &[]), agent("sweep", &["slow"])],
        &["slow"],
    );

    let refusal = world.run_with_stdin(
        &["reply", &run],
        &envelope(json!([{"op": "add", "node": {
            "id": "extra", "persona": "engineer", "task": "## What\nextra\n\n## Acceptance criteria\n- extra is done",
            "done_when": "the gate is green"}}])),
    );
    refusal
        .exited(REFUSED)
        .err_has("`done_when` is no longer a plan field")
        .err_has("`## Acceptance criteria` section of its own task")
        .err_has("under `user.done_when`");

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(
                json!([{"op": "requeue", "id": "sweep", "amend": {"done_when": "the gate is green"}}]),
            ),
        )
        .exited(REFUSED)
        .err_has("`done_when` is no longer a plan field");

    world.release("slow.go");
}

/// A planner who asks a node to verify via CI is told what already watches the
/// checks.
///
/// The second retired field, on the boundary a planner actually reaches it
/// through: a publication that failed its checks routes the failure back as
/// work, and "verify via CI this time" is the amendment that invites. An `add`
/// carrying it never parses into a command at all, so the envelope reader is
/// what has to name the field.
#[test]
fn an_added_node_asking_to_verify_via_ci_is_refused_by_name_at_the_envelope() {
    let world = World::new("edit-verifyci-add");
    // Registered, so the retired field is the only thing wrong with the node
    // below rather than a repository nobody declared.
    world.repository("local-direct", &[]);
    let run = live(&world, "ciadd", vec![agent("slow", &[])], &["slow"]);

    let mut node = lifecycle("extra", &[]);
    node["verify_via_ci"] = json!(true);
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "add", "node": node}])),
        )
        .exited(REFUSED)
        .err_has("'extra': `verify_via_ci` is no longer a plan field")
        .err_has("`merge_policy` is `change-auto`")
        .err_has("`checks-failed`")
        .err_lacks("unknown field");

    world.release("slow.go");
}

/// The same field on the other way in, and the likelier one: the node whose
/// publication failed is already in the graph, so a planner recovering it amends
/// that node rather than writing a new one.
///
/// A `requeue` parses — the amendment is a free-form mapping merged onto the
/// node — so nothing upstream refuses it and the reconciler is what has to.
#[test]
fn a_requeue_amending_a_node_to_verify_via_ci_is_refused_by_name_at_the_reconciler() {
    let world = World::new("edit-verifyci-requeue");
    world.repository("local-direct", &[]);
    let run = live(
        &world,
        "cirequeue",
        vec![agent("slow", &[]), lifecycle("publish", &["slow"])],
        &["slow"],
    );

    // Parked first, because a requeue is what returns a parked node to the
    // frontier: against a node nothing has cancelled it is refused with `is not
    // parked`, and the amendment would never be looked at.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "publish"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(
                json!([{"op": "requeue", "id": "publish", "amend": {"verify_via_ci": true}}]),
            ),
        )
        .exited(REFUSED)
        .err_has("requeue: node 'publish': `verify_via_ci` is no longer a plan field")
        .err_has("`merge_policy` is `change-auto`")
        .err_has("`checks-unsettled`")
        .err_lacks("unknown field");

    world.release("slow.go");
}

/// A title `onevcs` will not commit under is refused wherever it enters.
///
/// The project is one way in and the channel is the other — and the channel
/// has three ways to write a publication subject: `add` states one outright, a
/// `retry` replacement carries one for the node superseding the failure, and a
/// `requeue` amendment writes one onto a node already in the graph. All three
/// reach the same check, which matters most for the latter two: they are what a
/// planner writes *after* a publication failed, so refusing them here is what
/// stops the same title being recomputed and refused identically.
#[test]
fn an_edit_writing_an_unpublishable_title_is_refused_with_the_limit_it_broke() {
    let world = World::new("edit-longtitle");
    let run = live(
        &world,
        "edittitle",
        vec![agent("slow", &[]), agent("sweep", &["slow"])],
        &["slow"],
    );

    let over = "t".repeat(SUBJECT_LIMIT + 1);
    let refuses = |command: Value, node: &str| {
        world
            .run_with_stdin(&["reply", &run], &envelope(json!([command])))
            .exited(REFUSED)
            .err_has(&format!("node '{node}'"))
            .err_has(&format!("{} characters", SUBJECT_LIMIT + 1))
            .err_has(&format!("{SUBJECT_LIMIT}-character limit"));
    };

    refuses(
        json!({"op": "add", "node": {
            "id": "publish", "persona": "engineer", "task": "## What\npublish\n\n## Acceptance criteria\n- publish is done",
            "repo": "service", "title": &over}}),
        "publish",
    );

    refuses(
        json!({"op": "retry", "id": "slow", "node": {
            "id": "slow-2", "persona": "engineer", "task": "## What\nagain\n\n## Acceptance criteria\n- again is done",
            "repo": "service", "title": &over}}),
        "slow-2",
    );

    // A node has to be off the frontier before it can be requeued, so the park
    // is the setup rather than the subject — it is the one edit here that lands.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "sweep"}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });
    refuses(
        json!({"op": "requeue", "id": "sweep",
            "amend": {"repo": "service", "title": &over}}),
        "sweep",
    );

    assert_eq!(
        committed(&world, &run),
        vec!["cancel".to_string()],
        "a refused edit reached the graph"
    );

    world.release("slow.go");
}

#[test]
fn drop_requires_a_dependents_fate_and_detach_keeps_them() {
    let world = World::new("edit-drop");
    let run = live(
        &world,
        "dropped",
        vec![
            agent("slow", &[]),
            agent("victim", &[]),
            agent("dependent", &["victim"]),
        ],
        &["slow", "victim"],
    );

    // `dependents` is required, so an envelope without it never reaches the
    // reconciler.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "drop", "id": "victim"}])),
        )
        .exited(REFUSED);

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "drop", "id": "victim", "dependents": "detach"}])),
        )
        .exited(0);
    world.until("the drop to commit", |world| {
        committed(world, &run).contains(&"drop".to_string())
    });

    // A detached dependent still names the node the drop removed, and a
    // dependency that is no longer in the graph holds nothing: the hold that had
    // named `victim` clears while `victim` is still being held open, so what
    // released the dependent was the edit rather than the run moving on.
    world.until(
        "the dependent's hold on the dropped node to clear",
        |world| {
            world
                .events_of(&run, "node-unheld")
                .iter()
                .filter(|event| event["labels"]["node"] == "dependent")
                .any(|event| {
                    event["payload"]["released"]
                        .as_array()
                        .is_some_and(|released| {
                            released
                                .iter()
                                .any(|reason| reason["blocking"] == json!(["victim"]))
                        })
                })
        },
    );
    let restated: Vec<Value> = world
        .events_of(&run, "node-held")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "dependent")
        .filter(|event| {
            event["payload"]["reasons"]
                .as_array()
                .is_some_and(|reasons| reasons.iter().any(|reason| reason["blocking"] != json!([])))
        })
        .collect();
    assert_eq!(
        restated.len(),
        1,
        "the dependent was held again for a node the drop had removed: {restated:?}"
    );

    world.release("slow.go");
    world.release("victim.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    let ids: Vec<&str> = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert!(
        !ids.contains(&"victim"),
        "the dropped node survived: {ids:?}"
    );
    assert!(
        ids.contains(&"dependent"),
        "detach removed the dependent too"
    );
}

#[test]
fn drop_refuses_to_remove_the_last_unresolved_publication_anchor() {
    let world = World::new("edit-anchor");
    world.repository("local-direct", &[]);
    // Two lifecycle nodes on one repository: the second is stacked on the
    // first, so the first is what carries both of them to publication.
    let mut stacked = lifecycle("stacked", &["anchor"]);
    stacked["id"] = json!("stacked");
    let run = live(
        &world,
        "anchored",
        vec![agent("slow", &[]), lifecycle("anchor", &[]), stacked],
        &["slow", "anchor"],
    );

    // Dropping it would leave work for that repository with nothing left to
    // publish it — the stack would build on a branch that never lands.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "drop", "id": "anchor", "dependents": "detach"}])),
        )
        .exited(REFUSED)
        .err_has("publication anchor");

    world.release("slow.go");
    world.release("anchor.go");
}
#[test]
fn complete_is_journalled_without_touching_the_graph() {
    let world = World::new("edit-complete");
    let run = live(&world, "completed", vec![agent("slow", &[])], &["slow"]);

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "complete", "reason": "publication verified"}])),
        )
        .exited(0);
    let requested = world.events_of(&run, "completion-requested");
    assert_eq!(requested.len(), 1, "{requested:?}");
    assert_eq!(requested[0]["payload"]["reason"], "publication verified");
    world.release("slow.go");
}

#[test]
fn every_ops_refusal_case_is_answered_with_its_reason_and_exit_two() {
    let world = World::new("edit-refusals");
    let run = live(
        &world,
        "refusals",
        vec![agent("running", &[]), agent("pending", &["running"])],
        &["running"],
    );

    let cases: &[(&str, Value, &str)] = &[
        (
            "add over an existing id",
            json!([{"op": "add", "node": {"id": "running", "persona": "e", "task": "t\n\n## Acceptance criteria\n- It is done."}}]),
            "already exists",
        ),
        (
            "add with a dangling dependency",
            json!([{"op": "add", "node": {"id": "new", "persona": "e", "task": "t\n\n## Acceptance criteria\n- It is done.", "deps": ["nowhere"]}}]),
            "not in the plan",
        ),
        (
            "reparent a started node",
            json!([{"op": "reparent", "id": "running", "deps": []}]),
            "already started",
        ),
        (
            "reparent an unknown node",
            json!([{"op": "reparent", "id": "ghost", "deps": []}]),
            "no node 'ghost'",
        ),
        (
            "retry a node that is not running, failed, or cancelled",
            json!([{"op": "retry", "id": "pending", "node": {"id": "p2", "persona": "e", "task": "t\n\n## Acceptance criteria\n- It is done."}}]),
            "not running, failed, or cancelled",
        ),
        (
            "retry onto an id that already exists",
            json!([{"op": "retry", "id": "running", "node": {"id": "pending", "persona": "e", "task": "t\n\n## Acceptance criteria\n- It is done."}}]),
            "must be new",
        ),
        (
            "cancel an unknown node",
            json!([{"op": "cancel", "id": "ghost"}]),
            "no node 'ghost'",
        ),
        (
            "requeue a node that is not parked",
            json!([{"op": "requeue", "id": "pending"}]),
            "not parked",
        ),
        (
            "attest something that is not a waiting human action",
            json!([{"op": "attest", "ref": "running"}]),
            "not a ready, waiting human action",
        ),
        (
            "a note to an unknown node",
            json!([{"op": "note", "id": "ghost", "addressee": "worker", "text": "hello"}]),
            "no node 'ghost'",
        ),
        (
            "a note whose two fields leave it nowhere to go",
            json!([{"op": "note", "id": "pending", "addressee": "worker", "text": "hello",
                    "deliver": "next", "persist": false}]),
            "reaches nobody whatever the run does",
        ),
        (
            "drop the node an edit would leave in a cycle",
            json!([{"op": "reparent", "id": "pending", "deps": ["pending"]}]),
            "depends on itself",
        ),
    ];

    for (what, commands, expected) in cases {
        let run_result = world.run_with_stdin(&["reply", &run], &envelope(commands.clone()));
        run_result.exited(REFUSED);
        assert!(
            run_result.stderr.contains(expected),
            "{what}: {:?} lacks {expected:?}",
            run_result.stderr
        );
    }
    // Nothing was applied: a refused edit never reaches the graph.
    assert!(committed(&world, &run).is_empty());
    world.release("running.go");
}

/// An edit needs no live round, because there is no round: what decides where it
/// is applied is whether anything holds the run's ownership lock.
#[test]
fn an_edit_to_a_run_no_loop_is_driving_is_applied_under_the_lock() {
    let world = World::new("edit-undriven");
    let path = world.plan(
        "undrivengraph",
        &plan_of("undrivengraph", vec![human("approve", &[])]),
    );
    world.run(&["start", &path, "--attach"]).exited(0);

    world
        .run_with_stdin(
            &["reply", "undrivengraph"],
            &envelope(json!([{"op": "add", "node": {"id": "late", "persona": "e", "task": "t\n\n## Acceptance criteria\n- It is done."}}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    assert!(
        committed(&world, "undrivengraph").contains(&"add".to_string()),
        "the edit was not committed: {:?}",
        world.kinds("undrivengraph")
    );
    // The record this writer leaves names what it committed, exactly as the
    // reconciler's does: a reader keys on the operation kinds without knowing
    // which of the two writers judged the envelope.
    let record = world
        .events_of("undrivengraph", "edit-committed")
        .into_iter()
        .find(|event| event["payload"]["command"]["op"] == "add")
        .expect("the add was committed");
    assert_eq!(
        record["payload"]["operation_kinds"],
        json!(["node-added"]),
        "the single writer's record does not name what it committed: {record}"
    );

    world
        .run_with_stdin(
            &["reply", "undrivengraph"],
            &envelope(json!([{"op": "complete", "reason": "nothing left to do"}])),
        )
        .exited(0);
}

#[test]
fn a_rejected_edit_is_surfaced_as_a_proposal_rather_than_silently_dropped() {
    let world = World::new("edit-surfaced");
    let run = live(&world, "rejected", vec![agent("slow", &[])], &["slow"]);

    // llmlint: ignore-block[tests_mirror_real_usage] this deliberately writes the
    // durable queue rather than going through `reply`, because the case under test is
    // the one a user *cannot* type: an edit that passed submission and then lost a race
    // to the frontier it was validated against. Through the front door the submission
    // check would reject it first, and the reconciler's own rejection path — which is
    // what surfaces the proposal and writes `edit-rejected` — would never run.
    let queue = world.run_file(&run, "channel/commands.jsonl");
    std::fs::write(
        &queue,
        format!(
            "{}\n",
            json!({"id": 0, "commands": [{"op": "cancel", "id": "nowhere"}]})
        ),
    )
    .expect("the command is queued");

    // llmlint: ignore-end[tests_mirror_real_usage]
    world.until("the reconciler to reject it", |world| {
        !world.events_of(&run, "edit-rejected").is_empty()
    });
    let rejected = world.events_of(&run, "edit-rejected");
    assert!(
        rejected[0]["payload"]["reason"]
            .as_str()
            .expect("a reason")
            .contains("no node"),
        "{rejected:?}"
    );

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let surfaced = world.events_of(&run, "planner-surface-queued");
    assert!(
        surfaced.iter().any(|event| event["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("reconciler: rejected"))),
        "no rejection surfaced: {surfaced:?}"
    );
}

#[test]
fn edits_accepted_but_not_reconciled_in_time_are_reported_queued() {
    let world = World::new("edit-queued");
    let run = live(&world, "queued", vec![agent("slow", &[])], &["slow"]);

    // The reconciler drains the queue on every pass, so to observe the queued
    // verdict the wait has to expire first.
    let mut command = world.cmd(&["reply", &run]);
    command.env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "1");
    let cursor = world.run_file(&run, "channel/commands-cursor.json");
    // llmlint: ignore-block[tests_mirror_real_usage] advancing the reconciler's cursor
    // past this reply is how a reader-starved queue is arranged on purpose. The exit-1
    // verdict exists for a reconciler that did not get to the command in time, and there
    // is no invocation a planner can type that guarantees that timing.
    std::fs::write(&cursor, "99").expect("the cursor is advanced");

    // llmlint: ignore-end[tests_mirror_real_usage]
    let reply = world.run_with_stdin_on(
        command,
        &envelope(json!([
            {"op": "note", "id": "slow", "addressee": "worker", "text": "a note",
             "deliver": "next"}
        ])),
    );
    // Exit 0: the envelope was **accepted**, and this verb's non-zero statuses
    // are refusals to correct. What is left to happen is a reconciler, which the
    // receipt says and the reply says again on stderr.
    reply
        .exited(0)
        .out_has("\"queued\"")
        .err_has("not to be sent again");

    world.release("slow.go");
}

/// The reason `docs/contract-divergences.md` entry 57 names for one of its
/// fixtures, read out of the entry itself.
///
/// The entry's block is the source for what this build carries beyond the
/// contract, and `tests/contract.rs` holds the *types* against it. This reads the
/// same block so the journey holds the **record a run actually wrote** against it
/// too: a word only a test knows is a word the divergence record could stop
/// naming without anything saying so.
fn from_entry_57(field: &str) -> Value {
    let record = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
    )
    .expect("the divergence record reads");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with("57."))
        .expect("the divergence record still carries entry 57");
    let block = entry
        .split("```json")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("entry 57 carries the json block this journey drives");
    let block: Value = serde_json::from_str(block).expect("entry 57's block is JSON");
    block[field].clone()
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what this journey
// exercises is the crate's own edit vocabulary, reconciler and projection, which any
// change under `src/` can move, so a narrower project could not honestly run it.
/// A run holding nodes a live edit created **projects**, and each of them reaches
/// the board under its own id.
///
/// A node an `add` or a `retry` introduces carries no title unless the envelope
/// names one — deliberately, for the reason `graph::check_declared_version`
/// records — and a copy is one write of every item it carries, so an item a
/// destination refuses for having no title is every item of that copy missing. A
/// `retry`'s replacement is written onto the superseded node's item (entry 80 of
/// `docs/contract-divergences.md`), so the id it reaches the board under is its
/// lineage root's, and that is the title it gets.
#[test]
fn nodes_a_live_edit_added_reach_the_board_titled_by_their_own_ids() {
    let world = World::new("edit-untitled");
    let mut titled = agent("titled", &[]);
    titled["title"] = json!("feat: the node the plan titled");
    let run = live(
        &world,
        "untitled",
        vec![agent("slow", &[]), titled],
        &["slow"],
    );

    // Three of them, as a live edit produces them: an `add` naming no title at
    // all, an `add` naming a blank one, and the replacement a `retry` of the held
    // node clones.
    let added = |id: &str, title: Option<&str>| {
        let mut node = json!({"id": id, "persona": "engineer", "task": format!("## What\nDo {id}.\n\n## Acceptance criteria\n- {id} is done.")});
        if let Some(title) = title {
            node["title"] = json!(title);
        }
        json!({"op": "add", "node": node})
    };
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                added("no-title", None),
                added("blank-title", Some("   ")),
                {"op": "retry", "id": "slow",
                 "node": {"id": "slow-again", "persona": "engineer", "task": "## What\nDo slow again.\n\n## Acceptance criteria\n- It is done."}},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");

    // Each item's title and the lineage head it carries, by the lineage root it is
    // keyed under.
    let board = |world: &World| -> BTreeMap<String, (String, String)> {
        world
            .store_tasks(&format!("plans:{}", crate::harness::project_id(&run)))
            .into_iter()
            .filter_map(|task| {
                Some((
                    task["item"]["metadata"]["onepipeline.id"]
                        .as_str()?
                        .to_owned(),
                    (
                        task["item"]["title"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        task["item"]["metadata"]["onepipeline.node"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                ))
            })
            .collect()
    };
    // Every node the assertions below read, since each lineage lands by the attempt that
    // carries its own change rather than all of them in one copy.
    let projected = |world: &World| {
        let board = board(world);
        board
            .get("slow")
            .is_some_and(|(_, head)| head == "slow-again")
            && ["no-title", "blank-title", "titled"]
                .iter()
                .all(|id| board.contains_key(*id))
    };
    world.until_store("the edited graph to reach the project", projected);

    // The untitled three are on the board under their own ids — the replacement under
    // its root's, on the item the retry rewrote — and the title the plan gave the fourth
    // is untouched.
    let titles = |world: &World, id: &str| {
        board(world)
            .get(id)
            .map(|(title, _)| title.clone())
            .unwrap_or_else(|| panic!("{id} never reached the board: {:?}", board(world)))
    };
    for id in ["no-title", "blank-title", "slow"] {
        assert_eq!(
            titles(&world, id),
            id,
            "a node a live edit created reached the board with no label a destination \
             requiring one would take"
        );
    }
    assert_eq!(titles(&world, "titled"), "feat: the node the plan titled");
    assert!(
        !board(&world).contains_key("slow-again"),
        "the retry minted an item of its own for the replacement: {:?}",
        board(&world)
    );

    // And the projection the incident was about: after the run settles, **every**
    // node its own record holds is on the board, each with a title. The copy is a
    // whole-project write, so one item a destination refuses is every item of the
    // run missing — which is what six untitled nodes did to a run of twenty-five.
    world.release("slow.go");
    world.release("slow-again.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    world.until_store("the settlement to reach the project", |world| {
        world
            .store_tasks(&format!("plans:{}", crate::harness::project_id(&run)))
            .iter()
            .any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "slow"
                    && task["item"]["metadata"]["onepipeline.node"] == "slow-again"
                    && task["item"]["metadata"]["onepipeline.settlement"].is_object()
            })
    });
    let projected = board(&world);
    let result = world.run_json(&run, "result.json");
    let recorded = result["nodes"]
        .as_array()
        .expect("the run's own record names its nodes");
    assert!(recorded.len() >= 5, "{result}");
    // A superseded node's item is its lineage's, keyed by the root; the record says which
    // node superseded which, so each node is looked up under its root.
    let root_of = |id: &str| -> String {
        let mut root = id.to_owned();
        while let Some(superseded) = recorded
            .iter()
            .find(|node| node["superseded_by"] == root)
            .and_then(|node| node["id"].as_str())
        {
            root = superseded.to_owned();
        }
        root
    };
    for id in recorded.iter().filter_map(|node| node["id"].as_str()) {
        let root = root_of(id);
        assert!(
            projected
                .get(&root)
                .is_some_and(|(title, _)| !title.is_empty()),
            "the settlement projection has no titled item for '{id}' under '{root}': \
             {projected:?}"
        );
    }
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the twenty-seven other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What it exercises is the
// crate's own edit vocabulary and reconciler, which any change under `src/` can move, so a
// project edged narrower than the crate could not honestly run it — and edging one around
// three of a behaviour's journeys would split that behaviour across two projects to no
// reader's benefit. The dependency the finding names, `onepipeline` on
// `onepipeline-note-journeys`, is the repository's existing project graph rather than
// anything this change introduces.
/// A park says who made it and why, and a host-declared author may not undo the
/// planner's.
///
/// The failure this closes, measured on a live run: a manager parked a node to
/// keep a third very large build off a disk with little room left, the run's
/// watcher read an idle node and requeued it, then cancelled it, and four
/// dispatches were destroyed in five minutes — one of them with uncommitted work
/// lost. What the observer lacked was the one fact that would have stopped it,
/// so the park carries it and the refusal reads it back. The watcher is whatever
/// author the launch's bus configuration declares: the engine builds none in.
#[test]
fn a_park_records_its_author_and_reason_and_another_author_may_not_undo_the_planners() {
    const WATCHER: &str = "watcher";
    let world = World::new("edit-park-authored");
    let disk = from_entry_57("cancel")["reason"]
        .as_str()
        .expect("entry 57's cancel fixture states a reason")
        .to_string();
    let bus_config = world.root.join("onemessagebus.yaml");
    std::fs::write(
        &bus_config,
        format!(
            "version: 1\ntransport: {{kind: local}}\nauthors:\n  {WATCHER}:\n    \
             capabilities: [add, cancel, requeue]\n"
        ),
    )
    .expect("the bus configuration is written");
    world.script("slow.wait", "hold");
    let path = world.plan(
        "authored",
        &plan_of(
            "authored",
            vec![agent("slow", &[]), agent("sweep", &["slow"])],
        ),
    );
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--bus-config",
            &bus_config.to_string_lossy(),
        ])
        .exited(0);
    world.until("a node to be in flight", |world| {
        !world.events_of("authored", "node-dispatched").is_empty()
    });
    let run = "authored";
    let by_watcher = |commands: Value| {
        json!({"version": 2, "author": WATCHER, "commands": commands}).to_string()
    };

    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "cancel", "id": "sweep", "reason": disk}])),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, run).contains(&"cancel".to_string())
    });
    let park = operations(&world, run)
        .into_iter()
        .find(|operation| operation["kind"] == "node-parked")
        .expect("the park was recorded");
    assert_eq!(
        park,
        json!({"kind": "node-parked", "node": "sweep", "by": "planner", "reason": disk}),
        "the park does not say who made it or why"
    );

    // The watcher may not undo it, and is told whose decision it was and what it
    // said — which is what sends it to the planner instead of round the loop.
    world
        .run_with_stdin(
            &["reply", run],
            &by_watcher(json!([{"op": "requeue", "id": "sweep"}])),
        )
        .exited(REFUSED)
        .err_has("parked by the planner")
        .err_has(&disk)
        .err_has("surface it to the planner");

    // A reason that says nothing is refused rather than recorded: a park nobody
    // can read is indistinguishable from one that stated none.
    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "cancel", "id": "sweep", "reason": "   "}])),
        )
        .exited(REFUSED)
        .err_has("empty reason");

    // Its own park it may undo — in **one envelope**, which is how an observer
    // that has decided something writes it: the park it makes is the park the
    // requeue beside it is judged against, rather than one the frontier this
    // envelope was validated against had never heard of.
    world
        .run_with_stdin(
            &["reply", run],
            &by_watcher(json!([
                {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                       "task": "## What\nsweep up\n\n## Acceptance criteria\n- It is done.", "deps": ["slow"]}},
                {"op": "cancel", "id": "extra", "reason": "it is plainly redundant"},
                {"op": "requeue", "id": "extra"},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let watchers = operations(&world, run)
        .into_iter()
        .find(|operation| operation["node"] == "extra" && operation["kind"] == "node-parked")
        .expect("the watcher's own park was recorded");
    assert_eq!(
        watchers,
        json!({"kind": "node-parked", "node": "extra", "by": WATCHER,
               "reason": "it is plainly redundant"})
    );

    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "requeue", "id": "sweep"}])),
        )
        .exited(0);

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    let result = world.run_json(run, "result.json");
    for id in ["sweep", "extra"] {
        let node = result["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("the run holds '{id}': {result}"));
        assert_eq!(node["status"], "done", "a requeued node was not dispatched");
    }
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the twenty-seven other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What it exercises is the
// crate's own edit vocabulary and reconciler, which any change under `src/` can move, so a
// project edged narrower than the crate could not honestly run it — and edging one around
// three of a behaviour's journeys would split that behaviour across two projects to no
// reader's benefit. The dependency the finding names, `onepipeline` on
// `onepipeline-note-journeys`, is the repository's existing project graph rather than
// anything this change introduces.
/// A settle writes what an operator can see a node reached, and the node keeps
/// its id, its lineage, and its dependents' edges.
///
/// The alternative it replaces is replacing the node with a stand-in that
/// dispatches nothing and carries the evidence in prose — which renames it in
/// every downstream reference and forces a rewiring cascade. Four of those were
/// needed on one run.
#[test]
fn a_settle_keeps_the_node_and_journals_the_evidence_as_the_reason() {
    let world = World::new("edit-settle");
    // `publish` fails its dispatch, which is the case this op exists for: the
    // change merged and the run recorded the failure and never the merge.
    world.script("publish.fail", "1");
    let run = live(
        &world,
        "settled",
        vec![
            agent("slow", &[]),
            agent("publish", &[]),
            agent("announce", &["publish"]),
        ],
        &["slow"],
    );
    world.until("the node to settle failed", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "publish")
    });
    let evidence = "the change merged at 3f9a1c2 while the dispatch was dying; \
                    the run recorded the death and never the merge";
    let settle = |id: &str, evidence: &str| json!({"op": "settle", "id": id, "outcome": "done", "evidence": evidence});

    // Nor is a node the graph does not hold, nor a settlement with nothing
    // behind it.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([settle("nowhere", evidence)])),
        )
        .exited(REFUSED)
        .err_has("no node 'nowhere'");
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([settle("publish", "  ")])),
        )
        .exited(REFUSED)
        .err_has("no evidence at all");
    // Nor a landing nothing could resolve. It is handed back to `onevcs` as the
    // reference a release is measured against and printed into the views, so a
    // value carrying whitespace or a control character asks an unanswerable
    // question and forges a line where it lands.
    for unusable in [
        "",
        "3f9a1c2 and the one before it",
        "the-change-that-merged",
    ] {
        let mut named = settle("publish", evidence);
        named["landing"] = json!(unusable);
        world
            .run_with_stdin(&["reply", &run], &envelope(json!([named])))
            .exited(REFUSED)
            .err_has("neither the commit the change reached its base at")
            .err_has("nor the change request's URL")
            .err_has("omit the field");
    }

    // The planner's settle is applied to a node the run recorded **failed** —
    // the case this op exists for — and the node is left exactly as it was. Its
    // own identity on the board is what replacing it with a stand-in destroys:
    // the same task, under the same qualified id.
    let identified = |world: &World| {
        world
            .store_tasks(&format!("plans:{}", crate::harness::project_id(&run)))
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "publish")
            .map(|task| json!({"id": task["id"], "title": task["item"]["title"]}))
    };
    // Read once the run has projected, so what is compared either side of the
    // settle is the projection rather than the items the plan store was authored
    // with: the copy is a whole-project write, so the node this waits for
    // arriving means every node of the run has.
    world.until_store("the run to be projected", |world| {
        identified(world).is_some_and(|node| node["title"] == json!("publish"))
    });
    let announce = world
        .store_tasks(&format!("plans:{}", crate::harness::project_id(&run)))
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "announce")
        .expect("the dependent is on the board");
    // The count rather than the ids: the write-back copies through a shadow
    // project, so a dependency's *qualified* id on the board is whichever source
    // the last copy resolved it through, and what this journey is about is
    // whether the dependent still depends on exactly what it did.
    let wired = world
        .store_deps(announce["id"].as_str().expect("a qualified task id"))
        .len();
    assert_eq!(wired, 1, "the fixture's dependent is not wired to anything");
    let was = identified(&world).expect("the settled node is on the board");

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([settle("publish", evidence)])),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the settlement to commit", |world| {
        committed(world, &run).contains(&"settle".to_string())
    });
    let compiled: Vec<Value> = operations(&world, &run)
        .into_iter()
        .filter(|operation| operation["kind"] == "settled-from-evidence")
        .collect();
    assert_eq!(
        compiled,
        vec![json!({"kind": "settled-from-evidence", "node": "publish",
                    "outcome": "done", "evidence": evidence})]
    );
    // A settle naming no landing attributes none, so the record is the three
    // facts such a settlement has always carried and no fourth beside them.
    assert!(
        operations(&world, &run)
            .iter()
            .all(|operation| operation["kind"] != "landing-from-evidence"),
        "a settle that named no landing recorded one: {:?}",
        operations(&world, &run)
    );
    assert!(
        operations(&world, &run).iter().all(|operation| {
            !["edge-added", "edge-removed", "node-dropped", "node-added"]
                .contains(&operation["kind"].as_str().unwrap_or_default())
        }),
        "the settlement moved the graph: {:?}",
        operations(&world, &run)
    );

    // The run's own record says the node settled, under a word of its own, with
    // the evidence as the reason it is in that state — and the failure it
    // corrects is still there beside it, because the record was corrected rather
    // than rewritten.
    world.until("the settlement to reach the journal", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .filter(|event| event["labels"]["node"] == "publish")
            .count()
            >= 2
    });
    let settlements: Vec<Value> = world
        .events_of(&run, "node-settled")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "publish")
        .collect();
    assert_eq!(
        settlements[0]["payload"]["status"], "failed",
        "the settlement this corrects was erased: {settlements:?}"
    );
    let settlement = settlements
        .last()
        .cloned()
        .expect("the node settled from evidence");
    assert_eq!(settlement["payload"]["status"], "done");
    assert_eq!(
        settlement["payload"]["outcome"],
        from_entry_57("settled_outcome_word"),
        "the settlement is not written under the word entry 57 names"
    );
    assert_eq!(settlement["payload"]["detail"], json!(evidence));

    // A settle that would change nothing is refused, naming what the record
    // already says — a duplicate is a mistake and never a correction.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([settle("publish", "it merged, again")])),
        )
        .exited(REFUSED)
        .err_has("already settled done")
        .err_has("settles nothing")
        .err_has("different");

    // A node whose dispatch is still in flight is refused too: that dispatch
    // will settle it, on top of this. `slow` is the held one.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "settle", "id": "slow", "outcome": "failed",
                        "evidence": "its worker is wedged on a host that is gone"}])),
        )
        .exited(REFUSED)
        .err_has("dispatch in flight");

    // And the other outcome a settle may state, on a wait that can never clear.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": {"id": "waits", "persona": "engineer",
                                       "task": "## What\nwait\n\n## Acceptance criteria\n- It is done.", "deps": ["slow"]}},
                {"op": "settle", "id": "waits", "outcome": "failed",
                 "evidence": "the upstream run was abandoned, so this wait can never clear"},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the failed settlement to reach the journal", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "waits")
    });
    let never = world
        .events_of(&run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == "waits")
        .expect("the wait settled");
    assert_eq!(never["payload"]["status"], "failed");
    assert_eq!(
        never["payload"]["outcome"],
        from_entry_57("settled_outcome_word")
    );
    assert!(never["payload"]["detail"]
        .as_str()
        .expect("the evidence is the detail")
        .contains("can never clear"));

    // Its own identity and its dependent's edges both survived, and the
    // dependent starts on the settlement.
    world.until_store("the corrected settlement to reach the project", |world| {
        board_metadata(world, &run, "publish")
            .is_some_and(|metadata| metadata["onepipeline.id"] == "publish")
    });
    assert_eq!(
        identified(&world),
        Some(was),
        "the settled node was renamed or replaced"
    );
    assert_eq!(
        world
            .store_deps(announce["id"].as_str().expect("a qualified task id"))
            .len(),
        wired,
        "the dependent's edges moved"
    );
    world.until("the dependent to start on the settlement", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "announce")
    });

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    let publish = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == "publish")
        .expect("the settled node kept its id");
    assert_eq!(publish["status"], "done");
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the other live-edit journeys in this file, for the reason the settle journey
// above states: what it exercises is the crate's own edit vocabulary and reconciler,
// which any change under `src/` can move, so no project edged narrower than the crate
// could honestly run it.
/// A node one party parked and another settled is settled, not half-settled: the
/// settlement ends the park, its dependents start, and the run reports itself
/// complete.
///
/// The park lives on the definition and outranks every recorded status, and
/// `requeue` — the only other op that clears one — refuses across authorship
/// and would redispatch the node. Both halves are read off the run rather than
/// off the edit: the dependent's dispatch is the scheduler no longer holding
/// it, and the result's `complete` is the counter no longer reading the park.
#[test]
fn a_settled_node_is_no_longer_parked_and_the_run_reports_itself_complete() {
    let world = World::new("edit-park-settled");
    // `publish` waits on the held node, so the park lands on a node nothing has
    // dispatched, and `announce` is what the park was holding back.
    let run = live(
        &world,
        "park-settled",
        vec![
            agent("slow", &[]),
            agent("publish", &["slow"]),
            agent("announce", &["publish"]),
        ],
        &["slow"],
    );

    // The planner parks it, saying why.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [{
                "op": "cancel", "id": "publish",
                "reason": "the comment this node would post is already on the issue",
            }]})
            .to_string(),
        )
        .exited(0);
    world.until("the park to commit", |world| {
        committed(world, &run).contains(&"cancel".to_string())
    });

    // The planner settles it from the same evidence. Not a requeue: that would
    // dispatch the node against a deliverable already published, which is the
    // duplicate execution path the one-path rule forbids.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "settle", "id": "publish", "outcome": "done",
                "evidence": "the comment is on the issue; nothing is left for a dispatch to do",
            }])),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the settlement to commit", |world| {
        committed(world, &run).contains(&"settle".to_string())
    });

    // The dependent starts on the settlement: a park that outlived it would
    // have held `announce` blocked behind a node the run still read as idle.
    world.until("the dependent to start on the settlement", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "announce")
    });

    world.release("slow.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    let result = world.run_json(&run, "result.json");
    let status_of = |id: &str| {
        result["nodes"]
            .as_array()
            .expect("the result lists every node")
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("no node {id} in {result}"))["status"]
            .clone()
    };
    assert_eq!(
        status_of("publish"),
        "done",
        "the park outlived the settlement: {result}"
    );
    assert_eq!(status_of("announce"), "done");
    // Complete, and not `waiting`: every node reached a settled outcome, so
    // there is nothing left rather than something idle — which is what an
    // adopted driver over this run would find as well, since it derives the same
    // statuses from the same record.
    assert_eq!(result["state"], "complete", "{result}");
    // And the settled node was never dispatched for it: the settlement ended the
    // park without sending the node back for a redispatch.
    assert!(
        !world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "publish"),
        "the settled node was dispatched"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the twenty-seven other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What it exercises is the
// crate's own edit vocabulary and reconciler, which any change under `src/` can move, so a
// project edged narrower than the crate could not honestly run it — and edging one around
// three of a behaviour's journeys would split that behaviour across two projects to no
// reader's benefit. The dependency the finding names, `onepipeline` on
// `onepipeline-note-journeys`, is the repository's existing project graph rather than
// anything this change introduces.
/// A ready node's own fields move without replacing it, through the park and
/// requeue this build already has.
///
/// No second op for it: `cancel` accepts a node nothing has recorded a status
/// for — which is exactly a ready one — and `requeue`'s `amend` merges any field
/// but `id` and `deps`. So the node that was waiting on its dependency's
/// *release* is moved to waiting on its *work* with its id, its lineage and its
/// dependents' edges all surviving, and both halves journalled.
///
/// The node is genuinely ready rather than merely unstarted: `hog` holds the
/// run's only concurrency slot, so `consume` is eligible and not dispatched, and
/// the run says so in its own `node-held` record before the edit lands.
// llmlint: ignore-block[e2e_not_mocked] a ready-and-unstarted node is only observable
// while nothing is running it, which is the agent double's whole job here — the module
// note above carries the full rationale.
#[test]
fn a_ready_nodes_own_fields_change_in_place_with_its_lineage_intact() {
    let world = World::new("edit-ready-fields");
    world.script("hog.wait", "hold");
    let mut consume = agent("consume", &["approve"]);
    consume["adoption"] = json!("published");
    let mut plan = plan_of(
        "readyfields",
        vec![
            agent("hog", &[]),
            human("approve", &[]),
            consume,
            agent("after", &["consume"]),
        ],
    );
    plan["concurrency"] = json!(1);
    let path = world.plan("readyfields", &plan);
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the only slot to be taken", |world| {
        world
            .events_of("readyfields", "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "hog")
    });
    // `attest` validates against what the journal wrote, and the pass that
    // dispatched `hog` records `approve` as waiting only after that dispatch.
    world.until("the human action to be recorded as waiting", |world| {
        world
            .events_of("readyfields", "node-settled")
            .iter()
            .any(|event| {
                event["labels"]["node"] == "approve" && event["payload"]["status"] == "waiting"
            })
    });

    // The person acts, so `consume` is eligible — and the concurrency cap holds
    // it there, which is what makes it ready rather than merely unstarted.
    world.run(&["attest", "readyfields", "approve"]).exited(0);
    world.until("the ready node to be held by the cap", |world| {
        world
            .events_of("readyfields", "node-held")
            .iter()
            .any(|event| event["labels"]["node"] == "consume")
    });

    world
        .run_with_stdin(
            &["reply", "readyfields"],
            &envelope(json!([
                {"op": "cancel", "id": "consume",
                 "reason": "it waits on a release nobody is going to cut"},
                {"op": "requeue", "id": "consume", "amend": {"adoption": "fast"}},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("both halves to commit", |world| {
        let ops = committed(world, "readyfields");
        ops.contains(&"cancel".to_string()) && ops.contains(&"requeue".to_string())
    });
    let requeued = operations(&world, "readyfields")
        .into_iter()
        .find(|operation| operation["kind"] == "node-requeued")
        .expect("the requeue was recorded");
    assert_eq!(requeued["amend"], json!({"adoption": "fast"}));

    // The node kept its id and its lineage, its dependent was never rewired, and
    // nothing added or dropped a node to do it.
    assert!(
        operations(&world, "readyfields").iter().all(|operation| ![
            "node-added",
            "node-dropped",
            "edge-added",
            "edge-removed"
        ]
        .contains(&operation["kind"].as_str().unwrap_or_default())),
        "the field change replaced the node instead of amending it"
    );
    world.until_store("the amended node to reach the project", |world| {
        board_metadata(world, "readyfields", "consume")
            .is_some_and(|metadata| metadata["onepipeline.adoption"] == "fast")
    });
    let after = world
        .store_tasks(&format!(
            "plans:{}",
            crate::harness::project_id("readyfields")
        ))
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "after")
        .expect("the dependent is on the board");
    assert_eq!(
        world
            .store_deps(after["id"].as_str().expect("a qualified task id"))
            .len(),
        1,
        "the dependent lost the edge it depended on"
    );

    world.release("hog.go");
    world.until("the run to settle", |world| {
        world.run_file("readyfields", "result.json").is_file()
    });
    let result = world.run_json("readyfields", "result.json");
    for id in ["consume", "after"] {
        let node = result["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("the run holds '{id}': {result}"));
        assert_eq!(
            node["status"], "done",
            "the amended node was not dispatched"
        );
    }
}
// llmlint: ignore-end[e2e_not_mocked]
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the twenty-seven other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What it exercises is the
// crate's own edit vocabulary and reconciler, which any change under `src/` can move, so a
// project edged narrower than the crate could not honestly run it — and edging one around
// three of a behaviour's journeys would split that behaviour across two projects to no
// reader's benefit. The dependency the finding names, `onepipeline` on
// `onepipeline-note-journeys`, is the repository's existing project graph rather than
// anything this change introduces.
/// A settle applied by a `reply` that found nothing driving the run reaches the
/// run's record exactly as one the loop applied does.
///
/// The two writers of the graph are the reconcile loop and a `reply` that took
/// the ownership lock itself, and which of them applies an edit is an accident
/// of whether anything was driving the run. A settlement recorded on one path
/// only is silence on the other — and this is the path an operator correcting a
/// finished run's record is on, because a run whose driver has gone is exactly
/// when the world has had time to move past its record.
#[test]
fn a_settle_reaches_the_record_when_the_reply_is_the_only_writer() {
    let world = World::new("edit-settle-undriven");
    let path = world.plan(
        "undrivensettle",
        &plan_of(
            "undrivensettle",
            vec![human("approve", &[]), agent("orphan", &["approve"])],
        ),
    );
    // Returns when the run cannot advance without a person, so nothing is
    // driving it and `reply` becomes its single writer.
    world.run(&["start", &path, "--attach"]).exited(0);

    let evidence = "the upstream run was abandoned, so this wait can never clear";
    world
        .run_with_stdin(
            &["reply", "undrivensettle"],
            &envelope(json!([{"op": "settle", "id": "orphan", "outcome": "failed",
                              "evidence": evidence}])),
        )
        .exited(0)
        .out_has("\"applied\"");

    let settlement = world
        .events_of("undrivensettle", "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == "orphan")
        .unwrap_or_else(|| {
            panic!(
                "the settlement reached no record: {:?}",
                world.kinds("undrivensettle")
            )
        });
    assert_eq!(settlement["payload"]["status"], "failed");
    assert_eq!(
        settlement["payload"]["outcome"],
        from_entry_57("settled_outcome_word")
    );
    assert_eq!(settlement["payload"]["detail"], json!(evidence));

    // And a second one saying the same thing is refused here too, off the record
    // this writer just wrote.
    world
        .run_with_stdin(
            &["reply", "undrivensettle"],
            &envelope(json!([{"op": "settle", "id": "orphan", "outcome": "failed",
                              "evidence": evidence}])),
        )
        .exited(REFUSED)
        .err_has("already settled failed")
        .err_has("different");
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the twenty-eight other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What it exercises is the
// crate's own edit vocabulary and reconciler, which any change under `src/` can move, so a
// project edged narrower than the crate could not honestly run it.
/// A park recorded before the operation carried an author reads back as the
/// planner's, with no reason, and holds the monitor off exactly as one written
/// today does.
///
/// The compatibility half of the park's new fields, and the one an operator
/// meets first: a runs root outlives the build that wrote it, so the parks a
/// monitor is judged against on the day this ships are all the old shape. Read
/// as "no author" rather than as the planner's, they would let an observer undo
/// every decision made before the field existed — which is the failure the
/// fields were added for, arriving through the door left open behind them.
#[test]
fn a_park_recorded_before_it_carried_an_author_reads_as_the_planners() {
    let world = World::new("edit-park-legacy");
    let path = world.plan(
        "legacypark",
        &plan_of(
            "legacypark",
            vec![human("approve", &[]), agent("sweep", &["approve"])],
        ),
    );
    // Returns awaiting the person, so nothing is driving the run and its store
    // is not being written while this journey reads and rewrites it.
    world.run(&["start", &path, "--attach"]).exited(0);
    world
        .run_with_stdin(
            &["reply", "legacypark"],
            &envelope(json!([{"op": "cancel", "id": "sweep",
                              "reason": "the disk this host has 8G left on"}])),
        )
        .exited(0);

    // llmlint: ignore-block[tests_mirror_real_usage] the case is a record **this build does
    // not write**, and no invocation of this build can produce one: every park it commits
    // carries `by`, so reaching the compatibility path through the front door is impossible
    // by construction. The record is rewritten rather than the run raced — nothing is
    // driving it — and everything after this is the real binary reading a real store, which
    // is exactly how it meets an older run's journal.
    let journal = world.run_file("legacypark", "events.jsonl");
    let aged = std::fs::read_to_string(&journal)
        .expect("the run's journal reads")
        .replace(
            r#"{"kind":"node-parked","node":"sweep","by":"planner","reason":"the disk this host has 8G left on"}"#,
            r#"{"kind":"node-parked","node":"sweep"}"#,
        );
    assert!(
        !aged.contains(r#""by":"planner""#),
        "the park was not aged into the shape an older build wrote: {aged}"
    );
    std::fs::write(&journal, aged).expect("the aged journal is written");
    // llmlint: ignore-end[tests_mirror_real_usage]

    // And the planner still gets it back, so an aged park is a held decision
    // rather than a node nothing can move.
    world
        .run_with_stdin(
            &["reply", "legacypark"],
            &envelope(json!([{"op": "requeue", "id": "sweep"}])),
        )
        .exited(0)
        .out_has("\"applied\"");
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the six journeys
// below live beside the other live-edit journeys in this file, which is where a reader
// looks for one and what `just test-e2e` already runs on its own. What they exercise is
// the crate's own reconcile loop, its edit vocabulary and the record it writes — which any
// change under `src/` can move, and which `src/driver.rs`'s single-writer path duplicates —
// so a project edged narrower than the crate could not honestly run them, and edging one
// around a behaviour's journeys would split that behaviour across two projects to no
// reader's benefit.
/// The text an amendment carries in the atomicity journeys below, distinctive
/// enough that a view either shows it or does not.
const CORRECTION: &str = "## What\nthe corrected criterion this envelope carried";

/// A run with a turn open on one node and a second node that never dispatches.
///
/// The only shape that reaches a refusal **only the reconciler** can raise:
/// `reply` validates every command against the projected graph before it queues
/// anything, so a refusal `edits::compile` can make never gets as far as the loop,
/// while a `live` note that will persist to no dispatch does.
fn undeliverable_note_run(world: &World, name: &str) -> String {
    world.script("slow.turn-open", "");
    live(
        world,
        name,
        vec![agent("slow", &[]), agent("later", &["slow"])],
        &["slow"],
    )
}

/// The same property on the **other** writer: `reply` becomes a run's single
/// writer when nothing is driving it, and an envelope is all of its commands or
/// none there too.
///
/// Which of the two judged an envelope is an accident of whether a driver
/// happened to be alive, so a planner reading the record afterwards must not be
/// able to tell — the same argument `record_rejection` makes for putting a
/// refusal in the journal from both sides. The submission check turns away every
/// refusal `edits::compile` can raise before anything is queued, so the refusal
/// this reaches is the one only the applying pass can make: a `live` note that
/// will persist to no dispatch, refused where the note is *delivered*, after the
/// command before it has already compiled.
#[test]
fn an_envelope_refused_by_the_only_writer_a_run_has_leaves_no_record_of_any_of_it() {
    let world = World::new("edit-atomic-undriven");
    let path = world.plan(
        "atomicundriven",
        &plan_of("atomicundriven", vec![human("approve", &[])]),
    );
    world.run(&["start", &path, "--attach"]).exited(0);

    world
        .run_with_stdin(
            &["reply", "atomicundriven"],
            &envelope(json!([
                {"op": "add", "node": {"id": "late", "persona": "engineer",
                                       "task": "## What\nlate\n\n## Acceptance criteria\n- It is done."}},
                {"op": "note", "id": "late", "addressee": "worker",
                 "text": "start from the fixture", "deliver": "live", "persist": false},
            ])),
        )
        .exited(REFUSED)
        .err_has("composes it into no dispatch");

    assert!(
        world
            .events_of("atomicundriven", "edit-committed")
            .is_empty()
            && world
                .events_of("atomicundriven", "command-accepted")
                .is_empty(),
        "a command of a refused envelope reached the record: {:?}",
        world.kinds("atomicundriven")
    );
    // And the node the first command would have added is in no graph any reader
    // folds.
    world
        .run(&["status", "atomicundriven"])
        .exited(0)
        .out_lacks("late");
}

/// The `live` note that node cannot take, and the amendment that rode with it.
///
/// The pairing the documentation effectively prescribes — a correction said into
/// the running turn and the same correction made durable — and the one that
/// exposed the defect: the note could not be delivered, the loop stopped there,
/// and the amend was never compiled at all while the refusal named only the note.
fn correction_and_note() -> Value {
    json!([
        {"op": "amend", "id": "later", "text": CORRECTION},
        {"op": "note", "id": "later", "addressee": "worker",
         "text": "start from the fixture", "deliver": "live", "persist": false},
    ])
}

/// An envelope applies all of its commands or none of them.
///
/// `edits::compile` promises that a refused edit cannot half-apply, and that
/// promise is about **one** command's multi-edge mutation. Nothing provided it
/// for the envelope, so the commands before a refusal were committed and every
/// one after it was abandoned — which left a manager reading `applied: false`
/// about a note while an amendment they never saw ruled on had gone into the
/// graph, or not gone in, with no way to tell from the answer.
#[test]
fn an_envelope_whose_second_command_refuses_leaves_no_record_of_any_of_it() {
    let world = World::new("edit-atomic-refusal");
    let run = undeliverable_note_run(&world, "atomicrefusal");

    world
        .run_with_stdin(&["reply", &run], &envelope(correction_and_note()))
        .exited(REFUSED)
        .err_has("composes it into no dispatch");

    // Every record of this run attributable to the envelope: one rejection, of
    // the one command that refused, and nothing that says any command of it was
    // committed. Read out of the run's own journal, which is what a manager has.
    assert!(
        world.events_of(&run, "edit-committed").is_empty()
            && world.events_of(&run, "command-accepted").is_empty(),
        "a command of a refused envelope reached the record: {:?}",
        world.kinds(&run)
    );
    let rejected = world.events_of(&run, "edit-rejected");
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert_eq!(rejected[0]["payload"]["command"]["op"], "note");

    // And the graph is exactly as it was: the amendment the first command
    // carried is in neither view, because it was never applied.
    for verb in ["status", "results"] {
        world
            .run(&[verb, &run])
            .exited(0)
            .out_lacks("the corrected criterion this envelope carried");
    }

    // Re-sent on its own, the identical amendment commits immediately — which is
    // what makes the refusal above a report about the envelope rather than about
    // this command.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "later", "text": CORRECTION}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("the corrected criterion this envelope carried");

    world.release("slow.go");
}

/// The other half of the same property: an envelope that compiles whole applies
/// **every** command of it, with each one's mutation and its own record present.
#[test]
fn an_envelope_whose_commands_all_succeed_applies_and_records_every_one() {
    let world = World::new("edit-atomic-applied");
    let run = live(&world, "atomicapplied", vec![agent("slow", &[])], &["slow"]);

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                       "task": "## What\nextra\n\n## Acceptance criteria\n- It is done.", "max_turns": 2}},
                {"op": "reparent", "id": "extra", "deps": ["slow"]},
                {"op": "amend", "id": "extra", "text": CORRECTION},
                {"op": "note", "id": "extra", "addressee": "worker",
                 "text": "the fixture moved", "deliver": "next"},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");

    // One record per command, in the order the envelope carried them.
    assert_eq!(
        committed(&world, &run),
        vec!["add", "reparent", "amend", "note"]
    );
    // And each command's own mutation, read off the operations the records
    // carry: the node, the edge, the amendment, and the note owed forward.
    let kinds: Vec<String> = operations(&world, &run)
        .iter()
        .filter_map(|operation| operation["kind"].as_str().map(str::to_string))
        .collect();
    for expected in ["node-added", "edge-added", "task-amended", "note-delivered"] {
        assert!(
            kinds.contains(&expected.to_string()),
            "no {expected} operation was recorded: {kinds:?}"
        );
    }
    // The graph a fresh reader folds carries every one of them.
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("extra")
        .out_has("the corrected criterion this envelope carried");

    // And the answer reports each command's own result here too, rather than
    // only when one of them refuses: a reader keying on the entries has them for
    // every envelope, and does not have to know which case it is in.
    let answered = world
        .command_outcomes(&run)
        .last()
        .cloned()
        .expect("the envelope was answered");
    assert_eq!(answered["applied"], true, "{answered}");
    let results = answered["results"]
        .as_array()
        .unwrap_or_else(|| panic!("the answer reports each command: {answered}"))
        .clone();
    assert_eq!(results.len(), 4, "{answered}");
    for (index, op) in ["add", "reparent", "amend", "note"].iter().enumerate() {
        assert_eq!(results[index]["index"], index, "{answered}");
        assert_eq!(results[index]["op"], *op, "{answered}");
        assert_eq!(results[index]["outcome"], "applied", "{answered}");
        assert!(results[index]["reason"].is_null(), "{answered}");
    }

    world.release("slow.go");
}

/// The answer an envelope gets reports **each command's** own result.
///
/// One boolean and one reason could only ever name the command that refused, so
/// the commands that were never applied — which is what a manager has to resend —
/// were invisible in it. Both facts are still there: the envelope's own
/// `applied`, and one entry per command beside it, each with its own word.
#[test]
fn an_envelope_answers_each_of_its_commands_with_that_commands_own_result() {
    let world = World::new("edit-atomic-outcomes");
    let run = undeliverable_note_run(&world, "atomicoutcomes");

    world
        .run_with_stdin(&["reply", &run], &envelope(correction_and_note()))
        .exited(REFUSED);

    let outcomes = world.command_outcomes(&run);
    let answered = outcomes.last().expect("the envelope was answered");
    assert_eq!(answered["applied"], false, "{answered}");

    let results = answered["results"]
        .as_array()
        .unwrap_or_else(|| panic!("the answer reports each command: {answered}"));
    assert_eq!(results.len(), 2, "{answered}");

    // Each entry names the command it belongs to, by position and by op, and the
    // two do not say the same thing: the note carries the refusal it earned, and
    // the amendment carries the different fact that nothing was wrong with it —
    // so a manager knows which to fix and which to resend unchanged.
    assert_eq!(results[0]["index"], 0);
    assert_eq!(results[0]["op"], "amend");
    assert_eq!(results[0]["outcome"], "validated");
    let amend_said = results[0]["reason"].as_str().expect("a reason");
    assert!(
        amend_said.contains("this command validated")
            && amend_said.contains("command 1 ('note')")
            && amend_said.contains("resend this one on its own"),
        "the amendment's entry does not say why it was not applied: {amend_said}"
    );

    assert_eq!(results[1]["index"], 1);
    assert_eq!(results[1]["op"], "note");
    assert_eq!(results[1]["outcome"], "refused");
    assert!(
        results[1]["reason"]
            .as_str()
            .expect("a reason")
            .contains("composes it into no dispatch"),
        "the note's entry does not carry its own refusal: {answered}"
    );

    world.release("slow.go");
}

/// A command **after** one that refused is evaluated on its own merits and gets
/// its own answer.
///
/// The pass used to return at the first refusal, so every command after it was
/// reported "not applied" without ever having been looked at — the same words for
/// "this is wrong" and "we never asked". A manager reading that has no way to
/// tell which of the two it has, and the run has no answer to give if they ask.
///
/// **The second command refuses too, and that is what makes this a proof.** A
/// build that stopped at the first refusal cannot produce a second refusal with
/// its own reason naming its own node: it never reached the command. The third
/// command validates, so the answer also distinguishes the two things a single
/// "not applied" could not — a command that was wrong, and one that was fine and
/// went down with it.
///
/// The refusals are ones only the reconciler can make: `reply` validates every
/// command against the projected graph before it queues anything, and its
/// frontier carries no dispatch, so a `settle` of a node that **is** running
/// passes submission and is refused by the loop that knows what is in flight.
#[test]
fn a_command_after_a_refusal_is_still_evaluated_and_answered_on_its_own() {
    let world = World::new("edit-atomic-evaluated");
    let run = live(
        &world,
        "atomicevaluated",
        vec![
            agent("slow", &[]),
            agent("other", &[]),
            agent("later", &["slow"]),
        ],
        &["slow", "other"],
    );
    world.until("both held nodes to be in flight", |world| {
        ["slow", "other"].iter().all(|node| {
            world
                .events_of(&run, "node-dispatched")
                .iter()
                .any(|event| event["labels"]["node"] == *node)
        })
    });

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "settle", "id": "slow", "outcome": "done",
                 "evidence": "the change merged while nobody was looking"},
                {"op": "settle", "id": "other", "outcome": "done",
                 "evidence": "so did this one"},
                {"op": "amend", "id": "later", "text": CORRECTION},
            ])),
        )
        .exited(REFUSED)
        .err_has("still has a dispatch in flight");

    let answered = world
        .command_outcomes(&run)
        .last()
        .cloned()
        .expect("the envelope was answered");
    let results = answered["results"]
        .as_array()
        .unwrap_or_else(|| panic!("the answer reports each command: {answered}"))
        .clone();
    assert_eq!(results.len(), 3, "{answered}");

    // The first refused, with its own reason.
    assert_eq!(results[0]["op"], "settle");
    assert_eq!(results[0]["outcome"], "refused");
    assert!(
        results[0]["reason"]
            .as_str()
            .expect("a reason")
            .contains("node 'slow' still has a dispatch in flight"),
        "{answered}"
    );

    // And the second — which the pass reached only *after* that refusal — was
    // really evaluated: it carries a refusal of its own, about its own node,
    // which a pass that stopped at the first one could not have produced.
    assert_eq!(results[1]["op"], "settle");
    assert_eq!(
        results[1]["outcome"], "refused",
        "the command after a refusal was not evaluated: {answered}"
    );
    assert!(
        results[1]["reason"]
            .as_str()
            .expect("a reason")
            .contains("node 'other' still has a dispatch in flight"),
        "the second refusal does not carry its own reason, so it was never evaluated: \
         {answered}"
    );

    // And the third, which nothing was wrong with, is reported as the thing a
    // manager resends unchanged rather than as a third failure.
    assert_eq!(results[2]["op"], "amend");
    assert_eq!(
        results[2]["outcome"], "validated",
        "the command after two refusals was not evaluated: {answered}"
    );
    assert!(
        results[2]["reason"]
            .as_str()
            .expect("a reason")
            .contains("this command validated"),
        "{answered}"
    );

    // Every refusal is in the run's own record, not just the first: a planner
    // reading the journal afterwards has each of them.
    let rejected = world.events_of(&run, "edit-rejected");
    assert_eq!(rejected.len(), 2, "{rejected:?}");
    assert_eq!(rejected[0]["payload"]["command"]["id"], "slow");
    assert_eq!(rejected[1]["payload"]["command"]["id"], "other");

    // The envelope is still all-or-none: no command of it is in the record, and
    // the amendment the third one carried is in no view.
    assert!(
        world.events_of(&run, "edit-committed").is_empty()
            && world.events_of(&run, "command-accepted").is_empty(),
        "a command of a refused envelope reached the record: {:?}",
        world.kinds(&run)
    );
    for verb in ["status", "results"] {
        world
            .run(&[verb, &run])
            .exited(0)
            .out_lacks("the corrected criterion this envelope carried");
    }

    // Re-sent on its own, the identical amendment commits immediately — which is
    // what "validated" was telling the manager.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "later", "text": CORRECTION}])),
        )
        .exited(0)
        .out_has("\"applied\"");

    world.release("slow.go");
    world.release("other.go");
}

/// `edit-committed` means the graph changed, and a command that changed no graph
/// says so under its own kind — with the operation kinds on the record either
/// way, so a reader never has to parse the command that produced them.
#[test]
fn a_command_that_changes_no_graph_is_journalled_apart_from_one_that_does() {
    let world = World::new("edit-accepted-kinds");
    let run = live(
        &world,
        "acceptedkinds",
        vec![agent("slow", &[]), agent("after", &["slow"])],
        &["slow"],
    );

    // A `finding` mutates no graph: it compiles to one operation whose whole
    // record is the planner surface it raised.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "finding", "id": "slow", "message": "the branch has no commits yet"}
            ]})
            .to_string(),
        )
        .exited(0);

    let accepted = world.events_of(&run, "command-accepted");
    assert_eq!(accepted.len(), 1, "{:?}", world.kinds(&run));
    assert_eq!(accepted[0]["payload"]["command"]["op"], "finding");
    assert_eq!(
        accepted[0]["payload"]["operation_kinds"],
        json!(["finding-raised"]),
        "the accepted command does not name what it committed: {}",
        accepted[0]
    );
    assert!(
        world.events_of(&run, "edit-committed").is_empty(),
        "a command that changed no graph was journalled as a committed edit: {:?}",
        world.kinds(&run)
    );

    // An `add` naming a dependency commits several operations of several
    // distinguishable kinds, and every one of them is on the record.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": {"id": "extra", "persona": "engineer",
                                       "task": "## What\nextra\n\n## Acceptance criteria\n- It is done.", "deps": ["slow"]}}
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");

    let committed_edit = world.events_of(&run, "edit-committed");
    assert_eq!(committed_edit.len(), 1, "{:?}", world.kinds(&run));
    let named: Vec<String> = committed_edit[0]["payload"]["operation_kinds"]
        .as_array()
        .unwrap_or_else(|| panic!("the record names what it committed: {}", committed_edit[0]))
        .iter()
        .filter_map(|kind| kind.as_str().map(str::to_string))
        .collect();
    // Read off the operations the same record carries, so this asserts that
    // **none** is omitted rather than that some named set is present.
    let carried: Vec<String> = committed_edit[0]["payload"]["operations"]
        .as_array()
        .expect("the record carries its operations")
        .iter()
        .filter_map(|operation| operation["kind"].as_str().map(str::to_string))
        .collect();
    assert_eq!(named, carried, "{}", committed_edit[0]);
    assert!(
        carried.len() > 1
            && carried.contains(&"node-added".to_string())
            && carried.contains(&"edge-added".to_string()),
        "the command did not commit several distinguishable operation kinds: {carried:?}"
    );

    world.release("slow.go");
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the other live-edit journeys in this file, which is where a reader looks for one
// and what `just test-e2e` already runs on its own. What it exercises is the reconcile
// loop's commit of a `retry` and a `drop` together with the channel's answer record and
// the views `watch` and `status` read — which any change under `src/` can move — so a
// project edged narrower than the crate could not honestly run it.
/// A question `onepipeline ask --about NODE` raised, as a worker raises one, and
/// left waiting on its answer: the process is returned so the journey can read
/// what it was answered with.
fn asking_about(
    world: &World,
    run: &str,
    node: &str,
    question: &str,
) -> onepipeline_testfakes::profile::process::Child {
    let mut command = world.cmd(&["ask", "--about", node, "--timeout", "600", question]);
    command
        .env("ONEPIPELINE_RUN_ID", run)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command.spawn().expect("the binary starts")
}

/// Every surface on the run's channel, as `onepipeline channel queue` reports
/// them without consuming any.
fn surfaces_on(world: &World, run: &str) -> Vec<Value> {
    let queue = world.run(&["channel", "queue", run]);
    queue.exited(0);
    queue.json()["surfaces"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The correlation of the question the run raised about `node`, once it has.
fn question_about(world: &World, run: &str, node: &str) -> String {
    world.until(
        &format!("the question about '{node}' to be raised"),
        |world| {
            surfaces_on(world, run).iter().any(|surface| {
                surface["workstream"] == json!(node) && surface["correlation"].is_string()
            })
        },
    );
    surfaces_on(world, run)
        .into_iter()
        .find(|surface| surface["workstream"] == json!(node) && surface["correlation"].is_string())
        .and_then(|surface| surface["correlation"].as_str().map(str::to_owned))
        .expect("the question carries its correlation")
}

/// Every reply on the run's channel bound to the question `key` names.
fn answers_to(world: &World, run: &str, key: &str) -> Vec<Value> {
    let queue = world.run(&["channel", "queue", run]);
    queue.exited(0);
    queue.json()["replies"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|reply| reply["correlation"] == json!(key))
        .collect()
}

/// A decision about a node a committed edit took out of the graph stops being a
/// decision the run is held on: answered once, by that edit, with a reason
/// naming it — and a decision about a node still in the graph is left standing.
///
/// Issues #510 and #515: a worker asked about its node, the manager answered by
/// retrying it, and the question stayed pending, so `watch --until surface`
/// returned on it at once for the rest of the run and `status` kept asking for
/// it. Both removals are driven, `retry` and `drop`, on the reconcile loop's
/// commit, with the questions raised through the verb a worker raises them with
/// and a blocking `finding` beside each — the one kind of decision raised under
/// no correlation, which has nothing a reply could be bound to and is discharged
/// by its own id.
#[test]
fn a_decision_about_a_node_an_edit_removed_is_discharged_by_that_edit() {
    let world = World::new("edit-decision-discharge");
    world.script("holder.wait", "hold");
    let run = live(
        &world,
        "decision-discharge",
        vec![
            agent("build", &[]),
            agent("other", &[]),
            agent("kept", &[]),
            agent("holder", &[]),
        ],
        &["build", "other", "kept"],
    );

    // A watcher's blocking finding about the node — raised under no correlation,
    // so nothing a reply could be bound to — read off the queue so it is the
    // decision `status` names; and the worker's question about the same node,
    // left unread.
    let finding = "build is writing to the wrong table";
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "finding", "blocking": true, "id": "build", "message": finding
            }])),
        )
        .exited(0);
    world.until("the finding to be raised", |world| {
        surfaces_on(world, &run)
            .iter()
            .any(|surface| surface["kind"] == "finding" && surface["blocking"] == json!(true))
    });
    let next = world.run(&["next", &run]);
    next.exited(0);
    assert_eq!(
        next.json()["surface"]["message"],
        json!(finding),
        "{}",
        next.stdout
    );
    assert!(
        next.json()["surface"]["correlation"].is_null(),
        "{}",
        next.stdout
    );
    let asked = asking_about(&world, &run, "build", "should build keep the old schema?");
    let key = question_about(&world, &run, "build");
    world.run(&["status", &run]).exited(0).out_has(&format!(
        "waiting for planner decision: finding — {finding}"
    ));
    world
        .run(&["watch", &run, "--until", "surface", "--timeout", "0"])
        .exited(SURFACE_WAITING);

    // The retry that supersedes it, with no verdict and no correlation: a
    // commands-only envelope answers no question on its own.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "retry", "id": "build",
                "node": {
                    "id": "build-again", "persona": "engineer", "deps": ["holder"],
                    "task": "## What\nDo build again.\n\n## Why\nThe first took the wrong \
                             table.\n\n## Acceptance criteria\n- build is done."
                }
            }])),
        )
        .exited(0);
    world.until("the retry to be committed", |world| {
        committed(world, &run).iter().any(|op| op == "retry")
    });

    let answers = answers_to(&world, &run, &key);
    assert_eq!(
        answers.len(),
        1,
        "the question was answered {} times: {answers:#?}",
        answers.len()
    );
    let reason = answers[0]["reply"]["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("`retry` of 'build'") && reason.contains("'build-again'"),
        "the answer does not name the edit that removed the node: {:#}",
        answers[0]
    );
    // The worker that asked reads that answer as its reply.
    let output = asked.wait_with_output().expect("the question ends");
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{said}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(said.contains("`retry` of 'build'"), "{said}");

    // Neither the question nor the finding holds the run any more: the finding
    // `status` named is still shown, as one nobody is waiting on.
    world
        .run(&["status", &run])
        .exited(0)
        .out_lacks("waiting for planner decision")
        .out_has(&format!(
            "a planner update nobody is waiting on any more: finding — {finding}"
        ));
    // A discharged surface ends a watch only while `next` has not consumed it
    // (divergence entry 99): unread, the answered question still does; read, it
    // no longer does.
    world
        .run(&["watch", &run, "--until", "surface", "--timeout", "0"])
        .exited(SURFACE_WAITING);
    read_everything(&world, &run);
    world
        .run(&["watch", &run, "--until", "surface", "--timeout", "0"])
        .exited(WATCH_ELAPSED);

    // A `drop` discharges the same way, and only the decisions about the node it
    // removed: the question and the finding about `kept`, still in the graph,
    // stay standing.
    let dropped = asking_about(&world, &run, "other", "should other ship first?");
    let dropped_key = question_about(&world, &run, "other");
    // Read off the queue, so this one is discharged out of the pending slot
    // rather than out of `waiting`. `next` hands over what is still in `waiting`
    // oldest first, the question the retry already answered included, so it is
    // read until this one is the one handed over.
    let mut handed = Vec::new();
    while handed.last() != Some(&json!(dropped_key)) {
        assert!(
            handed.len() < 4,
            "`next` never handed over the question: {handed:?}"
        );
        let next = world.run(&["next", &run]);
        next.exited(0);
        handed.push(next.json()["surface"]["correlation"].clone());
    }
    world
        .run(&["status", &run])
        .exited(0)
        .out_has("waiting for planner decision: planner-question — should other ship first?");
    let gone = "other is duplicating kept's work";
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "finding", "blocking": true, "id": "other", "message": gone
            }])),
        )
        .exited(0);
    world.until("the finding about other to be raised", |world| {
        surfaces_on(world, &run)
            .iter()
            .any(|surface| surface["message"] == json!(gone))
    });
    let standing = asking_about(&world, &run, "kept", "should kept ship first?");
    let standing_key = question_about(&world, &run, "kept");
    let still = "kept is waiting on a schema nobody has approved";
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{
                "op": "finding", "blocking": true, "id": "kept", "message": still
            }])),
        )
        .exited(0);
    world.until("the finding about kept to be raised", |world| {
        surfaces_on(world, &run)
            .iter()
            .any(|surface| surface["message"] == json!(still))
    });
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "drop", "id": "other", "dependents": "detach"}])),
        )
        .exited(0);
    world.until("the drop to be committed", |world| {
        committed(world, &run).iter().any(|op| op == "drop")
    });
    let other = surfaces_on(&world, &run)
        .into_iter()
        .find(|surface| surface["message"] == json!(gone))
        .expect("the finding about other is on the queue");
    assert_eq!(
        other["abandoned"],
        json!(true),
        "the drop left the finding about its node standing: {other:#}"
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_lacks("should other ship first?");
    let answers = answers_to(&world, &run, &dropped_key);
    assert_eq!(answers.len(), 1, "{answers:#?}");
    assert!(
        answers[0]["reply"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("`drop` removed 'other'")),
        "the answer does not name the drop: {:#}",
        answers[0]
    );
    let output = dropped.wait_with_output().expect("the question ends");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        answers_to(&world, &run, &standing_key).is_empty(),
        "a question about a node still in the graph was answered"
    );
    world
        .run(&["watch", &run, "--until", "surface", "--timeout", "0"])
        .exited(SURFACE_WAITING);

    // Answered by the manager, it releases the run like any question.
    world
        .run_with_stdin(
            &["reply", &run, "--correlation", &standing_key],
            &json!({"version": 2, "message": "yes, ship kept first"}).to_string(),
        )
        .exited(0);
    let output = standing.wait_with_output().expect("the question ends");
    assert!(String::from_utf8_lossy(&output.stdout).contains("ship kept first"));
    // And the finding about the node still in the graph is still a decision the
    // run is held on: no edit removed its node, so nothing discharged it.
    let kept = surfaces_on(&world, &run)
        .into_iter()
        .find(|surface| surface["message"] == json!(still))
        .expect("the finding about kept is on the queue");
    assert_ne!(kept["abandoned"], json!(true), "{kept:#}");
    world
        .run(&["watch", &run, "--until", "surface", "--timeout", "0"])
        .exited(SURFACE_WAITING);

    world.run(&["stop", &run, "--force"]).exited(0);
    world.until("the stop to be recorded", |world| {
        !world.events_of(&run, "run-stopped").is_empty()
    });
    for node in ["build", "other", "kept", "holder"] {
        world.release(&format!("{node}.go"));
    }

    // A question an earlier reply answered is refused by a later verdict naming
    // it even when that verdict carries the retry of its node: the removal is
    // committed, and answered nothing, because the question already had its
    // answer.
    world
        .run_with_stdin(
            &["reply", &run, "--correlation", &standing_key],
            &json!({
                "version": 2,
                "message": "and retry it too",
                "commands": [{
                    "op": "retry", "id": "kept",
                    "node": {
                        "id": "kept-again", "persona": "engineer",
                        "task": "## What\nDo kept again.\n\n## Why\nIt was stopped.\n\n\
                                 ## Acceptance criteria\n- kept is done."
                    }
                }]
            })
            .to_string(),
        )
        .exited(REFUSED);
    let answers = answers_to(&world, &run, &standing_key);
    assert_eq!(
        answers.len(),
        1,
        "a later reply appended to a question an earlier one answered: {answers:#?}"
    );

    // With nothing driving the run, `reply` applies its own edit before it
    // delivers its verdict — so a reply bound to the question by name and
    // carrying the retry of its node finds that question answered by its own
    // commit. Its verdict is recorded beside that answer rather than refused.
    let asked = asking_about(&world, &run, "holder", "should holder wait for kept?");
    let key = question_about(&world, &run, "holder");
    let holder_key = key.clone();
    world
        .run_with_stdin(
            &["reply", &run, "--correlation", &key],
            &json!({
                "version": 2,
                "message": "no; start it again on its own",
                "commands": [{
                    "op": "retry", "id": "holder",
                    "node": {
                        "id": "holder-again", "persona": "engineer",
                        "task": "## What\nDo holder again.\n\n## Why\nIt was stopped.\n\n\
                                 ## Acceptance criteria\n- holder is done."
                    }
                }]
            })
            .to_string(),
        )
        .exited(0);
    let answers = answers_to(&world, &run, &key);
    assert_eq!(answers.len(), 2, "{answers:#?}");
    assert!(
        answers.iter().any(|reply| reply["reply"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("`retry` of 'holder'"))),
        "the commit did not answer the question: {answers:#?}"
    );
    assert!(
        answers
            .iter()
            .any(|reply| reply["reply"]["message"] == json!("no; start it again on its own")),
        "the verdict beside the edit was not recorded against the question: {answers:#?}"
    );
    let _ = asked.wait_with_output().expect("the question ends");

    // And the same for a `drop` of the node the question is about.
    let asked = asking_about(
        &world,
        &run,
        "holder-again",
        "is holder-again still needed?",
    );
    let key = question_about(&world, &run, "holder-again");
    world
        .run_with_stdin(
            &["reply", &run, "--correlation", &key],
            &json!({
                "version": 2,
                "message": "no; drop it",
                "commands": [{"op": "drop", "id": "holder-again", "dependents": "detach"}]
            })
            .to_string(),
        )
        .exited(0);
    let answers = answers_to(&world, &run, &key);
    assert_eq!(answers.len(), 2, "{answers:#?}");
    assert!(
        answers.iter().any(|reply| reply["reply"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("`drop` removed 'holder-again'"))),
        "the drop did not answer the question: {answers:#?}"
    );
    assert!(
        answers
            .iter()
            .any(|reply| reply["reply"]["message"] == json!("no; drop it")),
        "the verdict beside the drop was not recorded against the question: {answers:#?}"
    );
    let _ = asked.wait_with_output().expect("the question ends");

    // The exception is the answering reply's alone: a later verdict naming a
    // question a removal already answered is refused, whether it carries no edit
    // or an edit of some other node, and appends nothing to it.
    let standing = answers_to(&world, &run, &holder_key).len();
    for commands in [
        json!([]),
        json!([{"op": "amend", "id": "kept", "text": "## What\nstill kept"}]),
    ] {
        world
            .run_with_stdin(
                &["reply", &run, "--correlation", &holder_key],
                &json!({"version": 2, "message": "and once more", "commands": commands})
                    .to_string(),
            )
            .exited(REFUSED);
        assert_eq!(
            answers_to(&world, &run, &holder_key).len(),
            standing,
            "a later reply appended to a question a removal already answered"
        );
    }
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Read every surface the run has waiting, as a supervisor does between looks.
fn read_everything(world: &World, run: &str) {
    for _ in 0..64 {
        let read = world.run(&["next", run]);
        read.exited(0);
        if read.json()["status"] != json!("surface") {
            return;
        }
    }
    panic!("`next` never ran out of surfaces on {run}");
}

/// Every live edit accepts what the loader accepts: an `add`, a `retry` and a
/// `requeue` whose resulting node is a `local-direct` consumer naming `consumes`
/// are each applied — under `fast` and under `published` alike — and each node
/// then behaves as its adoption says: a `fast` one is dispatched once its producer
/// has landed, before any release, and a `published` one is held on the release.
///
/// The loader stopped refusing that pair, and no live-edit check refuses it
/// either, so plan load and every edit give one answer by construction; this is
/// the journey that says the edits give it through the real binary.
#[test]
fn every_live_edit_accepts_a_local_direct_consumer_and_runs_it_by_its_adoption() {
    let world = World::new("edit-consumes-local-direct");
    world.write_graphs();
    world.repository("local-direct", &[]);
    let engine_repo = world.extra_repository("engine");
    // A probe with no answer: nothing is released for as long as this runs.
    let (script, _no_release) = world.probe_in(&engine_repo, "engine");
    world.releases(&format!(
        "version: 1\n\
         repositories:\n\
         \x20 - match: {{host: github.com, owner: owner, name: engine}}\n\
         \x20   default_target: crate\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {script}, timeout_seconds: 30}}\n\
         default:\n\x20 adoption: fast\n"
    ));
    let mut engine = lifecycle("engine", &[]);
    engine["repo"] = json!("engine");
    world.script("engine.work", "the engine's work\n");
    const ADOPTIONS: [&str; 2] = ["fast", "published"];
    let mut nodes = vec![engine];
    for adoption in ADOPTIONS {
        // A node to retry, failing on its own.
        nodes.push(agent(&format!("flaky-{adoption}"), &[]));
        world.script(&format!("flaky-{adoption}.fail"), "1");
        // A node to requeue: parked from the plan, and amended into a consumer.
        let mut parked = lifecycle(&format!("requeued-{adoption}"), &["engine"]);
        parked["parked"] = json!(true);
        nodes.push(parked);
    }
    let run = live(&world, "consumes-edited", nodes, &["engine"]);
    world.until("the nodes to retry to fail", |world| {
        ADOPTIONS.iter().all(|adoption| {
            world.events_of(&run, "node-settled").iter().any(|event| {
                event["labels"]["node"] == format!("flaky-{adoption}")
                    && event["payload"]["status"] == "failed"
            })
        })
    });

    let consuming = |id: &str, adoption: &str| {
        let mut node = lifecycle(id, &["engine"]);
        node["consumes"] = json!({"engine": "crate"});
        node["adoption"] = json!(adoption);
        node
    };
    let mut commands = Vec::new();
    for adoption in ADOPTIONS {
        commands
            .push(json!({"op": "add", "node": consuming(&format!("added-{adoption}"), adoption)}));
        commands.push(json!({"op": "retry", "id": format!("flaky-{adoption}"),
            "node": consuming(&format!("retried-{adoption}"), adoption)}));
        commands.push(
            json!({"op": "requeue", "id": format!("requeued-{adoption}"), "amend": {
                "consumes": {"engine": "crate"}, "adoption": adoption,
            }}),
        );
    }
    for id in ["added", "retried", "requeued"] {
        for adoption in ADOPTIONS {
            world.script(
                &format!("{id}-{adoption}.work"),
                &format!("{id}-{adoption} pins the engine\n"),
            );
        }
    }
    for command in &commands {
        world
            .run_with_stdin(&["reply", &run], &envelope(json!([command])))
            .exited(0)
            .err_lacks("consumes")
            .err_lacks("opens no change request");
    }
    world.until("every edit to commit", |world| {
        committed(world, &run).len() == commands.len()
    });
    let dispatched = |world: &World, node: &str| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == node)
    };
    for id in ["added", "retried", "requeued"] {
        for adoption in ADOPTIONS {
            assert!(
                !dispatched(&world, &format!("{id}-{adoption}")),
                "{id}-{adoption} was dispatched before its producer landed"
            );
        }
    }

    // The producer lands. Every `fast` consumer starts on its branch with no
    // release out; every `published` one is held on the release instead.
    world.release("engine.go");
    world.until("every fast consumer to be dispatched", |world| {
        ["added", "retried", "requeued"]
            .iter()
            .all(|id| dispatched(world, &format!("{id}-fast")))
    });
    world.until(
        "every published consumer to be held on the release",
        |world| {
            ["added", "retried", "requeued"].iter().all(|id| {
                world
                    .events_of(&run, "release-wait")
                    .iter()
                    .any(|event| event["labels"]["node"] == format!("{id}-published"))
            })
        },
    );
    assert!(world.events_of(&run, "release-arrived").is_empty());
    for id in ["added", "retried", "requeued"] {
        assert!(
            !dispatched(&world, &format!("{id}-published")),
            "{id}-published was dispatched with its release still out"
        );
    }
}
