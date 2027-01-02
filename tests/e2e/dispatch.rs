//! The `oneagentgraph` seam, against the real `oneagentgraph`.
//!
//! Every other journey here substitutes that sibling wholesale, which is what
//! let a run report success while the sibling was refusing every dispatch it was
//! sent: the double accepted a `--label` the real CLI reserves. The journeys
//! here close that gap from the other side — the real binary resolves the
//! graph, supervises the member, and stamps the stream, and the only thing
//! standing in is the paid model turn, replaced at oneharness's own
//! `ONEHARNESS_BIN_CLAUDE_CODE` override.

// llmlint: ignore-file[e2e_not_mocked] the layer under test is this crate's dispatch
// *through* `oneagentgraph`, and that layer is real here: the sibling's own compiled
// binary resolves the graph, prepares the member, supervises it, and stamps the stream.
// What stands in is the innermost layer of the stack — the paid model turn, which
// `oneagentgraph` reaches by calling `oneharness` as a library and which oneharness
// spawns as the harness the member's identity chain selected. It is swapped at
// oneharness's own documented `ONEHARNESS_BIN_CLAUDE_CODE` override, which knows
// nothing about this crate. There is no offline stand-in for a provider turn, and
// these journeys run inside `just check`, which has neither a credential nor a budget
// for one.

use crate::harness::{agent, human, plan_of, rows, World, REFUSED, REPORTING_MEMBER};
use serde_json::{json, Value};

#[cfg(unix)]
use crate::harness::end_process;

/// The bound on how many times one driver starts a run's observer graph again.
///
/// Spelled rather than imported: the crate under test keeps it in a private
/// module, and it is reached here exactly as an operator reaches it, through the
/// environment of the process being driven.
pub const OBSERVER_RESTARTS_ENV: &str = "ONEPIPELINE_OBSERVER_RESTARTS";

/// The effective oneharness configuration one member's dispatch was prepared
/// with, read off the run's own merged store.
///
/// `oneagentgraph` publishes the path it composed for each member on that
/// member's `member-started` — its base config, the persona delta and every
/// `--set` resolved by the sibling itself — so which file a dispatch really ran
/// under is a fact of this crate's published surface rather than something a
/// double reported back.
fn configs_of(world: &World, run: &str, member: &str) -> Vec<(String, String)> {
    let events = world.journal(run);
    let started: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "member-started")
        .filter(|event| event["labels"]["member"] == member)
        .collect();
    assert!(
        !started.is_empty(),
        "no member '{member}' started in {run}: {events:#?}"
    );
    started
        .into_iter()
        .map(|event| {
            let path = event["payload"]["config"]
                .as_str()
                .expect("the sibling publishes the config it launched the member with");
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path} unreadable: {e}"));
            let node = event["labels"]["onepipeline.node"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (node, text)
        })
        .collect()
}

/// The same for a member dispatched once, which is every journey that does not
/// retry one.
fn config_of(world: &World, run: &str, member: &str) -> String {
    configs_of(world, run, member).swap_remove(0).1
}

/// Leave a run whose one dispatchable node is ready and whose driver has gone.
///
/// A human gate that has been attested: the loop settled on it and returned, so
/// the run is undriven with work still to do — which is exactly the state an
/// `adopt` picks up, and the state a corrupt ledger has to be refused from.
fn ready_and_undriven(world: &World, run: &str, node: Value) {
    let path = world.plan(run, &plan_of(run, vec![human("approve", &[]), node]));
    world.run(&["start", &path, "--attach"]).exited(0);
    // The driver the paused launch handed its run to is ended, as a host going down would
    // end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended(run);
    world.run(&["attest", run, "approve"]).exited(0);
}

/// Both shipped relative graph paths are bound to the directory `start` was
/// launched from before either graph can create a workspace. The direct node
/// proves the second graph was read and its member actually ran.
#[test]
fn relative_default_graphs_dispatch_from_the_launch_directory() {
    let world = World::new("real-relative-defaults");
    world.write_graphs();
    let path = world.plan(
        "relative-defaults",
        &plan_of("relative-defaults", vec![agent("build", &[])]),
    );
    let mut command = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        // Relative, and resolved against the launch directory below.
        "--dag-graph",
        "graphs/dag-scope.yaml",
    ]);
    command
        .current_dir(&world.root)
        .env_remove("ONEPIPELINE_NODE_GRAPH");

    let started = world.run_on(command, "start relative defaults");
    started.exited(0).settled();
    assert!(
        world
            .turns()
            .iter()
            .any(|turn| turn.prompt.contains("Do build.")),
        "the node-scope graph did not dispatch its member: {}",
        world.dump()
    );
    let launch = world.run_json("relative-defaults", "launch.json");
    for field in ["graph", "node_graph"] {
        assert!(
            std::path::Path::new(launch[field].as_str().expect("a graph path")).is_absolute(),
            "{field} was not resolved at launch: {launch}"
        );
    }
    // The directory every member of this run worked in, and the sibling's own id
    // for the graph that drove it — both read back off the record rather than
    // inferred, because this is the *library* backend an attached launch takes,
    // and the other one is what the detached journeys exercise.
    assert_eq!(launch["dir"], json!(world.root));
    // Held against the run's own merged store rather than against anything this
    // test knows: each observer's `graph-started` carries the run id
    // `oneagentgraph` stamped on it, so a record naming anything else is a record
    // naming a run that never watched this one.
    //
    // Every one of them, because a driver starts another observer when the one
    // watching it stops: the record has to name each graph that has watched, in
    // the order they did, or a reader meeting one graph's records in this very
    // store could not say whose observer wrote them.
    let announced: Vec<String> = world
        .journal("relative-defaults")
        .into_iter()
        .filter(|event| event["kind"] == "graph-started" && event["labels"]["node"].is_null())
        .filter_map(|event| event["labels"]["run_id"].as_str().map(str::to_string))
        .collect();
    assert!(
        !announced.is_empty(),
        "no observer announced itself into the merged store"
    );
    let watched: Vec<String> = launch["observer_runs"]
        .as_array()
        .expect("the record names the graphs that have watched")
        .iter()
        .filter_map(|run| run.as_str().map(str::to_string))
        .collect();
    // A prefix rather than the whole list: the last graph this driver started
    // may have been asked to stop before its announcement reached the store,
    // which is a graph the record still has to name.
    assert!(
        watched.starts_with(&announced),
        "the record does not name the graphs that watched this run, in order: \
         {watched:?} against {announced:?}"
    );
    assert_eq!(
        launch["graph_run"],
        json!(watched.last()),
        "the run addresses a graph that is not the last one it started: {launch}"
    );
}

/// Plan-owned graph references have the same launch-directory semantics as
/// the defaults. Both levels actually dispatch through the real sibling: the
/// node graph runs the first lifecycle step and the step graph runs the second.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey
// verifies the root crate's resolution and dispatch of node and step graphs
// through the real sibling; the root source edge must own that behavior.
#[test]
fn relative_node_and_step_graph_overrides_dispatch_from_the_launch_directory() {
    let world = World::new("real-relative-plan-overrides");
    world.write_graphs();
    world.repository("local-direct", &[]);
    for (source, target) in [
        ("node-scope.yaml", "node-override.yaml"),
        ("node-scope.yaml", "step-override.yaml"),
    ] {
        std::fs::copy(world.graphs().join(source), world.root.join(target))
            .expect("the relative graph override is written");
    }
    // The copied graphs name their member's config relative to themselves, so
    // the file has to travel with them under the name they name it by.
    let worker_config = "oneharness-worker.toml";
    std::fs::copy(
        world.graphs().join(worker_config),
        world.root.join(worker_config),
    )
    .expect("the relative graphs' harness config is written");
    let selected = world.harness_config("selected");
    std::fs::copy(
        world.graphs().join(selected.trim_start_matches("./")),
        world.root.join(selected.trim_start_matches("./")),
    )
    .expect("the selected harness config is beside both copied graphs");
    // The real sibling's worker is the harness double, and it writes, so the
    // workstream publishes rather than failing on a branch its steps left level
    // with the base.
    world.script("harness.work", "the engineer wrote this");
    let node = json!({
        "id": "service",
        "repo": "service",
        "title": "feat: land the workstream",
        "agent_graph": "node-override.yaml",
        "sets": [format!("members.worker.oneharness_config={selected}")],
        "steps": [
            {"id": "implement", "persona": "engineer", "task": "## What\nimplement\n\n## Acceptance criteria\n- It is done."},
            {
                "id": "review",
                "persona": "reviewer",
                "task": "## What\nreview\n\n## Acceptance criteria\n- It is done.",
                "deps": ["implement"],
                "agent_graph": "step-override.yaml",
            },
        ],
    });
    let path = world.plan(
        "relative-plan-overrides",
        &plan_of("relative-plan-overrides", vec![node]),
    );
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    command.current_dir(&world.root);

    world
        .run_on(command, "start relative plan graph overrides")
        .exited(0)
        .settled();

    for (step, graph) in [
        ("implement", world.root.join("node-override.yaml")),
        ("review", world.root.join("step-override.yaml")),
    ] {
        let graph = graph
            .canonicalize()
            .expect("the expected relative graph path resolves");
        assert!(
            world
                .journal("relative-plan-overrides")
                .iter()
                .any(|event| {
                    event["kind"] == "graph-started"
                        && event["labels"]["node"] == "service"
                        && event["labels"]["step"] == step
                        && event["payload"]["graph"].as_str().is_some_and(|actual| {
                            std::fs::canonicalize(actual)
                                .map(|actual| actual == graph)
                                .unwrap_or(false)
                        })
                }),
            "{step} did not dispatch with its resolved graph: {}",
            world.dump()
        );
    }
    let turns = world.turns();
    assert_eq!(
        turns.len(),
        2,
        "both steps used the real sibling: {turns:?}"
    );
    assert!(
        turns.iter().all(|turn| turn.member == "selected"),
        "a step lost the node override: {turns:?}"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Both graphs a lifecycle node dispatches under are the ones its **launch**
/// resolved, and a fresh driver replays them.
///
/// The node-scope graph its work runs under, and the pr-author graph its change
/// request's body is drafted by: each is resolved once, at `start`, against the
/// directory the operator launched from, and recorded. `adopt` runs from
/// somewhere else, under an environment naming a *different* node graph — what
/// the dispatches run under is the launch record either way.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey
// verifies the root crate's launch record and adoption dispatch through the
// real sibling, so it follows root source changes rather than note journeys.
#[test]
fn a_lifecycle_nodes_two_graphs_are_the_ones_its_launch_resolved() {
    let world = World::new("lifecycle-recorded-default-graph");
    world.repository("local-direct", &[]);
    world.script("driver.wait", "hold");
    world.script("service.work", "the worker wrote this\n");
    let launch_graph = crate::harness::repo_file("graphs/node-scope.yaml");
    let later_graph = world.root.join("later-node-scope.yaml");
    std::fs::copy(&launch_graph, &later_graph).expect("the later graph is written");
    let drafting = world.pr_author_graph();
    let mut service = crate::harness::lifecycle("service", &["approve"]);
    service["deps"] = json!(["approve"]);
    service["sets"] = json!(["members.worker.agent.model=service"]);
    let path = world.plan(
        "recorded-lifecycle-graph",
        &plan_of(
            "recorded-lifecycle-graph",
            vec![human("approve", &[]), service],
        ),
    );
    let mut start = world.cmd(&[
        "start",
        &path,
        "--attach",
        "--pr-author-graph",
        &drafting,
        "--node-set",
        "members.worker.agent.model=run",
    ]);
    start.env("ONEPIPELINE_NODE_GRAPH", &launch_graph);
    world
        .run_on(start, "start recorded lifecycle graph")
        .exited(0);
    // The driver the paused launch handed its run to is ended, as a host going down
    // would end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended("recorded-lifecycle-graph");

    // Recorded, which is what makes it replayable at all: a launcher that
    // resolved the reference and kept it to itself would leave every later
    // driver to guess.
    assert_eq!(
        world.run_json("recorded-lifecycle-graph", "launch.json")["pr_author_graph"],
        json!(drafting),
        "the launch record does not name the graph the launch was given"
    );
    world
        .run(&["attest", "recorded-lifecycle-graph", "approve"])
        .exited(0);
    // A fresh driver, under an environment naming a *different* node graph: what
    // the dispatches run under is the state the launch recorded, never whatever
    // this process happens to be pointed at.
    let mut adopted = world.cmd(&["adopt", "recorded-lifecycle-graph"]);
    adopted.env("ONEPIPELINE_NODE_GRAPH", &later_graph);
    world
        .run_on(adopted, "adopt with a changed live node graph")
        .exited(0);

    let invocations = world.invocations();
    let relevant: Vec<&Value> = invocations
        .iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=service"))
        })
        .collect();
    let under = |persona: &str| -> Vec<&Value> {
        relevant
            .iter()
            .filter(|call| {
                call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == persona))
            })
            .copied()
            .collect()
    };
    let drafts = under("onepipeline.persona=pr-author");
    assert_eq!(
        drafts.len(),
        1,
        "the body drafting dispatch did not run after adoption: {relevant:?}"
    );
    assert_eq!(
        drafts[0]["args"][1], drafting,
        "the drafting dispatch ran a graph the launch did not record: {drafts:?}"
    );
    assert!(
        !drafts[0]["args"]
            .as_array()
            .expect("argv")
            .iter()
            .any(|arg| arg
                .as_str()
                .is_some_and(|s| s.starts_with("members.worker.agent.model="))),
        "the drafting dispatch inherited node overrides: {drafts:?}"
    );
    let worked = under("onepipeline.persona=engineer");
    assert!(
        !worked.is_empty(),
        "the node never dispatched: {relevant:?}"
    );
    assert!(
        worked
            .iter()
            .all(|call| call["args"][1] == launch_graph.to_string_lossy().as_ref()),
        "a lifecycle dispatch re-read the live graph instead of launch state: {worked:?}"
    );
    assert!(
        worked.iter().all(|call| {
            call["args"]
                .as_array()
                .expect("argv")
                .windows(2)
                .rfind(|pair| pair[0] == "--set")
                .is_some_and(|pair| pair[1] == "members.worker.agent.model=service")
        }),
        "the node override did not win on its dispatch: {worked:?}"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

#[test]
fn an_unreadable_relative_graph_names_its_launch_base() {
    let world = World::new("relative-graph-error");
    let path = world.plan(
        "relative-error",
        &plan_of("relative-error", vec![agent("build", &[])]),
    );
    let mut command = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        "graphs/missing-dag.yaml",
    ]);
    command.current_dir(&world.root);

    let failed = world.run_on(command, "start missing relative graph");
    failed.exited(crate::harness::REFUSED);
    failed.err_has("graphs/missing-dag.yaml");
    failed.err_has(&world.root.to_string_lossy());
}

/// A graph reference that is *there* and holds nothing is refused by that, and
/// refused identically wherever the launch runs.
///
/// `""` joined onto the launch directory **is** the launch directory, so a
/// reference holding nothing used to mean whatever the host answers for opening
/// a directory — read on Linux, refused on Windows — and neither of those is
/// what the operator wrote. Refused before anything is joined or opened, so the
/// ending is a property of the launch rather than of the platform it ran on.
/// What names no graph at all names none; both spellings driven here, because a
/// blank arrives from argv and from a plan a planner templated alike.
#[test]
fn a_blank_graph_reference_is_refused_before_any_path_is_read() {
    let world = World::new("blank-graph-reference");
    world.write_graphs();
    let cases: [(&str, Vec<String>, Value); 2] = [
        (
            "blank-observer",
            vec!["--dag-graph".to_string(), String::new()],
            agent("build", &[]),
        ),
        (
            "blank-node-override",
            Vec::new(),
            json!({
                "id": "build",
                "persona": "engineer",
                "task": "## What\nbuild\n\n## Acceptance criteria\n- It is done.",
                "agent_graph": "",
            }),
        ),
    ];

    for (name, extra, node) in cases {
        let path = world.plan(name, &plan_of(name, vec![node]));
        let mut args = vec!["start".to_string(), path.clone(), "--attach".to_string()];
        args.extend(extra);
        let mut command =
            world.agentgraph_cmd(&args.iter().map(String::as_str).collect::<Vec<_>>());
        command.current_dir(&world.root);

        let failed = world.run_on(command, "start with a blank graph reference");
        failed.exited(REFUSED);
        failed.err_has("graph reference is blank");
        assert!(
            !world.run_file(name, "launch.json").exists(),
            "{name} minted a run for a reference nothing could resolve"
        );
    }
}

#[test]
fn an_unreadable_relative_node_graph_names_its_launch_base() {
    let world = World::new("relative-node-graph-error");
    world.write_graphs();
    let path = world.plan(
        "relative-node-error",
        &plan_of("relative-node-error", vec![agent("build", &[])]),
    );
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    command
        .current_dir(&world.root)
        .env("ONEPIPELINE_NODE_GRAPH", "graphs/missing-node.yaml");

    let failed = world.run_on(command, "start missing relative node graph");
    failed.exited(crate::harness::REFUSED);
    failed.err_has("graphs/missing-node.yaml");
    failed.err_has(&world.root.to_string_lossy());
}

#[test]
fn unreadable_relative_plan_graphs_name_their_path_and_launch_base() {
    let world = World::new("relative-plan-graph-errors");
    world.write_graphs();
    world.repository("local-direct", &[]);
    let cases = [
        (
            "missing-node-override",
            json!({
                "id": "build",
                "persona": "engineer",
                "task": "## What\nbuild\n\n## Acceptance criteria\n- It is done.",
                "agent_graph": "graphs/missing-node-override.yaml",
            }),
            "graphs/missing-node-override.yaml",
        ),
        (
            "missing-step-override",
            json!({
                "id": "service",
                "repo": "service",
                "title": "feat: land the workstream",
                "steps": [{
                    "id": "implement",
                    "persona": "engineer",
                    "task": "## What\nimplement\n\n## Acceptance criteria\n- It is done.",
                    "agent_graph": "graphs/missing-step-override.yaml",
                }],
            }),
            "graphs/missing-step-override.yaml",
        ),
    ];

    for (name, node, missing) in cases {
        let path = world.plan(name, &plan_of(name, vec![node]));
        let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
        command.current_dir(&world.root);

        let failed = world.run_on(command, &format!("start {name}"));
        failed.exited(crate::harness::REFUSED);
        failed.err_has(missing);
        failed.err_has(&world.root.to_string_lossy());
    }
}

#[test]
fn broken_launch_records_refuse_the_adoption_before_direct_or_lifecycle_dispatch() {
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI command corrupts or removes
    // its own ledger. These are external-state faults (partial write or cleanup), so the
    // arrangement mutates that persisted boundary; every observation and asserted
    // refusal still goes through the compiled CLI.
    let direct = World::new("corrupt-launch-direct");
    let mut build = agent("build", &["approve"]);
    build["deps"] = json!(["approve"]);
    ready_and_undriven(&direct, "corrupt-direct", build);
    std::fs::write(direct.run_file("corrupt-direct", "launch.json"), "not json")
        .expect("the launch record is corrupted");
    direct
        .run(&["adopt", "corrupt-direct"])
        .exited(crate::harness::REFUSED)
        .err_has("launch.json");

    let lifecycle_world = World::new("missing-launch-lifecycle");
    lifecycle_world.repository("local-direct", &[]);
    let mut service = crate::harness::lifecycle("service", &["approve"]);
    service["deps"] = json!(["approve"]);
    ready_and_undriven(&lifecycle_world, "missing-lifecycle", service);
    std::fs::remove_file(lifecycle_world.run_file("missing-lifecycle", "launch.json"))
        .expect("the launch record is removed");
    lifecycle_world
        .run(&["adopt", "missing-lifecycle"])
        .exited(crate::harness::REFUSED)
        .err_has("launch.json");
    // llmlint: ignore-end[tests_mirror_real_usage]
}

#[test]
fn a_legacy_launch_without_a_node_graph_fails_instead_of_reading_live_environment() {
    // llmlint: ignore-block[tests_mirror_real_usage] an older launch-record producer is
    // not a CLI operation this build can invoke. Writing that historical schema shape is
    // the necessary fault arrangement; the adoption and its refusal use the compiled CLI.
    let world = World::new("legacy-empty-node-graph");
    let mut build = agent("build", &["approve"]);
    build["deps"] = json!(["approve"]);
    ready_and_undriven(&world, "legacy-empty", build);
    let path = world.run_file("legacy-empty", "launch.json");
    let mut launch: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("the launch record reads"))
            .expect("the launch record parses");
    launch["node_graph"] = json!("");
    std::fs::write(&path, serde_json::to_vec_pretty(&launch).unwrap())
        .expect("the legacy launch record is written");

    let mut driving = world.cmd(&["adopt", "legacy-empty"]);
    driving.env(
        "ONEPIPELINE_NODE_GRAPH",
        world.graphs().join("node-scope.yaml"),
    );
    world
        .run_on(driving, "adopt legacy-empty")
        .exited(crate::harness::REFUSED)
        .err_has("has no resolved node graph");
    // llmlint: ignore-end[tests_mirror_real_usage]
}

/// A run launched before projects replaced plan paths remains operable.
// llmlint: ignore-block[tests_mirror_real_usage] an older launch-record producer is not a
// CLI operation this build can invoke. Replacing only the source field with the exact
// historical `plan` spelling arranges persisted pre-upgrade input; the current public
// `status` and `adopt` commands drive the compatibility behavior under test.
#[test]
fn a_legacy_plan_path_launch_record_is_still_reportable_and_adoptable() {
    let world = World::new("legacy-plan-launch-record").on_journey_clock_with_backstops();
    let mut build = agent("build", &["approve"]);
    build["deps"] = json!(["approve"]);
    ready_and_undriven(&world, "legacy-plan", build);

    let path = world.run_file("legacy-plan", "launch.json");
    let mut launch = world.run_json("legacy-plan", "launch.json");
    launch
        .as_object_mut()
        .expect("a launch record")
        .remove("project");
    launch["plan"] = json!("/retired/plan.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&launch).unwrap())
        .expect("the historical launch record is installed");

    world.run(&["status", "legacy-plan"]).exited(0);
    // A launch record naming no project the store can resolve projects nothing, so the adopting
    // driver's wait for its write-back's first attempt runs to its bound — a backstop, measured
    // on the journey's clock and passed there rather than sat out.
    let first_attempts = world
        .clock()
        .passing(&["deadline:write-back-first-attempt"]);
    world
        .run(&["adopt", "legacy-plan"])
        .exited(0)
        .out_has("\"settlement\":\"complete\"");
    drop(first_attempts);
}
// llmlint: ignore-end[tests_mirror_real_usage]

#[test]
fn launch_overrides_reach_the_graphs_that_actually_run() {
    let world = World::new("real-overrides");
    world.write_graphs();
    std::fs::write(
        world.graphs().join("dag-override.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n# DAG_OVERRIDE\n",
    )
    .expect("the dag override config is written");
    std::fs::write(
        world.graphs().join("node-override.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n# NODE_OVERRIDE\n",
    )
    .expect("the node override config is written");
    let path = world.plan(
        "overrides",
        &plan_of("overrides", vec![agent("build", &[])]),
    );

    let started = world.run_on_agentgraph(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
        "--set",
        "members.monitor.oneharness_config=./dag-override.toml",
        "--node-set",
        "members.worker.oneharness_config=./node-override.toml",
    ]);
    started.exited(0).settled();

    // Which config each member was prepared with, off the run's own store, and
    // that each of them then really ran — an override that reached a member
    // nobody started is an override that reached nothing.
    let turns = world.turns();
    for (member, marker, job) in [
        ("monitor", "DAG_OVERRIDE", "Observe this run"),
        ("worker", "NODE_OVERRIDE", "Do build."),
    ] {
        let config = config_of(&world, "overrides", member);
        assert!(
            config.contains(marker),
            "the {member} member did not receive its override: {config}"
        );
        assert!(
            turns.iter().any(|turn| turn.prompt.contains(job)),
            "the {member} member never ran its turn: {turns:?}"
        );
    }
}

/// The plan's persona is a graph setting, not merely a label on the dispatch.
/// The real sibling's content-addressed run record, read back through the
/// sibling's own `history` reader, proves that it resolved the requested persona
/// while preparing the member that subsequently ran. That is evidence from the
/// actual graph invocation, not this crate's event label.
#[test]
fn a_plan_persona_reaches_the_member_that_actually_runs() {
    let world = World::new("real-plan-persona");
    world.write_graphs();
    std::fs::write(
        world.graphs().join("requested-reviewer.yaml"),
        "name: requested-reviewer\nsystem_prompt: Review the change.\nuser:\n  persona: Demand evidence.\n",
    )
    .expect("the requested persona is written");
    let mut node = agent("review", &[]);
    node["persona"] = Value::from("./requested-reviewer.yaml");
    let path = world.plan("plan-persona", &plan_of("plan-persona", vec![node]));

    // Held open, and launched detached, so the record is read at the one moment
    // it has no writer. The sibling resolves every ref and records the inventory
    // *before* it starts a member, and replaces that record in place once more as
    // the run settles — on a process the dispatch's own teardown is by then
    // entitled to end. A journey that read afterwards was racing that
    // replacement, and a record it caught part way through parses as nothing,
    // which reads exactly like a persona that never arrived: that is how this
    // journey failed twice on a loaded runner while the persona had in fact
    // reached the member. With the turn held there is no writer left to race —
    // the inventory is on disk and nothing touches it again until this journey
    // lets the turn go.
    world.script("turn.hold", "");
    let launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    world.run_on(launch, "start plan-persona").exited(0);
    world.until("the node's member to take its turn", |world| {
        world
            .turns()
            .iter()
            .any(|turn| turn.prompt.contains("Do review."))
    });

    // Read the record back through `oneagentgraph history`, which is the reader
    // the sibling publishes for it — `history` lists the runs under the state
    // directory and `history show` prints one record whole. Nothing here opens a
    // file under that directory: where the record is kept, and whether it is a
    // file at all, is the sibling's to change.
    let state = world.graph_state();
    let sibling = |args: &[&str]| -> std::process::Output {
        onepipeline_testfakes::profile::process::Command::new(crate::harness::oneagentgraph_binary())
            .args(args)
            .env("ONEAGENTGRAPH_STATE_DIR", &state)
            .output()
            .expect("the real oneagentgraph runs")
    };
    // Each read is asserted rather than skipped on, because the member is running
    // and the run it belongs to therefore exists: a listing that answers with
    // nothing, and a record the sibling cannot print, are two different faults and
    // neither of them is a persona that failed to arrive. Reported as themselves,
    // with what the sibling said, so a failure here names the fault it is.
    let listed = sibling(&["history"]);
    let runs: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.split('\t').next().map(str::to_string))
        .collect();
    assert!(
        !runs.is_empty(),
        "the sibling lists no run at all while its member is taking a turn: it exited {:?} \
         saying {:?}",
        listed.status.code(),
        String::from_utf8_lossy(&listed.stderr)
    );
    let records: Vec<Value> = runs
        .iter()
        .map(|run| {
            let shown = sibling(&["history", "show", run]);
            serde_json::from_slice(&shown.stdout).unwrap_or_else(|error| {
                panic!(
                    "the sibling cannot print the record it listed for {run}: {error}; it exited \
                     {:?} saying {:?}",
                    shown.status.code(),
                    String::from_utf8_lossy(&shown.stderr)
                )
            })
        })
        .collect();
    assert!(
        records.iter().any(|record| {
            record["refs"].as_array().is_some_and(|refs| {
                refs.iter()
                    .any(|reference| reference["origin"] == "./requested-reviewer.yaml")
            })
        }),
        "the graph that dispatched the member did not resolve the plan's persona: {records:?}"
    );

    // Let the held turn finish, so the run this journey started ends the way any
    // other does rather than being taken down with the world.
    world.release("turn.go");
    world.release("turn.settle");
}

/// Node-scope overrides survive losing the driver that originally launched the
/// run. The adopted driver, rather than the original one, dispatches the node.
#[test]
fn adoption_retains_node_overrides_for_later_dispatches() {
    let world = World::new("real-adopted-node-override");
    world.write_graphs();
    // The first dispatch fails, so the run settles with work still to do and
    // nothing driving it — which is the state `adopt` is for.
    world.script("harness.fail", "");
    std::fs::write(
        world.graphs().join("adopted-node.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n# ADOPTED_NODE_OVERRIDE\n",
    )
    .expect("the adopted node config is written");
    let path = world.plan(
        "adopted-override",
        &plan_of("adopted-override", vec![agent("build", &[])]),
    );
    let mut start = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--node-set",
        "members.worker.oneharness_config=./adopted-node.toml",
    ]);
    start
        .current_dir(&world.root)
        .env("ONEPIPELINE_NODE_GRAPH", "graphs/node-scope.yaml");
    world.run_on(start, "start adopted-override");
    world.until("the run to settle on the failure", |world| {
        world.run_file("adopted-override", "result.json").is_file()
    });

    // A replacement for the failed node, applied to a run nothing is driving.
    std::fs::remove_file(world.fakes.join("harness.fail")).expect("the failure is cleared");
    world
        .run_with_stdin(
            &["reply", "adopted-override"],
            &json!({
                "version": 2,
                "commands": [{
                    "op": "retry",
                    "id": "build",
                    "node": {"id": "build-2", "persona": "engineer",
                             "task": "## What\nDo build.\n\n## Why\nIt failed.\n\n\
                                      ## Acceptance criteria\n- build is done."},
                }],
            })
            .to_string(),
        )
        .exited(0);

    // The adopted driver dispatches it, from another directory and under an
    // environment naming no graph at all: what it runs under is the overrides
    // the launch recorded.
    let mut adopt = world.agentgraph_cmd(&["adopt", "adopted-override"]);
    adopt
        .current_dir(&world.project)
        .env("ONEPIPELINE_NODE_GRAPH", "missing-node.yaml");
    let adopted = world.run_on(adopt, "adopt adopted-override");
    adopted.exited(0).settled();

    // The replacement node's own dispatch, picked out by the node it was for,
    // and the turn it then ran — the override reaching a member nobody started
    // would be the override reaching nothing.
    let configs = configs_of(&world, "adopted-override", "worker");
    let retried = configs
        .iter()
        .find(|(node, _)| node == "build-2")
        .unwrap_or_else(|| panic!("the replacement node was never dispatched: {configs:?}"));
    assert!(
        retried.1.contains("ADOPTED_NODE_OVERRIDE"),
        "the node dispatched after adoption did not run under its retained override: {}",
        retried.1
    );
    let turns = world.turns();
    assert!(
        turns.iter().any(|turn| turn.prompt.contains("It failed.")),
        "the replacement node's turn never ran: {turns:?}"
    );
}

/// The scratch directory a node dispatch is promised reaches the turn the
/// **library backend** runs.
///
/// The stack production takes. Read off the turn process itself, the harness
/// child at the bottom of it, so what is asserted is what an agent would hold.
/// No `ONEPIPELINE_ONEAGENTGRAPH_BIN`, because its absence is what makes the
/// graph under the dispatch this build's own rather than an installed sibling's.
#[test]
fn a_dispatchs_scratch_directory_reaches_the_turn_the_library_backend_runs() {
    let world = World::new("real-scratch");
    world.write_graphs();
    let path = world.plan("scratch", &plan_of("scratch", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0)
        .settled();

    let turns = world.turns();
    let worker = turns
        .iter()
        .find(|turn| turn.member == "worker")
        .unwrap_or_else(|| panic!("the node's own member never ran a turn: {turns:?}"));
    let at = std::path::Path::new(&worker.scratch);
    assert!(
        at.is_absolute(),
        "the turn was handed {:?}, which is not an absolute path\n{}",
        worker.scratch,
        world.dump()
    );
    assert!(
        !at.exists(),
        "settled scratch still exists: {}",
        at.display()
    );
    assert!(!world.run_file("scratch", "scratch").exists());
    assert_eq!(world.events_of("scratch", "scratch-removed").len(), 1);
}

/// Every reading a turn took of the scratch directory it was given, as
/// `(job, phase, path)`, in the order the turns took them.
fn scratch_readings(world: &World) -> Vec<(String, String, String)> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "claude-scratch")
        .map(|call| {
            let at = |n: usize| {
                call["args"][n]
                    .as_str()
                    .unwrap_or_else(|| panic!("a scratch reading is three strings: {call}"))
                    .to_string()
            };
            (at(0), at(1), at(2))
        })
        .collect()
}

/// Two dispatches running at once each hold their **own** scratch directory, and
/// hold it for as long as they run.
///
/// The promise is per *dispatch*, and the only thing that can break it is another
/// dispatch — so the scenario has to be two of them alive at the same instant.
/// Both turns are held at a barrier that releases when both have arrived, so each
/// one's second reading is taken while the other is demonstrably inside its own
/// dispatch. A value the two shared, or one either could overwrite, is a value
/// that has been overwritten by then.
///
/// Both halves are asserted, because either alone proves nothing: that the two
/// turns hold *different* directories, and that neither turn's own value moved
/// between its two readings. And each directory is written to at both readings,
/// so "exists and is writable" is a fact about the whole dispatch rather than
/// about the moment it started.
///
/// Driven against the real `oneagentgraph` — no `ONEPIPELINE_ONEAGENTGRAPH_BIN` —
/// because the sharing this closes was the sibling's library path composing a
/// member's environment from the hosting process's.
#[test]
fn concurrent_dispatches_each_hold_their_own_scratch_directory_throughout() {
    let world = World::new("real-scratch-concurrent");
    world.write_graphs();
    // Two parties: the two nodes below, which have nothing between them and so
    // are ready on the same pass.
    world.script("turn.concurrent", "2");
    let path = world.plan(
        "concurrent",
        &plan_of(
            "concurrent",
            vec![agent("first", &[]), agent("second", &[])],
        ),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0)
        .settled();

    // The barrier released, so both dispatches really were in flight together —
    // a journey where one ran after the other would have failed in the double —
    // and each party is the directory it was holding when it arrived, so this
    // file *is* the set of directories that were live at one instant.
    let arrived = std::fs::read_to_string(world.fakes.join("turn.concurrent.arrived"))
        .unwrap_or_else(|error| panic!("no barrier was reached: {error}\n{}", world.dump()));
    let live: std::collections::BTreeSet<&str> = arrived
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        live.len(),
        2,
        "two dispatches in flight at one instant were not holding two directories: \
         {arrived:?}\n{}",
        world.dump()
    );

    let readings = scratch_readings(&world);
    let held = |job: &str| -> Vec<(String, String)> {
        readings
            .iter()
            .filter(|(prompt, _, _)| prompt.contains(job))
            .map(|(_, phase, at)| (phase.clone(), at.clone()))
            .collect()
    };

    let mut each = Vec::new();
    for job in ["Do first.", "Do second."] {
        let taken = held(job);
        assert_eq!(
            taken.len(),
            2,
            "{job} did not read its scratch directory on both sides of the barrier: \
             {readings:?}\n{}",
            world.dump()
        );
        assert_eq!(taken[0].0, "entered");
        assert_eq!(taken[1].0, "beside the others");
        assert_eq!(
            taken[0].1, taken[1].1,
            "{job} was holding one scratch directory when it started and another while \
             its sibling dispatch ran: {taken:?}"
        );
        let at = std::path::PathBuf::from(&taken[1].1);
        assert!(
            at.is_absolute(),
            "{job} was given {at:?}, which is not absolute"
        );
        assert!(
            !at.exists(),
            "settled scratch still exists: {}",
            at.display()
        );
        each.push(at);
    }
    assert_ne!(
        each[0], each[1],
        "two dispatches running at once were handed one directory between them: {each:?}"
    );
    // And they are the two the barrier saw live together, so the readings above
    // are of the same instant this journey proved was concurrent.
    assert_eq!(
        each.iter()
            .map(|at| at.display().to_string())
            .collect::<std::collections::BTreeSet<String>>(),
        live.iter().map(|at| (*at).to_owned()).collect(),
    );

    // And both nodes really ran to a settlement, so none of the above is a
    // property of a dispatch that never happened.
    let settled = world.events_of("concurrent", "node-settled");
    assert_eq!(settled.len(), 2, "{settled:?}\n{}", world.dump());
}

/// A whole run, dispatched through the real sibling: the plan is launched, its
/// driver is a real graph run, the node's dispatch is another, and a member runs
/// in each.
///
/// This is the journey the reserved-label collision broke. It failed as a run
/// that recorded a launch and never dispatched anything, so the assertions are
/// on what the member was actually asked to do, not only on the exit code.
#[test]
fn a_plan_dispatches_through_the_real_oneagentgraph_and_its_members_run() {
    let world = World::new("real-dispatch");
    world.write_graphs();
    let path = world.plan("real", &plan_of("real", vec![agent("build", &[])]));

    let started = world.run_on_agentgraph(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    started.exited(0).settled();
    let run = started.json()["run_id"]
        .as_str()
        .expect("the launch named its run")
        .to_string();

    // Two members really ran, each on the job its graph gave it. The run's own
    // store says a member was *started* and which config it was prepared with;
    // what it was asked to do is prose the library hands the turn in memory, so
    // the turn itself is what says it — which is also the stronger claim, a
    // member started and a member that ran being different facts.
    for (member, job) in [("monitor", "Observe this run"), ("worker", "Do build.")] {
        let prompt = world.turn_of(member);
        assert!(
            prompt.contains(job),
            "the {member} member was not given its own job: {prompt}"
        );
        assert!(
            !config_of(&world, &run, member).is_empty(),
            "the {member} member was started with an empty configuration"
        );
    }

    // The envelope the handshake spent is still in the stream. Learning that the
    // graph started means reading its first line, and that line is the event
    // saying the driver began — read to settle the launch and then replayed at
    // the head, not consumed by it. Swallowed, a run's own record would begin
    // with the driver already working and nothing saying it ever started.
    assert!(
        world
            .journal(&run)
            .iter()
            .any(|event| event["source"] == "agentgraph"
                && event["kind"] == "graph-started"
                && event["labels"]["node"].is_null()),
        "the driver's own start never reached the merged store: {}",
        world.dump()
    );

    // And each of them worked: a turn is what the sibling reports when the
    // member it launched produced something, so a graph that only *started* a
    // member does not get one.
    assert!(
        world
            .journal(&run)
            .iter()
            .any(|event| event["kind"] == "turn-activity"),
        "no member reported a turn: {}",
        world.dump()
    );

    // And the node settled on what that member did.
    assert_eq!(
        world.run_json(&run, "result.json")["state"],
        "complete",
        "the run did not settle: {}",
        world.dump()
    );
    let journal = world.journal(&run);
    let graph_settled = journal
        .iter()
        .position(|event| {
            event["source"] == "agentgraph"
                && event["kind"] == "graph-settled"
                && event["labels"]["node"] == "build"
        })
        .expect("the linked graph published its terminal event");
    let node_settled = journal
        .iter()
        .position(|event| event["kind"] == "node-settled" && event["labels"]["node"] == "build")
        .expect("the terminal graph event settled its node");
    assert!(
        graph_settled < node_settled,
        "the node settled without relaying the linked graph's terminal answer: {}",
        world.dump()
    );

    // The sibling's own envelopes are in the merged store, under the node they
    // belong to — which is the namespacing working end to end: the label was
    // accepted on the way out and read back on the way in.
    let relayed: Vec<serde_json::Value> = world
        .journal(&run)
        .into_iter()
        .filter(|event| event["source"] == "agentgraph" && event["labels"]["node"] == "build")
        .collect();
    assert!(
        !relayed.is_empty(),
        "no relayed envelope belongs to the node: {}",
        world.dump()
    );
    for event in relayed {
        assert_eq!(
            event["labels"]["onepipeline.run_id"],
            run.as_str(),
            "{event}"
        );
        assert_ne!(
            event["labels"]["run_id"],
            run.as_str(),
            "the graph run's own id was overwritten by this run's: {event}"
        );
    }
}

/// A terminal graph event settles its node without waiting for graph-final
/// process reaping to disconnect the sibling's event channel.
///
/// The library run is still where it always was — one process further down, in
/// the `drive` child a dispatch is retained with — so what this reaches is the
/// same channel it always reached, through the pipe that child writes on.
///
/// The one thing that child *is* held for sits between the announcement and
/// the reap: the sibling's write of its ending onto the run record, which
/// `a_dispatch_records_its_ending_before_its_launch_can_exit` is about. So the
/// record is read here too, once the node has settled — it carries the ending,
/// and the reaper's kill has not landed — which is what says the launch was
/// released on the record rather than on the bound behind it: a launch that
/// sat out that bound would have let the reap run first.
#[cfg(unix)]
#[test]
fn a_dispatch_settles_on_its_terminal_event_while_the_graphs_final_reaper_runs() {
    let world = World::new("real-terminal-before-reap");
    world.write_graphs();
    world.script("harness.outlives-graph", "");
    let path = world.plan(
        "terminal-before-reap",
        &plan_of("terminal-before-reap", vec![agent("build", &[])]),
    );
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    let mut launch = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the attached launch starts");
    world.until("the node to settle", |world| {
        !world
            .events_of("terminal-before-reap", "node-settled")
            .is_empty()
    });

    let pid: u32 = std::fs::read_to_string(world.fakes.join("harness.outlives-graph.pid"))
        .expect("the process held for graph-final teardown recorded its pid")
        .trim()
        .parse()
        .expect("the process recorded a pid");
    let still_running = onepipeline_testfakes::profile::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .expect("the host answers about the fixture process")
        .success();
    if still_running {
        end_process(pid);
    }
    assert!(
        still_running,
        "the node waited for graph-final reaping instead of settling on graph-settled"
    );
    let graph_run = world.events_of("terminal-before-reap", "graph-started")[0]["labels"]["run_id"]
        .as_str()
        .expect("the sibling's own run id is on its announcement")
        .to_string();
    let recorded = oneagentgraph::history::show(&world.graph_state(), &graph_run)
        .unwrap_or_else(|error| panic!("the settled node's record does not read back: {error}"));
    assert!(
        recorded.finished_ms.is_some(),
        "the node settled ahead of its record's ending: {recorded:?}"
    );
    let status = launch.wait().expect("the attached launch exits");
    assert!(status.success(), "the attached launch failed: {status}");
}

/// The graph-final survivor a dispatch of a detached run leaves — the judge
/// double's `outlive-the-graph`, which ignores `SIGTERM` — ends with the world
/// that launched the run, even after the turn that started it has exited, the
/// run has finished, and its driver is gone.
///
/// No walk from this test reaches it: its parent was the provider turn, which
/// has exited, so it belongs to `init`. It is not in the retained driver's group
/// either: oneharness leads a group of its own for every harness process it
/// runs, and the survivor inherits its starter's. That group is what the
/// survivor registered with the world, so the world's teardown ends it. Neither
/// the survivor nor the driver is ended here: the world is dropped as a
/// journey's is, and the host's process table is what is asked afterwards.
#[cfg(unix)]
#[test]
fn a_detached_runs_graph_final_survivor_ends_with_the_world_that_launched_it() {
    use crate::harness::{live_members_of, process_ended, process_group_of};

    let run = "survivor-of-a-detached-run";
    let (survivor, group) = {
        let world = World::new("survivor-detached");
        world.write_graphs();
        world.script("harness.outlives-graph", "");
        let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
        world
            .run_on_agentgraph(&["start", &path, "--detach"])
            .exited(0);
        let read_pid = |name: &str| -> u32 {
            let at = world.fakes.join(name);
            world.until(&format!("{name} to be written"), |_| {
                std::fs::read_to_string(&at).is_ok_and(|said| said.ends_with('\n'))
            });
            std::fs::read_to_string(&at)
                .expect("the pid is written")
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("{name} holds no pid"))
        };
        let survivor = read_pid("harness.outlives-graph.pid");
        let turn = read_pid("harness.outlives-graph.by");
        let driver = u32::try_from(
            world.run_json(run, "launch.json")["pid"]
                .as_u64()
                .expect("the launch record names its driver"),
        )
        .expect("a pid");
        world.until("the turn that started the survivor to exit", |_| {
            process_ended(turn)
        });
        assert!(
            !process_ended(survivor),
            "the survivor at pid {survivor} had ended before the teardown, so this proves \
             nothing about it"
        );
        let group = process_group_of(survivor).expect("the survivor is running");
        assert_eq!(
            group, turn,
            "the survivor at pid {survivor} is not in the group of the exited turn that \
             started it"
        );
        assert_ne!(
            Some(group),
            process_group_of(std::process::id()),
            "the survivor is in this test's own group, which a walk of it would reach anyway"
        );
        assert_ne!(
            group, driver,
            "the survivor is in the driver's group, not the one its turn led"
        );
        (survivor, group)
    };

    assert!(
        process_ended(survivor),
        "the graph-final survivor at pid {survivor} outlived the world that launched its run"
    );
    let members = live_members_of(&[group]);
    assert!(
        members.is_empty(),
        "pids {members:?} of the survivor's group {group} outlived the world that launched \
         its run"
    );
}

/// How many events a `status` line reports for one node.
///
/// Read off the rendered line rather than out of the journal: the claim under
/// test is what an operator sees, and a count taken from anywhere else would
/// pass while the line said something different.
fn events_reported(status: &str, node: &str) -> u64 {
    let line = status
        .lines()
        .find(|line| line.trim_start().starts_with(&format!("{node}: running")))
        .unwrap_or_else(|| panic!("`status` has no in-flight line for {node}:\n{status}"));
    let at = line
        .find(" event(s)")
        .unwrap_or_else(|| panic!("`{line}` carries no event count"));
    let digits: String = line[..at]
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .unwrap_or_else(|e| panic!("`{line}` carries no readable count: {e}"))
}

/// Two dispatches of one run are two registrations, and a stop over them is a
/// clean stop.
///
/// A registry keyed by pid alone held one entry for both of them — the second
/// overwrote the first, and the first to end took the survivor's registration
/// away — and the two of them racing one temporary would leave an entry no
/// reader could parse, which is now a `stop` that refuses a perfectly healthy
/// run. The key is a pid **and** a claim for that reason, and the claim is what
/// still separates two dispatches that do share a process: a launch whose
/// environment is the driver's own stays in it, and so does every dispatch a
/// consumer that linked this crate makes without going through its command line.
///
/// The second dispatch is released by an attestation rather than started beside
/// the first, which is how a real run reaches this state — a node becoming ready
/// while another is already in flight — and it also keeps this journey clear of
/// the sibling's own naming of a library run's state directory, which is the
/// clock and the process.
///
/// `#[cfg(unix)]` because of what it reads the registry *through*: a `stop`
/// reporting `signalled` over the roots this run holds, which is
/// `sys::platform_stop`'s fold — and that fold's Windows arm is `taskkill`'s,
/// held there by the ungated journeys `src/sys.rs` names beside it. The gate is
/// therefore about where the teardown half is proven per platform and not about
/// anything here being unix-shaped; nothing this journey reaches for is. It has
/// never been run on Windows, so it is not claimed for that platform either.
#[cfg(unix)]
#[test]
fn two_dispatches_of_one_run_are_stopped_as_one_run() {
    let world = World::new("real-shared-process");
    world.write_graphs();
    world.script("turn.hold", "hold");
    let path = world.plan(
        "shared",
        &plan_of(
            "shared",
            vec![
                agent("first", &[]),
                human("approve", &[]),
                agent("second", &["approve"]),
            ],
        ),
    );
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);

    let dispatched = |world: &World| -> Vec<String> {
        world
            .events_of("shared", "node-dispatched")
            .iter()
            .filter_map(|event| event["labels"]["node"].as_str().map(str::to_string))
            .collect()
    };
    world.until(
        "the first node to be in flight beside the person",
        |world| {
            dispatched(world).contains(&"first".to_string())
                && !world.events_of("shared", "node-settled").is_empty()
        },
    );

    // The second becomes ready while the first is still in flight, so the driver
    // is running two dispatches inside itself.
    world.run(&["attest", "shared", "approve"]).exited(0);
    world.until("both nodes to be in flight", |world| {
        dispatched(world).contains(&"second".to_string())
    });
    world
        .run(&["status", "shared"])
        .exited(0)
        .out_has("first: running")
        .out_has("second: running");

    let stopped = world.run(&["stop", "shared"]);
    stopped.exited(0).out_has("\"stopped\":true");
    assert_eq!(
        stopped.json()["teardown"],
        json!("signalled"),
        "a stop over two dispatches in one driver did not report reaching them:\n{}",
        stopped.stdout
    );
    world.release("turn.go");
    world.release("turn.settle");
}

/// What a live node is doing, read while it is doing it.
///
/// Mid-run, `status` used to say a node had been in flight for thirty-four
/// minutes and nothing else — the readout a healthy node has twice been
/// reported dead against. The producer emits the tool summary this needs; the
/// claim here is that it is read, and that it **advances** between two readings
/// of a dispatch that is still in flight for both of them.
#[test]
fn status_says_what_a_live_dispatch_is_doing_and_the_readout_advances() {
    let world = World::new("real-activity");
    world.write_graphs();
    world.script("turn.hold", "hold");
    let path = world.plan("watched", &plan_of("watched", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);

    // Its first **call**, not its first activity: a turn reasons before it acts,
    // and each arrives on the stream as its own record. A reading taken between
    // the two says the agent is thinking — true, and not the call this reading is
    // about — which a host that relays them a moment apart produces.
    world.until("the dispatch to report its first tool call", |world| {
        world
            .events_of("watched", "turn-activity")
            .iter()
            .any(|event| event["payload"]["kind"] == "tool_call")
    });
    // Read through the ordinary view wiring: `status` only reads the merged
    // store, so the sibling behind it is the health probe's and nothing else.
    let first = world.run(&["status", "watched"]);
    first
        .exited(0)
        .out_has("build: running")
        .out_has("now echo the turn ran (")
        .out_has("event(s)")
        .out_has("ago");
    let before = events_reported(&first.stdout, "build");

    world.release("turn.go");
    // A second **call**, not a second activity: a turn publishes the observation
    // that answered a call as well as the call, so counting activities would let
    // this through on the answer to the first one — with the readout still
    // saying what the first call said, which is the thing under test.
    world.until("the dispatch to report a second tool call", |world| {
        world
            .events_of("watched", "turn-activity")
            .iter()
            .filter(|event| event["payload"]["kind"] == "tool_call")
            .count()
            > 1
    });
    let second = world.run(&["status", "watched"]);
    second
        .exited(0)
        .out_has("build: running")
        .out_has("now cargo llvm-cov --workspace (");
    assert!(
        events_reported(&second.stdout, "build") > before,
        "the readout did not advance while the node was still in flight:\n{}",
        second.stdout
    );

    world.release("turn.settle");
    world.until("the run to settle", |world| {
        world.run_file("watched", "result.json").is_file()
    });
}

/// A change request body drafted through the **real** siblings, end to end.
///
/// Every layer between the plan and the published body is the real thing: real
/// `oneagentgraph` resolves the pr-author graph and prepares its member, real
/// `oneharness` reads that member's own config, sees the `schema_file` it
/// declares, runs the turn buffered rather than streamed, validates what comes
/// back against that schema, and stores it at `results[].structured` of the
/// result that ran. This crate retains that report as it ingests the settlement,
/// reads the body out of its own copy, and hands it to `onevcs`, which opens the
/// change request with it. Only the paid model turn stands in.
///
/// That chain is a cross-repository contract with no shared type, so it is
/// proven rather than assumed: a sibling that stopped putting a validated answer
/// where this crate reads it would publish an empty change request and nothing
/// else would say so.
#[test]
fn a_drafted_body_reaches_the_change_request_through_the_real_siblings() {
    let world = World::new("real-pr-author");
    world.write_graphs();
    // A change request left open for review: a body is prose on one, and a
    // direct merge opens none.
    world.repository("change-open", &[]);
    world.script("harness.work", "the worker wrote this");
    let drafted = "## What\nRead off the branch's own diff.\n\n## Why\nSo a reviewer knows.";
    world.script("harness.body", drafted);
    let drafting = world.pr_author_graph();
    let node = json!({
        "id": "service",
        "repo": "service",
        "persona": "engineer",
        "title": "feat: land what the member made",
        "task": "## What\nship the thing\n\n## Acceptance criteria\n- It is done.",
    });
    let path = world.plan("authored", &plan_of("authored", vec![node]));
    let launched =
        world.run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting]);
    launched.settled();
    // What the host was asked to open the change request with.
    let opened = world.changes_opened();
    assert_eq!(opened.len(), 1, "{opened:?}\n{}", world.dump());
    assert_eq!(
        opened[0]["body"],
        drafted,
        "the drafted body did not reach the change request: {opened:?}\n{}",
        world.dump()
    );

    // And it came off this run's **own** copy of the report, which is the file
    // the reader opens: the run kept one, and the validated answer is where the
    // producing library puts it rather than where this crate hoped.
    let kept: Vec<serde_json::Value> = std::fs::read_dir(world.run_file("authored", "reports"))
        .expect("the run kept the reports its dispatches settled with")
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    assert!(
        kept.iter().any(|report| {
            report["results"]
                .as_array()
                .is_some_and(|results| results.iter().any(|result| {
                    result["schema_valid"] == json!(true) && result["structured"]["body"] == drafted
                }))
        }),
        "no report this run retained carries the validated answer the body was read from: {kept:#?}"
    );
}

/// An answer the schema accepted that carries no body publishes without one.
///
/// The other ending of a drafting dispatch that *worked*: the member ran, the
/// harness answered, and the producing library validated what came back — so
/// every failure path is untaken and `schema_valid` is true — and the body in it
/// is blank. Distinct from the refused-graph journey below, where no answer
/// exists at all: here one does, this crate reads it, and what it decides is
/// that blank prose is not a body worth publishing.
///
/// Worth driving rather than leaving to the reader's unit tests, because the
/// blankness has to survive four hand-offs to be observable — the harness's
/// structured answer, the library's validation, the report this run retains, and
/// the publish request — and a crate that passed `Some("")` on would open a
/// change request whose body is a blank line nobody wrote.
#[test]
fn a_validated_answer_carrying_no_body_publishes_the_change_request_without_one() {
    let world = World::new("blank-pr-author");
    world.write_graphs();
    world.repository("change-open", &[]);
    world.script("harness.work", "the worker wrote this");
    // Spacing only, which is what a turn that answered the schema and said
    // nothing looks like: the schema requires the key, not prose under it.
    world.script("harness.body", "   \n");
    let drafting = world.pr_author_graph();
    let node = json!({
        "id": "service",
        "repo": "service",
        "persona": "engineer",
        "title": "feat: land it with a blank draft",
        "task": "## What\nship the thing\n\n## Acceptance criteria\n- It is done.",
    });
    let path = world.plan("blankdraft", &plan_of("blankdraft", vec![node]));
    let launched =
        world.run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting]);
    launched.settled();

    // Published, with the plan's own title and no body — not a body of spaces.
    let opened = world.changes_opened();
    assert_eq!(opened.len(), 1, "{opened:?}\n{}", world.dump());
    assert_eq!(opened[0]["title"], "feat: land it with a blank draft");
    assert_eq!(
        opened[0]["body"], "",
        "a validated answer with no body in it still put one on the change request: {opened:?}"
    );
    assert_eq!(
        world.run_json("blankdraft", "result.json")["state"],
        "complete",
        "a drafting dispatch that answered blank took the publication with it:\n{}",
        world.dump()
    );

    // And the answer really was accepted: the emptiness is this crate's reading
    // of a validated answer, not a validation the dispatch failed. Without this
    // the journey would pass just as well against a member that never ran.
    let kept: Vec<serde_json::Value> = std::fs::read_dir(world.run_file("blankdraft", "reports"))
        .expect("the run kept the reports its dispatches settled with")
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    assert!(
        kept.iter().any(|report| {
            report["results"].as_array().is_some_and(|results| {
                results.iter().any(|result| {
                    result["schema_valid"] == json!(true) && result["structured"]["body"] == ""
                })
            })
        }),
        "no report this run retained carries a validated answer with a blank body: {kept:#?}"
    );

    // And the run says so: a drafter that answers inside its schema with
    // nothing in it is a drafter to correct, and it is named apart from one
    // whose answer the schema refused and one that never ran.
    let undrafted = world.events_of("blankdraft", "body-not-drafted");
    assert_eq!(undrafted.len(), 1, "{undrafted:?}\n{}", world.dump());
    assert_eq!(undrafted[0]["payload"]["ending"], "no-body");
    assert_eq!(undrafted[0]["labels"]["node"], "service");
}

/// A drafting graph the runner refuses costs the change request its body and
/// nothing else.
///
/// The document exists — a launch resolves the reference against its own
/// directory and refuses one it cannot read, so a reference that got this far
/// names a file — and the **runner** is what will not have it. That refusal
/// arrives where the drafting dispatch is built, after the branch is verified
/// and while the session still holds the work, which is exactly the moment
/// nothing may take the publication down with it.
///
/// The real sibling, because the refusal is its: a launcher holding a second
/// opinion about what a graph document may contain is the defect this file
/// exists for.
#[test]
fn a_drafting_graph_the_runner_refuses_still_publishes_the_change_request() {
    let world = World::new("real-pr-author-refused");
    world.write_graphs();
    world.repository("change-open", &[]);
    world.script("harness.work", "the worker wrote this");
    // A readable file that is not a graph the runner will run: it names a member
    // kind that does not exist, which `oneagentgraph` refuses in its own words.
    let refused = world.graphs().join("unrunnable.yaml");
    std::fs::write(
        &refused,
        format!(
            "version: {}\nname: pr-author\nmembers:\n  author:\n    kind: nonesuch\n",
            oneagentgraph::config::SCHEMA_VERSION
        ),
    )
    .expect("the unrunnable graph is written");
    let node = json!({
        "id": "service",
        "repo": "service",
        "persona": "engineer",
        "title": "feat: land it with no body",
        "task": "## What\nship the thing\n\n## Acceptance criteria\n- It is done.",
    });
    let path = world.plan("refuseddraft", &plan_of("refuseddraft", vec![node]));
    let launched = world.run_on_agentgraph(&[
        "start",
        &path,
        "--attach",
        "--pr-author-graph",
        &refused.to_string_lossy(),
    ]);
    launched.settled();

    // The node published, and the change request carries the plan's own title
    // and no body at all.
    let opened = world.changes_opened();
    assert_eq!(opened.len(), 1, "{opened:?}\n{}", world.dump());
    assert_eq!(opened[0]["title"], "feat: land it with no body");
    assert_eq!(opened[0]["body"], "", "{opened:?}");
    assert_eq!(
        world.run_json("refuseddraft", "result.json")["state"],
        "complete",
        "a drafting graph the runner refused took the publication with it:\n{}",
        world.dump()
    );
    // And it is not silent: a launch that named a drafting graph and drafted
    // nothing reads exactly like one that named none. The drafting dispatch is
    // given a process of its own — its environment is its own — so the runner's
    // refusal is that process's settlement rather than a refusal to this one,
    // and the operator is told either way.
    for said in [
        "node 'service'",
        "the drafting dispatch settled without succeeding",
        "so it publishes with no body",
    ] {
        assert!(
            launched.stderr.contains(said),
            "the refusal never reached the operator, which lacks {said:?}:\n{}",
            launched.stderr
        );
    }
    // And it reaches the run's own record too, where a reader who was not
    // watching stderr finds it: the sibling's refusal, under the ending that
    // says the dispatch is what failed rather than its answer.
    let undrafted = world.events_of("refuseddraft", "body-not-drafted");
    assert_eq!(undrafted.len(), 1, "{undrafted:?}\n{}", world.dump());
    assert_eq!(undrafted[0]["payload"]["ending"], "dispatch-failed");
    assert_eq!(undrafted[0]["labels"]["node"], "service");
    let detail = undrafted[0]["payload"]["detail"]
        .as_str()
        .unwrap_or_default();
    assert!(
        detail.contains("the drafting dispatch settled without succeeding"),
        "the recorded ending does not carry the sibling's refusal: {detail}"
    );
    assert!(
        detail.contains("nonesuch") || detail.contains("kind"),
        "the recorded ending does not carry the runner's own words: {detail}"
    );
    // The node settled on its publication, and its detail says the same thing.
    let settled = world.events_of("refuseddraft", "node-settled");
    assert_eq!(
        settled[0]["payload"]["detail"], undrafted[0]["payload"]["detail"],
        "the settlement of a node whose drafter would not start did not name it"
    );
}

/// A worker turn that writes what the base already carries leaves a level
/// branch, and the node fails naming the comparison rather than publishing.
///
/// The one lifecycle shape the worlds here could not reach on their own: every
/// repository a journey seeds is fresh, so a worker that writes is a worker
/// that leaves a diff. A repository that has already landed a run's work is
/// not. The smoke's scratch repository keeps what every run merged, and when a
/// hosted runner reissued a pid the branch derived from it came round again —
/// and with it the body derived from the branch: the turn rewrote `work.md`
/// byte for byte, `git status` saw nothing, and the merge path answered
/// `empty-branch`. That answer is the engine's and it is right: the
/// branch *is* level with its base, and the detail says what it was compared
/// against. Held here through the real siblings with the turn's own record
/// proving that it wrote, so the answer cannot be mistaken for a turn that
/// never ran or a dispatch whose work was lost after its stream drained.
#[test]
fn a_worker_that_rewrites_what_the_base_carries_settles_empty_branch_naming_the_comparison() {
    let world = World::new("real-rewrite-level");
    a_worker_rewrites_what_the_base_carries(&world);
}

/// The same rewrite under `core.autocrlf=true`, which is what the hosted
/// Windows leg runs the journey above under: Git for Windows sets it in its
/// system config, below the global one the world redirects.
///
/// There the journey above settled `publication-failed`. A checkout under that
/// option writes `work.md` with CRLF, the double rewrites it with LF, and `git
/// status --porcelain` — which reads the stat cache before any byte — calls it
/// modified on the size alone. The engine's level-branch read took that as a
/// tree the sibling was about to commit, the sibling's `git commit` of it was
/// refused as nothing to commit, and a failure nobody caused settled the node.
/// The read now compares content, and asks for the untracked files separately.
/// Set in the world's git config so the shape is driven on every platform, and
/// the option is read back off the checkout so a git that ignored it — or a
/// world that stopped redirecting the global config — cannot pass this vacuously.
#[test]
fn a_worker_that_rewrites_what_the_base_carries_under_autocrlf_still_settles_empty_branch() {
    let world = World::new("real-rewrite-level-crlf");
    let gitconfig = world.gitconfig();
    let mut config = std::fs::read_to_string(&gitconfig).expect("the world's git config");
    config.push_str("[core]\n\tautocrlf = true\n");
    std::fs::write(&gitconfig, config).expect("the world's git config is written");
    let repo = a_worker_rewrites_what_the_base_carries(&world);
    assert_eq!(
        crate::harness::git(
            &world,
            &repo.checkout,
            &["config", "--get", "core.autocrlf"]
        )
        .trim(),
        "true",
        "the checkout does not read the option, so the shape was not driven"
    );
}

/// Seed a base that already carries the worker's file, run one lifecycle node
/// whose worker turn rewrites it with the same content, and hold the node to
/// `empty-branch` naming the comparison.
fn a_worker_rewrites_what_the_base_carries(world: &World) -> crate::harness::Repository {
    world.write_graphs();
    let repo = world.repository("local-direct", &[]);
    // The base already carries the file the turn is about to write, with the
    // very content it will write — as the scratch repository did after #170.
    let body = "the worker wrote this";
    std::fs::write(repo.checkout.join("work.md"), format!("{body}\n"))
        .expect("the base's copy of the worker's file is written");
    crate::harness::git(world, &repo.checkout, &["add", "-A"]);
    crate::harness::git(
        world,
        &repo.checkout,
        &["commit", "-q", "-m", "feat: an earlier run's work"],
    );
    crate::harness::git(world, &repo.checkout, &["push", "-q", "origin", "main"]);
    world.script("harness.work", body);
    let node = json!({
        "id": "service",
        "repo": "service",
        "persona": "engineer",
        "title": "feat: land what the base already has",
        "task": "## What\nship the thing\n\n## Acceptance criteria\n- It is done.",
    });
    let path = world.plan("rewritten", &plan_of("rewritten", vec![node]));
    let launched = world.run_on_agentgraph(&["start", &path, "--attach"]);
    launched.settled();

    // The turn ran and wrote, into the worktree the dispatch was given: the
    // double records the file it left, and it is the one the base carries.
    // llmlint: ignore-block[tests_mirror_real_usage] the write is the *arrangement*, and
    // the double's own record is the only place it is observable: what the turn wrote is
    // byte for byte what the base already carries, so a read of the worktree shows the
    // file whether or not the turn wrote it, and the tree the sibling disposes of when
    // the node settles holds no diff to publish or view. What the journey proves — the
    // settlement, its words, and that nothing was published — is read below through
    // `results` and the run's own recorded journal, as every level-branch journey does.
    let turns = world.turns();
    assert_eq!(turns.len(), 1, "{turns:?}\n{}", world.dump());
    let wrote = world
        .invocations()
        .into_iter()
        .find(|call| {
            call["tool"]
                .as_str()
                .is_some_and(|tool| tool.ends_with("-work"))
        })
        .unwrap_or_else(|| panic!("the worker turn recorded no write:\n{}", world.dump()));
    let written = std::path::PathBuf::from(
        wrote["args"][0]
            .as_str()
            .expect("the double records the path it wrote"),
    );
    assert_eq!(
        written.parent().map(std::path::Path::to_path_buf),
        Some(std::path::PathBuf::from(&turns[0].cwd)),
        "the turn wrote outside the worktree it was given: {wrote}"
    );
    assert_eq!(
        written.file_name().and_then(|name| name.to_str()),
        Some("work.md"),
        "the double now writes a file the base was not seeded with: {wrote}"
    );
    // llmlint: ignore-end[tests_mirror_real_usage]

    // And the branch it left is level with its base, which the node says in
    // the merge path's own words: what was compared, and that this dispatch
    // committed nothing — not `done` under the no-change word, which is for a
    // node that declared it expects none.
    let node = world.run_json("rewritten", "result.json")["nodes"][0].clone();
    assert_eq!(node["status"], "failed", "{node}\n{}", world.dump());
    assert_eq!(node["outcome"], "empty-branch", "{node}");
    let detail = world.events_of("rewritten", "node-settled")[0]["payload"]["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(detail.contains("compared against origin/main"), "{detail}");
    assert!(detail.contains("committed nothing"), "{detail}");
    assert!(
        !detail.contains("already carries what this dispatch committed"),
        "a turn that wrote a tracked file's own content was read as a commit: {detail}"
    );
    // Nothing was published: the branch never left the session.
    let spent: Vec<String> = world
        .journal("rewritten")
        .iter()
        .filter(|event| event["source"] == "vcs")
        .filter_map(|event| event["kind"].as_str().map(str::to_string))
        .filter(|kind| ["push", "published", "change-opened"].contains(&kind.as_str()))
        .collect();
    assert!(spent.is_empty(), "a level branch was published: {spent:?}");
    // And `results` shows a reader the same word and the same comparison.
    world
        .run(&["results", "rewritten"])
        .exited(0)
        .out_has("empty-branch")
        .out_has("compared against origin/main");
    repo
}

/// The tools a real dispatched turn used, read back off the CLI.
///
/// There was no transcript verb at all: the evidence was retained — the
/// sibling stores each settled member's full report and says where — and nothing
/// read it, so an agent supervising a run could see that a turn happened and
/// never what it did.
///
/// The member here is `kind: oneharness`, so the retained report is
/// **oneharness's own run report** rather than onejudge's conversation: one entry
/// per harness the chain attempted, carrying that harness's final answer and the
/// actions it took. `src/report.rs::turns` reads both shapes, and this is where
/// the second one is driven — through the verb, against a report the real
/// `oneharness_core` composed. A reader that knew only the first answered
/// `it carries no transcript` for every single-sided dispatch.
#[test]
fn transcript_renders_a_real_dispatched_turns_tools_and_words() {
    let world = World::new("real-transcript");
    world.write_graphs();
    let path = world.plan("read", &plan_of("read", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .exited(0)
        .settled();

    let transcript = world.run(&["transcript", "read", "build"]);
    transcript.exited(0).out_has("read  build");
    transcript.out_has(r#"tool_call bash  {"command":"echo the turn ran"}"#);
    transcript.out_has("report ");
    transcript.out_has("Ran what the task asked for.");
    // Both sources carry what the tool **returned**, which is the half a reader
    // was never shown: a `tool_result` states its text under `output` and states
    // no `detail` at all, so a third column read out of `detail` rendered every
    // observation a dispatch made as a blank. Split at the report line, because
    // the two sources render the same exchange and only the indent tells them
    // apart.
    let (from_the_store, from_the_report) = transcript
        .stdout
        .split_once("\n  report ")
        .expect("the transcript renders the store's summaries and then the report");
    assert!(
        from_the_store
            .lines()
            .any(|line| line == "    tool_result bash  the turn ran"),
        "what the tool returned is a blank column in the store's own summaries:\n{}",
        transcript.stdout
    );
    assert!(
        from_the_report
            .lines()
            .any(|line| line == "      tool_result bash  the turn ran"),
        "what the tool returned is a blank column in the retained report:\n{}",
        transcript.stdout
    );
    assert!(
        !transcript.stdout.contains("unreadable from this host"),
        "the retained report was named and not read:\n{}",
        transcript.stdout
    );

    // A node this run has no record for is refused by name rather than answered
    // with an empty transcript, which reads identically to a quiet one.
    world
        .run(&["transcript", "read", "nowhere"])
        .exited(crate::harness::REFUSED)
        .err_has("has recorded nothing for node 'nowhere'")
        .err_has("build");
}

/// What the agent **said and thought**, read back off every view that renders a
/// turn — and told apart from the tools it ran, which read exactly as before.
///
/// `oneharness` normalizes a turn's `message` and `reasoning` items beside its
/// tool events, and `oneagentgraph` relays them as `turn-activity` under their
/// own kind: text under `output`, and no tool name. Read as a tool, each was a
/// call to nothing with a blank column — `message   ` in the transcript, the
/// bare kind in `monitor`, and nothing at all in `status`, whose readout kept
/// naming the last command while the agent was explaining what it had found.
///
/// The dispatch is real: the engine launches the real `oneagentgraph`, which
/// runs the turn through the linked `oneharness_core` against `fake-claude`
/// streaming a thinking block, a tool call and its answer, and a final text —
/// so the run itself records all three kinds. The turn is held just after it
/// reasons and just after it speaks, because `status` reads a node's activity
/// only while it is running.
#[test]
fn the_views_show_what_a_dispatched_agent_said_and_thought_apart_from_its_tools() {
    const THOUGHT: &str = "The quickest proof is to run it.";
    const SAID: &str = "Ran what the task asked for.";
    let world = World::new("real-words");
    world.write_graphs();
    world.script("thought.hold", "hold");
    world.script("said.hold", "hold");
    let path = world.plan("spoken", &plan_of("spoken", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    let relayed = |world: &World, kind: &str| {
        world
            .events_of("spoken", "turn-activity")
            .iter()
            .any(|event| event["payload"]["kind"] == kind)
    };

    world.until("the turn to reason", |world| relayed(world, "reasoning"));
    world
        .run(&["status", "spoken"])
        .exited(0)
        .out_has("build: running")
        .out_has(&format!("now (thinking) {THOUGHT} ("));
    world.release("thought.go");

    world.until("the turn to speak", |world| relayed(world, "message"));
    world
        .run(&["status", "spoken"])
        .exited(0)
        .out_has("build: running")
        .out_has(&format!("now › {SAID} ("));
    world.release("said.go");
    world.until("the run to settle", |world| {
        world.run_file("spoken", "result.json").is_file()
    });

    // `monitor`: the agent's words on the stream's own line, marked as what
    // they are, and a tool's activity still the bare kind it always was.
    // `--all`, because the default profile leaves relayed activity out.
    let monitor = world.run(&["monitor", "spoken", "--all"]);
    monitor
        .exited(0)
        .out_has(&format!("turn-activity (thinking) {THOUGHT}"))
        .out_has(&format!("turn-activity › {SAID}"));
    let activities: Vec<&str> = monitor
        .stdout
        .lines()
        .filter(|line| line.contains("turn-activity"))
        .collect();
    // The call and its answer reference their history, so each reads as the
    // one line describing it: the command, and the first line it returned.
    for described in [
        "turn-activity echo the turn ran",
        "turn-activity the turn ran",
    ] {
        assert!(
            activities
                .iter()
                .any(|line| line.trim_end().ends_with(described)),
            "the call and its answer do not read as their descriptions:\n{}",
            monitor.stdout
        );
    }

    // `transcript`: both sources — the store's relayed summaries and the
    // retained report — draw the words under their marks, and the exchange
    // exactly as before.
    let transcript = world.run(&["transcript", "spoken", "build"]);
    transcript.exited(0);
    let (from_the_store, from_the_report) = transcript
        .stdout
        .split_once("\n  report ")
        .expect("the transcript renders the store's summaries and then the report");
    // The call's input reads whole from either source: the history file the
    // store's record references, and the report's structured input.
    for (source, text, indent, input) in [
        (
            "store",
            from_the_store,
            "    ",
            r#"{"command":"echo the turn ran"}"#,
        ),
        (
            "report",
            from_the_report,
            "      ",
            r#"{"command":"echo the turn ran"}"#,
        ),
    ] {
        let lines: Vec<&str> = text.lines().collect();
        for expected in [
            format!("{indent}(thinking) {THOUGHT}"),
            format!("{indent}tool_call bash  {input}"),
            format!("{indent}tool_result bash  the turn ran"),
            format!("{indent}› {SAID}"),
        ] {
            assert!(
                lines.contains(&expected.as_str()),
                "the {source} half does not draw {expected:?}:\n{}",
                transcript.stdout
            );
        }
        assert!(
            !lines
                .iter()
                .any(|line| line.trim_start().starts_with("message")
                    || line.trim_start().starts_with("reasoning")),
            "the {source} half draws the agent's words as a tool:\n{}",
            transcript.stdout
        );
    }
}

/// A transcript names the identity that answered, and shows no turn for the ones
/// the chain stepped past.
///
/// A single-sided member's report is one entry per harness the run **attempted**,
/// so a two-candidate chain whose first is not installed retains two — and the
/// one it stepped past neither answered nor acted. Rendered, that is a turn with
/// a provider's name and nothing under it, above the only turn a reader came for;
/// a chain of four would bury it entirely. And the turn that did run has to be
/// attributed, because a reader with two entries in front of them has no other
/// way to tell which identity said which.
///
/// The chain is real rather than scripted: this launch's `ONEHARNESS_BIN_CODEX`
/// names a path that does not exist, so oneharness falls through that candidate
/// exactly as it would on a host where the harness is not installed. Named
/// rather than left to the `PATH`, because the `PATH` a launch inherits is the
/// developer's: on a host that has `codex`, the first candidate answered, the
/// chain stepped past nothing, and this journey failed reporting the fall-through
/// it was written to observe as missing.
///
/// The `PATH` is narrowed underneath that anyway, and checked. `ONEHARNESS_BIN_*`
/// is what decides the candidate, but the `PATH`
/// [`World::agentgraph_cmd`](crate::harness::World::agentgraph_cmd) builds keeps
/// the inherited one behind the siblings' directories, so a launch left on it can
/// resolve whatever else the operator installed. This one is given a `PATH`
/// holding nothing but what a dispatch resolves by name, and
/// [`World::resolved_on`](crate::harness::World::resolved_on) refuses before a
/// dispatch is spent if `codex` is reachable on it after all — so the premise is
/// arranged at both seams and stated as a checked fact at the one an override
/// could be dropped from.
#[test]
fn a_transcript_names_the_harness_that_answered_and_skips_the_ones_it_stepped_past() {
    let world = World::new("real-fallback-transcript");
    world.write_graphs();
    std::fs::write(
        world.graphs().join("chain.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"codex\", \"claude-code\"]\n",
    )
    .expect("the two-candidate chain is written");
    let path = world.plan("chained", &plan_of("chained", vec![agent("build", &[])]));
    let mut launch = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--node-set",
        "members.worker.oneharness_config=./chain.toml",
    ]);
    launch.env(
        "ONEHARNESS_BIN_CODEX",
        world.graphs().join("no-codex-on-this-host"),
    );
    launch.env("PATH", world.path_with_only_what_a_dispatch_resolves());
    if let Some(found) = World::resolved_on(&launch, "codex") {
        panic!(
            "this launch can resolve codex at {}, so its first candidate would run rather than \
             be stepped past and the fall-through below would never happen",
            found.display()
        );
    }
    // The second candidate is named by `ONEHARNESS_BIN_CLAUDE_CODE` and not by
    // the `PATH` above, which is what lets the first be unresolvable without the
    // chain running out.
    world.run_on(launch, "start --attach").exited(0).settled();

    // The chain really did step past the first candidate, which is what makes
    // the transcript below a claim about a fall-through rather than about a
    // one-candidate run.
    let advanced = world.events_of("chained", "fallback-advanced");
    assert!(
        advanced
            .iter()
            .any(|event| event["payload"]["identity"] == "codex"),
        "the chain never stepped past its first candidate: {advanced:#?}"
    );

    let transcript = world.run(&["transcript", "chained", "build"]);
    transcript
        .exited(0)
        .out_has("claude-code")
        .out_has("Ran what the task asked for.");
    assert!(
        !transcript.stdout.contains("codex"),
        "a candidate the chain stepped past was rendered as a turn:\n{}",
        transcript.stdout
    );
}

/// A launch the sibling refuses is a failed launch.
///
/// The defect this guards against is not that the graph said no — it is that
/// saying no was invisible: the launcher exited 0 and printed the pid of a
/// process that had already died, and the reason was in a stream nobody read.
///
/// Both launch forms, because the graph's words are somewhere different in each:
/// a detaching launcher gives its driver a log file, an attaching one a pipe,
/// and a refusal that only one of them reported would leave the other silent.
#[test]
fn a_launch_the_graph_refuses_fails_with_the_graphs_own_words() {
    let world = World::new("real-refusal");
    // Deliberately not written, so the graph the driver is launched with names a
    // file the sibling cannot read — a refusal it reports in its own words.
    let path = world.plan("refused", &plan_of("refused", vec![agent("build", &[])]));

    for form in ["--detach", "--attach"] {
        let started =
            world.run_on_agentgraph(&["start", &path, form, "--dag-graph", &world.dag_graph()]);

        started.exited(crate::harness::REFUSED);
        started.err_has("oneagentgraph");
        started.err_has("dag-scope.yaml");
        assert!(
            !started.stdout.contains("\"pid\""),
            "`start {form}` still printed a pid to drive:\n{}",
            started.stdout
        );
    }
}

/// An adoption whose graph refuses is a failed adoption.
///
/// `adopt` is the other launcher, and it is the one reached from a run that has
/// already lost a driver: an adoption that reported success while starting
/// nothing would leave that run undriven a second time, with the offered way
/// back looking like it had worked.
#[test]
fn an_adoption_the_graph_refuses_fails_rather_than_leaving_the_run_undriven() {
    let world = World::new("real-adopt-refusal");
    world.write_graphs();
    // A human action nothing can clear, so the loop returns and the run is left
    // intact and undriven — which is what `adopt` is for.
    let path = world.plan(
        "orphaned",
        &plan_of("orphaned", vec![human("approve", &[])]),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);
    world.until("the driver to be gone", |world| {
        world
            .run_on_agentgraph(&["status", "orphaned"])
            .stdout
            .contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, "orphaned");

    // The graph the launch record names goes away under it, so the relaunch the
    // adoption performs is refused by the sibling.
    std::fs::remove_file(world.graphs().join("dag-scope.yaml")).expect("the graph is removed");

    let adopted = world.run_on_agentgraph(&["adopt", "orphaned"]);
    adopted.exited(crate::harness::REFUSED);
    adopted.err_has("oneagentgraph");
    assert!(
        world.events_of("orphaned", "driver-adopted").len() == 1,
        "the adoption was recorded more than once: {:?}",
        world.events_of("orphaned", "driver-adopted")
    );
}

/// The environment keys and fallbacks this crate restates are still the ones
/// the sibling's own CLI applies.
///
/// `run::start`, `run::signal`, and `control::interrupt` take their environment
/// as a parameter, which is what lets a consumer hold two runs on two installs
/// — but the *names* in it, and the fallbacks around them, are private
/// `const`s and private functions in the sibling's **binary**. So
/// `src/agentgraph.rs` restates them, and nothing in the type system says when
/// they stop being right: renamed upstream, this crate would keep resolving the
/// old spelling and put a run's state somewhere the sibling's own verbs cannot
/// find it. Recorded as divergence 20; this is the drift gate that stands in
/// until it closes.
///
/// Held with **both** sides real, which is the only way it gates anything: a
/// dispatch this crate ran places the run state, and the sibling's own binary
/// — the one `Cargo.lock` pins — is then asked, through the same variable,
/// what it can find there. Neither side's answer is written down here.
///
/// So a rename lands as a failure whichever side it happens on. Drifted in
/// `src/agentgraph.rs`, the resolution falls back to `$HOME/.local/state` and
/// the run is not under the directory the launch named; drifted upstream, the
/// sibling looks somewhere else for it. Either way `history` lists nothing.
#[test]
fn the_run_state_this_crate_places_is_where_the_sibling_looks_for_it() {
    let world = World::new("state-dir-drift");
    world.write_graphs();
    // The directory `agentgraph_cmd` hands the launch at the variable under
    // test, and the one the sibling is asked about below.
    let state = world.root.join("graph-state");
    let path = world.plan(
        "state-drift",
        &plan_of("state-drift", vec![agent("build", &[])]),
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .exited(0)
        .settled();

    let history = onepipeline_testfakes::profile::process::Command::new(
        crate::harness::oneagentgraph_binary(),
    )
    .arg("history")
    // The one variable under test. Everything else is left alone, so a
    // listing that comes back empty is this directory being empty rather
    // than the sibling being pointed elsewhere.
    .env("ONEAGENTGRAPH_STATE_DIR", &state)
    .output()
    .expect("the real oneagentgraph runs");
    // A refusal also prints nothing to stdout, so reading only stdout would report
    // a sibling that *answered* "no runs here" when it never answered at all — the
    // drift this gate names would be the one thing the failure did not say. Asked
    // first, and separately, so each failure carries its own cause.
    assert!(
        history.status.success(),
        "the sibling refused to list the directory this crate placed a run in, so this gate \
         learned nothing about drift — it exited {} saying:\n{}\n{}",
        history.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&history.stderr).trim(),
        world.dump()
    );
    let listed = String::from_utf8_lossy(&history.stdout);
    // The graph the node dispatch runs, so the line names a run this crate's
    // own launch created rather than any run that happened to be there.
    assert!(
        listed.lines().any(|line| line.contains("node-scope")),
        "the sibling found no run where this crate placed one — the state-directory variable, \
         or the fallback around it, has drifted on one side. It listed:\n{listed}\nand the \
         directory it was asked about holds:\n{}\n{}",
        placed(&state),
        world.dump()
    );
}

/// What the sibling's own store holds, as its listing reads it.
///
/// `history` skips a run directory whose record it cannot read and still exits
/// zero, so an empty listing is *either* no run directory at all *or* one whose
/// record it would not take — and those two want opposite repairs. Read the same
/// file it reads, per entry, so the gate above says which of the two it met
/// rather than leaving the next reader to infer it from an absence.
fn placed(state: &std::path::Path) -> String {
    let Ok(entries) = std::fs::read_dir(state) else {
        return "  (no state directory at all)".into();
    };
    let mut held: Vec<String> = entries
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let record = entry.path().join(oneagentgraph::run::RECORD_FILE);
            match std::fs::read_to_string(&record) {
                Ok(text) => format!(
                    "  {name}: {}",
                    text.split_whitespace().collect::<Vec<_>>().join(" ")
                ),
                Err(error) => format!(
                    "  {name}: no readable {}: {error}",
                    oneagentgraph::run::RECORD_FILE
                ),
            }
        })
        .collect();
    held.sort();
    if held.is_empty() {
        return "  (the state directory is empty)".into();
    }
    held.join("\n")
}

/// The exit codes this crate maps the sibling's `Error` onto are still the ones
/// its own CLI exits with.
///
/// The subprocess path read a code off a child; the library path is handed an
/// `Error` and `src/agentgraph.rs`'s `exit_for` turns it into the code the CLI
/// would have carried. That mapping is a copy of a private function upstream —
/// the other half of divergence 20 — so a run must not settle differently
/// depending on which path drove it. Driven against the real binary, so the
/// left-hand side of the comparison is the sibling's own answer.
// llmlint: ignore-block[tests_mirror_real_usage] this is a drift gate over a *sibling's*
// exit codes, not a journey: what it compares is the code the sibling's own binary carries
// a refusal out on against the constant `src/agentgraph.rs` maps that refusal onto, and
// only one side of that comparison is reachable through this crate's interface. Driving
// `onepipeline` here would put its own error handling between the two things being held to
// each other. The journeys that do drive the binary are every other test in this file, and
// the two drift gates either side of this one both go through it.
#[test]
fn the_siblings_own_refusals_still_exit_with_the_codes_this_crate_maps_onto() {
    let world = World::new("exit-code-drift");
    let missing = world.root.join("no-such-graph.yaml");
    let refused = onepipeline_testfakes::profile::process::Command::new(
        crate::harness::oneagentgraph_binary(),
    )
    .args(["run", &missing.to_string_lossy(), "--task", "anything"])
    .env("ONEAGENTGRAPH_STATE_DIR", world.root.join("graph-state"))
    .output()
    .expect("the real oneagentgraph runs");
    assert_eq!(
        refused.status.code(),
        Some(oneagentgraph::error::EXIT_INVALID_CONFIG),
        "an unreadable graph is no longer the invalid-config exit this crate maps \
         `Error::InvalidConfig` onto: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The `oneagentgraph` double refuses a `run`'s task where the released sibling
/// does, in its words and with its code.
///
/// Which flag carries the task is read by the sibling's own parser inside the
/// double, but the two refusals after it live in the sibling's private
/// `requested_task`, so the double spells them — and this holds that copy to the
/// released binary: a task named twice, and a task file that cannot be read.
// llmlint: ignore-block[tests_mirror_real_usage] a drift gate over a *double* against the
// sibling it stands in for, not a journey: both sides are the two executables themselves,
// and driving `onepipeline` between them would put this crate's own launch in front of the
// refusals being compared. The journeys that reach the double through the binary are the
// retained-launch ones above, which hand it `--task-file` the way every launch does.
#[test]
fn the_oneagentgraph_double_refuses_a_task_as_the_released_sibling_does() {
    let world = World::new("task-refusal-drift");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let graph = graph.to_string_lossy();
    let file = world.root.join("task.md");
    std::fs::write(&file, "Do the work.").expect("the task file is written");
    let file = file.to_string_lossy();
    let missing = world.root.join("no-such-task.md");
    let missing = missing.to_string_lossy();
    let refusal = |program: std::path::PathBuf, args: &[&str]| {
        let output = onepipeline_testfakes::profile::process::Command::new(program)
            .arg("run")
            .arg(graph.as_ref())
            .args(args)
            .args(["--output", "json"])
            .env("ONEAGENTGRAPH_STATE_DIR", world.root.join("graph-state"))
            .env("ONEPIPELINE_FAKE_DIR", &world.fakes)
            .output()
            .expect("the program runs");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        )
    };
    for args in [
        vec!["--task", "Do the work.", "--task-file", file.as_ref()],
        vec!["--task-file", missing.as_ref()],
    ] {
        let real = refusal(crate::harness::oneagentgraph_binary(), &args);
        let double = refusal(crate::harness::double("fake-oneagentgraph"), &args);
        assert_eq!(
            real.0,
            Some(oneagentgraph::error::EXIT_INVALID_CONFIG),
            "the sibling no longer refuses {args:?}: {}",
            real.1
        );
        assert_eq!(
            double, real,
            "the double refuses {args:?} unlike the sibling"
        );
    }
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The double standing at the paid model turn refuses an argument Claude Code
/// does not take.
///
/// Every journey in this file that reaches a member's turn reaches it through
/// `fake-claude`, so what those journeys are worth is what that double refuses.
/// An argv waved through here would let `oneharness` start sending a flag the
/// real CLI exits on while every member in this file still settled green, and
/// the first thing to say otherwise would be a provider. The accepting half is
/// already the rest of the file — the real `oneharness` drives this binary and
/// those members run — so this is the half no passing journey can show.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is a *double*, driven at the
// process boundary the real `oneharness` reaches it on and with the argv that sibling sends
// plus one flag. Going through `onepipeline` would prove the opposite of the point: this
// crate never composes a harness argv, so there is no journey that can make the sibling send
// an undeclared flag on purpose.
#[test]
fn the_model_turn_double_refuses_an_argument_the_real_claude_does_not_take() {
    let world = World::new("claude-argv");
    let sent = |extra: &[&str]| {
        let mut args = vec![
            "-p",
            "Do build.",
            "--permission-mode",
            "acceptEdits",
            "--output-format",
            "json",
        ];
        args.extend_from_slice(extra);
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("fake-claude"))
            .args(&args)
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("the double runs")
    };

    let refused = sent(&["--dangerously-skip-permissions"]);
    let said = String::from_utf8_lossy(&refused.stderr).to_string();
    assert_eq!(
        refused.status.code(),
        Some(i32::from(onepipeline_testfakes::USAGE)),
        "an argv the real claude exits on ran a turn instead: {said}"
    );
    assert!(
        said.contains("--dangerously-skip-permissions"),
        "the refusal does not name what it refused: {said}"
    );

    // A declared flag with nothing after it, which the real CLI refuses the same
    // way it refuses an undeclared one. Read as a usage refusal rather than as
    // the flag never having been sent: leniently, an option `oneharness` started
    // sending without its value would settle every member here green and die
    // against a provider, which is the one thing this double is worth.
    let truncated = sent(&["--input-format"]);
    let said = String::from_utf8_lossy(&truncated.stderr).to_string();
    assert_eq!(
        truncated.status.code(),
        Some(i32::from(onepipeline_testfakes::USAGE)),
        "an option sent with no value after it ran a turn instead: {said}"
    );
    assert!(
        said.contains("--input-format"),
        "the refusal does not name the option that was left without a value: {said}"
    );

    // The same line without it, so the refusal is about that flag rather than
    // about the argv every other journey here sends.
    let ran = sent(&[]);
    assert_eq!(
        ran.status.code(),
        Some(0),
        "the argv `oneharness` really sends was refused: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The `oneharness` executable the sibling drives is still named by the
/// variable this crate restates.
///
/// The third restated key, and the launch it reaches has moved: from
/// `oneagentgraph 0.2.18` a **single-sided** member's turn is an
/// `oneharness_core` library call with no `oneharness` process in it at all, so
/// that member no longer reads the variable and a journey aimed at one would go
/// green on a value nothing consumed. What still reads it is a `kind: onejudge`
/// member, whose conversation drives each side as `oneharness run` — the
/// sibling writes the executable into the provider block of the config it
/// composes, and publishes that config's path on `member-started`.
///
/// So the assertion is on the launch the sibling prepared rather than on a
/// failure to start: it is published before the turn runs, which is what lets
/// this stay offline. `src/agentgraph.rs` restates the key for its own
/// `interrupt` delivery, and this is the one surface that says the sibling still
/// spells it the same way.
#[test]
fn the_sibling_still_takes_its_harness_from_the_variable_this_crate_restates() {
    let world = World::new("harness-bin-drift");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "engineer");
    let mut node = agent("build", &[]);
    node["persona"] = Value::from("./engineer.yaml");
    let path = world.plan("harness-bin", &plan_of("harness-bin", vec![node]));

    let named = "oneharness-that-is-not-installed";
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    command.env("ONEAGENTGRAPH_ONEHARNESS_BIN", named);
    world.run_on(command, "start --attach").settled();

    let config = config_of(&world, "harness-bin", "worker");
    assert!(
        config.contains(named),
        "the config the sibling composed does not name the harness it was told to \
         drive, so the variable was not read — it has drifted:\n{config}"
    );
}

/// A note reaches the **real** sibling's two-party note seam, and what that
/// conversation answers is what the run records.
///
/// The other live-edit journeys state their scenario at
/// `ONEPIPELINE_ONEAGENTGRAPH_BIN`, which is the override path; this one takes
/// the default, so the delivery is `oneagentgraph::control::note` called in this
/// process. The sibling addresses the member out of its own state and answers for
/// itself.
///
/// The answer here is that there is no conversation to hand it to: the member is
/// real and running, and the harness standing in for its paid turn is a
/// single-sided one with no two-party conversation behind it. That is a genuine
/// case rather than a contrivance, and it is the one `persist` exists for — so
/// both halves are asserted: the run records `carried` rather than a delivery to
/// a turn, and the note really rides the node's next dispatch.
// llmlint: ignore-block[tests_mirror_real_usage] the name reads as the sibling's binary
// and is not: [`World::agentgraph_cmd`] composes **this crate's own** command through
// `World::cmd`, and what it changes is the environment around it — it removes
// `ONEPIPELINE_ONEAGENTGRAPH_BIN` so every verb takes the default library path, and puts
// the real sibling on `PATH`. So the envelope below goes in at `onepipeline reply`, on
// stdin, which is the documented product entry point and the only one this journey uses.
#[test]
fn a_note_delivered_through_the_real_sibling_records_what_the_conversation_answered() {
    let world = World::new("real-note");
    world.write_graphs();
    world.script("turn.hold", "hold");
    let path = world.plan("noted", &plan_of("noted", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    world.until("the dispatch to report a turn", |world| {
        !world.events_of("noted", "turn-activity").is_empty()
    });

    let note = "the fixture moved to tests/data; stop editing src/old.rs";
    let submitted = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", "noted"]),
        &json!({
            "version": 2,
            "commands": [{
                "op": "note", "id": "build", "addressee": "worker", "text": note
            }],
        })
        .to_string(),
    );
    submitted.exited(0);

    world.until("the note to be reconciled", |world| {
        !world.events_of("noted", "edit-committed").is_empty()
    });
    let committed = world.events_of("noted", "edit-committed");
    assert_eq!(
        committed[0]["payload"]["operations"][0]["reached"],
        json!("carried"),
        "a note no turn of the real conversation took was not carried to the next \
         dispatch: {committed:?}"
    );
    assert_eq!(
        committed[0]["payload"]["operations"][0]["text"],
        json!(note),
        "the record does not carry what the note said: {committed:?}"
    );
    // The note seam pulls no interrupt lever: it is a conversation's own verb,
    // and a run that published a `turn-interrupted` for it would be reporting a
    // mechanism nobody used.
    assert!(
        world.events_of("noted", "turn-interrupted").is_empty(),
        "a note reached for the interrupt lever: {:?}",
        world.kinds("noted")
    );

    world.release("turn.go");
    world.release("turn.settle");
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A `cancel` stops a dispatch running on the **library** backend, through that
/// library's own two levers.
///
/// The other cancellation journeys state their scenario at
/// `ONEPIPELINE_ONEAGENTGRAPH_BIN`, which is the process backend: the run is
/// addressed through the sibling's CLI and the teardown reaps a child this
/// crate started. This one takes the default, so both halves are library calls
/// in this process — `oneagentgraph::control::interrupt` for the ask, and the
/// sibling's own cancel for the teardown — and neither may go silent because of
/// how the run happens to be reached.
///
/// The lever answers that there is no controllable turn, which is a genuine
/// case rather than a contrivance: the harness standing in for the member's paid
/// turn is not one `oneharness` can reach a lever into, which is why the note
/// beside it is carried to the next dispatch rather than taken by a turn. That is the answer a cancellation must carry on from — and the
/// deadline is what actually stops this dispatch, which is the escalation
/// running end to end against the real sibling.
#[test]
fn a_cancel_against_a_real_dispatch_asks_its_lever_and_reaps_it_at_the_deadline() {
    let world = World::new("real-cancel");
    world.write_graphs();
    // Held open and, being a harness with no out-of-band control, deaf to the
    // ask: the dispatch is still there when the deadline arrives.
    world.script("turn.hold", "hold");
    let path = world.plan("stopped", &plan_of("stopped", vec![agent("build", &[])]));
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(crate::harness::CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    world.until("the dispatch to report a turn", |world| {
        !world.events_of("stopped", "turn-activity").is_empty()
    });

    world
        .run_with_stdin(
            &["reply", "stopped"],
            &json!({"version": 2, "commands": [{"op": "cancel", "id": "build"}]}).to_string(),
        )
        .exited(0);

    // The ask reached the sibling and it answered, and the run says what it
    // answered rather than only that a cancel was issued.
    world.until("the interrupt to be recorded", |world| {
        !world.events_of("stopped", "turn-interrupted").is_empty()
    });
    let interrupted = world.events_of("stopped", "turn-interrupted");
    assert_eq!(interrupted[0]["payload"]["delivered"], json!(false));
    assert_eq!(
        interrupted[0]["labels"]["node"], "build",
        "the envelope is not stamped with the node it is about: {}",
        interrupted[0]
    );
    assert!(
        interrupted[0]["payload"]["input_bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "the cancellation offered the turn no redirection at all: {}",
        interrupted[0]
    );

    // And the deadline tore it down, through the sibling's own cancel — which is
    // what ends a held turn nothing could redirect.
    world.until("the deadline to expire", |world| {
        world
            .events_of("stopped", "planner-surface-queued")
            .iter()
            .any(|event| event["payload"]["kind"] == "dispatch-killed")
    });
    world.until("the cancelled node to settle", |world| {
        world
            .events_of("stopped", "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "build")
    });
    let settled = world
        .events_of("stopped", "node-settled")
        .into_iter()
        .find(|event| event["labels"]["node"] == "build")
        .expect("the settlement was just seen");
    assert_eq!(settled["payload"]["status"], "cancelled", "{settled}");

    world.release("turn.go");
    world.release("turn.settle");
}

/// A view still renders when the provider-health block comes from the library.
///
/// `status` asks the sibling what this host's identities are, and on the
/// default path that ask is `oneagentgraph::health::read` rather than a
/// process. What the answer *is* depends on the host's own oneharness
/// configuration and is therefore not something a journey can assert; what the
/// contract fixes is the other half — a probe that cannot run is silence and
/// not a failure, so the view reports everything else it knows either way.
///
/// That is the half held here, and it is the half that broke when the call
/// moved: a library read that refused, or that panicked on a host with no
/// identities configured, would take the whole view down where the old
/// `Command` merely failed to start. The run is a real one so the rest of the
/// view has something to render, which is what makes "everything else it knows"
/// checkable rather than vacuous.
#[test]
fn a_view_renders_with_the_health_block_read_through_the_library() {
    let world = World::new("real-health");
    world.write_graphs();
    let path = world.plan("probed", &plan_of("probed", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .exited(0)
        .settled();

    // No `ONEPIPELINE_ONEAGENTGRAPH_BIN`, so the probe is the library call.
    let status = world.run_on(world.agentgraph_cmd(&["status", "probed"]), "status probed");
    status.exited(0).out_has("probed").out_has("SETTLED");
    // The override's own answer must not be what came back: that string is the
    // double's, and seeing it here would mean the default path had not been taken.
    assert!(
        !status.stdout.contains("fake-provider"),
        "the view carried the override's health block on the default path:\n{}",
        status.stdout
    );
}

/// A launch's own environment reaches the turn the library backend runs.
///
/// The launcher hands the observer graph two pairs — the run's id, and where its
/// ledger lives — and a member of that graph is an agent whose job is to look at
/// the run they name. The subprocess backend sets them on the child it spawns.
/// The library backend has no child to set them on: `oneagentgraph 0.2.18` runs a
/// single-sided member's turn in this process and the harness it spawns inherits
/// *this* process's environment, so a launch that only put them in the map it
/// hands the sibling would hand its members nothing — and the member would go
/// looking for a run named by nothing.
///
/// Read through the observer's own record of what it found: it writes the run it
/// was started for and whether that run's ledger was there to read, which is both
/// halves at once and is what the member itself saw rather than anything this
/// crate wrote down. `--attach` and no `ONEPIPELINE_ONEAGENTGRAPH_BIN`, because
/// that pair is what selects the library backend.
#[test]
fn a_launchs_own_environment_reaches_the_member_the_library_backend_runs() {
    let world = World::new("real-launch-env");
    world.write_graphs();
    let path = world.plan("carried", &plan_of("carried", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0)
        .settled();

    let saw = world.observer_saw();
    assert_eq!(
        saw.first().map(|saw| saw["run"].clone()),
        Some(json!("carried")),
        "the observer was not told which run it was started for: {saw:?}\n{}",
        world.dump()
    );
    assert_eq!(
        saw[0]["launch_record"],
        json!(true),
        "the observer was not told where the run's ledger lives: {saw:?}"
    );
}

/// The launcher has one answer about what a graph document may contain,
/// whichever way a run is launched.
///
/// A launcher holding a second, staler parser refused a document the runner
/// accepted — the same file, one flag apart. So the document declares
/// [`oneagentgraph::config::SCHEMA_VERSION`](oneagentgraph::config::SCHEMA_VERSION)
/// and uses a field only that version allows, read off the runner rather than
/// written down here, and `PATH` is emptied so neither form can resolve a
/// sibling by name.
///
/// What the document *means* is the runner's business; this crate's claim is
/// only that it holds one parser, so the journey ends where the graph runs.
///
/// It ends there rather than at settlement, and what happens after it is a fact
/// about the **host** rather than about the launch — decided after the launch
/// this journey is about, and asserted below so the two are never confused for
/// one another. That fact is the one thing here the two platforms do not share,
/// because the question a dispatch is registered against — when its process
/// started — is asked through `ps` on the Unix targets other than Linux and
/// macOS, procfs on Linux, the kernel's process record on macOS, and the process
/// itself on Windows. So it is stated per platform at the assertion,
/// and no platform is left asserting nothing.
#[test]
fn a_document_the_runner_accepts_launches_whichever_way_it_is_asked_for() {
    for form in ["--attach", "--detach"] {
        let world = World::new(&format!("runner-schema-{}", form.trim_start_matches("--")));
        world.write_graphs_at_the_runners_schema();
        let path = world.plan("schema", &plan_of("schema", vec![agent("build", &[])]));

        let mut command =
            world.agentgraph_cmd(&["start", &path, form, "--dag-graph", &world.dag_graph()]);
        command.env("PATH", world.empty_path());
        let started = world.run_on(command, &format!("start {form}"));
        // The whole of the defect, in one line of the run's own record: the
        // launcher that refused this document refused it here, naming a field
        // list that predates the one it carries — so no graph ever started. It
        // is a launch rather than a parse, and this is the graph the runner
        // accepted, ran, and settled.
        assert!(
            !started.stderr.contains("schema_version"),
            "the launch refused the document the runner accepts:\n{}",
            started.stderr
        );
        // Read off what the graph's own member did, because that is the same
        // evidence either way a run is launched: an attached launch relays the
        // observer's envelopes into the run's store and a detached one hands
        // them to its driver log, but the member runs in both.
        world.until("the graph the launch named to run", |world| {
            !world.observer_saw().is_empty()
        });

        // And the loop drove: it dispatched the node, and the node settled. What
        // it settled *as* is the per-platform half below.
        world.until("the run to settle", |world| {
            world.run_file("schema", "result.json").is_file()
        });
        assert!(
            !world.events_of("schema", "node-dispatched").is_empty(),
            "the loop never dispatched the node:\n{}",
            world.dump()
        );
        let settled = world.events_of("schema", "node-settled");
        // On the Unix targets other than Linux and macOS,
        // `sys::process_start_token` asks `ps`, resolved by name off the empty
        // `PATH`, so the dispatch cannot be stamped and is refused rather than
        // run blind.
        #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
        assert_eq!(
            settled[0]["payload"]["outcome"],
            json!("infrastructure-failure"),
            "a dispatch nothing could stamp settled as something else: {}",
            settled[0]
        );
        // Linux asks procfs, macOS the kernel's record of the process and Windows
        // the **process**, none of which resolves a program by name. So an
        // emptied `PATH` takes nothing away here — the dispatch is stamped and
        // registered, and it runs, because everything below it in this world is
        // named by absolute path.
        // Asserted rather than gated away, so the platform that *can* stamp is
        // held to running the node through to a settlement rather than to
        // whatever it happened to do.
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        assert_eq!(
            settled[0]["payload"]["status"],
            json!("done"),
            "a dispatch this host could stamp did not run: {}",
            settled[0]
        );
        let results = world.run(&["results", "schema"]);
        results.exited(0).out_has("build");
    }
}

/// Every dag-scope member is handed what the run *is*, and its own job around
/// it.
///
/// The launcher's one `--task` reaches every member of the graph carrying none
/// of its own, so it names the run and its goal and stops; a member that must be
/// told what to do about it composes its own `task` from `{task}`.
///
/// Read off the turn each member actually ran, which is what it was really
/// asked to do rather than anything this crate wrote down about it. Each member
/// names itself out of its own harness config's `[env]`, so what is compared is
/// the job that reached *that* member.
#[test]
fn every_dag_scope_member_is_given_the_runs_description_and_its_own_job() {
    let world = World::new("neutral-run-task");
    world.write_graphs_at_the_runners_schema();
    let path = world.plan("neutral", &plan_of("neutral", vec![agent("build", &[])]));
    world
        .run_on(
            world.agentgraph_cmd(&[
                "start",
                &path,
                "--attach",
                "--dag-graph",
                &world.dag_graph(),
            ]),
            "start neutral",
        )
        .exited(0)
        .settled();

    // The dag-scope members only: a node's dispatch is the `worker`, and it is
    // given that node's task, which is a different composition entirely.
    let monitor = world.turn_of("monitor");
    let reporter = world.turn_of(REPORTING_MEMBER);

    for (member, prompt) in [("monitor", &monitor), (REPORTING_MEMBER, &reporter)] {
        // What the run is, and what it is for. `plan_of` states the goal, so a
        // member that never received it is one the run description did not reach.
        for expected in ["neutral", "Deliver neutral"] {
            assert!(
                prompt.contains(expected),
                "member '{member}' was not told {expected:?}: {prompt}"
            );
        }
    }
    // And each member's job is its own: the reporter carrying the monitor's is
    // the defect.
    assert!(
        monitor.contains("Observe this run"),
        "the monitor was not given its own job: {monitor}"
    );
    assert!(
        !reporter.contains("Observe this run"),
        "a member whose job is not the monitor's was given it: {reporter}"
    );
    assert!(
        reporter.contains("Report on this run"),
        "the reporter was not given its own job: {reporter}"
    );
}

/// The retained driver relays its graph's stream and answers with its code.
///
/// `drive` is what `start --detach` spawns of this binary, and it is the whole
/// reason a detached launch composes the same `oneagentgraph` an attached one
/// does. Nothing but the launcher types it, so `--help` gives no one a reason to
/// notice it broke — and a launcher reads two things off it: the NDJSON on its
/// stdout, which is how the announcement and every later envelope arrive, and
/// its exit status, which is the graph's own answer rather than a second opinion
/// about it.
#[test]
fn the_retained_driver_relays_its_graphs_stream_and_exits_with_its_code() {
    let world = World::new("drive-relay");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");

    let driven = world.run_on(
        world.agentgraph_cmd(&[
            "drive",
            &graph.to_string_lossy(),
            "--task",
            "Do the work and settle.",
            "--dir",
            &dir.to_string_lossy(),
        ]),
        "drive node-scope",
    );
    driven.exited(0);

    let relayed: Vec<Value> = driven
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("`drive` wrote a line that is not an envelope: {error}\n{line}")
            })
        })
        .collect();
    assert!(
        relayed
            .iter()
            .any(|event| event["kind"] == "member-started"),
        "the relay carried no member-started:\n{}",
        driven.stdout
    );
    assert!(
        relayed
            .iter()
            .all(|event| event["source"] == "agentgraph" && event["v"] == 1),
        "the relay rewrote the envelopes it was given:\n{}",
        driven.stdout
    );
}

/// A relay that cannot write says so, rather than reporting a run that settled.
///
/// The launcher points a retained driver's stdout at a file and reads its
/// evidence back out of it, so a write that fails is a full disk under a live
/// run. What must not happen is that the driver swallows it and exits 0: the
/// launcher would record a graph that ran and said nothing, which is
/// indistinguishable from one that had nothing to say.
///
/// `/dev/full` is the deterministic version of a full disk — every write to it
/// fails with `ENOSPC` — and it is Linux's, which is why this is scoped to it.
#[cfg(target_os = "linux")]
#[test]
fn a_retained_driver_that_cannot_write_its_relay_refuses() {
    let world = World::new("drive-nospace");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");

    let mut command = world.agentgraph_cmd(&[
        "drive",
        &graph.to_string_lossy(),
        "--task",
        "Do the work and settle.",
        "--dir",
        &dir.to_string_lossy(),
    ]);
    command.stdout(
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .expect("/dev/full"),
    );
    let refused = world.run_on(command, "drive onto a full disk");
    assert_ne!(
        refused.code, 0,
        "a driver that could not relay its own stream reported success:\n{}",
        refused.stderr
    );
    refused.err_has("relaying graph event");
}

/// A graph whose member fails reaches the launcher as its own exit code.
///
/// The retained driver is the only thing between a failing graph and the launch
/// log an operator reads afterwards, and it must not improve on what it saw: the
/// exit status is the graph's own answer rather than a second opinion about it.
/// A driver that exited 0 here would hand the launcher a run that started and
/// settled — the silent total failure this whole change is about.
///
/// The member fails *after* it has started and streamed, which is the case the
/// settlement decides: a graph that refuses before it runs never reaches the
/// settlement at all, because the relay carries that refusal out of the event
/// loop instead.
#[test]
fn a_retained_driver_carries_a_failing_graphs_own_exit_code() {
    let world = World::new("drive-failed");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven-failed");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");

    // A turn that ran and did not get there: it starts, streams, and settles on
    // a non-zero exit paired with a `turn_failed` report, which is the shape a
    // caller reading the graph's settlement actually sees.
    world.script("harness.fail", "the turn did not get there");
    let failed = world.run_on(
        world.agentgraph_cmd(&[
            "drive",
            &graph.to_string_lossy(),
            "--task",
            "Do the work and settle.",
            "--dir",
            &dir.to_string_lossy(),
        ]),
        "drive a graph whose member fails",
    );
    // The graph's *own* code, not merely "not success": a launcher reading this
    // process's exit reads the sibling's answer, and the sibling answers a member
    // that failed with this one.
    assert_eq!(
        failed.code,
        oneagentgraph::error::EXIT_MEMBER_FAILED,
        "a driver did not carry its graph's own exit code:\nstdout: {}\nstderr: {}",
        failed.stdout,
        failed.stderr
    );
    // It really ran: the member started and streamed before it failed, so this
    // is the settlement's answer rather than a refusal on the way in.
    assert!(
        failed
            .stdout
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|event| event["kind"] == "member-started"),
        "the graph never started a member, so its code is not a settlement:\n{}",
        failed.stdout
    );
}

/// Linux's ceiling on one argument (`MAX_ARG_STRLEN`): what a task handed over on
/// an argv could not exceed without the child being refused before it started.
const SINGLE_ARGUMENT_LIMIT: usize = 128 * 1024;

/// A writer's brief of about 200 KiB, as the `## What` of a plan node's task.
///
/// Every line is numbered, so a task cut short or reordered anywhere is a
/// different string, and one carries text outside ASCII, so a hand-off that
/// re-encoded it would be one too.
fn a_brief_over_the_argument_limit() -> String {
    let mut what = String::from("## What\nWrite the long-form chapter — every section below.\n");
    let mut line = 0;
    while what.len() < 200 * 1024 {
        what.push_str(&format!(
            "{line:05}. A paragraph of the brief the writer must carry.\n"
        ));
        line += 1;
    }
    assert!(
        what.len() > SINGLE_ARGUMENT_LIMIT,
        "the brief must exceed one argument"
    );
    what
}

/// A world whose every process resolves its temporary directory to one of the
/// world's own, so what a launch leaves there is this journey's to count and no
/// concurrent journey's. All three names, because Unix reads `TMPDIR` and
/// Windows `TMP` and then `TEMP`.
fn a_world_with_its_own_temp(name: &str) -> (World, std::path::PathBuf) {
    let world = World::new(name);
    let temp = world.root.join("temp");
    std::fs::create_dir_all(&temp).expect("the world's temporary directory");
    let named = temp.to_string_lossy().into_owned();
    let world = world
        .with_env("TMPDIR", &named)
        .with_env("TMP", &named)
        .with_env("TEMP", &named);
    (world, temp)
}

/// Everything of a retained launch's task in `temp`: any entry named for one,
/// the directory every launch once shared included.
fn task_leftovers(temp: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(temp)
        .expect("the world's temporary directory reads")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("onepipeline-task"))
        .collect()
}

/// A plan of one node whose task opens with `what`.
fn a_plan_with_a_task_of(world: &World, name: &str, what: &str) -> String {
    world.plan(
        name,
        &plan_of(
            name,
            vec![json!({
                "id": "writer",
                "persona": "engineer",
                "task": format!(
                    "{what}\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- writer is done."
                ),
                "deps": [],
            })],
        ),
    )
}

/// A node whose task is larger than one argument may be starts through the
/// retained path under this build's own `drive`, and its member is handed all of
/// it.
///
/// The retained launch is the one every dispatch from the command line takes, so
/// a task over Linux's single-argument limit spelled onto its argv failed before
/// the child existed — as an infrastructure failure, retried into the same
/// refusal. No `ONEPIPELINE_ONEAGENTGRAPH_BIN`, so the child is this binary's
/// `drive`, and what is asserted is the prose the member's turn was given.
#[test]
fn a_task_over_the_argument_limit_reaches_its_member_through_the_retained_drive() {
    let (world, temp) = a_world_with_its_own_temp("drive-long-task");
    world.write_graphs();
    let what = a_brief_over_the_argument_limit();
    let path = a_plan_with_a_task_of(&world, "long", &what);
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0)
        .settled();

    let prompt = world.turn_of("worker");
    assert!(
        prompt.contains(&what),
        "the member was not handed the whole {}-byte brief; its turn held {} bytes:\n{}",
        what.len(),
        prompt.len(),
        world.dump()
    );
    // The launch has ended, and nothing of its task is left where it was handed over.
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "a settled launch left its task in the temporary directory"
    );
}

/// The same node under the `oneagentgraph` override: the sibling's `run` is
/// handed `--task-file`, never `--task`, and reads the whole task out of it.
///
/// The file is the launch's own, so it is gone once the launch is — a task file
/// left behind is a copy of every task a host ever ran, in its temporary
/// directory.
#[test]
fn a_task_over_the_argument_limit_reaches_the_overridden_sibling_as_a_file() {
    let (world, temp) = a_world_with_its_own_temp("override-long-task");
    world.write_graphs();
    let what = a_brief_over_the_argument_limit();
    let path = a_plan_with_a_task_of(&world, "long", &what);
    world.run(&["start", &path, "--attach"]).exited(0).settled();

    let launched: Vec<Value> = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"][0] == "run"
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=writer"))
        })
        .collect();
    let first = launched
        .first()
        .unwrap_or_else(|| panic!("the node was never launched:\n{}", world.dump()));
    let args: Vec<&str> = first["args"]
        .as_array()
        .expect("an invocation carries args")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        !args.contains(&"--task"),
        "the sibling was handed the task inline: {args:?}"
    );
    assert!(
        args.contains(&"--task-file"),
        "the sibling was handed no --task-file: {args:?}"
    );
    let handed = crate::harness::task_handed(first).expect("the sibling read a task");
    assert!(
        handed.contains(&what),
        "the sibling read {} bytes, not the whole {}-byte brief",
        handed.len(),
        what.len()
    );
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "the launch's task outlived the launch in the temporary directory"
    );
}

/// The `oneagentgraph` invocations this world recorded under `tool` for `node`,
/// oldest first.
fn calls_for(world: &World, tool: &str, node: &str) -> Vec<Value> {
    let label = format!("onepipeline.node={node}");
    world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == tool
                && call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| *arg == *label || arg == node))
        })
        .collect()
}

/// [`calls_for`] node `writer`.
fn writer_calls(world: &World, tool: &str) -> Vec<Value> {
    calls_for(world, tool, "writer")
}

/// Wait until the process `pid` has ended: the launch is over, so what it left
/// is what it leaves.
fn until_ended(world: &World, what: &str, pid: u32) {
    world.until(what, |_| crate::harness::process_ended(pid));
}

/// A retained launch whose driver is killed outright — no drop, no cleanup, no
/// later driver — leaves nothing of its task in the temporary directory, and
/// goes on working on the whole of it with no driver at all.
///
/// Both moments a kill can land once the launch has read its task, under the
/// `oneagentgraph` override whose `run` removes nothing of its own: before the
/// dispatch has said a word (`.wait` alone holds it silent, which is the window
/// before any announcement), and after it has opened its turn (`.turn-open`).
/// The dispatch is held while its driver is killed, so the absence is read with
/// the launch still running and cannot be its ending's doing. It is released
/// only once the driver is confirmed gone, and what it records on release — the
/// task it goes on to work on, and its pid — is therefore an act of the launch
/// after its driver's death; the last reading waits for that process to end.
#[test]
fn a_killed_driver_leaves_no_task_behind_and_its_dispatch_keeps_the_whole_task() {
    for (moment, scripts) in [
        ("before-announcing", &["writer.wait"][..]),
        ("after-announcing", &["writer.wait", "writer.turn-open"][..]),
    ] {
        let (world, temp) = a_world_with_its_own_temp(&format!("killed-{moment}"));
        world.write_graphs();
        for script in scripts {
            world.script(script, "hold");
        }
        let what = a_brief_over_the_argument_limit();
        let path = a_plan_with_a_task_of(&world, "long", &what);
        world.run(&["start", &path, "--detach"]).exited(0);

        world.until("the held dispatch to have started", |world| {
            !writer_calls(world, "oneagentgraph").is_empty()
        });
        if moment == "after-announcing" {
            world.until("the dispatch's turn to reach the run", |world| {
                world
                    .journal("long")
                    .iter()
                    .any(|event| event["source"] == "agentgraph")
            });
        }
        let driver = crate::harness::end_driver(&world, "long");
        assert!(
            crate::harness::process_ended(driver),
            "{moment}: the driver outlived its kill"
        );

        // The driver is gone and the launch is not: nothing of its task is left.
        // Unix alone, because only there is the file unlinked before the child
        // exists. On Windows the running child holds it open by name until it
        // ends, by design, and the reading after its end below is the bar there.
        #[cfg(unix)]
        assert_eq!(
            task_leftovers(&temp),
            Vec::<String>::new(),
            "{moment}: a launch whose driver was killed left its task behind"
        );
        assert!(
            writer_calls(&world, "oneagentgraph-released").is_empty(),
            "{moment}: the dispatch was released before its driver was killed"
        );

        // Released with nothing driving it, it goes on with the whole task.
        world.release("writer.go");
        world.until("the released dispatch to act", |world| {
            !writer_calls(world, "oneagentgraph-released").is_empty()
        });
        let released = writer_calls(&world, "oneagentgraph-released").remove(0);
        let task = released["task"].as_str().unwrap_or_default();
        assert!(
            task.contains(&what),
            "{moment}: after its driver died the dispatch worked on {} bytes, not the whole \
             {}-byte brief",
            task.len(),
            what.len()
        );
        let pid = released["args"][0]
            .as_str()
            .and_then(|pid| pid.parse::<u32>().ok())
            .unwrap_or_else(|| panic!("{moment}: the release names no pid: {released}"));
        until_ended(&world, "the released dispatch to end", pid);
        assert_eq!(
            task_leftovers(&temp),
            Vec::<String>::new(),
            "{moment}: the ended launch left its task behind"
        );
    }
}

/// A launch whose driver is killed **at the handoff** — the instant its child
/// exists, before the driver has done anything more for it, and before the child
/// has read its task — still reads all of it, and leaves nothing behind once it
/// ends.
///
/// The window a launcher-owned file loses. The driver is held at the failpoint it
/// meets the moment its child is created, and killed there; the double is held
/// before it opens its `--task-file` (`task-file.wait`), and its read is let go
/// only once the driver is confirmed gone. Whatever holds the task then has to be
/// the child's own from its creation, since the process that wrote it no longer
/// exists and did nothing past the spawn. Run on every platform, because each
/// holds the file by a different mechanism.
#[test]
fn a_launch_whose_driver_dies_before_it_reads_its_task_still_reads_all_of_it() {
    // llmlint: ignore-block[tests_mirror_real_usage] where the driver is held is the
    // property, and no user-facing input can place it. The failpoint only orders the
    // real binary; the launch and the double are the binary's own.
    let handed = crate::harness::Rendezvous::failpoint();
    let (world, temp) = a_world_with_its_own_temp("killed-before-read");
    let world = world.with_env("ONEPIPELINE_TEST_TASK_HANDED_GATE", &handed.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.write_graphs();
    world.script("task-file.wait", "hold");
    let what = a_brief_over_the_argument_limit();
    let path = a_plan_with_a_task_of(&world, "long", &what);
    world.run(&["start", &path, "--detach"]).exited(0);

    let held = handed.arrived_within_a_step(&world, "the driver to hand its child its task");
    let driver = crate::harness::end_driver(&world, "long");
    assert_eq!(held.pid, driver, "the handoff was met by another process");
    assert!(
        crate::harness::process_ended(driver),
        "the driver outlived its kill"
    );
    drop(held);

    let arrived = world.fakes.join("task-file.arrived");
    world.until("the launch to wait before reading its task", |_| {
        std::fs::read_to_string(&arrived).is_ok_and(|pids| !pids.trim().is_empty())
    });
    let pid: u32 = std::fs::read_to_string(&arrived)
        .expect("the arrival reads")
        .lines()
        .next()
        .and_then(|pid| pid.trim().parse().ok())
        .expect("the arrival names a pid");
    assert!(
        writer_calls(&world, "oneagentgraph").is_empty(),
        "the launch read its task before it was held"
    );

    world.release("task-file.go");
    world.until("the launch to read its task", |world| {
        !writer_calls(world, "oneagentgraph").is_empty()
    });
    let call = writer_calls(&world, "oneagentgraph").remove(0);
    let task = crate::harness::task_handed(&call).unwrap_or_default();
    assert!(
        task.contains(&what),
        "a launch whose driver died before it read its task read {} bytes, not the whole \
         {}-byte brief: {}",
        task.len(),
        what.len(),
        call["args"]
    );
    until_ended(&world, "the launch to end", pid);
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "the ended launch left its task behind"
    );
}

/// A retained launch's task is gone from the temporary directory once that
/// launch has ended, while a process its driver started for something else
/// entirely is still alive — so no process but the launch's own can be what
/// keeps it.
///
/// The other process is a `kind: command` node: a plain child of the same
/// driver, started beside the launch and not one, held open by the double's
/// `outlive-the-dispatch` until this journey lets it go — which it does only
/// after the reading. The launch's own end is waited for by its pid, and the
/// reading is waited for as long as a reading ever is, never for the command.
#[test]
fn a_launchs_task_is_gone_while_an_unrelated_child_of_its_driver_lives_on() {
    let (world, temp) = a_world_with_its_own_temp("unrelated-child");
    world.write_graphs();
    world.script("first.wait", "hold");
    let what = a_brief_over_the_argument_limit();
    let go = world.fakes.join("keeper.go");
    let gone = world.fakes.join("keeper.gone");
    let run = "unrelated";
    let plan = plan_of(
        run,
        vec![
            json!({
                "id": "first",
                "persona": "engineer",
                "task": format!(
                    "{what}\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- first is done."
                ),
                "deps": [],
            }),
            json!({
                "id": "keeper",
                "kind": "command",
                "command": [
                    crate::harness::double("fake-oneagentgraph").display().to_string(),
                    "outlive-the-dispatch",
                    go.display().to_string(),
                    gone.display().to_string(),
                ],
                "deps": [],
            }),
        ],
    );
    let path = world.plan(run, &plan);
    world.run(&["start", &path, "--detach"]).exited(0);

    let journalled = |world: &World, kind: &str, node: &str| {
        world
            .events_of(run, kind)
            .iter()
            .any(|event| event["labels"]["node"] == node)
    };
    world.until("both nodes to be running", |world| {
        journalled(world, "command-started", "keeper")
            && !calls_for(world, "oneagentgraph", "first").is_empty()
    });
    world.release("first.go");
    world.until("the launch to act once released", |world| {
        !calls_for(world, "oneagentgraph-released", "first").is_empty()
    });
    let released = calls_for(&world, "oneagentgraph-released", "first").remove(0);
    assert!(
        released["task"]
            .as_str()
            .is_some_and(|task| task.contains(&what)),
        "the launch did not work on its whole task"
    );
    let pid = released["args"][0]
        .as_str()
        .and_then(|pid| pid.parse::<u32>().ok())
        .unwrap_or_else(|| panic!("the release names no pid: {released}"));
    until_ended(&world, "the launch to end", pid);

    world.until(
        "the ended launch's task to leave the temporary directory",
        |_| task_leftovers(&temp).is_empty(),
    );
    // Read only now, so the reading above was taken with the command still alive.
    assert!(
        !gone.exists() && !journalled(&world, "command-exited", "keeper"),
        "the unrelated child ended before the reading, so it proves nothing"
    );

    world.release("keeper.go");
    world.until_driver_exited(run);
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "the settled run left a launch's task behind"
    );
}

/// A retained node dispatch under this build's own `drive` whose driver is
/// killed outright leaves nothing of its task in the temporary directory —
/// while it runs on without a driver, and once it has ended.
///
/// The default path, so the child is this build's own `drive` composing the real
/// sibling. The member's turn is held so the driver dies mid-dispatch; the last
/// reading waits for the `drive` the run registered to end.
#[cfg(unix)]
#[test]
fn a_retained_drive_whose_driver_is_killed_leaves_no_task_behind() {
    let (world, temp) = a_world_with_its_own_temp("drive-killed");
    world.write_graphs();
    world.script("turn.hold", "hold");
    let what = a_brief_over_the_argument_limit();
    let path = a_plan_with_a_task_of(&world, "long", &what);
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    world.until("the dispatch to report a turn", |world| {
        !world.events_of("long", "turn-activity").is_empty()
    });
    let records = world.dispatch_records("long");
    let drive = records
        .iter()
        .filter_map(|record| std::fs::read_to_string(record).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .find_map(|entry| {
            entry["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
        })
        .unwrap_or_else(|| panic!("the run registered no dispatch: {records:?}"));
    let driver = crate::harness::end_driver(&world, "long");
    assert!(
        crate::harness::process_ended(driver),
        "the driver outlived its kill"
    );
    assert!(
        !crate::harness::process_ended(drive),
        "the drive ended with its driver, so nothing outlived it"
    );
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "a drive whose driver was killed left its task behind"
    );

    world.release("turn.go");
    world.release("turn.settle");
    until_ended(&world, "the drive to end", drive);
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "the ended drive left its task behind"
    );
}

/// The pid of the retained `drive` observing `run` in `world`: the one process
/// whose command line follows that run's journal, which only an observer launch
/// is handed. Read off `ps`, because no record of the run names the observer's
/// own process.
#[cfg(unix)]
fn observer_drive(world: &World, run: &str) -> Option<u32> {
    let root = world
        .root
        .file_name()
        .expect("a world's root has a name")
        .to_string_lossy()
        .into_owned();
    let journal = format!("{run}/events.jsonl");
    let listed = std::process::Command::new("ps")
        .args(["-eo", "pid=,args="])
        .output()
        .expect("this host lists its processes");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|line| {
            line.contains(" drive ")
                && line.contains("--follow-events")
                && line.contains(&root)
                && line.contains(&journal)
        })
        .find_map(|line| line.split_whitespace().next()?.parse().ok())
}

/// A detached run's observer — the retained launch that is meant to outlive the
/// driver that started it — goes on working on its **whole** task once that
/// driver is killed, and leaves nothing of the task in the temporary directory,
/// while it runs and once it has ended.
///
/// The default path, so the observer is this build's own `drive` composing the
/// real sibling. Its task is the run description, which carries the plan's goal,
/// and the goal here is the brief of over one argument. The observer's turn is
/// held, the driver killed and confirmed gone, and only then is the turn
/// released: what it records then, with the prompt it goes on with, is the
/// launch acting on its task after its driver's death. The turn is held open
/// again once it has recorded that, until the test has checked that the observer
/// is still running. This graph's observer ends soon after its one turn does, so
/// without that hold the check raced the observer's normal exit and failed on
/// macOS whenever the exit won. The run is then stopped, as an operator
/// would stop a run whose driver died, and the last reading waits for the
/// observer to end.
#[cfg(unix)]
#[test]
fn an_observer_outlives_its_killed_driver_on_its_whole_task_and_leaves_nothing() {
    let (world, temp) = a_world_with_its_own_temp("observer-killed");
    world.write_graphs();
    // The node's turn is held too, so the run is still in flight — and the
    // observer still observing — when its driver is killed.
    world.script("turn.hold", "hold");
    world.script("observer.wait", "hold");
    // Held open again once it has acted, so asking whether the observer is
    // still running is not a race against the end of its only turn.
    world.script("observed.hold", "hold");
    let what = a_brief_over_the_argument_limit();
    let run = "observed-long";
    let mut plan = plan_of(run, vec![agent("build", &[])]);
    plan["goal"] = json!({ "text": what });
    let path = world.plan(run, &plan);
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);
    world.until("the observer to be inside its turn", |world| {
        !world.observer_saw().is_empty()
    });
    world.until("the observer's drive to be listed", |world| {
        observer_drive(world, run).is_some()
    });
    let observer = observer_drive(&world, run).expect("the observer's drive");
    let ended = |world: &World| {
        world
            .invocations()
            .into_iter()
            .filter(|call| {
                call["tool"] == "claude-observed"
                    && call["args"][0]
                        .as_str()
                        .is_some_and(|prompt| prompt.contains(run))
            })
            .collect::<Vec<_>>()
    };

    let driver = crate::harness::end_driver(&world, run);
    assert!(
        crate::harness::process_ended(driver),
        "the driver outlived its kill"
    );
    assert!(
        !crate::harness::process_ended(observer),
        "the observer ended with its driver, so nothing outlived it"
    );
    assert!(
        ended(&world).is_empty(),
        "the observer's watch was let go before its driver was killed"
    );
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "an observer whose driver was killed left its task behind"
    );

    world.release("observer.go");
    world.until("the observer to act on its task", |world| {
        !ended(world).is_empty()
    });
    let prompt = ended(&world)[0]["args"][0]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        prompt.contains(&what),
        "after its driver died the observer went on with {} bytes, not the whole {}-byte goal",
        prompt.len(),
        what.len()
    );
    assert!(
        !crate::harness::process_ended(observer),
        "the observer acted and was gone, rather than outliving its driver"
    );
    world.release("observed.go");

    world.run_on_agentgraph(&["stop", run]).exited(0);
    world.release("turn.go");
    world.release("turn.settle");
    until_ended(&world, "the observer to end", observer);
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "the ended observer left its task behind"
    );
}

/// A detached run that settles of itself leaves nothing of any launch's task in
/// the temporary directory: neither its node's dispatch nor its observer, once
/// the driver has let go and the observer it retained has ended.
///
/// The default path, so both are this build's own `drive`; the observer's task
/// carries a goal of over one argument, and the node's task a brief of one.
#[cfg(unix)]
#[test]
fn a_detached_run_that_settles_leaves_no_task_of_its_dispatch_or_observer() {
    let (world, temp) = a_world_with_its_own_temp("observer-settled");
    world.write_graphs();
    // Held until its pid is read, so a run that settles at once cannot end the
    // observer between its being listed and its pid being taken.
    world.script("observer.wait", "hold");
    let what = a_brief_over_the_argument_limit();
    let run = "settled-long";
    let mut plan = plan_of(
        run,
        vec![json!({
            "id": "writer",
            "persona": "engineer",
            "task": format!(
                "{what}\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- writer is done."
            ),
            "deps": [],
        })],
    );
    plan["goal"] = json!({ "text": what });
    let path = world.plan(run, &plan);
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);
    let mut listed = None;
    world.until("the observer's drive to be listed", |world| {
        listed = observer_drive(world, run);
        listed.is_some()
    });
    let observer = listed.expect("the observer's drive");
    world.release("observer.go");
    world.until_driver_exited(run);
    until_ended(&world, "the observer to end", observer);
    assert!(
        world.turns().iter().any(|turn| turn.prompt.contains(&what)),
        "no member was handed the whole brief"
    );
    assert_eq!(
        task_leftovers(&temp),
        Vec::<String>::new(),
        "a run that settled left a launch's task behind"
    );
}

/// `drive` takes its task from a file as it does inline, and the member is given
/// the same text either way, byte for byte.
#[test]
fn the_retained_driver_hands_its_members_the_same_task_inline_or_from_a_file() {
    let world = World::new("drive-task-forms");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");
    // Trailing whitespace and text outside ASCII: what a reader that trimmed or
    // re-encoded the file would change.
    let task = "Do the work — and settle.\n\n  Then stop.  \n";
    let file = world.root.join("task.md");
    std::fs::write(&file, task).expect("the task file is written");

    for form in [["--task", task], ["--task-file", &file.to_string_lossy()]] {
        world
            .run_on(
                world.agentgraph_cmd(&[
                    "drive",
                    &graph.to_string_lossy(),
                    form[0],
                    form[1],
                    "--dir",
                    &dir.to_string_lossy(),
                ]),
                &format!("drive {}", form[0]),
            )
            .exited(0);
    }

    let prompts: Vec<String> = world
        .turns()
        .into_iter()
        .filter(|turn| turn.member == "worker")
        .map(|turn| turn.prompt)
        .collect();
    assert_eq!(prompts.len(), 2, "one turn per drive: {prompts:?}");
    assert!(prompts[0].contains(task), "{:?}", prompts[0]);
    assert_eq!(
        prompts[0], prompts[1],
        "the file form handed the member a different task from the inline one"
    );
}

/// `drive` refuses a task given twice or not at all, and a task file it cannot
/// read as text, naming that file.
#[test]
fn the_retained_driver_refuses_an_ambiguous_missing_or_unreadable_task() {
    let world = World::new("drive-task-refused");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let graph = graph.to_string_lossy();
    let dir = world.root.join("driven");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");
    let dir = dir.to_string_lossy();
    let file = world.root.join("task.md");
    std::fs::write(&file, "Do the work.").expect("the task file is written");
    let file = file.to_string_lossy();
    let drive = |extra: &[&str], what: &str| {
        let mut args = vec!["drive", graph.as_ref(), "--dir", dir.as_ref()];
        args.extend_from_slice(extra);
        world.run_on(world.agentgraph_cmd(&args), what)
    };

    let both = drive(&["--task", "Do the work.", "--task-file", &file], "both");
    assert_ne!(both.code, 0, "both forms at once were accepted");
    both.err_has("--task-file").err_has("cannot be used with");

    let neither = drive(&[], "neither");
    assert_ne!(neither.code, 0, "a drive with no task was accepted");
    neither.err_has("--task");

    let missing = world.root.join("no-such-task.md");
    let missing = missing.to_string_lossy();
    let unreadable = drive(&["--task-file", &missing], "an unreadable task file");
    assert_ne!(unreadable.code, 0, "an unreadable task file was accepted");
    unreadable.err_has(&format!("cannot read --task-file {missing}"));

    let binary = world.root.join("binary-task.md");
    std::fs::write(&binary, [0x66, 0x6f, 0xff, 0xfe]).expect("the task file is written");
    let binary = binary.to_string_lossy();
    let not_text = drive(&["--task-file", &binary], "a task file that is not UTF-8");
    assert_ne!(
        not_text.code, 0,
        "a task file that is not UTF-8 was accepted"
    );
    not_text
        .err_has(&format!("cannot read --task-file {binary}"))
        .err_has("not UTF-8");
    // Refused before a graph started, so no member was handed anything.
    assert!(world.turns().is_empty(), "a refused drive ran a turn");
}

/// A classification the harness's own record contradicts does not kill the
/// member: the turn that record describes is carried as a settlement instead.
///
/// The loss this is named for, and why this crate cares rather than only the
/// sibling. A `member-died` is the one event a node is settled **dead** on —
/// `src/engine.rs` reads the producer's cause straight off it — so a node was
/// settled `failed` on `{"cause":"rate_limit"}` while the harness's record for
/// the same turn read `status: ok`, `exit_code: 0` and billed usage, and the
/// finished work went with it. `oneagentgraph` 0.3.14 weighs the two before it
/// publishes a death, and that is a floor **this build links** rather than a rule
/// written here: below it this journey fails rather than reading differently.
///
/// Driven through the real supervisor: the real sibling drives a real two-party
/// member, and the contradiction is a record `oneharness`'s own double writes in
/// that library's own types — `status: ok`, `exit_code: 0`, billed usage, beside
/// `failure_kind: rate_limit`. Nothing is asserted at a seam: what this reads is
/// the sibling's published events and the report it stored.
#[test]
fn a_classification_the_harness_record_contradicts_settles_rather_than_dies() {
    let world = World::new("drive-reconciled");
    world.write_graphs();
    // Two-party, because the reconciliation is the supervisor's: a classification
    // is only ever weighed against a record where there is a judge to publish a
    // death in place of a settlement.
    world.write_supervised_node_graph();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven-reconciled");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");

    world.script("harness.rejects", "");
    let driven = world.run_on(
        world.agentgraph_cmd(&[
            "drive",
            &graph.to_string_lossy(),
            "--task",
            "Be billed for a turn the provider then rejects.",
            "--dir",
            &dir.to_string_lossy(),
        ]),
        "drive a graph whose classification its own record contradicts",
    );
    let published: Vec<Value> = driven
        .stdout
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();

    // Still a member that did not reach its bar — so still the sibling's own
    // member-failed code — but one that *failed its task* rather than one that
    // died, which is the whole of the distinction a node is settled on.
    assert_eq!(
        driven.code,
        oneagentgraph::error::EXIT_MEMBER_FAILED,
        "a driver did not carry its graph's own exit code:\nstdout: {}\nstderr: {}",
        driven.stdout,
        driven.stderr
    );
    assert!(
        !published.iter().any(|event| event["kind"] == "member-died"),
        "a turn the harness recorded as completed and billed was published as a \
         death, which is what a node destroys finished work on:\n{}",
        driven.stdout
    );
    let settled: Vec<&Value> = published
        .iter()
        .filter(|event| event["kind"] == "member-settled")
        .collect();
    assert_eq!(
        settled.len(),
        1,
        "the carried turn did not settle exactly once:\n{}",
        driven.stdout
    );
    assert_eq!(
        settled[0]["payload"]["completed"],
        json!(false),
        "a turn that never reached its bar settled as one that did: {}",
        settled[0]
    );

    // And the reconciliation is on the stored report rather than left for nobody
    // to find: the classification, and the record's own facts beside it.
    let stored = settled[0]["payload"]["report_path"]
        .as_str()
        .unwrap_or_else(|| panic!("the settle named no stored report: {}", settled[0]));
    let report: Value = serde_json::from_str(
        &std::fs::read_to_string(stored).expect("the stored report is readable"),
    )
    .expect("the stored report is JSON");
    let why = report["settled_reason"]
        .as_str()
        .unwrap_or_else(|| panic!("the carried turn said nothing about why: {report}"));
    for said in ["rate_limit", "status ok", "exit code 0"] {
        assert!(
            why.contains(said),
            "the carried turn's reason does not name {said:?}: {why}"
        );
    }
}

/// A candidate whose server would run the turn under a model other than the one
/// its config names is refused before a token is spent, stepped past, and named
/// — on the record the settled node points at and under the node's own failure
/// line, as the recovery it was.
///
/// What puts `oneharness-core` 0.13's fix in front of a dispatch is **this
/// build's lock**: a dispatched node runs the `oneagentgraph`, `onejudge` and
/// `oneharness-core` this crate links, never the CLI pins beside them. So this
/// journey drives the three linked releases together through the real
/// supervisor and the real graph, with the one stand-in at onejudge's spawning
/// seam, and a lock resolving any of them below its floor fails here rather
/// than reading differently.
///
/// The node fails on its **own** bar — the evaluator refuses its `done_when` —
/// because a failed node is the one place this crate renders what a chain did,
/// and the point of the line is that a chain which recovered is reported beside
/// the failure and never as its reason. Every spelling below is read through
/// oneharness's own types rather than restated here.
#[test]
fn a_candidate_served_under_the_wrong_model_is_stepped_past_and_named_on_the_record() {
    use oneharness_core::domain::fallback::FallThroughReason;
    use oneharness_core::domain::signals::FailureKind;

    let world = World::new("real-misrouted-model");
    world.write_graphs();
    world.write_supervised_node_graph();
    let requested = "gpt-5.5";
    let served = "gpt-5.5-mini";
    // The agent side's chain, with the model its first candidate is asked for
    // stated where oneharness reads it: the candidate's own section.
    std::fs::write(
        world.graphs().join("chain.toml"),
        format!(
            "run_mode = \"fallback\"\nharnesses = [\"codex\", \"claude-code\"]\n\n\
             [harness.codex]\nmodel = \"{requested}\"\n"
        ),
    )
    .expect("the two-candidate chain is written");
    // What the first candidate's server says the thread would run under.
    world.script("harness.serves", served);
    // The evaluator refuses the node's own criterion over the finished
    // conversation, which is the one failure that is the node's rather than a
    // harness's.
    world.script("judge.unmet", "the change builds nothing");
    let path = world.plan(
        "misrouted",
        &plan_of("misrouted", vec![agent("build", &[])]),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--node-set",
            "members.worker.agent.oneharness_config=./chain.toml",
        ])
        .settled();
    world.until("the run to settle on the refused criterion", |world| {
        world.run_file("misrouted", "result.json").is_file()
    });
    let node = world.run_json("misrouted", "result.json")["nodes"][0].clone();
    assert_eq!(
        node["status"], "failed",
        "the node fails on its own criterion over the turn the honouring candidate ran, \
         not on the chain: {node}"
    );
    assert_eq!(
        node["outcome"], "task-failed",
        "a chain that recovered was settled as something other than its own \
         conversation's verdict: {node}"
    );

    // The advance, as the real graph published it and this crate relayed it:
    // the identity stepped past, under oneharness's own reason for it.
    let advanced: Vec<Value> = world
        .journal("misrouted")
        .into_iter()
        .filter(|event| {
            event["source"] == "agentgraph"
                && event["kind"] == "fallback-advanced"
                && event["labels"]["onepipeline.node"] == "build"
        })
        .collect();
    assert_eq!(
        advanced.len(),
        1,
        "one candidate was stepped past once: {advanced:#?}"
    );
    let advanced: oneagentgraph::event::FallbackAdvanced =
        serde_json::from_value(advanced[0]["payload"].clone())
            .expect("the relayed advance is the sibling's own payload");
    assert_eq!(advanced.identity, "codex", "{advanced:?}");
    assert_eq!(
        advanced.reason,
        FallThroughReason::ModelMismatch.as_str(),
        "the chain stepped past the misrouted candidate for some other reason: {advanced:?}"
    );

    // The settlement's own report attributes the refused candidate by kind, with
    // both models, and names the one that ran — onejudge's typed telemetry, at
    // the copy this build links.
    let settled = world.events_of("misrouted", "member-settled");
    let stored = settled[0]["payload"]["report_path"]
        .as_str()
        .unwrap_or_else(|| panic!("the settle named no stored report: {settled:#?}"));
    let report: Value = serde_json::from_str(
        &std::fs::read_to_string(stored).expect("the stored report is readable"),
    )
    .expect("the stored report is JSON");
    let telemetry: onejudge::Telemetry = serde_json::from_value(report["telemetry"].clone())
        .expect("the retained report carries onejudge's telemetry");
    let attribution = telemetry
        .attribution
        .iter()
        .find(|attribution| {
            attribution.role == onejudge::TelemetryRole::Agent && attribution.turn_index == 1
        })
        .unwrap_or_else(|| {
            panic!("the agent side's first turn attributes nothing: {telemetry:#?}")
        });
    assert_eq!(
        attribution.ran.as_deref(),
        Some("claude-code"),
        "{attribution:#?}"
    );
    let [fell] = attribution.fell_through.as_slice() else {
        panic!("one candidate fell through: {attribution:#?}");
    };
    assert_eq!(fell.harness, "codex", "{attribution:#?}");
    assert_eq!(
        fell.reason,
        FallThroughReason::ModelMismatch.as_str(),
        "{attribution:#?}"
    );
    let [refused, ran] = attribution.candidates.as_slice() else {
        panic!("two candidates were attempted, in order: {attribution:#?}");
    };
    assert_eq!(refused.harness, "codex", "{attribution:#?}");
    assert!(!refused.ran, "{attribution:#?}");
    assert_eq!(
        refused.failure_kind.as_deref(),
        Some(FailureKind::ModelMismatch.as_str()),
        "the refused candidate is attributed under some other kind: {attribution:#?}"
    );
    assert_eq!(
        refused.model.as_deref(),
        Some(requested),
        "{attribution:#?}"
    );
    assert_eq!(ran.harness, "claude-code", "{attribution:#?}");
    assert!(ran.ran, "{attribution:#?}");

    // The record the settled node points at: the run's `oneharness-session` for
    // that side and turn, resolved through oneharness's own store layout and
    // read through its own reader. The refused candidate's record carries both
    // models — the served one as `observed_model`, exactly as the stand-in
    // reported it and nowhere it did not — beside the kind; the one that ran
    // reports no observation, and is the record the pointer names.
    let session = world
        .journal("misrouted")
        .into_iter()
        .filter(|event| {
            event["source"] == "agentgraph"
                && event["kind"] == "oneharness-session"
                && event["labels"]["onepipeline.node"] == "build"
        })
        .find_map(|event| {
            serde_json::from_value::<oneagentgraph::event::OneharnessSession>(
                event["payload"].clone(),
            )
            .ok()
            .filter(|session| {
                session.role == oneagentgraph::event::Role::Agent && session.turn == 1
            })
        })
        .expect("the agent side's first turn names the record it wrote");
    let file = oneharness_core::io::history::find_session_path(
        std::path::Path::new(&session.history_dir),
        Some(&session.history_project),
        &session.history_session,
    )
    .expect("the history store is readable")
    .unwrap_or_else(|| panic!("the pointer names a session the store does not hold: {session:?}"));
    let records = oneharness_core::io::history::read_session(&file)
        .expect("the session file is oneharness's");
    let record_of = |identity: &str| {
        records
            .iter()
            .find(|record| record.harness_id == identity)
            .unwrap_or_else(|| {
                panic!(
                    "no record for '{identity}' in {}: {records:#?}",
                    file.display()
                )
            })
    };
    let misrouted = record_of("codex");
    assert_eq!(
        misrouted.model.as_deref(),
        Some(requested),
        "{misrouted:#?}"
    );
    assert_eq!(
        misrouted.observed_model.as_deref(),
        Some(served),
        "the record does not carry the model the server said it would run under: {misrouted:#?}"
    );
    assert_eq!(
        misrouted.failure_kind,
        Some(FailureKind::ModelMismatch),
        "{misrouted:#?}"
    );
    let honoured = record_of("claude-code");
    assert_eq!(
        honoured.observed_model, None,
        "an observation was invented for a harness that reported none: {honoured:#?}"
    );
    assert_eq!(
        honoured.history_id.to_string(),
        session.history_id,
        "the pointer names a record other than the invocation that ran: {session:?}"
    );

    // And the line a reader is shown under the node's failure: the side, the
    // identity, oneharness's reason, and who served the turn instead — a
    // recovery beside the failure, never the reason for it, because the chain
    // did not run out.
    let line = format!(
        "fallback: the agent side fell through 'codex' ({}) → served by 'claude-code'",
        FallThroughReason::ModelMismatch.as_str()
    );
    let results = world.run(&["results", "misrouted"]);
    results.exited(0).out_has(&line);
    assert!(
        !results.stdout.contains("provider:") && !results.stdout.contains("refused"),
        "a chain that recovered was reported as a refusal:\n{}",
        results.stdout
    );
    let status = world.run(&["status", "misrouted"]);
    status
        .exited(0)
        .out_has("build: fallback — the agent side fell through 'codex'")
        .out_has("served by 'claude-code'");
    assert!(
        !status.stdout.contains("build: failed — the agent side"),
        "a chain that recovered was reported as the node's failure:\n{}",
        status.stdout
    );
}

/// An identity Claude Code answers `Not logged in` for is stepped past as
/// **unauthenticated**, and a reader is told so — never that it was rate limited.
///
/// What puts that reading in front of a dispatch is **this build's lock**, as
/// with the journey above: a single-sided member's turn is an `oneharness_core`
/// library call in the process this crate links, so the classifier that reads
/// the harness's answer is the copy `Cargo.lock` resolves, never the CLI pinned
/// beside it (nickderobertis/oneharness#1290). Below the release carrying it,
/// the refusal matched nothing specific, the record's incidental `duration_ms`
/// of `429` read as a rate limit, and an operator was sent to wait out a limit
/// that did not exist rather than to authenticate the identity.
///
/// Driven through the real graph and the real `oneharness_core`, with the one
/// stand-in at the paid harness: `fake-claude` answers with the terminal
/// document an unauthenticated Claude Code run ends on. The reason is read
/// through oneharness's own type rather than restated here.
#[test]
fn a_claude_login_refusal_is_stepped_past_as_unauthenticated_rather_than_rate_limited() {
    use oneharness_core::domain::fallback::FallThroughReason;

    let world = World::new("real-login-refused");
    world.write_graphs();
    world.script("harness.login-refused", "");
    let path = world.plan("unauthed", &plan_of("unauthed", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();
    world.until("the run to settle on the refused identity", |world| {
        world.run_file("unauthed", "result.json").is_file()
    });
    let node = world.run_json("unauthed", "result.json")["nodes"][0].clone();
    assert_eq!(
        node["status"], "failed",
        "a turn no model ever answered settled as work: {node}"
    );

    // The advance, as the real graph published it and this crate relayed it:
    // the identity, under oneharness's own reason for stepping past it.
    let advanced: Vec<Value> = world
        .journal("unauthed")
        .into_iter()
        .filter(|event| {
            event["source"] == "agentgraph"
                && event["kind"] == "fallback-advanced"
                && event["labels"]["onepipeline.node"] == "build"
        })
        .collect();
    assert_eq!(
        advanced.len(),
        1,
        "the refused identity was not stepped past once: {advanced:#?}"
    );
    let advanced: oneagentgraph::event::FallbackAdvanced =
        serde_json::from_value(advanced[0]["payload"].clone())
            .expect("the relayed advance is the sibling's own payload");
    assert_eq!(advanced.identity, "claude-code", "{advanced:?}");
    assert_eq!(
        advanced.reason,
        FallThroughReason::Auth.as_str(),
        "a Claude login refusal was stepped past as something other than an \
         unauthenticated identity: {advanced:?}"
    );

    let results = world.run(&["results", "unauthed"]);
    results.exited(0).out_has(&format!(
        "fell through 'claude-code' ({})",
        FallThroughReason::Auth.as_str()
    ));
    assert!(
        !results
            .stdout
            .contains(FallThroughReason::RateLimit.as_str()),
        "an unauthenticated identity was reported as rate limited:\n{}",
        results.stdout
    );
}

/// A Codex `server_overloaded` refusal is retried on its candidate and, once
/// the budget is spent, stepped past as **server-overloaded** — oneharness's own
/// reason — and the node settles on the provider rather than on its task.
///
/// What puts that reading in front of a dispatch is **this build's lock**, as
/// with the two journeys above: the classifier that reads Codex's terminal
/// `turn.failed` is the `oneharness_core` this crate links
/// (nickderobertis/oneharness#1295). Below the release carrying it the refusal
/// matched nothing, the candidate was neither retried nor stepped past, and
/// the node failed on a sentence rather than a classification.
///
/// Driven through the real graph and the real `oneharness_core`, with the one
/// stand-in at the paid harness: `fake-codex`, named on this launch alone —
/// the suite's launches otherwise leave Codex uninstalled — answers every
/// attempt with the overload event Codex ends on. The chain is the one
/// candidate, so the retry the linked core makes is observable as a second
/// attempt on the same double, and the chain has nothing left to reach.
#[test]
fn a_codex_server_overload_that_outlasts_its_retries_is_stepped_past_as_server_overloaded() {
    use oneharness_core::domain::fallback::FallThroughReason;

    let world = World::new("real-server-overloaded");
    world.write_graphs();
    std::fs::write(
        world.graphs().join("overloaded.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"codex\"]\nserver_overloaded_max_retries = 1\n",
    )
    .expect("the overloaded candidate's config is written");
    let path = world.plan(
        "overloaded",
        &plan_of("overloaded", vec![agent("build", &[])]),
    );
    let mut launch = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--node-set",
        "members.worker.oneharness_config=./overloaded.toml",
    ]);
    launch.env("ONEHARNESS_BIN_CODEX", crate::harness::double("fake-codex"));
    world.run_on(launch, "start --attach").settled();
    world.until("the overloaded node to settle", |world| {
        world.run_file("overloaded", "result.json").is_file()
    });

    // The linked core's own retry: one configured retry is two attempts on the
    // same candidate before the chain gives it up.
    let attempts: Vec<Value> = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "codex")
        .collect();
    assert_eq!(
        attempts.len(),
        2,
        "one configured retry means two attempts on the same candidate: {attempts:#?}"
    );

    // The advance, as the real graph published it and this crate relayed it:
    // the identity, under oneharness's own reason for stepping past it.
    let advanced: Vec<Value> = world
        .journal("overloaded")
        .into_iter()
        .filter(|event| {
            event["source"] == "agentgraph"
                && event["kind"] == "fallback-advanced"
                && event["labels"]["onepipeline.node"] == "build"
        })
        .collect();
    assert_eq!(
        advanced.len(),
        1,
        "the overloaded candidate was not stepped past once: {advanced:#?}"
    );
    let advanced: oneagentgraph::event::FallbackAdvanced =
        serde_json::from_value(advanced[0]["payload"].clone())
            .expect("the relayed advance is the sibling's own payload");
    assert_eq!(advanced.identity, "codex", "{advanced:?}");
    assert_eq!(
        advanced.reason,
        FallThroughReason::ServerOverloaded.as_str(),
        "a Codex overload was stepped past as something other than a server overload: \
         {advanced:?}"
    );

    // The settlement: the provider's failure, not the task's. Its `cause` reads
    // `unclassified` rather than the kind above, because `oneagentgraph` 0.4.4
    // publishes `unclassified` for every single-sided oneharness failure —
    // oneharness's `FailureKind`s have no spelling in that crate's closed
    // `cause` set, and widening it is a proposal its `docs/oneharness-library.md`
    // records — and this crate carries a published death's word as it was
    // published rather than re-deriving it from the advance above.
    let node = world.run_json("overloaded", "result.json")["nodes"][0].clone();
    assert_eq!(
        node["status"], "failed",
        "a turn no server ever accepted settled as work: {node}"
    );
    assert_eq!(
        node["outcome"], "provider-failed",
        "a chain that reached no server settled on something other than the provider: {node}"
    );
}

/// A dispatched Codex turn starts with plugins **off** unless its config opts
/// in, so a host's dispatches stop downloading Codex's remote plugin catalog
/// with no configuration of their own.
///
/// What decides it is **this build's lock**: the `oneharness_core` the real
/// graph links builds the `codex` argv, and from 0.26.0 that argv carries `-c
/// features.plugins=false` unless the resolved config says `plugins = true`
/// (nickderobertis/oneharness#1457). Driven through the real graph and the real
/// core, as the overload journey above is, with `fake-codex` the one stand-in —
/// it records the argv it was started with, which is the whole of the evidence.
#[test]
fn a_dispatched_codex_turn_starts_with_plugins_off_unless_its_config_opts_in() {
    let started = |name: &str, config: &str| -> Vec<String> {
        let world = World::new(name);
        world.write_graphs();
        std::fs::write(world.graphs().join("codex.toml"), config)
            .expect("the codex candidate's config is written");
        let path = world.plan(name, &plan_of(name, vec![agent("build", &[])]));
        let mut launch = world.agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--node-set",
            "members.worker.oneharness_config=./codex.toml",
        ]);
        launch.env("ONEHARNESS_BIN_CODEX", crate::harness::double("fake-codex"));
        world.run_on(launch, "start --attach").settled();
        world.until("the codex node to settle", |world| {
            world.run_file(name, "result.json").is_file()
        });
        let calls: Vec<Value> = world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "codex")
            .collect();
        assert_eq!(calls.len(), 1, "codex was not started once: {calls:#?}");
        serde_json::from_value(calls[0]["args"].clone()).expect("an argv is strings")
    };
    let base =
        "run_mode = \"fallback\"\nharnesses = [\"codex\"]\nserver_overloaded_max_retries = 0\n";
    let reenabled = |argv: &[String], from: usize| {
        argv.windows(2).skip(from).any(|pair| {
            (pair[0] == "-c"
                && pair[1].starts_with("features.plugins=")
                && pair[1] != "features.plugins=false")
                || (pair[0] == "--enable" && pair[1] == "plugins")
        })
    };

    let unstated = started("codex-plugins-unstated", base);
    let off = unstated
        .windows(2)
        .rposition(|pair| pair == ["-c", "features.plugins=false"])
        .unwrap_or_else(|| {
            panic!("a config with no `plugins` key started codex with plugins on: {unstated:?}")
        });
    assert!(
        !reenabled(&unstated, off + 2),
        "a later flag turned plugins back on after they were disabled: {unstated:?}"
    );

    let opted_in = started(
        "codex-plugins-opted-in",
        &format!("{base}\n[harness.codex]\nplugins = true\n"),
    );
    assert!(
        !opted_in.iter().any(|arg| arg.contains("plugins")),
        "a config that opts into plugins still started codex with a plugins flag: {opted_in:?}"
    );
}

/// A judged Codex turn starts with plugins **off** unless its config opts in.
///
/// The same claim as the journey above, through the path a supervised node
/// takes: the engine dispatches a `kind: onejudge` member, the real graph drives
/// onejudge in process, and onejudge spawns the **real** `oneharness` CLI — built
/// from this lock, over its one `oneharness-core` — for each turn, which starts
/// the harness. Nothing above `codex` is stood in for: the graph's
/// `fake-oneharness` override and its `ONEHARNESS_BIN_CODEX` seam are both
/// removed, and `codex` is resolved by name off a `PATH` whose first entry holds
/// `fake-codex` under that name, which records the argv it was started with.
/// The real CLI starts the agent side as one shared `codex app-server` (oneharness
/// 0.25, core 0.28), under an environment cleared to its base and `CODEX_*`
/// variables, so the double reads its world from the file written beside it. It
/// records that line and then refuses it, which ends the turn: the argv is the
/// whole of the evidence, so the member's settlement is not read.
#[test]
fn a_judged_codex_turn_starts_with_plugins_off_unless_its_config_opts_in() {
    let started = |name: &str, config: &str| -> Vec<Vec<String>> {
        let world = World::new(name);
        world.write_graphs();
        world.write_supervised_node_graph();
        std::fs::write(world.graphs().join("oneharness.toml"), config)
            .expect("both sides' codex config is written");
        let path = world.plan(name, &plan_of(name, vec![agent("build", &[])]));

        let on_path = world.root.join("codex-on-path");
        std::fs::create_dir_all(&on_path).expect("a directory for codex");
        std::fs::copy(
            crate::harness::double("fake-codex"),
            on_path.join(format!("codex{}", std::env::consts::EXE_SUFFIX)),
        )
        .expect("the codex double is placed under codex's own name");
        // The shared app-server the real CLI starts runs under an environment
        // cleared to its base variables, so the double finds its world here.
        std::fs::write(
            on_path.join("onepipeline-fake-dir"),
            world.fakes.to_string_lossy().as_bytes(),
        )
        .expect("the codex double is told where its world is");
        let mut launch = world.agentgraph_cmd(&["start", &path, "--attach"]);
        let inherited = launch
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
            .expect("the graph's launch names a PATH");
        launch
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(on_path).chain(std::env::split_paths(&inherited)),
                )
                .expect("a PATH"),
            )
            .env(
                "ONEAGENTGRAPH_ONEHARNESS_BIN",
                crate::harness::oneharness_binary(),
            )
            .env_remove("ONEHARNESS_BIN_CODEX");
        world.run_on(launch, "start --attach").settled();
        world.until("the judged node to settle", |world| {
            world.run_file(name, "result.json").is_file()
        });

        let invocations = world.invocations();
        assert!(
            !invocations.iter().any(|call| call["tool"] == "oneharness"),
            "a turn reached the oneharness double rather than the real CLI: {invocations:#?}"
        );
        let launches: Vec<Vec<String>> = invocations
            .iter()
            .filter(|call| call["tool"] == "codex")
            .map(|call| serde_json::from_value(call["args"].clone()).expect("an argv is strings"))
            .filter(|argv: &Vec<String>| argv.as_slice() != ["--version"])
            .collect();
        assert!(
            !launches.is_empty(),
            "the real oneharness never started codex off the PATH: {invocations:#?}"
        );
        launches
    };
    let base =
        "run_mode = \"fallback\"\nharnesses = [\"codex\"]\nserver_overloaded_max_retries = 0\n";
    let reenabled = |argv: &[String], from: usize| {
        argv.windows(2).skip(from).any(|pair| {
            (pair[0] == "-c"
                && pair[1].starts_with("features.plugins=")
                && pair[1] != "features.plugins=false")
                || (pair[0] == "--enable" && pair[1] == "plugins")
        })
    };

    for argv in started("judged-codex-plugins-unstated", base) {
        let off = argv
            .windows(2)
            .rposition(|pair| pair == ["-c", "features.plugins=false"])
            .unwrap_or_else(|| {
                panic!("a config with no `plugins` key started codex with plugins on: {argv:?}")
            });
        assert!(
            !reenabled(&argv, off + 2),
            "a later flag turned plugins back on after they were disabled: {argv:?}"
        );
    }

    for argv in started(
        "judged-codex-plugins-opted-in",
        &format!("{base}\n[harness.codex]\nplugins = true\n"),
    ) {
        assert!(
            !argv.iter().any(|arg| arg.contains("plugins")),
            "a config that opts into plugins still started codex with a plugins flag: {argv:?}"
        );
    }
}

/// Two judged Codex turns dispatched at once run on **one** `codex app-server`
/// process when their config names no `app_server` key, rather than each
/// starting its own.
///
/// What decides it is **this build's lock**: from `oneharness-core` 0.28 a
/// controlled Codex turn leases a pooled server keyed by its configuration, and
/// 0.28.3 is the release a host adopts for it. The path is the one a supervised
/// node takes, as in the plugins journey above: the engine dispatches two
/// `kind: onejudge` members side by side, the real graph drives onejudge in
/// process, and onejudge spawns the **real** `oneharness` CLI — built from this
/// lock, over its one core — whose linked pool starts the harness. Only `codex`
/// is stood in for, by `fake-codex` under that name on `PATH`, which serves the
/// app-server and records every turn it completes with its own pid and how many
/// turns that process had started by then. Each turn waits until the process
/// serving it has started two, so records from one pid that each saw two
/// started are concurrent turns on one server: turns on two servers, or run one
/// after another, leave the first to complete having seen one.
#[cfg(unix)]
#[test]
fn two_concurrent_judged_codex_turns_share_one_app_server() {
    use onepipeline_testfakes::codex_app_server::{AWAIT_TURNS_FILE, RESUMES_FILE, TURNS_FILE};

    let name = "judged-codex-shared-app-server";
    let world = World::new(name);
    world.write_graphs();
    world.write_supervised_node_graph();
    // No `app_server` key: the pool's default, which is the one a host's
    // dispatches run under unless they configure otherwise.
    std::fs::write(
        world.graphs().join("oneharness.toml"),
        "run_mode = \"fallback\"\nharnesses = [\"codex\"]\nserver_overloaded_max_retries = 0\n",
    )
    .expect("both sides' codex config is written");
    let config = std::fs::read_to_string(world.graphs().join("oneharness.toml"))
        .expect("the config reads back");
    assert!(!config.contains("app_server"), "{config}");
    std::fs::write(world.fakes.join(AWAIT_TURNS_FILE), "2")
        .expect("the double is told how many turns to wait for");
    let path = world.plan(
        name,
        &plan_of(name, vec![agent("left", &[]), agent("right", &[])]),
    );

    let on_path = world.root.join("codex-on-path");
    std::fs::create_dir_all(&on_path).expect("a directory for codex");
    std::fs::copy(crate::harness::double("fake-codex"), on_path.join("codex"))
        .expect("the codex double is placed under codex's own name");
    // The shared app-server runs under an environment cleared to its base
    // variables, so the double finds its world here.
    std::fs::write(
        on_path.join("onepipeline-fake-dir"),
        world.fakes.to_string_lossy().as_bytes(),
    )
    .expect("the codex double is told where its world is");
    let daemon_dir = world.root.join("codex-daemon");
    // The state directory both sockets live under — the turn's control socket in
    // the session store and the pooled server's in the pool — kept short: on
    // macOS the world's temp root alone leaves the session store's `control/`
    // past the 104-byte `sun_path` budget, so oneharness refuses `--control`,
    // onejudge retries the turn without it, and Codex runs as `codex exec`.
    let state = ShortDir::new("op-sas");
    let mut launch = world.agentgraph_cmd(&["start", &path, "--attach"]);
    let inherited = launch
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
        .expect("the graph's launch names a PATH");
    launch
        .env(
            "PATH",
            std::env::join_paths(std::iter::once(on_path).chain(std::env::split_paths(&inherited)))
                .expect("a PATH"),
        )
        .env(
            "ONEAGENTGRAPH_ONEHARNESS_BIN",
            crate::harness::oneharness_binary(),
        )
        // Codex's socket rendezvous directory, which a launch prepares: the
        // world's own rather than the host's, which every Codex on it shares.
        .env(oneharness_core::io::app_server::DAEMON_DIR_ENV, &daemon_dir)
        .env(crate::harness::STATE_HOME_ENV, &state.0)
        .env_remove("ONEHARNESS_BIN_CODEX");
    world.run_on(launch, "start --attach").settled();
    world.until("both judged nodes to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });

    let invocations = world.invocations();
    assert!(
        !invocations.iter().any(|call| call["tool"] == "oneharness"),
        "a turn reached the oneharness double rather than the real CLI: {invocations:#?}"
    );
    let servers: Vec<&Value> = invocations
        .iter()
        .filter(|call| call["tool"] == "codex" && call["args"][0] == "app-server")
        .collect();
    let turns = crate::harness::read_jsonl(&world.fakes.join(TURNS_FILE));
    let pool_logs: Vec<_> = std::fs::read_dir(state.0.join("oneharness/servers"))
        .into_iter()
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path().join("server.log")).ok())
        .collect();
    assert_eq!(
        servers.len(),
        1,
        "two concurrent turns under one config did not start exactly one app-server: \
         {invocations:#?}; completed turns: {turns:#?}; server logs: {pool_logs:#?}"
    );
    assert!(
        turns.len() >= 2,
        "fewer than two codex turns ran on an app-server: {turns:#?}"
    );
    let pids: std::collections::BTreeSet<u64> = turns
        .iter()
        .map(|turn| turn["server_pid"].as_u64().expect("a recorded pid"))
        .collect();
    assert_eq!(
        pids.len(),
        1,
        "the codex turns ran on more than one app-server process: {turns:#?}"
    );
    // The double answers "ok", which is not an evaluator verdict. Judged
    // retries resume existing threads through the real linked client, holding
    // the double's resume schema alongside the fresh-thread turns.
    let resumes = crate::harness::read_jsonl(&world.fakes.join(RESUMES_FILE));
    assert!(
        !resumes.is_empty(),
        "no linked resume request reached the double"
    );
    assert!(
        resumes
            .iter()
            .all(|resume| pids
                .contains(&resume["server_pid"].as_u64().expect("a resumed server pid"))),
        "a resumed turn left the shared server: {resumes:#?}"
    );
    // Every turn, the first to complete included: turns run one after another
    // leave the first waiting out the double's bound alone and recording one.
    let alone: Vec<&Value> = turns
        .iter()
        .filter(|turn| turn["turns_started"].as_u64() < Some(2))
        .collect();
    assert!(
        alone.is_empty(),
        "a turn completed before a second had started on its server, so the two did not \
         run on it concurrently: {turns:#?}"
    );
    // The pool's sweeper — what stops a server whose last caller has gone with
    // no later pool operation — is started only by a process that hosts one, so
    // its record in the one pool entry says the process that started the server
    // was such a process: the `oneharness` a member's onejudge spawns, never
    // this engine, which runs no controlled turn of its own. An entry is a
    // directory named by a pool key: the pooled server runs in the pool's root,
    // so whatever else it leaves there — the `.profraw` an instrumented double
    // writes under the coverage tier — is no server.
    let entries: Vec<std::path::PathBuf> =
        std::fs::read_dir(state.0.join("oneharness").join("servers"))
            .expect("the pool root holds the shared server's entry")
            .map(|entry| entry.expect("a pool entry").path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            oneharness_core::domain::control::PoolKey::parse(name).is_ok()
                        })
            })
            .collect();
    assert_eq!(entries.len(), 1, "{entries:#?}");
    // The sweeper's record lasts only as long as the server: the double exits
    // once it has been idle a few seconds, and the sweeper's next pass then
    // forgets the dead server and removes both records — under a loaded runner,
    // before this reads them. So either record standing is the evidence: a
    // sweeper still watching the server, or the server's record already
    // reconciled away with no dispatch left to do it but a sweeper. The log
    // beside them is opened only by a process that hosts one, just before it
    // starts it, and nothing removes it.
    let entry = &entries[0];
    let swept = !entry.join("server.json").exists();
    assert!(
        entry.join("sweeper.log").is_file() && (entry.join("sweeper.json").is_file() || swept),
        "the process that started the shared app-server started no sweeper beside it: {}: {:#?}",
        entry.display(),
        std::fs::read_dir(entry).map(|listing| listing
            .flatten()
            .map(|item| item.file_name())
            .collect::<Vec<_>>())
    );
}

/// A dispatched Codex worker's history says how each of its turns started, and a turn
/// resuming a thread asks Codex to leave the thread's past turns out of its answer.
///
/// Both are **this build's lock**: `oneharness-core` records `startup` and sends
/// `excludeTurns` from 0.48.0. The path is the one a supervised node takes, as in the
/// journey above — real engine, graph, onejudge and `oneharness` CLI, with only `codex`
/// stood in for — and the worker's supervisor sends it back once, so its second turn
/// resumes the thread its first opened. The records are the ones the run's own pointer
/// file leads to. A second dispatch in the same world runs on Claude Code, which has no
/// such steps and records none, and `transcript` and `agents` read both runs.
#[cfg(unix)]
#[test]
fn a_dispatched_codex_workers_turns_record_how_they_started_and_a_resume_skips_past_turns() {
    use oneharness_core::io::history::{read_pointers, read_session};
    use onepipeline_testfakes::codex_app_server::{RESUMES_FILE, TURNS_FILE};

    let world = World::new("codex-turn-startup");
    world.write_graphs();
    world.write_supervised_node_graph();
    // The supervisor is a command, so only the worker's turns are harness runs: its
    // first decision of a run sends the worker back, and its next is satisfied.
    let judge = world.root.join("judge.sh");
    std::fs::write(
        &judge,
        "IFS= read -r request\nasked=\"$0.$1.asked\"\ncase \"$request\" in\n  \
         *'\"op\":\"supervisor\"'*)\n    if [ -e \"$asked\" ]; then\n      \
         echo '{\"completion\": true, \"reason\": \"both turns ran\"}'\n    else\n      \
         : > \"$asked\"\n      \
         echo '{\"completion\": false, \"message\": \"Go on.\", \"reason\": \"one turn ran\"}'\n    \
         fi ;;\n  *) echo '{\"value\": true, \"reason\": \"both turns ran\"}' ;;\nesac\n",
    )
    .expect("the judge command is written");

    let on_path = world.root.join("codex-on-path");
    std::fs::create_dir_all(&on_path).expect("a directory for codex");
    std::fs::copy(crate::harness::double("fake-codex"), on_path.join("codex"))
        .expect("the codex double is placed under codex's own name");
    std::fs::write(
        on_path.join("onepipeline-fake-dir"),
        world.fakes.to_string_lossy().as_bytes(),
    )
    .expect("the codex double is told where its world is");
    // Short for the reason the shared-server journey gives: both sockets' path budget.
    let state = ShortDir::new("op-start");

    // Runs one node on `harness` and answers its worker's two turns, in order.
    let dispatched = |harness: &str| {
        write_judged_node_graph(
            &world,
            1,
            &format!("{{command: [sh, '{}', {harness}]}}", judge.display()),
            &[],
        );
        std::fs::write(
            world.graphs().join("oneharness.toml"),
            format!(
                "run_mode = \"fallback\"\nharnesses = [\"{harness}\"]\n\
                 server_overloaded_max_retries = 0\n"
            ),
        )
        .expect("the worker's config is written");
        let run = format!("startup-{harness}");
        let path = world.plan(&run, &plan_of(&run, vec![agent("build", &[])]));
        let mut launch = world.agentgraph_cmd(&["start", &path, "--attach"]);
        let inherited = launch
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
            .expect("the graph's launch names a PATH");
        launch
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(on_path.clone()).chain(std::env::split_paths(&inherited)),
                )
                .expect("a PATH"),
            )
            .env(
                "ONEAGENTGRAPH_ONEHARNESS_BIN",
                crate::harness::oneharness_binary(),
            )
            .env(
                oneharness_core::io::app_server::DAEMON_DIR_ENV,
                world.root.join("codex-daemon"),
            )
            .env(crate::harness::STATE_HOME_ENV, &state.0)
            .env_remove("ONEHARNESS_BIN_CODEX");
        world.run_on(launch, "start --attach").exited(0).settled();

        let pointers = read_pointers(&world.run_file(&run, onepipeline::agents::SESSIONS_FILE))
            .expect("the run's pointer file reads")
            .pointers;
        let worker: Vec<_> = pointers
            .iter()
            .filter(|pointer| {
                pointer
                    .labels()
                    .as_map()
                    .get(onepipeline::agents::NODE_LABEL)
                    .is_some_and(|node| node == "build")
            })
            .collect();
        let files: std::collections::BTreeSet<&str> = worker
            .iter()
            .map(|pointer| pointer.history_file())
            .collect();
        let mut records: Vec<_> = files
            .into_iter()
            .flat_map(|file| {
                read_session(std::path::Path::new(file)).expect("the session file reads")
            })
            .collect();
        records.sort_by(|one, next| one.started_at.cmp(&next.started_at));
        assert_eq!(
            records.len(),
            2,
            "the worker did not take two turns: {records:#?}\n{}",
            world.dump()
        );
        for record in &records {
            assert_eq!(record.harness_id, harness, "{record:#?}");
        }

        let transcript = world.run(&["transcript", &run]);
        transcript.exited(0);
        let agents = world.run(&["agents", &run, "build"]);
        agents.exited(0);
        for pointer in &worker {
            agents.out_has(pointer.history_session());
        }
        for shown in ["  turn 1\n", "  turn 2\n"] {
            assert!(
                transcript.stdout.contains(shown),
                "`transcript` does not show {shown:?}:\n{}",
                transcript.stdout
            );
        }
        records
    };

    let records = dispatched("codex");
    for record in &records {
        let startup = record
            .startup
            .unwrap_or_else(|| panic!("a Codex turn recorded no start: {record:#?}"));
        let instants: Vec<u64> = [
            startup.server_ready_ms,
            startup.thread_open_sent_ms,
            startup.thread_opened_ms,
            startup.turn_started_ms,
        ]
        .into_iter()
        .flatten()
        .collect();
        assert_eq!(instants.len(), 4, "an instant is missing: {startup:?}");
        assert!(
            instants.is_sorted(),
            "the instants are out of order: {startup:?}"
        );
    }
    let turns = crate::harness::read_jsonl(&world.fakes.join(TURNS_FILE));
    let resumes = crate::harness::read_jsonl(&world.fakes.join(RESUMES_FILE));
    assert_eq!(turns.len(), 2, "{turns:#?}");
    assert_eq!(
        turns[0]["thread"], turns[1]["thread"],
        "the second turn ran on another thread: {turns:#?}"
    );
    assert_eq!(resumes.len(), 1, "{resumes:#?}");
    assert_eq!(resumes[0]["thread"], turns[0]["thread"], "{resumes:#?}");
    assert_eq!(
        resumes[0]["exclude_turns"],
        json!(true),
        "the resume asked Codex to send back the thread's past turns: {resumes:#?}"
    );

    for record in dispatched("claude-code") {
        assert_eq!(
            record.startup, None,
            "a harness with no such steps recorded a start: {record:#?}"
        );
    }
}

/// A completed or refused controlled turn leaves neither the shared server nor
/// its sweeper alive after the last lease's linger. The sibling's mock stays
/// listening until the pool stops it, unlike our short-lived Codex double.
#[cfg(unix)]
#[test]
fn a_judged_codex_dispatch_retires_its_shared_server_and_sweeper() {
    use crate::harness::process_ended;
    use std::os::unix::fs::PermissionsExt;

    // Re-enter the test executable as an embedding host, without parsing the
    // CLI: LocalExecutor then runs the graph in process. A CLI dispatch retains
    // a child that exits on settlement before the graph's final reap, masking
    // the sweeper's inherited-stamp regression.
    if let Some(graph) = std::env::var_os("ONEPIPELINE_TEST_POOL_GRAPH") {
        use oneagentgraph::config::ConfigRef;
        use onepipeline::controls::NodeControls;
        use onepipeline::event::Labels;
        use onepipeline::executor::{
            CancellationToken, DispatchRequest, Executor, LocalExecutor, WorkspaceSpec,
        };
        let mut handle = LocalExecutor
            .dispatch(DispatchRequest {
                graph: ConfigRef(graph.to_string_lossy().into_owned()),
                task: "Complete the controlled turn.".into(),
                labels: Labels::default(),
                controls: NodeControls::default(),
                workspace: WorkspaceSpec::Path(
                    std::env::current_dir().expect("the work directory exists"),
                ),
                cancel: CancellationToken::new(),
                attempt: std::num::NonZeroU32::MIN,
            })
            .expect("the public executor starts the controlled turn");
        for event in handle.events() {
            event.expect("the engine relays the real graph events");
        }
        handle.wait().expect("the dispatch ends");
        std::fs::write(
            std::env::var_os("ONEPIPELINE_TEST_POOL_SETTLED").unwrap(),
            "settled",
        )
        .expect("the dispatch ending is recorded");
        // Keep the embedding host alive while the graph's final reap runs.
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(30));
        return;
    }

    for (tag, fault) in [("complete", ""), ("refused", "refuse-thread-start")] {
        let name = format!("codex-pool-retirement-{tag}");
        let world = World::new(&name);
        world.write_graphs();
        world.write_supervised_node_graph();
        std::fs::write(
            world.graphs().join("oneharness.toml"),
            "run_mode = \"fallback\"\nharnesses = [\"codex\"]\nserver_overloaded_max_retries = 0\n",
        )
        .expect("the controlled turn selects Codex");
        let wrapper = world.root.join("mock-codex");
        // exec preserves the PID the pool records. Only the harness process,
        // never the real oneharness CLI driving it, enters mock mode.
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nexport ONEHARNESS_INTERNAL_MOCK_HARNESS=1\nexec '{}' \"$@\"\n",
                crate::harness::oneharness_binary()
                    .to_string_lossy()
                    .replace('\'', "'\"'\"'")
            ),
        )
        .expect("the mock harness launcher is written");
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
            .expect("the mock harness launcher is executable");
        let state = ShortDir::new(if fault.is_empty() { "op-rc" } else { "op-rf" });
        let records = world.root.join("mock-server");
        let release = world.root.join("complete-turn");
        let settled = world.root.join("dispatch-settled");
        // A concurrent build can replace this test image. Linux keeps the
        // running image available here even when current_exe names a deleted file.
        let executable = if cfg!(target_os = "linux") {
            std::path::PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe().expect("the embedding test executable exists")
        };
        let mut command = std::process::Command::new(executable);
        command
            .args([
                "--exact",
                "dispatch::a_judged_codex_dispatch_retires_its_shared_server_and_sweeper",
                "--nocapture",
            ])
            .env_remove("ONEPIPELINE_ONEAGENTGRAPH_BIN")
            // Match World::agentgraph_cmd: an embedding host must not inherit
            // the outer dispatch's harness or model selection.
            .env_remove("ONEHARNESS_HARNESSES")
            .env_remove("ONEHARNESS_MODEL")
            .env_remove("ONEHARNESS_MODELS")
            .env_remove("ONEHARNESS_MODE")
            .env(
                "ONEPIPELINE_TEST_POOL_GRAPH",
                world.graphs().join("node-scope.yaml"),
            )
            .env("ONEPIPELINE_TEST_POOL_SETTLED", &settled)
            .env("ONEAGENTGRAPH_STATE_DIR", world.graph_state());
        command
            .env(
                "ONEAGENTGRAPH_ONEHARNESS_BIN",
                crate::harness::oneharness_binary(),
            )
            .env("ONEHARNESS_BIN_CODEX", &wrapper)
            .env("CODEX_MOCK_DIR", &records)
            .env("CODEX_MOCK_FAULT", fault)
            .env("MOCK_CODEX_HOLD_UNTIL", &release)
            .env(oneharness_core::io::app_server::LINGER_ENV, "2000")
            .env(
                oneharness_core::io::app_server::DAEMON_DIR_ENV,
                world.root.join("daemon"),
            )
            .env(crate::harness::STATE_HOME_ENV, &state.0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut launch = command.spawn().expect("the engine starts the dispatch");
        let mut pids = Vec::new();
        world.until("the pool to record its server and sweeper", |_| {
            let Ok(entries) = std::fs::read_dir(state.0.join("oneharness/servers")) else {
                return false;
            };
            for entry in entries.flatten() {
                let read_pid = |file: &str| -> Option<u32> {
                    let record: Value =
                        serde_json::from_slice(&std::fs::read(entry.path().join(file)).ok()?)
                            .ok()?;
                    u32::try_from(record["pid"].as_u64()?).ok()
                };
                if let (Some(server), Some(sweeper)) =
                    (read_pid("server.json"), read_pid("sweeper.json"))
                {
                    pids = vec![server, sweeper];
                    return true;
                }
            }
            false
        });
        assert!(pids.iter().all(|pid| !process_ended(*pid)), "{pids:?}");
        std::fs::write(&release, "complete").expect("the controlled turn may finish");
        world.until("the dispatch to settle", |_| settled.is_file());
        assert!(std::fs::read_dir(&records)
            .expect("the mock ran")
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("server-")));
        let frames = std::fs::read_dir(&records)
            .expect("the mock recorded its connections")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("conn-"))
            .map(|entry| std::fs::read_to_string(entry.path()).expect("the frames read back"))
            .collect::<String>();
        let expected = if fault.is_empty() {
            "turn/completed"
        } else {
            "the mock refuses thread/start"
        };
        assert!(frames.contains(expected), "{tag}: no {expected}: {frames}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(17);
        while pids.iter().any(|pid| !process_ended(*pid)) && std::time::Instant::now() < deadline {
            onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
        }
        let survivors: Vec<_> = pids
            .into_iter()
            .filter(|pid| !process_ended(*pid))
            .collect();
        // On a regression, clean up only the PIDs captured from this pool entry.
        for pid in &survivors {
            end_process(*pid);
        }
        launch.kill().expect("end the captured embedding host");
        launch.wait().expect("reap the embedding host");
        assert!(
            survivors.is_empty(),
            "{tag}: pool processes survived linger and stop deadline: {survivors:?}"
        );
    }
}

/// A directory directly under `/tmp`, removed when dropped: a world's root sits
/// under the platform temp directory, which on macOS is long enough to put a
/// socket the journey above needs past that platform's `sun_path` budget.
#[cfg(unix)]
struct ShortDir(std::path::PathBuf);

#[cfg(unix)]
impl ShortDir {
    fn new(tag: &str) -> Self {
        let dir = std::path::Path::new("/tmp").join(format!("{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a short scratch directory");
        Self(dir)
    }
}

#[cfg(unix)]
impl Drop for ShortDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The line `fake-codex` answers with is one the **linked** classifier reads as
/// a server overload.
///
/// The drift gate for that double's copy of Codex's wire: no crate here declares
/// that shape as data, and its one reader in this build is `oneharness_core`'s
/// Codex dialect. A release of that core that stopped reading this line as
/// `server_overloaded` — or a Codex whose spelling moved and took the classifier
/// with it — fails here by name rather than as a journey that stepped past
/// nothing. Beside the journey above rather than instead of it: this holds the
/// bytes, and that holds what the graph does with them.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is a *double*'s wire, driven at
// the process boundary the real `oneharness` reaches it on and with the `codex exec` line that
// sibling sends, and read by the one reader those bytes have in this build — the linked
// classifier, which no `onepipeline` command exposes on its own. The usage a person makes of
// it is the journey above, through the real graph; what that journey cannot do is name the
// bytes when they drift, which is this test's one job.
#[test]
fn the_codex_doubles_overload_answer_is_the_one_the_linked_classifier_reads() {
    use oneharness_core::domain::signals::{
        detect_harness_provider_failure, FailureDialect, FailureKind,
    };

    let world = World::new("codex-wire");
    let answered =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("fake-codex"))
            .args(["exec", "--json", "Do build."])
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("the double runs");
    let said = String::from_utf8_lossy(&answered.stdout).to_string();
    assert!(
        answered.status.success(),
        "the double did not end the turn cleanly on its overload event: {said} {}",
        String::from_utf8_lossy(&answered.stderr)
    );
    assert_eq!(
        said.trim(),
        onepipeline_testfakes::CODEX_SERVER_OVERLOADED,
        "the double answered with something other than the one line it is named for"
    );

    let read = detect_harness_provider_failure(FailureDialect::Codex, &said)
        .expect("the linked classifier reads the double's terminal event as a failure");
    assert_eq!(
        read.kind,
        FailureKind::ServerOverloaded,
        "the linked core reads the double's answer as some other failure: {read:?}"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The Codex double answers every `codex exec` form oneharness builds with its
/// one line, and refuses every line the real `codex exec` would refuse.
///
/// The half no passing journey can show, as for `fake-claude` above: the
/// overload journey proves the real `oneharness` drives this binary on the one
/// argv it built there, and this proves each other form it may build is
/// answered — a resumed thread, a sandbox, a model, a config override, a prompt
/// on stdin — and that
/// an argv it does not build is refused rather than answered: a verb other
/// than `exec`, a `resume` with no thread, an option with no value or an
/// unknown one, a flag Codex does not take, two prompts, none, and the probe's
/// flag sent inside a turn, which the real CLI exits on and which a looser
/// double would answer as a probe — and an `app-server` line with no address,
/// an argument oneharness does not send, or a setting it does not send.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is a *double*, driven at the
// process boundary the real `oneharness` reaches it on and with the argv that sibling sends
// plus one flag. Going through `onepipeline` would prove the opposite of the point: this
// crate never composes a harness argv, so there is no journey that can make the sibling send
// an undeclared flag on purpose.
#[test]
fn the_codex_double_answers_each_exec_line_oneharness_builds_and_refuses_each_it_does_not() {
    let world = World::new("codex-argv");
    let sent = |argv: &[&str]| {
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("fake-codex"))
            .args(argv)
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("the double runs")
    };

    for argv in [
        &["exec", "--json", "Do build."][..],
        &[
            "exec",
            "--dangerously-bypass-approvals-and-sandbox",
            "--json",
            "Do build.",
        ][..],
        &["exec", "--sandbox", "read-only", "--json", "Do build."][..],
        &[
            "exec",
            "--sandbox",
            "workspace-write",
            "--model",
            "gpt-5-codex",
            "--json",
            "-",
        ][..],
        &["exec", "resume", "thread-1", "--json", "Do build."][..],
        &[
            "exec",
            "-c",
            "features.plugins=false",
            "--json",
            "Do build.",
        ][..],
        &["exec", "-c", "features.plugins=true", "--json", "Do build."][..],
        &[
            "exec",
            "-c",
            "features.plugins=false",
            "-c",
            "features.apps=false",
            "-c",
            "analytics.enabled=false",
            "-c",
            "model_catalog_json=\"/catalog.json\"",
            "--json",
            "Do build.",
        ][..],
    ] {
        let answered = sent(argv);
        let said = String::from_utf8_lossy(&answered.stdout).to_string();
        assert!(
            answered.status.success(),
            "a line oneharness builds was refused rather than answered {argv:?}: {said} {}",
            String::from_utf8_lossy(&answered.stderr)
        );
        assert_eq!(
            said.trim(),
            onepipeline_testfakes::CODEX_SERVER_OVERLOADED,
            "the double answered {argv:?} with something other than the one line it is named for"
        );
    }

    for (argv, named) in [
        (&["chat", "--json", "Do build."][..], "`codex exec`"),
        (&["exec", "resume", "--json", "Do build."][..], "thread id"),
        (
            &["exec", "--sandbox", "--json", "Do build."][..],
            "no sandbox \"--json\"",
        ),
        (
            &["exec", "--json", "Do build.", "--sandbox"][..],
            "--sandbox takes a value",
        ),
        (
            &[
                "exec",
                "--sandbox",
                "danger-full-access",
                "--json",
                "Do build.",
            ][..],
            "no sandbox \"danger-full-access\"",
        ),
        (
            &["exec", "--json", "Do build.", "--model"][..],
            "--model takes a value",
        ),
        (
            &["exec", "--model", "--json", "Do build."][..],
            "\"--json\" is an option",
        ),
        (
            &[
                "exec",
                "--dangerously-skip-permissions",
                "--json",
                "Do build.",
            ][..],
            "--dangerously-skip-permissions",
        ),
        (
            &["exec", "--version", "--json", "Do build."][..],
            "--version",
        ),
        (
            &["exec", "--json", "Do build.", "Do it again."][..],
            "two were sent",
        ),
        (&["exec", "--json"][..], "no prompt"),
        (
            &["exec", "-c", "model=o3", "--json", "Do build."][..],
            "no setting \"model=o3\"",
        ),
        (
            &["exec", "--json", "Do build.", "-c"][..],
            "-c takes a setting",
        ),
        (
            &["app-server", "-c", "features.plugins=false"][..],
            "no --listen address",
        ),
        (
            &[
                "app-server",
                "--stdio",
                "--listen",
                "unix:///app-server.sock",
            ][..],
            "no argument \"--stdio\"",
        ),
        (
            &[
                "app-server",
                "-c",
                "model=o3",
                "--listen",
                "unix:///app-server.sock",
            ][..],
            "no argument \"-c\" Some(\"model=o3\")",
        ),
    ] {
        let refused = sent(argv);
        let said = String::from_utf8_lossy(&refused.stderr).to_string();
        assert_eq!(
            refused.status.code(),
            Some(i32::from(onepipeline_testfakes::USAGE)),
            "an argv the real codex exits on ran a turn instead of refusing {argv:?}: {said}"
        );
        assert!(
            said.contains(named),
            "the refusal of {argv:?} does not name what it refused: {said}"
        );
    }
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The turn ceiling the dispatch of `node` — or of one of its steps — was
/// actually handed.
///
/// Read through the run's **own merged stream**, which is this crate's published
/// surface: `oneagentgraph` publishes the configuration path it launched a member
/// with on that member's `member-started`, so the run says which file each
/// dispatch was given rather than a test guessing at one. That file is the
/// sibling's *effective* configuration for the member — its base config, the
/// persona delta, and every `--set` applied, resolved by the sibling itself —
/// and it is what onejudge is handed. Nothing else offline can state a turn
/// ceiling: a two-party member needs a provider turn to spend one, and this
/// suite has no stand-in for a paid turn.
fn turns_dispatched(world: &World, run: &str, node: &str, step: Option<&str>) -> u64 {
    let events = world.journal(run);
    let started = events
        .iter()
        .filter(|event| event["kind"] == "member-started")
        .find(|event| {
            event["labels"]["onepipeline.node"] == node
                && step.is_none_or(|step| event["labels"]["onepipeline.step"] == step)
        })
        .unwrap_or_else(|| panic!("no member started for {node}/{step:?}: {events:?}"));
    let config = started["payload"]["config"]
        .as_str()
        .expect("the sibling publishes the config it launched the member with");
    let text = std::fs::read_to_string(config).expect("that configuration is on disk");
    let effective: Value = onepipeline_testfakes::yaml::from_str(&text).expect("it parses");
    effective["user"]["max_turns"]
        .as_u64()
        .unwrap_or_else(|| panic!("{config} states no turn ceiling: {text}"))
}

/// One persona file, so a two-party member has a delta to resolve.
fn write_persona(world: &World, name: &str) {
    std::fs::write(
        world.graphs().join(format!("{name}.yaml")),
        format!("name: {name}\nsystem_prompt: Ship it.\nuser:\n  persona: Review it.\n"),
    )
    .expect("the persona is written");
}

/// The brief onejudge opens every supervisor prompt on, which is what tells a
/// judge's prompt from the worker's among everything the harness was handed.
const SUPERVISOR_OPENING: &str = "You are the simulated USER and completion supervisor";

/// The heading onejudge renders a judge's named artifacts under.
const ARTIFACTS_HEADING: &str = "ARTIFACTS TO READ DIRECTLY";

/// Every supervisor prompt the harness double was really handed, in order.
fn judge_prompts(world: &World) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneharness-config")
        .filter_map(|call| call["args"][0].as_str().map(str::to_string))
        .filter(|prompt| prompt.contains(SUPERVISOR_OPENING))
        .collect()
}

/// A dispatched `kind: onejudge` member whose persona delta names `user.artifacts`
/// gives its judge a prompt naming them, and one naming none does not.
///
/// The third root cause of ai-orchestrator #1004: a judge of a design document
/// looped on a git question, because the document was untracked and git was all
/// the evidence it had been pointed at. onejudge 0.11.0 renders the paths a persona
/// names into its judge-side prompts, and `oneagentgraph` 0.4.1 carries a persona's
/// list there — neither reaches a dispatch unless this build links them. So this
/// drives the whole path: the plan's persona, the sibling's merge, onejudge
/// composing the prompt, and the harness double recording what it was handed.
///
/// Both spellings of a path are named: a relative one, resolved against the judge's
/// evidence worktree, and an absolute one that exists. The run naming none goes
/// first, so the section appearing afterwards is the persona's doing rather than
/// something every judge prompt of this build carries.
///
/// Last, the persona names **images** and the worker's change adds and modifies more
/// than the judge's harness chain carries in one turn. That dispatch spawns the released
/// `oneharness` CLI, so what the provider double records is what a real provider would be
/// sent: the named images, then as much of the change as fits, each labelled with its
/// path, and a prompt naming the rest.
#[test]
fn a_persona_naming_artifacts_gives_its_judge_a_prompt_naming_them() {
    let world = World::new("real-judge-artifacts");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "plain");
    let design = world.graphs().join("design.md");
    std::fs::write(&design, "# Design\n").expect("the design document is written");
    std::fs::write(
        world.graphs().join("reviewer.yaml"),
        format!(
            "name: reviewer\nsystem_prompt: Ship it.\nuser:\n  persona: Review it.\n  \
             artifacts:\n    - docs/design-notes\n    - '{}'\n",
            design.display()
        ),
    )
    .expect("the persona naming artifacts is written");

    let judged = |run: &str, persona: &str| -> Vec<String> {
        let before = judge_prompts(&world).len();
        let mut node = agent(run, &[]);
        node["persona"] = Value::from(format!("./{persona}.yaml"));
        let path = world.plan(run, &plan_of(run, vec![node]));
        // This crate's own `onepipeline start`, dispatching through the real
        // `oneagentgraph` rather than the double every other journey puts on its
        // path: the harness below onejudge is the only thing stood in for.
        world
            .run_on_agentgraph(&["start", &path, "--attach"])
            .exited(0)
            .settled();
        let mut prompts = judge_prompts(&world);
        let asked = prompts.split_off(before);
        assert!(
            !asked.is_empty(),
            "the {run} member's judge was never asked, so nothing here is proven: {:?}",
            world.invocations()
        );
        asked
    };

    for prompt in judged("unnamed", "plain") {
        assert!(
            !prompt.contains(ARTIFACTS_HEADING),
            "a persona naming no artifacts gave its judge an artifacts section:\n{prompt}"
        );
    }

    let design = design.display().to_string();
    for prompt in judged("named", "reviewer") {
        assert!(
            prompt.contains(ARTIFACTS_HEADING),
            "the persona's artifacts never reached its judge's prompt:\n{prompt}"
        );
        assert!(
            prompt.contains("design-notes"),
            "the relative artifact is not named to the judge:\n{prompt}"
        );
        assert!(
            prompt.contains(&design) && !prompt.contains(&format!("{design} (does not exist)")),
            "the absolute artifact is not named to the judge as the file it is:\n{prompt}"
        );
    }

    the_judge_is_attached_the_named_images_then_the_change_up_to_the_cap(&world);
}

/// The heading onejudge lists the images a turn could not carry under.
const OMITTED_IMAGES_HEADING: &str = "IMAGES NOT ATTACHED";

fn grey_png(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("the PNG header is written");
    writer
        .write_image_data(&vec![shade; width as usize * height as usize])
        .expect("the PNG's pixels are written");
    writer.finish().expect("the PNG is ended");
    bytes
}

fn the_judge_is_attached_the_named_images_then_the_change_up_to_the_cap(world: &World) {
    use oneharness_core::domain::lean::{base64_encode, cut_image, image_capacity, ImageInput};
    use oneharness_core::io::lean::images_fitting;

    // The one harness `write_graphs` puts on both sides' chain.
    const HARNESS: &str = "claude-code";
    const MODIFIED: &str = "000-modified.png";
    // Last in path order, so only its being named can put it ahead of the rest.
    const NAMED: &str = "zzz-named.png";

    let repo = world.repository("local-direct", &[]);
    let shots = repo.checkout.join("shots");
    std::fs::create_dir_all(&shots).expect("the repository's image directory");
    std::fs::write(shots.join(MODIFIED), grey_png(8, 8, 1)).expect("the base's image is written");
    crate::harness::git(world, &repo.checkout, &["add", "-A"]);
    crate::harness::git(
        world,
        &repo.checkout,
        &["commit", "-q", "-m", "docs: add a shot"],
    );
    crate::harness::git(world, &repo.checkout, &["push", "-q", "origin", "main"]);

    // What the worker's one tool call copies over its worktree.
    let change = world.root.join("change");
    let staged = change.join("shots");
    std::fs::create_dir_all(&staged).expect("a directory for the worker's change");
    std::fs::write(staged.join(MODIFIED), grey_png(8, 8, 2)).expect("the modified image");
    std::fs::write(staged.join(NAMED), grey_png(8, 8, 3)).expect("the named image");
    let outside = world.graphs().join("reference.png");
    std::fs::write(&outside, grey_png(8, 8, 4)).expect("the reference image is written");

    // Strips the harness is sent in many parts each: a file per part would put
    // hundreds of paths on one command line, past what Windows takes. Added until the
    // chain leaves two of them out.
    let mut unnamed = vec![MODIFIED.to_owned()];
    let fitting = loop {
        let named = [staged.join(NAMED), outside.clone()];
        let candidates: Vec<_> = named
            .into_iter()
            .chain(unnamed.iter().map(|name| staged.join(name)))
            .collect();
        let fitting = images_fitting(&[HARNESS], &candidates).expect("the images are readable");
        if fitting + 2 <= candidates.len() {
            break fitting - 2;
        }
        assert!(
            unnamed.len() < 100,
            "{HARNESS} carries any number of images"
        );
        let strip = format!("strip-{:03}.png", unnamed.len());
        let shade = u8::try_from(unnamed.len() + 10).expect("a shade per strip");
        std::fs::write(staged.join(&strip), grey_png(8, 80_000, shade))
            .expect("a strip is written");
        unnamed.push(strip);
    };
    assert!(
        fitting > 1,
        "no strip fits, so nothing here shows the change filling the turn"
    );

    std::fs::write(
        world.graphs().join("illustrated.yaml"),
        format!(
            "name: illustrated\nsystem_prompt: Ship it.\nuser:\n  persona: Review it.\n  \
             artifacts:\n    - shots/{NAMED}\n    - '{}'\n",
            outside.display()
        ),
    )
    .expect("the persona naming images is written");
    world.script(
        "harness.shell",
        &format!("cp -R '{}/.' .", crate::harness::shell_path(&change)),
    );
    let mut node = crate::harness::lifecycle("illustrated", &[]);
    node["persona"] = Value::from("./illustrated.yaml");
    let path = world.plan("illustrated", &plan_of("illustrated", vec![node]));
    let mut launch = world.agentgraph_cmd(&["start", &path, "--attach"]);
    launch.env(
        "ONEAGENTGRAPH_ONEHARNESS_BIN",
        crate::harness::double("oneharness-cli"),
    );
    world
        .run_on(launch, "start the illustrated run")
        .exited(0)
        .settled();

    let worktree = std::path::PathBuf::from(two_party_worktree(world, "illustrated"));
    let in_worktree = |name: &str| worktree.join("shots").join(name).display().to_string();
    let (carried, left_out) = unnamed.split_at(fitting);
    let mut expected: Vec<Value> = Vec::new();
    let attached = [
        (in_worktree(NAMED), staged.join(NAMED)),
        (outside.display().to_string(), outside.clone()),
    ]
    .into_iter()
    .chain(
        carried
            .iter()
            .map(|name| (in_worktree(name), staged.join(name))),
    );
    for (label, file) in attached {
        let bytes = std::fs::read(&file).expect("the image reads back");
        let image = ImageInput::from_bytes(&label, &label, &bytes).expect("it is an image");
        for part in cut_image(&image, image_capacity(HARNESS).as_ref()).expect("it is cut") {
            expected.push(json!([part.label(), base64_encode(part.bytes())]));
        }
    }
    let not_attached: Vec<String> = left_out
        .iter()
        .map(|name| format!("  - {} (not attached)", in_worktree(name)))
        .collect();

    let asked: Vec<Vec<String>> = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "claude-images")
        .map(|call| serde_json::from_value(call["args"].clone()).expect("strings are recorded"))
        .collect();
    assert!(
        asked
            .iter()
            .any(|turn| turn[0].contains(SUPERVISOR_OPENING)),
        "the provider was never handed a judge's turn with images:\n{}",
        world.dump()
    );
    for turn in &asked {
        let (prompt, images) = (&turn[0], &turn[1..]);
        let received: Vec<Value> = images.chunks(2).map(|image| json!(image)).collect();
        let labels = |images: &[Value]| -> Vec<String> {
            images.iter().map(|image| image[0].to_string()).collect()
        };
        assert_eq!(
            labels(&received),
            labels(&expected),
            "the judge was not attached the named images and then the change's, in order"
        );
        assert!(
            received == expected,
            "an image reached the judge under another image's label"
        );
        let disclosed: Vec<&str> = prompt
            .split_once(OMITTED_IMAGES_HEADING)
            .unwrap_or_else(|| panic!("the prompt names no image left out:\n{prompt}"))
            .1
            .lines()
            .filter(|line| line.ends_with("(not attached)"))
            .collect();
        assert_eq!(disclosed, not_attached, "{prompt}");
    }
}

/// The heading onejudge opens the one evidence contract under, whatever mode the
/// judge resolves.
const EVIDENCE_CONTRACT: &str = "EVIDENCE CONTRACT\n";

/// Replace the node-scope graph with a two-party worker judged by `judge` — the
/// graph's own `judge:` value, as YAML flow — at graph schema `version`, and
/// write each `(file, mode)` as a harness judge config resolving that mode.
fn write_judged_node_graph(world: &World, version: u32, judge: &str, configs: &[(&str, &str)]) {
    for (file, mode) in configs {
        std::fs::write(
            world.graphs().join(file),
            format!("run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\nmode = \"{mode}\"\n"),
        )
        .expect("the judge config is written");
    }
    std::fs::write(
        world.graphs().join("node-scope.yaml"),
        format!(
            "version: {version}\nname: node-scope\nmembers:\n  worker:\n    kind: onejudge\n    \
             base_config: ./onejudge.base.yaml\n    agent:\n      \
             oneharness_config: ./oneharness.toml\n    judge: {judge}\n    mode: bypass\n"
        ),
    )
    .expect("the node-scope graph is written");
}

/// Dispatch one persona-carrying agent node as plan `run` through the real
/// sibling, with `extra` launch arguments, and return the launch.
fn dispatch_judged(world: &World, run: &str, extra: &[&str]) -> crate::harness::Run {
    let mut node = agent(run, &[]);
    node["persona"] = Value::from("./plain.yaml");
    let path = world.plan(run, &plan_of(run, vec![node]));
    let mut args = vec!["start", path.as_str(), "--attach"];
    args.extend_from_slice(extra);
    world.run_on_agentgraph(&args)
}

/// The onejudge report the one dispatch in `run` settled on.
fn settled_report(world: &World, run: &str) -> Value {
    let settled = world.events_of(run, "member-settled");
    let stored = settled
        .first()
        .and_then(|event| event["payload"]["report_path"].as_str())
        .unwrap_or_else(|| panic!("the settle named no stored report: {settled:#?}"));
    serde_json::from_str(&std::fs::read_to_string(stored).expect("the stored report is readable"))
        .expect("the stored report is JSON")
}

/// The provider block onejudge read the dispatch of the worker in `run` from.
fn provider_block(world: &World, run: &str) -> Value {
    let effective: Value = onepipeline_testfakes::yaml::from_str(&config_of(world, run, "worker"))
        .expect("the member's effective onejudge config parses");
    effective["provider"].clone()
}

/// A dispatched member judged by a **panel** whose harness judges each resolve
/// `read-only` runs without `allow_writable_judges`, settles its node `done`, and
/// the onejudge report records what each judge decided under that posture.
///
/// onejudge refuses a panel holding a writable harness judge unless the split
/// allows it, so a posture that did not reach the linked onejudge as `read-only`
/// would refuse this dispatch rather than settle it.
#[test]
fn a_panel_of_read_only_judges_settles_its_node_with_each_judges_decision_recorded() {
    let world = World::new("real-judge-panel");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "plain");
    write_judged_node_graph(
        &world,
        1,
        "[{oneharness_config: ./judge-reader.toml, label: reader}, \
         {oneharness_config: ./judge-checker.toml, label: checker}]",
        &[
            ("judge-reader.toml", "read-only"),
            ("judge-checker.toml", "read-only"),
        ],
    );

    dispatch_judged(&world, "panel", &[]).exited(0).settled();

    let block = provider_block(&world, "panel");
    assert_eq!(block["kind"], "split", "the panel was not split: {block}");
    assert!(
        block.get("allow_writable_judges").is_none(),
        "the panel was dispatched already allowing writable judges: {block}"
    );
    let settled = world.events_of("panel", "node-settled");
    assert_eq!(
        settled.first().map(|event| &event["payload"]["status"]),
        Some(&json!("done")),
        "the panel's node did not settle done: {settled:#?}\n{}",
        world.dump()
    );

    let report = settled_report(&world, "panel");
    let turns: Vec<onejudge::JudgedTurn> =
        serde_json::from_value(report["judge_decisions"].clone())
            .expect("the report carries onejudge's per-judge decisions");
    let last = turns
        .last()
        .unwrap_or_else(|| panic!("the report records no judged turn: {report}"));
    let judged: Vec<(&str, &str)> = last
        .decisions
        .iter()
        .map(|decision| {
            (
                decision.judge.as_str(),
                decision
                    .posture
                    .as_ref()
                    .map_or("(none)", |posture| posture.mode.as_str()),
            )
        })
        .collect();
    assert_eq!(
        judged,
        vec![("reader", "read-only"), ("checker", "read-only")],
        "{turns:#?}"
    );
    assert!(
        last.decisions
            .iter()
            .all(|decision| decision.decision == onejudge::Decision::Done),
        "a judge did not call the work done: {turns:#?}"
    );
}

/// The judge prompt a dispatch hands the harness carries onejudge's one evidence
/// contract — inspect, verify, and the closed `git_status`/`git_diff` requests —
/// the same whether the judge config resolves `read-only` or `default`, and
/// neither tells the judge what its permissions are.
#[test]
fn a_read_only_and_a_default_judge_are_handed_the_same_evidence_contract() {
    let world = World::new("real-evidence-contract");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "plain");

    let contract_of = |run: &str, mode: &str| -> String {
        let file = format!("judge-{mode}.toml");
        write_judged_node_graph(
            &world,
            1,
            &format!("{{oneharness_config: ./{file}}}"),
            &[(&file, mode)],
        );
        let before = judge_prompts(&world).len();
        dispatch_judged(&world, run, &[]).exited(0).settled();
        let mut prompts = judge_prompts(&world);
        let asked = prompts.split_off(before);
        assert!(
            !asked.is_empty(),
            "the {mode} judge was never asked, so nothing here is proven: {:?}",
            world.invocations()
        );
        let mut contracts = asked.iter().map(|prompt| {
            for absent in ["READ-ONLY", "read-only", "MODE:", "permission"] {
                assert!(
                    !prompt.contains(absent),
                    "the {mode} judge's prompt carries {absent:?}:\n{prompt}"
                );
            }
            let start = prompt
                .find(EVIDENCE_CONTRACT)
                .unwrap_or_else(|| panic!("the {mode} judge's prompt has no contract:\n{prompt}"));
            let contract = &prompt[start..];
            contract[..contract.find("Worktree:").unwrap_or(contract.len())].to_owned()
        });
        let contract = contracts.next().expect("one prompt at least");
        assert!(
            contracts.all(|other| other == contract),
            "the {mode} judge was handed two contracts"
        );
        contract
    };

    let read_only = contract_of("reader", "read-only");
    let default = contract_of("writer", "default");
    for instruction in [
        "Inspect files, git state, and full history",
        "verify the work yourself",
        "`{\"tool\":\"git_status\"}` or `{\"tool\":\"git_diff\"}`; no other member is allowed",
    ] {
        assert!(
            read_only.contains(instruction),
            "the contract does not say {instruction:?}:\n{read_only}"
        );
    }
    assert_eq!(
        read_only, default,
        "the read-only and the default judge were handed different contracts"
    );
}

/// `--node-set members.worker.judge_settings.<key>=<value>` reaches the provider
/// block the dispatched member is handed, through no engine code of its own:
/// the engine forwards the override, and the linked oneagentgraph composes it.
///
/// The fields are graph schema 10's, so the shipped version-1 default refuses
/// the same override at launch, naming the version it needs.
#[test]
fn node_scope_judge_settings_reach_the_provider_block_a_dispatch_is_handed() {
    let world = World::new("real-judge-settings");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "plain");
    let set = "members.worker.judge_settings.instructions=Read the commit log first.";

    let refused = dispatch_judged(&world, "unversioned", &["--node-set", set]);
    assert_ne!(refused.code, 0, "the version-1 graph took the override");
    assert!(
        refused.stderr.contains(
            "`judge_settings` or a judge's `settings`, which requires graph schema version 10"
        ),
        "the refusal does not name the version the field needs:\n{}",
        refused.stderr
    );

    write_judged_node_graph(
        &world,
        10,
        "{oneharness_config: ./judge.toml}",
        &[("judge.toml", "read-only")],
    );
    let before = judge_prompts(&world).len();
    dispatch_judged(&world, "versioned", &["--node-set", set])
        .exited(0)
        .settled();
    let block = provider_block(&world, "versioned");
    assert_eq!(
        block["instructions"], "Read the commit log first.",
        "the override never reached the provider block: {block}"
    );
    let asked = judge_prompts(&world).split_off(before);
    assert!(
        !asked.is_empty()
            && asked
                .iter()
                .all(|prompt| prompt.contains("Read the commit log first.")),
        "the setting never reached the judge onejudge ran: {asked:#?}"
    );
}

/// A node's turn budget reaches the configuration its dispatch is handed, and
/// beats the run-wide override an operator set.
///
/// Three values are distinct on purpose: the base config's `12`, the operator's
/// run-wide `9`, and the node's own `45`. A budget that never left this crate
/// reads as `12` — which is exactly what the defect this fixes did — one that
/// lost to the run-wide override reads as `9`, and only forwarding it as the more
/// specific of the two reads as `45`.
///
/// One node per run, and the runs are sequential: a node-scope graph run is named
/// for the millisecond and process that minted it, so two dispatched together
/// from one process can collide over the sibling's state directory. That is a
/// fault of its own and not this journey's subject.
#[test]
fn a_nodes_turn_budget_reaches_its_dispatch_and_outranks_the_run_wide_one() {
    let world = World::new("real-turn-budget");
    world.write_graphs();
    world.write_supervised_node_graph();
    for persona in ["budgeted", "plain"] {
        write_persona(&world, persona);
    }

    let dispatched = |run: &str, node: Value| {
        let path = world.plan(run, &plan_of(run, vec![node]));
        world
            .run_on_agentgraph(&[
                "start",
                &path,
                "--attach",
                "--node-set",
                "members.worker.max_turns=9",
            ])
            .settled();
        turns_dispatched(&world, run, run, None)
    };

    let mut budgeted = agent("budgeted", &[]);
    budgeted["persona"] = Value::from("./budgeted.yaml");
    budgeted["max_turns"] = json!(45);
    let mut plain = agent("plain", &[]);
    plain["persona"] = Value::from("./plain.yaml");

    assert_eq!(
        dispatched("budgeted", budgeted),
        45,
        "the node's own turn budget did not reach the member that runs its work"
    );
    assert_eq!(
        dispatched("plain", plain),
        9,
        "the operator's run-wide override did not reach a node that declared none"
    );
}

/// Two nodes share one real graph; the named node's list wins after the run-wide
/// list and the following node keeps the run-wide choice.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey
// exercises onepipeline's node dispatch and override precedence through the real
// oneagentgraph binary, so it belongs to the root crate's source edge. A separate
// note-journey project cannot own it without missing changes to this dispatch code;
// the root project's dependency on that project is shared configuration beyond
// this test's site.
#[test]
fn a_node_set_selects_only_its_own_harness_configuration() {
    let world = World::new("real-node-sets");
    world.write_graphs();
    let selected = world.harness_config("selected");
    let runwide = world.harness_config("runwide");
    let mut first = agent("first", &[]);
    first["sets"] = json!([format!("members.worker.oneharness_config={selected}"),]);
    let second = agent("second", &["first"]);
    let path = world.plan("node-sets", &plan_of("node-sets", vec![first, second]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--node-set",
            &format!("members.worker.oneharness_config={runwide}"),
        ])
        .settled();
    let turns = world.turns();
    assert_eq!(turns.len(), 2, "both nodes dispatched: {turns:#?}");
    assert_eq!(turns[0].member, "selected", "the node's config won");
    assert_eq!(
        turns[1].member, "runwide",
        "the next node kept the run list"
    );
    let loaded = world.run_json("node-sets", "plan.json");
    assert_eq!(loaded["tasks"][0]["sets"].as_array().map(Vec::len), Some(1));
    assert!(loaded["tasks"][1].get("sets").is_none());
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The directory a two-party member was started in, read off the run's own
/// merged stream.
///
/// `oneagentgraph` publishes each member's prepared launch on its
/// `member-started`, and for a `kind: onejudge` member that launch names the
/// `worktree` it hands onejudge — which onejudge puts on the agent side's
/// `oneharness run --cwd`. So the directory the member really works in is a fact
/// of this crate's published surface, in the store `docs/contract.md` defines,
/// rather than something recovered from a process nobody kept.
///
/// The two-party member is picked out by the engine its launch names: a
/// single-sided member is a process of its own and its record carries `cwd`
/// instead.
fn two_party_worktree(world: &World, run: &str) -> String {
    let started: Vec<Value> = world
        .journal(run)
        .into_iter()
        .filter(|event| event["kind"] == "member-started")
        .collect();
    started
        .iter()
        .find(|event| event["payload"]["engine"] == "onejudge")
        .and_then(|event| event["payload"]["worktree"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("no two-party member was started in {run}: {started:#?}"))
}

/// A two-party member is started in the directory the graph was given.
///
/// The whole of what a `kind: onejudge` member is *for* rests on this. Its agent
/// side does the node's work, and a lifecycle node's work is in a repository — so
/// a member started anywhere else has to guess where its checkout is, and
/// whatever it writes to the one it guesses is never seen again: publication
/// reads the session's own branch and nothing else. `oneagentgraph` below 0.2.12
/// started that side in the member's own scratch,
/// `<state>/runs/<graph run>/members/<member>`, which is not a repository at all.
///
/// Held against the **session's own worktree** — what this crate hands the
/// sibling for a lifecycle node — rather than against a directory this test
/// names, so what is asserted is the composition and not a literal. Both values
/// come off the run's merged store, and the sibling that wrote one of them is
/// real: a dependency that is merely *pinned* rather than linked cannot pass
/// this.
///
/// What this journey deliberately does not assert is a *settled* two-party
/// member. onejudge spawns the agent side as `oneharness run … --prompt-file -`,
/// which the harness double does not speak — it stands in for the provider CLI
/// `oneharness` itself spawns, one layer further down — so the conversation
/// cannot complete offline. The launch is the fact under test and it is published before the turn
/// runs, which is why every two-party journey in this file reads one.
#[test]
fn a_two_party_member_is_started_in_the_directory_the_graph_was_given() {
    let world = World::new("real-two-party-cwd");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "engineer");
    world.repository("local-direct", &[]);

    let node = json!({
        "id": "service",
        "repo": "service",
        "persona": "./engineer.yaml",
        "task": "## What\nship the thing\n\n## Acceptance criteria\n- It is done.",
        // The title its change request opens under, which a lifecycle node
        // states from plan schema 3 on.
        "title": "feat: land what the member made",
    });
    let path = world.plan("twoparty", &plan_of("twoparty", vec![node]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();

    // Where `onevcs` cut this node's worktree, read off the run's own record of
    // opening the session rather than reconstructed from the sibling's layout.
    // Compared as the two sides spell it rather than as the filesystem resolves
    // it: the session is closed by the time this runs and its worktree is gone,
    // so there is nothing left to canonicalise. Both spellings descend from the
    // world root, which `World::new` already resolved, so there is one spelling
    // of this directory on every platform.
    let session_worktree = world
        .journal("twoparty")
        .into_iter()
        .filter(|event| event["source"] == "vcs" && event["kind"] == "session-opened")
        .find_map(|event| event["payload"]["worktree"].as_str().map(str::to_string))
        .expect("the lifecycle node's session opened a worktree");

    assert_eq!(
        two_party_worktree(&world, "twoparty"),
        session_worktree,
        "the two-party member was started somewhere other than the directory the graph was \
         given. A member started in its own scratch has no repository to work in, and the work \
         it leaves there is discarded at publication as `no-changes`."
    );
}

/// A step's turn budget reaches that step's own dispatch.
///
/// A workstream's steps are dispatched one at a time on one branch, each with its
/// own persona and its own controls — and a node that declares steps may not
/// declare a budget at all, so the step's is the only budget there is. The
/// repository side is real too: the step runs in a `onevcs` session.
#[test]
fn a_steps_turn_budget_reaches_that_steps_own_dispatch() {
    let world = World::new("real-step-budget");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "implementer");
    world.repository("local-direct", &[]);

    let node = json!({
        "id": "service",
        "repo": "service",
        // The title its change request opens under, which a lifecycle node
        // states from plan schema 3 on.
        "title": "feat: land what the step made",
        "steps": [
            {"id": "implement", "persona": "./implementer.yaml", "task": "## What\nimplement\n\n## Acceptance criteria\n- It is done.",
             "max_turns": 45},
        ],
    });
    let path = world.plan("stepbudget", &plan_of("stepbudget", vec![node]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();

    assert_eq!(
        turns_dispatched(&world, "stepbudget", "service", Some("implement")),
        45,
        "the step's own turn budget did not reach the dispatch that ran it; the graph's \
         own default is 12"
    );
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this real
// sibling journey proves the root crate's node dispatch precedence over step
// controls, and therefore belongs to the root source edge.
#[test]
fn a_node_set_takes_precedence_over_a_steps_turn_budget() {
    let world = World::new("real-node-set-turn-budget");
    world.write_graphs();
    world.write_supervised_node_graph();
    write_persona(&world, "implementer");
    world.repository("local-direct", &[]);
    let node = json!({
        "id": "service", "repo": "service", "title": "feat: ship service",
        "sets": ["members.worker.max_turns=7"],
        "steps": [{"id": "implement", "persona": "./implementer.yaml",
                   "task": "## What\nimplement\n\n## Acceptance criteria\n- It is done.", "max_turns": 45}]
    });
    let path = world.plan(
        "node-set-turn-budget",
        &plan_of("node-set-turn-budget", vec![node]),
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();
    assert_eq!(
        turns_dispatched(&world, "node-set-turn-budget", "service", Some("implement")),
        7
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// `filters.agentgraph` reaches every `oneagentgraph` launch the run starts.
///
/// The real sibling is what filters here: the launch is handed the filter on its
/// own `--event-filter` / `events.filter` surface, so the events never reach this
/// crate at all — which is the point, since a run that relayed them and dropped
/// them would still have paid to relay them.
///
/// Read against a control run in the same world that names no `filters:` block,
/// because "narrowed" is a comparison: the same plan, the same graph, and the
/// same real member, ingested twice.
#[test]
fn a_launchs_agentgraph_filter_reaches_the_real_sibling_and_narrows_what_it_relays() {
    let world = World::new("real-agentgraph-filter");
    world.write_graphs();

    // Read through `monitor --all`, which is the unfiltered view of the merged
    // store a person opens — so what this asserts is what a reader of the run
    // sees, rather than what a file under the run directory happens to hold.
    let relayed = |run: &str| -> String { world.run(&["monitor", run, "--all"]).stdout };

    // No `filters:` block at all: ingestion is what it always was.
    let path = world.plan(
        "unfiltered",
        &plan_of("unfiltered", vec![agent("build", &[])]),
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();
    let ingested = relayed("unfiltered");
    for kind in ["turn-activity", "member-settled"] {
        assert!(
            ingested.contains(kind),
            "a launch naming no filters did not ingest {kind}:\n{ingested}"
        );
    }

    let path = world.plan("filtered", &plan_of("filtered", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--filter-agentgraph",
            r#"{"exclude": [{"kind": "turn-*"}]}"#,
        ])
        .settled();

    let kinds = relayed("filtered");
    assert!(
        !kinds.contains("turn-"),
        "the source filter did not reach `oneagentgraph`:\n{kinds}"
    );
    // Narrowed, not silenced, and the run still settled on what the member did —
    // a filter says what is emitted, never what the run acts on.
    assert!(
        kinds.contains("member-settled"),
        "the source filter dropped the settlement, which it admits:\n{kinds}"
    );
    world
        .run(&["results", "filtered"])
        .exited(0)
        .out_has("build")
        .out_has("done");
}

/// The observer graph is one of the run's `oneagentgraph` launches too, and the
/// spec may be a file.
///
/// Two things the journey above leaves out, and both are paths an operator
/// reaches: `--dag-graph` starts a *second* graph, launched from somewhere else
/// in this crate entirely, and a filter long enough to be worth writing down is
/// kept in a file and named by path rather than pasted onto one line of argv.
///
/// The observer's envelopes are the ones carrying no `node` label: a node-scope
/// dispatch is stamped with the node it is running and the observer is stamped
/// with the run alone, because it is watching all of them.
#[test]
fn the_observer_graphs_own_stream_is_filtered_too_and_the_spec_may_be_a_file() {
    let world = World::new("real-observer-filter");
    world.write_graphs();

    let spec = world.root.join("relay.json");
    std::fs::write(&spec, r#"{"exclude": [{"kind": "turn-*"}]}"#).expect("the spec is written");

    // llmlint: ignore-block[tests_mirror_real_usage] the claim is about *which of the
    // run's two graph launches* relayed a record, and the label that distinguishes them
    // — a node-scope dispatch is stamped with its node, the observer with the run alone
    // — is not rendered by any view: `monitor` gives every agentgraph line the same
    // `agent:{stream}` id, and the filter grammar has no way to ask for an *absent*
    // label. The merged store is the contract's own artifact ("envelope NDJSON, one
    // store per run"), and it is where this distinction exists to be read.
    let observed = |run: &str| -> Vec<String> {
        world
            .journal(run)
            .iter()
            .filter(|event| event["source"] == "agentgraph" && event["labels"]["node"].is_null())
            .filter_map(|event| event["kind"].as_str().map(str::to_string))
            .collect()
    };
    // llmlint: ignore-end[tests_mirror_real_usage]

    let path = world.plan("watched", &plan_of("watched", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .settled();
    let ingested = observed("watched");
    assert!(
        ingested.iter().any(|kind| kind.starts_with("turn-")),
        "the observer graph relayed no turn of its own, so this journey could not \
         tell a filtered observer from a quiet one: {ingested:?}\n{}",
        world.dump()
    );

    let path = world.plan("quiet", &plan_of("quiet", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
            "--filter-agentgraph",
            &spec.to_string_lossy(),
        ])
        .settled();

    let kinds = observed("quiet");
    assert!(
        !kinds.iter().any(|kind| kind.starts_with("turn-")),
        "the source filter did not reach the observer graph's own launch: {kinds:?}"
    );
    // And it is the filter that did it, rather than an observer that never ran:
    // the launch it made is recorded, and the graph it started announced itself.
    assert!(
        !kinds.is_empty(),
        "the observer graph relayed nothing at all, so nothing here is about the filter"
    );
}

/// An observer killed outright — mid-turn, having written no ending — is the
/// death only the `owner.lock` can report, and this drives it.
///
/// The process to kill comes from that graph run's own lock rather than from
/// anything matched against a command line, which knows nothing about whose work
/// it matched.
#[cfg(unix)]
#[test]
fn a_run_whose_observer_graph_is_watching_and_then_is_killed_reads_as_each() {
    // Restarting switched off, because the subject here is the *reading* — what
    // a view answers about a graph run whose owner is gone — and a driver that
    // started a replacement would put a live graph in front of it before the
    // question could be asked. Zero is the operator's own off switch and is
    // exactly what every build before restarting did; the restart itself is
    // driven by
    // `a_killed_observer_is_replaced_and_the_run_goes_on_being_watched` below.
    let world = World::new("real-observer-dead").with_env(OBSERVER_RESTARTS_ENV, "0");
    world.write_graphs();
    // The node's turn is held for the whole journey, so both runs are executing
    // throughout: an observer verdict is about a run that is *working*.
    world.script("turn.hold", "hold");
    // And the observing turn is held, so the graph is mid-turn when it is killed
    // rather than a graph that had already finished and said so.
    world.script("observer.wait", "hold");

    for (run, dag_graph) in [("watched", true), ("bare", false)] {
        let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
        let mut launch = vec!["start".to_string(), path];
        launch.push("--detach".into());
        if dag_graph {
            launch.push("--dag-graph".into());
            launch.push(world.dag_graph());
        }
        world
            .run_on_agentgraph(&launch.iter().map(String::as_str).collect::<Vec<_>>())
            .exited(0);
    }

    let graph_run = || {
        world.run_json("watched", "launch.json")["graph_run"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    world.until("the observer graph to be recorded", |_| {
        !graph_run().is_empty()
    });
    let graph_dir = world.graph_state().join(graph_run());
    let record = || {
        std::fs::read_to_string(graph_dir.join(oneagentgraph::run::RECORD_FILE)).unwrap_or_default()
    };
    let line = |run: &str, view: &[&str]| -> String {
        let rendered = world.run_on_agentgraph(view);
        rendered.exited(0);
        rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains(run))
            .unwrap_or_else(|| panic!("no line for {run} in:\n{}", rendered.stdout))
            .to_string()
    };

    for view in [vec!["runs"], vec!["status"]] {
        assert!(
            !record().contains("finished_ms"),
            "the observer settled before it was read"
        );
        // Watching: nothing says the graph has stopped, so the line says nothing
        // about the observer beyond the run being driven.
        let watching = line("watched", &view);
        assert!(
            watching.contains("ACTIVE") && !watching.contains("OBSERVER"),
            "a run whose observer is still taking its turn is reported unwatched: {watching}"
        );
        // Never observed: a different fact, on the same line, from the start.
        let bare = line("bare", &view);
        assert!(
            bare.contains("NO OBSERVER") && !bare.contains("OBSERVER DEAD"),
            "a run launched with no observer reads as one whose observer died: {bare}"
        );
        assert_ne!(watching, bare);
    }

    // The process that owns this graph run's state, as that run's own lock names
    // it: `<pid> <start token>`. Nothing is searched for and nothing is matched —
    // the sibling wrote down which process holds this directory.
    let lock = std::fs::read_to_string(graph_dir.join(oneagentgraph::liveness::OWNER_LOCK_FILE))
        .expect("the graph run records who owns its state");
    let owner: i32 = lock
        .split_whitespace()
        .next()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("the owner lock names no process: {lock:?}"));
    assert!(
        oneagentgraph::scratch::reclaimable(&graph_dir).is_err(),
        "the graph run's state was already unowned, so killing its owner proves nothing"
    );
    // SAFETY: `kill` takes a pid and a signal and reports failure in its return
    // value; nothing is borrowed. The pid is the one this run's own ownership
    // record names, which is the only process this journey may end.
    assert_eq!(
        unsafe { libc::kill(owner, libc::SIGKILL) },
        0,
        "could not end the process the graph run's own lock names"
    );

    // Killed outright, so no ending was ever written: what answers now is the
    // ownership record alone, which is the half of this verdict a settled record
    // cannot cover.
    world.until("the driver to notice its observer is gone", |_| {
        line("watched", &["runs"]).contains("OBSERVER DEAD")
    });
    assert!(
        !record().contains("finished_ms"),
        "the observer wrote an ending after being killed, so this proves the \
         record rather than the lock: {}",
        record()
    );

    for view in [vec!["runs"], vec!["status"]] {
        let dead = line("watched", &view);
        assert!(
            dead.contains("ACTIVE") && dead.contains("OBSERVER DEAD"),
            "a run whose observer was killed is still reported as watched: {dead}"
        );
        let bare = line("bare", &view);
        assert!(
            bare.contains("NO OBSERVER") && !bare.contains("OBSERVER DEAD"),
            "the run that never had an observer changed when another run's died: {bare}"
        );
        assert_ne!(dead, bare);
    }

    // And the driver said so where a detached run's driver says everything: an
    // operator following the log learns its monitor went, rather than only
    // noticing it had stopped saying anything.
    //
    // Waited for rather than read once: the verdict above answers off the
    // ownership lock, which is true the instant the process dies, while this
    // line comes from the driver's own watch on its own poll — so reading the
    // log the moment the views agree is a race the driver loses on a loaded
    // host, and did, on macOS.
    world.until_run_file_holds("watched", "driver.log", "has stopped watching");
    world.release("observer.go");
    world.release("turn.go");
    world.release("turn.settle");
}

/// A killed observer is replaced, and the run goes on being watched.
///
/// Against the real sibling, because the claim is that a graph run this host can
/// prove is over has another in its place: a run whose observer has gone
/// executes with nothing comparing what it is doing against what it was asked to
/// do, while every view reports a plain `ACTIVE`.
///
/// The observer here really ends — its owning process is killed outright, mid
/// turn — while the run is still being driven, and what is asserted is that the
/// run is watched *again* afterwards, by a graph run of its own rather than by
/// the one that was killed.
#[cfg(unix)]
#[test]
fn a_killed_observer_is_replaced_and_the_run_goes_on_being_watched() {
    let world = World::new("real-observer-restarted");
    world.write_graphs();
    // The node's turn is held for the whole journey, so the run is being driven
    // throughout: a restart is for a run that is still working, and one whose
    // loop had finished would need no observer at all.
    world.script("turn.hold", "hold");
    // And every observing turn is held, so each graph is genuinely watching —
    // the first when it is killed, the second when it is read.
    world.script("observer.wait", "hold");

    let path = world.plan(
        "rewatched",
        &plan_of("rewatched", vec![agent("build", &[])]),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);

    let recorded = || world.run_json("rewatched", "launch.json");
    let graph_run = || {
        recorded()["graph_run"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    world.until("the observer graph to be recorded", |_| {
        !graph_run().is_empty()
    });
    let killed = graph_run();

    // The process that owns that graph run's state, as the run's own lock names
    // it: `<pid> <start token>`. Nothing is searched for and nothing is matched
    // against a command line, which knows nothing about whose work it matched.
    let graph_dir = world.graph_state().join(&killed);
    let lock = std::fs::read_to_string(graph_dir.join(oneagentgraph::liveness::OWNER_LOCK_FILE))
        .expect("the graph run records who owns its state");
    let owner: i32 = lock
        .split_whitespace()
        .next()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("the owner lock names no process: {lock:?}"));
    // SAFETY: `kill` takes a pid and a signal and reports failure in its return
    // value; nothing is borrowed. The pid is the one this run's own ownership
    // record names, which is the only process this journey may end.
    assert_eq!(
        unsafe { libc::kill(owner, libc::SIGKILL) },
        0,
        "could not end the process the graph run's own lock names"
    );

    world.until("the run to be watched by another graph", |_| {
        let now = graph_run();
        !now.is_empty() && now != killed
    });
    let record = recorded();
    // Both of them, in order, so a reader meeting either graph's records in the
    // merged store can still say whose observer wrote them.
    assert_eq!(
        record["observer_runs"],
        json!([killed, graph_run()]),
        "the run does not name the graphs that have watched it: {record}"
    );
    assert!(
        record["observer_ending"].is_null(),
        "a run that is being watched again says nothing is watching it: {record}"
    );

    for view in [vec!["runs"], vec!["status"]] {
        let rendered = world.run_on_agentgraph(&view);
        rendered.exited(0);
        let line = rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains("rewatched"))
            .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout));
        assert!(
            line.contains("ACTIVE") && !line.contains("OBSERVER"),
            "a run whose observer was replaced still reads as unwatched: {line}"
        );
    }
    // And the driver said both halves where a detached run's driver says
    // everything, so an operator following the log reads the replacement rather
    // than inferring it from a graph run id that changed.
    world.until_run_file_holds("rewatched", "driver.log", "started another observer graph");

    world.release("observer.go");
    world.release("turn.go");
    world.release("turn.settle");
}

/// A supervisory read can say **which graph** a settlement record belongs to,
/// after the run has moved past that graph.
///
/// A `graph-settled` names no member, so the graph run `oneagentgraph` stamped it
/// with is the only thing on it that says whose it is. Unless the run names every
/// graph that has watched it, that id has nothing to be held against once
/// `graph_run` has moved on, and the dead observer's records in the store are
/// indistinguishable from a node dispatch's.
///
/// Read the way a supervisor reads: the run's own merged store, joined to the
/// run's own launch record. Nothing here knows a graph run id in advance.
#[test]
fn a_settlement_record_is_still_attributable_to_the_observer_that_wrote_it() {
    // One restart, so the run has had exactly two observers by the time the
    // bound is spent — enough that `graph_run` has moved past the first, which
    // is the state the attribution has to survive.
    let world = World::new("real-observer-attributed").with_env(OBSERVER_RESTARTS_ENV, "1");
    world.write_graphs();
    // The node's turn is held for the whole journey and the observing one is
    // not, so each observer settles while the run it was watching goes on being
    // driven.
    world.script("turn.hold", "hold");

    let path = world.plan(
        "attributed",
        &plan_of("attributed", vec![agent("build", &[])]),
    );
    // Attached, because that is the launch that relays what its observer says
    // into the run's own store — and spawned, because it stays for the run.
    let mut command = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    let mut launch = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the attached launch starts");

    world.until("the run to be recorded", |world| {
        world.run_file("attributed", "launch.json").is_file()
    });
    let watched = || -> Vec<String> {
        world.run_json("attributed", "launch.json")["observer_runs"]
            .as_array()
            .map(|runs| {
                runs.iter()
                    .filter_map(|run| run.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    world.until("the driver to spend its restart bound", |world| {
        watched().len() == 2
            && world.run_json("attributed", "launch.json")["observer_ending"].is_string()
    });
    let observers = watched();
    let record = world.run_json("attributed", "launch.json");
    assert_eq!(
        record["graph_run"],
        json!(observers[1]),
        "the run addresses a graph that is not the last one it started: {record}"
    );

    // The records of the graph that is *gone*: the run has moved on, and its
    // settlement still has to be readable as this run's observer.
    let of = |run: &str, kind: &str| -> Vec<Value> {
        world
            .journal("attributed")
            .into_iter()
            .filter(|event| event["kind"] == json!(kind) && event["labels"]["run_id"] == json!(run))
            .collect()
    };
    world.until("the first observer's settlement to reach the store", |_| {
        !of(&observers[0], "graph-settled").is_empty()
    });
    let settled = of(&observers[0], "graph-settled");
    assert_eq!(
        settled.len(),
        1,
        "the graph that stopped watching settled more than once: {settled:#?}"
    );
    // What a supervisory read has to be able to say about it, and all of it is
    // on the record itself: which graph wrote it, and that the graph was this
    // run's observer rather than one of its node dispatches.
    assert!(
        settled[0]["labels"]["node"].is_null(),
        "the observer's settlement is labelled as a node dispatch's: {}",
        settled[0]
    );
    assert!(
        observers.contains(
            &settled[0]["labels"]["run_id"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        ),
        "the run does not name the graph that wrote its observer's settlement: {record}"
    );
    // And it ran before it ended: both halves of that graph's life are in the
    // one store an operator reads.
    assert!(
        !of(&observers[0], "graph-started").is_empty(),
        "the store says the observer settled without ever having started"
    );

    // The join discriminates rather than matching everything: the graph
    // dispatching the node is stamped with a run of its own, which this run's
    // record does not name as an observer.
    let dispatched: Vec<String> = world
        .journal("attributed")
        .into_iter()
        .filter(|event| event["labels"]["node"] == json!("build"))
        .filter_map(|event| event["labels"]["run_id"].as_str().map(str::to_string))
        .collect();
    assert!(
        !dispatched.is_empty(),
        "the node was never dispatched, so there is nothing to tell the observer from"
    );
    assert!(
        dispatched.iter().all(|run| !observers.contains(run)),
        "a node dispatch's graph is named as one of this run's observers: {dispatched:?}"
    );

    world.release("turn.go");
    world.release("turn.settle");
    let status = launch.wait().expect("the attached launch exits");
    assert!(status.success(), "the attached launch failed: {status}");
}

/// The other way an observer stops: it finishes, and the run it was watching
/// does not.
///
/// A graph that settles writes an ending into its own run record, which is what
/// this half of the verdict reads — the ordinary case, beside the killed one
/// that never got to write anything.
#[test]
fn a_run_whose_observer_graph_finished_is_reported_unwatched() {
    // Restarting switched off, for the reason the killed journey above gives:
    // this is about the half of the verdict a *settled* graph run answers, and a
    // replacement would answer it instead.
    let world = World::new("real-observer-finished").with_env(OBSERVER_RESTARTS_ENV, "0");
    world.write_graphs();
    // The node's turn is held and the observing one is not, so the graph settles
    // while the run it was watching is still going.
    world.script("turn.hold", "hold");

    let path = world.plan("outlived", &plan_of("outlived", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);

    let graph_run = || {
        world.run_json("outlived", "launch.json")["graph_run"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    world.until("the observer graph to be recorded", |_| {
        !graph_run().is_empty()
    });
    world.until("the observer graph to write its ending", |world| {
        std::fs::read_to_string(
            world
                .graph_state()
                .join(graph_run())
                .join(oneagentgraph::run::RECORD_FILE),
        )
        .is_ok_and(|record| record.contains("finished_ms"))
    });

    for view in [vec!["runs"], vec!["status"]] {
        let rendered = world.run_on_agentgraph(&view);
        rendered.exited(0);
        let line = rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains("outlived"))
            .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout));
        assert!(
            line.contains("ACTIVE") && line.contains("OBSERVER DEAD"),
            "a run whose observer finished is still reported as watched: {line}"
        );
    }
    world.release("turn.go");
    world.release("turn.settle");
}

/// The same verdict read while the driver has **claimed the run and appended
/// nothing since**: the listing reads a live driver, not the launcher it took
/// over from.
///
/// A detached launcher claims the run, appends its first records — each
/// rewriting the run's summary document from the launch record naming that
/// launcher — and exits once its retained driver has written its own claim. That
/// claim is a rewrite of the launch record and no append, so until the driver's
/// loop appends, the summary is current against the journal and names a process
/// that has exited. `runs` read its driver off the summary, and so read `DRIVER
/// DEAD` there: the Windows lane's `0/1 done  DRIVER DEAD`, where the observer
/// settled before the driver's first append.
///
/// The driver is held at that point rather than raced to it, so the window is the
/// journey's order on any host.
#[test]
fn a_run_whose_observer_finished_before_its_drivers_first_append_is_listed_driven() {
    // llmlint: ignore-block[tests_mirror_real_usage] where the driver is held is the
    // property, and no user-facing input can place it. The failpoint only orders the
    // real binary; the launch, the observer graph and both views are the binary's own.
    let claimed = crate::harness::Rendezvous::failpoint();
    // Restarting switched off, for the reason the journeys above give.
    let world = World::new("real-observer-before-append")
        .with_env(OBSERVER_RESTARTS_ENV, "0")
        .with_env("ONEPIPELINE_TEST_DRIVER_CLAIMED_GATE", &claimed.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.write_graphs();
    world.script("turn.hold", "hold");

    let path = world.plan("outlived", &plan_of("outlived", vec![agent("build", &[])]));
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);
    let held = claimed.arrived_within_a_step(&world, "the retained driver to claim the run");

    let graph_run = || {
        world.run_json("outlived", "launch.json")["graph_run"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert!(
        !graph_run().is_empty(),
        "the driver's claim does not name its observer graph"
    );
    world.until("the observer graph to write its ending", |world| {
        std::fs::read_to_string(
            world
                .graph_state()
                .join(graph_run())
                .join(oneagentgraph::run::RECORD_FILE),
        )
        .is_ok_and(|record| record.contains("finished_ms"))
    });
    // The window this journey is about: the summary still names the launcher.
    let summary = world.run_json("outlived", "summary.json");
    let launch = world.run_json("outlived", "launch.json");
    assert_ne!(
        summary["pid"], launch["pid"],
        "the summary already names the driver, so there is no window to read: {summary}"
    );

    for view in [vec!["runs"], vec!["status"]] {
        let rendered = world.run_on_agentgraph(&view);
        rendered.exited(0);
        let line = rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains("outlived"))
            .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout));
        assert!(
            line.contains("ACTIVE") && line.contains("OBSERVER DEAD"),
            "a run its driver has claimed is read by {view:?} as undriven: {line}"
        );
    }
    held.release();
    world.release("turn.go");
    world.release("turn.settle");
}

/// An observer's **ending is recorded before anything can read that it has
/// gone**: nothing this crate publishes lands inside the interval between the
/// graph announcing it has settled and its record saying so.
///
/// `oneagentgraph` emits `graph-settled` and only *then* stamps `finished_ms`
/// onto its run record and writes it. Everything this crate says about a graph
/// that has stopped watching used to be released by the announcement alone —
/// the relay behind [`agentgraph::GraphRun`] answered off the envelope — so the
/// retained process carrying the graph could reach its own exit inside that
/// interval and take the unwritten record with it. A reader in there meets a
/// graph that has said it is done and a record that does not say so, and a
/// reader after such a teardown meets a record that never will: that is the
/// macOS lane's `timed out waiting for the observer graph to write its ending`,
/// and it is the record the `OBSERVER DEAD` verdict beside it is read off.
///
/// What answers it is the launch saying which of the two its caller reads: an
/// observer is launched `Ending::Recorded` and is held until the sibling's own
/// wait returns, and the retained half carries that on its argv, so the `drive`
/// child cannot exit inside the interval either. A dispatch stays
/// `Ending::Announced` — see the journey named for its final reaper, and
/// `a_dispatch_records_its_ending_before_its_launch_can_exit` for the half of
/// the interval it is held for all the same — so the three are one decision.
///
/// **The interval is widened on purpose**, because a host that wins the race
/// every time cannot observe it: the sibling renames a finished record onto the
/// name while holding that record's own lock, so taking the lock holds the write
/// there for exactly as long as this journey keeps it. Nothing is substituted and
/// no call is intercepted — the graph, its driver, the record and both views are
/// the real ones, meeting the lock every writer of that record waits on.
///
/// Unix only, as the lane this exists for is: macOS, which the matrix runs.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] measured rather than assumed: run
// with its neighbours (`-E 'binary(e2e) and test(observer)'`) this journey takes 2.7s, less than
// five of the eighteen observer journeys beside it in the same target — `a_run_whose_observer_
// graph_is_watching_and_then_is_killed_reads_as_each` is 4.2s and the channel journeys 6.9-8.9s.
// The two-second window is the driver's own poll cadence forty times over, and the one-step
// wait for the held write is the bound a *failing* run stops at, never spent on a passing one.
#[cfg(unix)]
#[test]
fn an_observer_records_its_ending_before_anything_reads_that_it_has_gone() {
    // Restarting switched off, for the reason the journeys above give: the
    // subject is what a *stopping* observer publishes and in what order, and a
    // replacement would put a live graph in front of the question.
    let world = World::new("real-observer-ending").with_env(OBSERVER_RESTARTS_ENV, "0");
    world.write_graphs();
    // The node's turn is held for the whole journey, so the run goes on being
    // driven while its observer ends — an observer verdict is about a run that
    // is working.
    world.script("turn.hold", "hold");
    // And the observing turn is held until the interposition is in place, so the
    // graph cannot reach its ending before the record it would write is the one
    // this journey is holding.
    world.script("observer.wait", "hold");

    let path = world.plan(
        "outlasted",
        &plan_of("outlasted", vec![agent("build", &[])]),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--detach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .exited(0);

    let graph_run = || {
        world.run_json("outlasted", "launch.json")["graph_run"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    world.until("the observer graph to be recorded", |_| {
        !graph_run().is_empty()
    });
    // The graph writes its record at startup and not again until its ending, and
    // its monitor member takes its turn between the two. Waiting for that turn is
    // what puts the interposition below in the gap rather than under a write.
    world.until("the observer to take its turn", |world| {
        !world.observer_saw().is_empty()
    });

    let graph_dir = world.graph_state().join(graph_run());
    let record = graph_dir.join(oneagentgraph::run::RECORD_FILE);
    // llmlint: ignore-block[tests_mirror_real_usage] the interval this journey is about is the one
    // between the graph's announcement and its own write of that record, and no user-facing
    // surface can hold a write still: taking the record's lock is the kernel's own rendezvous,
    // met by the real write any host would make, and it is the only way a machine that wins
    // the race every time can observe the state a macOS runner lost.
    let write_held = hold_the_records_write(&record);
    // llmlint: ignore-end[tests_mirror_real_usage]

    world.release("observer.go");
    // Read off the observer's own output rather than the run's merged store: a
    // detached launch gives its observer a **file**, and what that file holds is
    // the envelope the graph flushed as it announced itself. The merged store is
    // downstream of the driver collecting that file, which is exactly the
    // reporting this journey is about and cannot also be its clock.
    world.until("the observer graph to announce it has settled", |world| {
        std::fs::read_to_string(world.run_file("outlasted", "driver.log"))
            .unwrap_or_default()
            .lines()
            .any(|line| line.contains("\"kind\":\"graph-settled\"") && line.contains(&graph_run()))
    });

    // Inside the interval. Two things would say the observer has gone, and this
    // is the whole of what a reader has: the sibling's own ownership record,
    // which is what the `OBSERVER DEAD` verdict falls back on, and the driver's
    // line, which it writes once its observer's process is away. Neither may say
    // so while the ending is unwritten.
    //
    // llmlint: ignore-block[tests_mirror_real_usage] the view that renders this verdict is the
    // one thing that cannot be asked here: `views::observer_liveness` reads it through
    // `agentgraph::graph_run_ended`, which reads the record under the lock this journey is
    // holding, so a `runs` inside the interval would wait on this journey's own hold.
    // `reclaimable` is the very call that verdict falls back on,
    // read at the one moment the surface over it cannot answer; the surface itself is asserted
    // below, once the ending is written.
    let gone = |world: &World| -> Option<String> {
        if oneagentgraph::scratch::reclaimable(&graph_dir).is_ok() {
            return Some(format!(
                "the graph run's state is already unowned: {}",
                graph_dir.display()
            ));
        }
        let log =
            std::fs::read_to_string(world.run_file("outlasted", "driver.log")).unwrap_or_default();
        log.contains("has stopped watching")
            .then(|| format!("the driver said its observer had stopped watching:\n{log}"))
    };
    // llmlint: ignore-end[tests_mirror_real_usage]
    // The window only means something once the write is waiting at the lock: a sibling
    // whose write no longer waits there would leave this journey watching nothing.
    world.until(
        "the graph's ending to wait at its record's lock, or its observer to be reported gone",
        |world| held_ending(&record).is_some() || gone(world).is_some(),
    );
    // Watched for rather than sampled once: the driver polls on its own cadence,
    // so a single read taken the instant the announcement lands would pass
    // against a build that ends its observer there and had simply not been asked
    // yet. Forty times its poll interval is the budget.
    let mut said = None;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < until && said.is_none() {
        said = gone(&world);
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Let the ending through, whatever the window read, before anything else reads
    // the record: a reader of it waits on this lock.
    drop(write_held);

    assert!(
        said.is_none(),
        "the observer was reported gone with its ending unwritten: {}",
        said.unwrap_or_default()
    );
    // Its rename lands now the lock is free, and only a process still running can make it.
    world.until("the graph's ending to land on its record", |_| {
        std::fs::read_to_string(&record).is_ok_and(|text| text.contains("finished_ms"))
    });

    // And only now does anything say the observer has stopped — the driver's own
    // line, and the verdict both views read off the record it managed to write.
    world.until_run_file_holds("outlasted", "driver.log", "has stopped watching");
    for view in [vec!["runs"], vec!["status"]] {
        let rendered = world.run_on_agentgraph(&view);
        rendered.exited(0);
        let line = rows(&rendered.stdout)
            .into_iter()
            .find(|line| line.contains("outlasted"))
            .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout));
        assert!(
            line.contains("ACTIVE") && line.contains("OBSERVER DEAD"),
            "a run whose observer finished is still reported as watched: {line}"
        );
    }
    world.release("turn.go");
    world.release("turn.settle");
}

/// A dispatch's **ending is recorded before its launch can exit**: the `drive`
/// child a dispatch is retained with does not reach its own exit inside the
/// sibling's write of its run record.
///
/// The interval is the one the observer journey above describes, met from the
/// other side of the decision it records. A dispatch settles on the graph's
/// announcement and never waits for its final reaper — that is what the journey
/// named for the reaper holds — and the announcement is emitted *before* the
/// record's ending is written, so a `drive` released by the announcement alone
/// could exit with that write half made: before oneagentgraph 0.9.2 it truncated
/// and then wrote, and an exit between the two left an empty `record.json`, which
/// is a run the sibling's own `history` no longer lists. That is what
/// `the_run_state_this_crate_places_is_where_the_sibling_looks_for_it` met on
/// the hosted runner, twice — an empty listing over a record that had nothing
/// in it — and it is the observation this journey stages on purpose.
///
/// **The interval is widened** the way the observer journey widens it: holding
/// the record's lock keeps the sibling's rename of its finished record waiting,
/// the whole ending already written beside the name. What the two halves then
/// differ on is what the launch is waiting for. An observer waits for the
/// sibling's own wait, reap included; a dispatch may not — the outliving process
/// in the reaper journey has to still be there when its node settles — so it is
/// held on the record itself, read back with its ending on it, by a read that
/// never takes that lock.
///
/// So the sequence is: the graph announces, its ending is seen waiting at the
/// lock, and the launch is *not* seen to settle its node inside the window —
/// because it is held on a record that does not carry that ending yet. Against a
/// build that exits on the announcement, the node settles inside the window. The
/// hold is bounded, and the second half keeps the lock past that bound to hold
/// that the launch is released on it — a settled node is never held indefinitely
/// for a record that is not coming.
///
/// Unix only, as the observer journey is.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what a passing run spends
// beyond the observer journey above is the one-second window and the product's own
// five-second bound, which the second half exists to spend; the one-step wait for the held
// write is what a *failing* run stops at, never spent on a passing one. Measured in one invocation on a host
// at load 16-21 of 14 cores, before the bound was added to the journey: 19.4s here against
// 18.3s for the observer journey and 16.3s for
// `a_plan_dispatches_through_the_real_oneagentgraph_and_its_members_run`, the plainest
// attached dispatch in this target — so those two waits are the whole cost.
#[cfg(unix)]
#[test]
fn a_dispatch_records_its_ending_before_its_launch_can_exit() {
    let world = World::new("real-dispatch-ending");
    world.write_graphs();
    // The turn is held until the interposition is in place, so the graph cannot
    // reach its ending before the record it would write is the one this
    // journey is holding.
    world.script("turn.hold", "hold");
    let path = world.plan(
        "recorded-ending",
        &plan_of("recorded-ending", vec![agent("build", &[])]),
    );
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    let mut launch = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the attached launch starts");

    // The sibling writes its record at startup — twice, both before it announces
    // `graph-started` — and not again until its ending, so the interposition
    // below lands in the gap rather than under a write.
    world.until("the dispatch's graph to start", |world| {
        !world
            .events_of("recorded-ending", "graph-started")
            .is_empty()
    });
    let graph_run = world.events_of("recorded-ending", "graph-started")[0]["labels"]["run_id"]
        .as_str()
        .expect("the sibling's own run id is on its announcement")
        .to_string();
    let record = world
        .graph_state()
        .join(&graph_run)
        .join(oneagentgraph::run::RECORD_FILE);
    // llmlint: ignore-block[tests_mirror_real_usage] the interval this journey is about is the
    // one between the graph's announcement and its own write of the record, and no user-facing
    // surface can hold a write still: taking the record's lock is the kernel's own rendezvous,
    // met by the real write any host would make, and it is the only way a machine that wins
    // the race every time can observe the state the hosted runner lost.
    let write_held = hold_the_records_write(&record);
    // llmlint: ignore-end[tests_mirror_real_usage]

    world.release("turn.go");
    world.release("turn.settle");
    world.until("the dispatch's graph to announce it has settled", |world| {
        !world
            .events_of("recorded-ending", "graph-settled")
            .is_empty()
    });

    // Inside the interval. The node settling is the launch having let its
    // `drive` child go — the stream ends when that process does — and a build
    // that exits on the announcement settles it here, with the write still
    // waiting at the lock and nothing left to make it. Watched for rather than
    // sampled once, because the parent collects its child on its own cadence;
    // fifty times its relay poll is the budget.
    let settled_inside = |world: &World| {
        !world
            .events_of("recorded-ending", "node-settled")
            .is_empty()
    };
    // The window only means something once the write is waiting at the lock: a sibling
    // whose write no longer waits there would leave this journey watching nothing.
    world.until(
        "the graph's ending to wait at its record's lock, or the node to settle",
        |world| held_ending(&record).is_some() || settled_inside(world),
    );
    let mut settled_early = false;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while std::time::Instant::now() < until && !settled_early {
        settled_early = settled_inside(&world);
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(20));
    }

    // The whole ending the graph has ready, read from beside the name it is waiting
    // to replace. Absent, the launch let go of the process that was to write it.
    let written = held_ending(&record).unwrap_or_else(|| {
        // The launch is collected either way, so a failing run leaves nothing
        // of its own behind.
        let _ = launch.wait();
        panic!(
            "the graph's ending was never written: its launch settled the node inside the \
             interval and left nobody to write it:\n{}",
            world.dump()
        )
    });
    assert!(
        !settled_early,
        "the node settled inside the interval, ahead of the ending's write: {}",
        world.dump()
    );
    assert!(
        written.contains("finished_ms"),
        "the graph settled without recording an ending: {written}"
    );

    // The hold is bounded, and this is the bound being what releases it: the
    // lock is kept, so the rename never lands and the launch never sees the
    // ending, and it still hands back with its node done rather than holding a
    // settled run for a record that is not coming. `wait` is the clock here: a
    // launch held past the bound is one this journey's own deadline, not the
    // product's, would end.
    let status = launch.wait().expect("the attached launch exits");
    assert!(status.success(), "the attached launch failed: {status}");
    world.until("the node to settle", |world| {
        world
            .events_of("recorded-ending", "node-settled")
            .iter()
            .any(|event| event["payload"]["status"] == "done")
    });

    // Its writer went with the launch, so the ending it had ready lands here, as
    // its rename would have — and the sibling lists the run whose ending that is.
    drop(write_held);
    // llmlint: ignore-block[tests_mirror_real_usage] nothing is manufactured here: `written` is
    // the record the real sibling composed and left in its partial file, read back above. Its
    // writer died with the launch while this journey held the lock, so the one step it never
    // reached — the rename — has no process left to make it and no sibling surface that does.
    std::fs::write(&record, &written).expect("the record is put back where the sibling reads it");
    // llmlint: ignore-end[tests_mirror_real_usage]
    let history = onepipeline_testfakes::profile::process::Command::new(
        crate::harness::oneagentgraph_binary(),
    )
    .arg("history")
    .env("ONEAGENTGRAPH_STATE_DIR", world.graph_state())
    .output()
    .expect("the real oneagentgraph runs");
    let listed = String::from_utf8_lossy(&history.stdout);
    assert!(
        history.status.success() && listed.lines().any(|line| line.contains(&graph_run)),
        "the sibling does not list the run whose ending it wrote — exited {} with:\n{listed}\n{}",
        history.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&history.stderr).trim(),
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Hold a graph run's next write of its `record`, by taking the lock that write
/// waits on.
///
/// oneagentgraph writes a whole new record to a sibling file and renames it onto
/// the name while holding `.<record>.lock` exclusively, so a write made while this
/// is held stands complete beside the name until it is dropped. The lock exists
/// from the record's first write, which is before the run announces itself. A
/// reader of the record through oneagentgraph waits on this too.
#[cfg(unix)]
fn hold_the_records_write(record: &std::path::Path) -> std::fs::File {
    let name = record
        .file_name()
        .expect("a record is a file")
        .to_string_lossy();
    let path = record.with_file_name(format!(".{name}.lock"));
    let lock = std::fs::File::open(&path)
        .unwrap_or_else(|error| panic!("no lock at {}: {error}", path.display()));
    lock.lock().expect("the record's lock is taken");
    lock
}

/// What a write held by [`hold_the_records_write`] has ready, once all of it is
/// there: the sibling file parses as a whole record, which a part of one does not.
#[cfg(unix)]
fn held_ending(record: &std::path::Path) -> Option<String> {
    let name = record.file_name()?.to_string_lossy();
    let prefix = format!(".{name}.");
    std::fs::read_dir(record.parent()?)
        .ok()?
        .flatten()
        .filter(|entry| {
            let entry = entry.file_name();
            let entry = entry.to_string_lossy();
            entry.starts_with(&prefix) && entry.ends_with(".partial")
        })
        .find_map(|entry| {
            let text = std::fs::read_to_string(entry.path()).ok()?;
            serde_json::from_str::<oneagentgraph::run::Record>(&text)
                .is_ok()
                .then_some(text)
        })
}

/// `adopt` replays the launch's source filter onto the observer it relaunches.
///
/// An adoption starts a **fresh** graph run, from a different process and often
/// from a different directory, so the filter has to come off the launch record
/// rather than off the command line nobody typed this time. A run that filtered
/// its observer until its first driver died, and then relayed everything after
/// it was adopted, would be a run whose ingestion depends on how many drivers it
/// has had.
#[test]
fn an_adoption_relaunches_the_observer_under_the_launchs_own_filter() {
    let world = World::new("real-adopt-filter");
    world.write_graphs();

    // llmlint: ignore-block[tests_mirror_real_usage] the claim is about *which of the
    // run's two graph launches* relayed a record, and the label that distinguishes them
    // — a node-scope dispatch is stamped with its node, the observer with the run alone
    // — is not rendered by any view: `monitor` gives every agentgraph line the same
    // `agent:{stream}` id, and the filter grammar has no way to ask for an *absent*
    // label. The merged store is the contract's own artifact ("envelope NDJSON, one
    // store per run"), and it is where this distinction exists to be read.
    let observed = |run: &str| -> Vec<String> {
        world
            .journal(run)
            .iter()
            .filter(|event| event["source"] == "agentgraph" && event["labels"]["node"].is_null())
            .filter_map(|event| event["kind"].as_str().map(str::to_string))
            .collect()
    };
    // llmlint: ignore-end[tests_mirror_real_usage]

    // A human gate ahead of the work, so the launch settles undriven with the
    // node still to run — which is the state an `adopt` picks up.
    let path = world.plan(
        "readopted",
        &plan_of(
            "readopted",
            vec![human("approve", &[]), agent("build", &["approve"])],
        ),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
            "--filter-agentgraph",
            r#"{"exclude": [{"kind": "turn-*"}]}"#,
        ])
        .exited(0);
    // The driver the paused launch handed its run to is ended, as a host going down
    // would end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended("readopted");
    world.run(&["attest", "readopted", "approve"]).exited(0);
    let before = observed("readopted").len();

    world
        .run_on_agentgraph(&["adopt", "readopted"])
        .exited(0)
        .settled();

    let kinds = observed("readopted");
    assert!(
        kinds.len() > before,
        "the adoption relaunched no observer, so nothing here is about its filter: {kinds:?}"
    );
    assert!(
        !kinds.iter().any(|kind| kind.starts_with("turn-")),
        "the adoption relaunched the observer without the launch's own filter: {kinds:?}"
    );
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] measured at about 11
// seconds on the wall, and what it holds is this crate's lock: the engine's launch and
// adoption driving the `oneagentgraph` and `onejudge` it links over the `oneharness` CLI that
// lock builds, so a `Cargo.lock` bump or any change to `driver`, `engine` or `agentgraph`
// must schedule it. The narrowest edge it can honestly sit behind is the crate itself, which
// is this target's — the ground the two observer journeys above it run under.
/// An observer's two-party monitor takes its first turn under **its own** worker
/// config, in a launch directory whose `oneharness.toml` it could not run under —
/// at launch, and again when the run is adopted.
///
/// The incident: a run started from a checkout whose root carried an operator's
/// `oneharness.toml` selecting a variant whose `env_from` names a variable the
/// launcher's environment does not set — the same identity the monitor's own
/// config selects. The monitor's worker side layered the config the graph stamped
/// for it over that discovered file rather than running under its own alone, so
/// the variant gained the indirection, the real `oneharness` refused it, and the
/// member died on its first turn: the run executed with nothing watching it, at
/// launch and after every adoption alike.
///
/// Through the real engine, the linked `oneagentgraph` and `onejudge`, and the
/// **released** `oneharness` CLI shell at `ONEAGENTGRAPH_ONEHARNESS_BIN`: the
/// refusal this journey must be able to meet is oneharness's own, so oneharness is
/// not doubled. Only the paid harness is, by `fake-claude` at
/// `ONEHARNESS_BIN_CLAUDE_CODE`. The monitor's judge side is a command that waits
/// once asked about a turn the worker took, so a monitor whose agent turn
/// completed is one still watching when the views are read.
#[cfg(unix)]
#[test]
fn an_observers_monitor_runs_under_its_own_config_beside_a_launch_config_it_cannot_satisfy() {
    const UNSET: &str = "ONEPIPELINE_E2E_MONITOR_IDENTITY_UNSET";
    // The identity both files name: the host's, which the monitor's own config
    // spells for itself and the checkout's spells through an indirection.
    const IDENTITY: &str = "host";
    let world = World::new("real-monitor-own-config");
    world.write_graphs();

    let launch = world.root.join("launch");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("oneharness.toml"),
        format!(
            "run_mode = \"fallback\"\nharnesses = [\"claude-code:{IDENTITY}\"]\n\n\
             [harness.claude-code.variant.{IDENTITY}]\n\
             env_from = {{ CLAUDE_CONFIG_DIR = \"{UNSET}\" }}\n"
        ),
    )
    .expect("the launch directory's own oneharness config is written");
    // The monitor's own config: the same identity, defined without the
    // indirection. Its paid harness is the doubled one at
    // `ONEHARNESS_BIN_CLAUDE_CODE`, which oneharness reads for every
    // `claude-code` variant after the variant's own key.
    let monitor_config = world.graphs().join("oneharness.monitor.toml");
    std::fs::write(
        &monitor_config,
        format!(
            "run_mode = \"fallback\"\nharnesses = [\"claude-code:{IDENTITY}\"]\n\n\
             [harness.claude-code.variant.{IDENTITY}]\n\
             env = {{ ONEPIPELINE_E2E_MONITOR_IDENTITY = \"{IDENTITY}\" }}\n"
        ),
    )
    .expect("the monitor's own oneharness config is written");

    let cli = crate::harness::double("oneharness-cli");
    // The fixture is only the incident if the real CLI refuses it: the
    // monitor's config layered over the launch directory's — the order a
    // discovered project file and an appended `--config` reach oneharness in —
    // is the refusal the monitor died on.
    let refused = std::process::Command::new(&cli)
        .args(["run", "--prompt", "Observe this run.", "--config"])
        .arg(launch.join("oneharness.toml"))
        .arg("--config")
        .arg(&monitor_config)
        .current_dir(&launch)
        .env_remove(UNSET)
        .env(
            "ONEHARNESS_BIN_CLAUDE_CODE",
            crate::harness::double("fake-claude"),
        )
        .output()
        .expect("the oneharness CLI runs");
    let refusal = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success() && refusal.contains(&format!("indirection `{UNSET}`")),
        "the real CLI does not refuse the monitor's config layered over the launch \
         directory's, so this journey proves nothing about it: {refusal}"
    );

    // The observer graph: a two-party monitor whose agent side is that config,
    // and whose judge side is onejudge's command protocol, one process per
    // request. A supervisor asked about a turn the worker **took** waits —
    // bounded, so nothing outlives a failure — which keeps a monitor whose turn
    // completed watching while the views are read; any other request is
    // refused, so a turn the worker lost ends the member instead of hiding its
    // death behind a judge that never answers.
    std::fs::write(
        world.graphs().join("onejudge.base.yaml"),
        "system_prompt: Watch the run.\nuser:\n  persona: Review it.\n  \
         done_when: the run is complete\n  max_turns: 12\n",
    )
    .expect("the onejudge base config is written");
    let judge = world.root.join("judge.sh");
    std::fs::write(
        &judge,
        "IFS= read -r request\ncase \"$request\" in\n  \
         *'\"op\":\"supervisor\"'*'\"outcome\":\"taken\"'*) ;;\n  *) exit 1 ;;\nesac\n\
         i=0\nwhile [ \"$i\" -lt 1500 ]; do sleep 0.2; i=$((i+1)); done\n",
    )
    .expect("the monitor's judge command is written");
    std::fs::write(
        world.graphs().join("dag-scope.yaml"),
        format!(
            "version: 1\nname: dag-scope\nmembers:\n  monitor:\n    task: {}\n    \
             kind: onejudge\n    base_config: ./onejudge.base.yaml\n    agent:\n      \
             oneharness_config: ./oneharness.monitor.toml\n    judge:\n      \
             command: [sh, '{}']\n    mode: bypass\nenv:\n  ONEPIPELINE_RUN_ID: ${{ONEPIPELINE_RUN_ID}}\n  \
             ONEPIPELINE_RUNS_DIR: ${{ONEPIPELINE_RUNS_DIR}}\n",
            serde_json::to_string(crate::harness::MONITOR_TASK).expect("the task is quoted"),
            judge.display()
        ),
    )
    .expect("the observer graph is written");

    // Work held on both sides of a human gate: the first launch's driver is
    // driving while its monitor is read, and exits at the gate; the adoption's
    // is driving the second half while its relaunched monitor is read.
    world.script("turn.hold", "hold");
    let run = "own-config";
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![
                agent("build", &[]),
                human("approve", &["build"]),
                agent("ship", &["approve"]),
            ],
        ),
    );
    let host = |args: &[&str]| {
        let mut command = world.agentgraph_cmd(args);
        command
            .env("ONEAGENTGRAPH_ONEHARNESS_BIN", &cli)
            .env_remove(UNSET)
            .env_remove("ONEHARNESS_CONFIG")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    };

    // llmlint: ignore-block[tests_mirror_real_usage] which graph run a turn belongs to
    // is the claim, and no view renders it: the merged store is the contract's own
    // per-run artifact, and the observer's records are the ones with no `node` label.
    let observer_events = || -> Vec<Value> {
        world
            .journal(run)
            .into_iter()
            .filter(|event| event["source"] == "agentgraph" && event["labels"]["node"].is_null())
            .collect()
    };
    let monitor_turns_completed = || -> Vec<Value> {
        observer_events()
            .into_iter()
            .filter(|event| {
                event["kind"] == "turn-completed" && event["payload"]["role"] == "assistant"
            })
            .collect()
    };
    // llmlint: ignore-end[tests_mirror_real_usage]
    let refused_deaths = || -> Vec<Value> {
        observer_events()
            .into_iter()
            .filter(|event| {
                event["kind"] == "member-died" && event.to_string().contains("indirection")
            })
            .collect()
    };
    let watched = || {
        for view in [vec!["runs"], vec!["status"]] {
            let rendered = world.run_on_agentgraph(&view);
            rendered.exited(0);
            let line = rows(&rendered.stdout)
                .into_iter()
                .find(|line| line.contains(run))
                .unwrap_or_else(|| panic!("no line for the run in:\n{}", rendered.stdout))
                .to_string();
            assert!(
                line.contains("ACTIVE") && !line.contains("OBSERVER"),
                "a run whose monitor took its turn is not reported watched: {line}\n\
                 the observer recorded: {:#?}",
                observer_events()
                    .into_iter()
                    .filter(|event| event["kind"] != "member-heartbeat")
                    .map(|event| json!([event["kind"], event["payload"]]))
                    .collect::<Vec<_>>()
            );
        }
    };

    let mut start = host(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    start.current_dir(&launch);
    let mut driver = start.spawn().expect("the attached launch starts");
    world.until("the monitor's first turn to complete", |_| {
        !monitor_turns_completed().is_empty() || !refused_deaths().is_empty()
    });
    assert!(
        refused_deaths().is_empty(),
        "the monitor died on the launch directory's config: {:#?}",
        refused_deaths()
    );
    // The graph run that took it, as the run's own launch record names its
    // observer: so the turn read here is the launch's monitor and not a node's.
    let launched_by = monitor_turns_completed()[0]["labels"]["run_id"].clone();
    assert_eq!(
        world.run_json(run, "launch.json")["graph_run"],
        launched_by,
        "the completed turn is not the launch's own observer's"
    );
    watched();

    world.release("turn.go");
    world.release("turn.settle");
    assert!(
        driver.wait().expect("the launch is waited on").success(),
        "the launch did not exit cleanly at the gate: {}",
        world.dump()
    );
    world.unscript("turn.go");
    world.unscript("turn.settle");
    // The driver the paused launch handed its run to is ended, as a host going down would end
    // it: the adoption below takes up a run nothing drives.
    world.paused_and_ended(run);
    world.run(&["attest", run, "approve"]).exited(0);

    // Adopted from elsewhere: the recorded launch directory is what the
    // relaunched monitor works in, so it meets the same config.
    let mut adopter = host(&["adopt", run]).spawn().expect("the adoption starts");
    world.until("the relaunched monitor's first turn to complete", |_| {
        monitor_turns_completed()
            .iter()
            .any(|event| event["labels"]["run_id"] != launched_by)
            || !refused_deaths().is_empty()
    });
    assert!(
        refused_deaths().is_empty(),
        "the relaunched monitor died on the launch directory's config: {:#?}",
        refused_deaths()
    );
    let relaunched = world.run_json(run, "launch.json");
    assert!(
        relaunched["graph_run"] != launched_by
            && monitor_turns_completed()
                .iter()
                .any(|event| event["labels"]["run_id"] == relaunched["graph_run"]),
        "the turn that completed is not the adoption's own observer's: {relaunched}"
    );
    watched();

    world.release("turn.go");
    world.release("turn.settle");
    assert!(
        adopter.wait().expect("the adoption is waited on").success(),
        "the adoption did not drive the run to its end: {}",
        world.dump()
    );
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the run did not settle: {}",
        world.dump()
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The retained driver reads its own `--event-filter`, and refuses one it could
/// not honour.
///
/// `drive` is the process a detached launch retains, so the spec crosses a
/// process boundary as text and becomes a value again on the far side. A driver
/// that took a spec it could not honour would be a detached run relaying
/// everything, with the refusal in a stream nobody read — and the launcher that
/// started it already gone.
#[test]
fn the_retained_driver_reads_its_own_event_filter_and_refuses_an_unusable_one() {
    let world = World::new("drive-filter");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let dir = world.root.join("driven");
    std::fs::create_dir_all(&dir).expect("a directory for the driven graph");

    let drive = |spec: &str| {
        world.run_on(
            world.agentgraph_cmd(&[
                "drive",
                &graph.to_string_lossy(),
                "--task",
                "Do the work and settle.",
                "--dir",
                &dir.to_string_lossy(),
                "--event-filter",
                spec,
            ]),
            "drive with an event filter",
        )
    };

    // A spec this build says it will not honour, refused before a graph starts.
    let refused = drive(r#"{"include": [{"role": "agent"}]}"#);
    assert_eq!(refused.code, REFUSED, "{}", refused.stderr);
    assert!(
        refused.stderr.contains("role"),
        "the refusal does not name the offending field:\n{}",
        refused.stderr
    );

    // And one it can honour reaches the graph it drives: the relay is this
    // process's stdout, so what the filter left out is simply not on it.
    let driven = drive(r#"{"exclude": [{"kind": "turn-*"}]}"#);
    assert_eq!(driven.code, 0, "{}", driven.stderr);
    assert!(
        !driven.stdout.contains("turn-activity"),
        "the retained driver relayed what its filter excluded:\n{}",
        driven.stdout
    );
    assert!(
        driven.stdout.contains("member-settled"),
        "the retained driver relayed nothing at all, so nothing here is about the \
         filter:\n{}",
        driven.stdout
    );
}

/// A worker **turn** of a detached run can put a question to its manager,
/// through the real `oneagentgraph`.
///
/// One process further in than the journeys in `driver.rs`: the operator's
/// `ask-manager` wrapper runs inside the model turn, so what has to arrive is
/// the run id in *that* process's environment — and the real sibling composing a
/// member's environment per launch is what stands between the dispatch and it.
/// Detached with no dag-scope graph, because that is the shipped default and the
/// shape a long run is launched in.
#[test]
fn a_detached_runs_worker_turn_can_ask_its_manager() {
    let world = World::new("real-detached-run-id");
    world.write_graphs();
    world.script(
        "harness.asks",
        "the worker: this repository has two mains. Which?",
    );
    let path = world.plan("askable", &plan_of("askable", vec![agent("build", &[])]));

    let started = world.run_on(
        world.agentgraph_cmd(&["start", &path, "--detach"]),
        "start --detach with no dag-scope graph",
    );
    started.exited(0);
    let run = started.json()["run_id"]
        .as_str()
        .expect("a detached launch names its run")
        .to_string();

    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(
        world.question_for_the_manager_on(world.agentgraph_cmd(&["next", &run]), &run),
        "the worker: this repository has two mains. Which?"
    );
    assert_eq!(
        world.run_json(&run, "result.json")["state"],
        "complete",
        "the run did not settle: {}",
        world.dump()
    );
}

/// A world whose observer graph declares one command judge, and the plan of the
/// one-node run it observes.
///
/// The linked bus package has no binary target. The judge's command reads one
/// request, then becomes the suite's real TERM-resistant process fixture, which
/// requires the graph's final reaper just as a blocked command provider does.
/// Every judge any observer of the run starts records its own pid in its own
/// file under the returned directory, so one an observer restart started is
/// found as surely as the first.
#[cfg(unix)]
fn observed_by_a_command_judge(name: &str) -> (World, String, std::path::PathBuf) {
    let world = World::new(name);
    world.write_graphs();
    world.write_supervised_node_graph();
    world.script("turn.hold", "hold");
    let judges = world.root.join("judges");
    std::fs::create_dir_all(&judges).expect("the judges' directory is made");
    let script = world.root.join("judge.sh");
    std::fs::write(
        &script,
        format!(
            "IFS= read -r request\nexec '{}' outlive-the-graph '{}/'\"$$\".pid\n",
            crate::harness::double("fake-claude").display(),
            judges.display()
        ),
    )
    .expect("the command provider is written");
    std::fs::write(
        world.graphs().join("dag-scope.yaml"),
        format!(
            "version: 1\nname: command-observer\nmembers:\n  monitor:\n    task: {}\n    kind: onejudge\n    base_config: ./onejudge.base.yaml\n    agent:\n      oneharness_config: ./oneharness.toml\n    judge:\n      command: [sh, '{}']\n    mode: bypass\n",
            serde_json::to_string(crate::harness::MONITOR_TASK).expect("the monitor task is quoted"),
            script.display()
        ),
    )
    .expect("the observer declares a command judge");
    let path = world.plan(
        "command-stop",
        &plan_of("command-stop", vec![agent("work", &[])]),
    );
    (world, path, judges)
}

/// Every judge that has recorded its pid under `judges`, in no order.
///
/// A file the fixture has created and not yet written is skipped rather than
/// read as a pid: it is a judge still starting, and the next look finds it.
#[cfg(unix)]
fn judges_started(judges: &std::path::Path) -> Vec<u32> {
    std::fs::read_dir(judges)
        .expect("the judges' directory is readable")
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path()).ok())
        .filter_map(|recorded| recorded.trim().parse().ok())
        .collect()
}

/// End every judge under `judges` still running five seconds after a stop
/// answered, and answer which those were — so a journey that fails on one
/// leaves nothing behind it.
#[cfg(unix)]
fn end_judges_surviving_the_stop(judges: &std::path::Path) -> Vec<u32> {
    use crate::harness::process_ended;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while judges_started(judges)
        .into_iter()
        .any(|pid| !process_ended(pid))
        && std::time::Instant::now() < deadline
    {
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
    }
    let surviving: Vec<u32> = judges_started(judges)
        .into_iter()
        .filter(|pid| !process_ended(*pid))
        .collect();
    for pid in &surviving {
        end_process(*pid);
    }
    surviving
}

/// Stopping an attached engine reaps its observer's blocked command provider —
/// and every other one its observers started, a restarted observer's included,
/// so a passing run leaves no judge running.
#[cfg(unix)]
#[test]
fn stopping_a_run_ends_its_observers_command_judge() {
    use crate::harness::process_ended;

    let (world, path, judges) = observed_by_a_command_judge("observer-command-stop");
    let mut owner = world
        .agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the attached engine starts");
    world.until("the observer command provider to start", |_| {
        !judges_started(&judges).is_empty()
    });
    let pid = judges_started(&judges)[0];
    assert!(!process_ended(pid), "the provider must be live before stop");
    // Capture only this engine's tree before stop can reparent its children.
    let listing = std::process::Command::new("ps")
        .args(["-e", "-o", "pid=,ppid=,comm="])
        .output()
        .expect("the host describes the controlled engine's children");
    let table: Vec<(u32, u32, String)> = String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            Some((
                columns.next()?.parse().ok()?,
                columns.next()?.parse().ok()?,
                columns.next()?.to_owned(),
            ))
        })
        .collect();
    let mut owned = vec![owner.id()];
    loop {
        let before = owned.len();
        for (child, parent, _) in &table {
            if owned.contains(parent) && !owned.contains(child) {
                owned.push(*child);
            }
        }
        if owned.len() == before {
            break;
        }
    }
    // stop confirms process absence; reap our direct child while it does so,
    // rather than making stop wait for a zombie only this test can collect.
    let reaped = std::thread::spawn(move || owner.wait());
    let stopped = world.run_on_agentgraph(&["stop", "command-stop"]);
    let surviving: Vec<_> = table
        .iter()
        .filter(|(child, _, _)| owned.contains(child) && !process_ended(*child))
        .collect();
    eprintln!(
        "judge PID {pid} ended: {}; engine-tree survivors: {surviving:?}",
        process_ended(pid)
    );
    if stopped.code != 0 {
        for (child, _, _) in &surviving {
            end_process(*child);
        }
    }
    let judges_left = end_judges_surviving_the_stop(&judges);
    stopped.exited(0);
    reaped
        .join()
        .expect("the engine reaper finishes")
        .expect("the stopped engine exits");
    assert!(
        judges_left.is_empty(),
        "observer command(s) {judges_left:?} of {:?} survived five seconds after stop",
        judges_started(&judges)
    );
}

/// A world whose observer graph's monitor is a two-party member judged by a
/// command that answers as a host's message bus does, and the plan of the
/// one-node run it observes.
///
/// The judge is the host's rule from ai-orchestrator's `config/onemessagebus.yaml`
/// acted out over the real CLI: a supervisor request whose `turn.outcome` is
/// `lost` raises a non-blocking `monitor-failed` surface on the run's channel
/// through `onepipeline surface` and fails the member, and any other request is
/// answered with a continue. A line that is not a supervisor request naming its
/// turn's outcome, matched on onejudge's own encoding of one, is refused, and the
/// log is read back through [`SupervisorRequest`]. Every request it is handed is appended, whole, to
/// the returned file before it is acted on, so a judge torn down mid-answer has
/// still said what it was asked.
#[cfg(unix)]
fn judged_like_a_host_bus(name: &str, run: &str) -> (World, String, std::path::PathBuf) {
    let world = World::new(name);
    world.write_graphs();
    std::fs::write(
        world.graphs().join("onejudge.base.yaml"),
        "system_prompt: Watch the run.\nuser:\n  persona: Supervise the watcher.\n  \
         done_when: the run has settled\n  max_turns: 12\n",
    )
    .expect("the onejudge base config is written");
    let requests = world.root.join("judge-requests.jsonl");
    let script = world.root.join("judge.sh");
    std::fs::write(
        &script,
        format!(
            "while IFS= read -r request; do\n  \
             printf '%s\\n' \"$request\" >>'{requests}'\n  \
             case \"$request\" in\n    \
             '{{\"op\":\"supervisor\",'*) ;;\n    \
             *) printf 'not a supervisor request: %s\\n' \"$request\" >&2; exit 2 ;;\n  \
             esac\n  \
             case \"$request\" in\n    \
             *'\"turn\":{{\"outcome\":\"lost\",'*)\n      \
             printf 'monitor turn failed: its turn was lost\\n' \
             | '{cli}' surface '{run}' --kind monitor-failed >/dev/null 2>&1\n      \
             exit 1 ;;\n    \
             *'\"turn\":{{\"outcome\":\"taken\"}}'*)\n      \
             printf '%s\\n' '{{\"completion\":false,\"message\":\"Keep watching.\"}}' ;;\n    \
             *) printf 'a supervisor request with no turn outcome: %s\\n' \"$request\" >&2; exit 2 ;;\n  \
             esac\n\
             done\n",
            requests = requests.display(),
            cli = crate::harness::binary().display(),
        ),
    )
    .expect("the command judge is written");
    std::fs::write(
        world.graphs().join("dag-scope.yaml"),
        format!(
            "version: 1\nname: bus-judged-observer\nenv:\n  ONEPIPELINE_RUN_ID: ${{ONEPIPELINE_RUN_ID}}\n  \
             ONEPIPELINE_RUNS_DIR: ${{ONEPIPELINE_RUNS_DIR}}\nmembers:\n  monitor:\n    task: {}\n    \
             kind: onejudge\n    base_config: ./onejudge.base.yaml\n    agent:\n      \
             oneharness_config: ./oneharness.toml\n    judge:\n      command: [sh, '{}']\n    \
             mode: bypass\n",
            serde_json::to_string(crate::harness::MONITOR_TASK).expect("the monitor task is quoted"),
            script.display()
        ),
    )
    .expect("the observer declares a command judge");
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    (world, path, requests)
}

/// The part of onejudge's `supervisor` request a host bus decides on, read off
/// the judge's log: a line missing either, or naming an outcome onejudge does not
/// send, fails the journey rather than dropping out of it.
#[cfg(unix)]
#[derive(Debug, serde::Deserialize)]
struct SupervisorRequest {
    op: String,
    turn: TurnReport,
}

#[cfg(unix)]
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase", deny_unknown_fields)]
enum TurnReport {
    Taken,
    Lost {
        cause: String,
        harness: Option<String>,
    },
}

/// The cause and harness of each lost turn the host-bus judge was handed, in
/// order.
#[cfg(unix)]
fn lost_turns_put_to_the_judge(requests: &std::path::Path) -> Vec<(String, Option<String>)> {
    std::fs::read_to_string(requests)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let request: SupervisorRequest = serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("the judge was handed {line:?}: {error}"));
            assert_eq!(request.op, "supervisor", "the judge was handed {line:?}");
            match request.turn {
                TurnReport::Lost { cause, harness } => Some((cause, harness)),
                TurnReport::Taken => None,
            }
        })
        .collect()
}

#[cfg(unix)]
fn monitor_failures(world: &World, run: &str) -> Vec<Value> {
    world
        .queued_surfaces(run)
        .into_iter()
        .filter(|surface| surface["kind"] == "monitor-failed")
        .collect()
}

/// An observer graph stopped at its run's settlement while its monitor's turn is
/// in flight puts no lost turn to the monitor's judge side, so a host bus judging
/// that monitor raises no `monitor-failed` surface for the run's own ending.
///
/// The turn the stop tears down fails of the stop, and two things keep that from
/// reading as lost. The driver asks the graph to stop before it ends anything,
/// so the member marks itself stopping before its harness is torn down; and
/// onejudge answers that stop before it would ask a command judge to recover a
/// lost turn (onejudge #203). Without either, the judge is asked about the
/// cancelled turn and ai-orchestrator's bus raises `monitor-failed` for the run's
/// own settlement.
#[cfg(unix)]
#[test]
fn an_observer_stopped_at_settlement_mid_turn_raises_no_monitor_failure() {
    let run = "settledmidturn";
    let (world, path, requests) = judged_like_a_host_bus("observer-settled-mid-turn", run);
    world.script("observer.wait", "");
    world.script("turn.hold", "hold");
    world.script("build.work", "the worker wrote this\n");
    let driver = world
        .agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the driver starts");
    // The monitor's turn has begun — its first act, reading the run's ledger, is
    // recorded — and is held on `observer.wait` while the worker runs to
    // completion and the run settles under it.
    world.until("the monitor's turn to be in flight", |world| {
        !world.observer_saw().is_empty()
    });
    world.release("turn.go");
    world.release("turn.settle");
    let ended = driver
        .wait_with_output()
        .expect("the driver exits at settlement");
    world.release("observer.go");
    assert!(
        ended.status.success(),
        "the attached driver failed: {}",
        String::from_utf8_lossy(&ended.stderr)
    );
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the run did not settle: {}",
        world.dump()
    );

    let lost = lost_turns_put_to_the_judge(&requests);
    assert!(
        lost.is_empty(),
        "the turn the observer's own stop cancelled was put to its judge as lost: {lost:#?}"
    );
    let failures = monitor_failures(&world, run);
    assert!(
        failures.is_empty(),
        "the run's own settlement raised a monitor failure: {failures:#?}"
    );
}

/// The other half, so the journey above is not vacuous: a monitor turn that is
/// lost while its observer is still watching *is* put to the same judge, and the
/// host bus raises `monitor-failed` for it on the run's channel.
#[cfg(unix)]
#[test]
fn a_monitor_turn_lost_while_its_observer_watches_raises_a_monitor_failure() {
    let run = "lostwhilewatched";
    let (world, path, requests) = judged_like_a_host_bus("observer-lost-turn", run);
    // Every turn fails; the worker's is held in flight so the run is still live,
    // and its observer still watching, when the monitor's turn is lost.
    world.script("harness.fail", "");
    world.script("turn.hold", "hold");
    let driver = world
        .agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the driver starts");
    world.until("a monitor failure on the run's channel", |world| {
        !monitor_failures(world, run).is_empty()
    });
    world.release("turn.go");
    world.release("turn.settle");
    driver
        .wait_with_output()
        .expect("the driver exits at settlement");

    let lost = lost_turns_put_to_the_judge(&requests);
    assert!(
        !lost.is_empty(),
        "a monitor failure was raised with no lost turn put to the judge"
    );
    assert!(
        lost.iter().all(|(cause, _)| !cause.is_empty()),
        "a lost turn reached the judge without its cause: {lost:#?}"
    );
}

/// Where, inside a `stop`, the driver's observer watch sees the observer the
/// stop cancelled settle and asks whether to start another.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
enum RestartAsked {
    /// Once the stop has cancelled the recorded observer, before it lists and
    /// signals the run's tree: a judge a restart started here is in the tree
    /// the stop signals, and ignores the signal.
    BetweenTheCancelAndTheSignal,
    /// Once the stop has listed the tree it signals: a judge a restart started
    /// here is in no tree the stop looks at.
    AfterTheSignalsListing,
}

/// A `stop` ends a run whose driver's observer watch sees the stop's own cancel
/// of the observer and asks to restart it at `asked` — with no observer
/// restarted, the stop clean, and no judge left running.
///
/// Both processes are the real ones, and so is the sibling the observer runs
/// on. The stop meets its own ordering failpoints, after its cancel and after
/// its listing; the driver's watch meets one where it first sees an observer
/// stop. Held rather than raced, so which side of the stop the restart is asked
/// on is the journey's order and not the host's, on any host.
#[cfg(unix)]
fn a_stop_ends_an_observer_restart_asked(asked: RestartAsked) {
    let (world, path, judges) =
        observed_by_a_command_judge(&format!("observer-restart-stop-{asked:?}"));
    let driver_log = world.root.join("driver.err");
    // llmlint: ignore-block[tests_mirror_real_usage] which point of a stop the
    // driver's restart is asked at is the property, and no user-facing input can
    // place it. The failpoints only order the real binaries; the attached launch,
    // the stop, the observer graph and every outcome asserted are the binaries' own.
    let settled = crate::harness::Rendezvous::failpoint();
    let cancelled = crate::harness::Rendezvous::failpoint();
    let listed = crate::harness::Rendezvous::failpoint();
    let mut start = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    start
        .env("ONEPIPELINE_TEST_OBSERVER_SETTLED_GATE", settled.address())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&driver_log).expect("the driver's log is made"));
    let mut stop = world.agentgraph_cmd(&["stop", "command-stop"]);
    stop.env(
        "ONEPIPELINE_TEST_STOP_OBSERVER_CANCELLED_GATE",
        cancelled.address(),
    )
    .env("ONEPIPELINE_TEST_STOP_LISTED_GATE", listed.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let mut owner = start.spawn().expect("the attached engine starts");
    world.until("the observer command provider to start", |_| {
        !judges_started(&judges).is_empty()
    });
    let first = judges_started(&judges);
    // The driver is this journey's child, so it is reaped here while the stop
    // watches it go, rather than leaving a zombie the stop would wait out.
    let reaped = std::thread::spawn(move || owner.wait());
    let answered = |_: &World| {
        let said = std::fs::read_to_string(&driver_log).unwrap_or_default();
        said.contains("no other is started")
            || (said.contains("started another observer graph")
                && judges_started(&judges).len() > first.len())
    };
    let stopped = std::thread::scope(|scope| {
        let stopping = scope.spawn(|| world.run_on(stop, "stop command-stop"));
        let at_the_cancel = cancelled.arrived();
        let watch = settled.arrived();
        match asked {
            RestartAsked::BetweenTheCancelAndTheSignal => {
                watch.release();
                world.until("the driver to answer the observer that settled", answered);
                at_the_cancel.release();
                listed.arrived().release();
            }
            RestartAsked::AfterTheSignalsListing => {
                at_the_cancel.release();
                let at_the_listing = listed.arrived();
                watch.release();
                world.until("the driver to answer the observer that settled", answered);
                at_the_listing.release();
            }
        }
        stopping.join().expect("the stop returns")
    });
    let started = judges_started(&judges);
    let judges_left = end_judges_surviving_the_stop(&judges);
    reaped
        .join()
        .expect("the engine reaper finishes")
        .expect("the stopped engine exits");
    stopped.exited(0);
    assert!(
        judges_left.is_empty(),
        "{asked:?}: observer command(s) {judges_left:?} of {started:?} survived five seconds after stop"
    );
    let said = std::fs::read_to_string(&driver_log).expect("the driver's log");
    assert!(
        !said.contains("started another observer graph"),
        "{asked:?}: the driver restarted an observer a stop had begun ending; judges {started:?}:\n{said}"
    );
    assert_eq!(
        started, first,
        "{asked:?}: a judge was started after the stop began"
    );
    let run_stopped = world.events_of("command-stop", "run-stopped");
    assert_eq!(
        run_stopped
            .last()
            .map(|stopped| stopped["payload"]["teardown"].clone()),
        Some(json!("signalled")),
        "{asked:?}: {run_stopped:?}"
    );
}

/// Before the stop held its run's observer restarts, a judge restarted here was
/// in the tree the stop signalled and ignored the signal, so the stop refused.
#[cfg(unix)]
#[test]
fn a_stop_ends_an_observer_restart_asked_between_its_cancel_and_its_signal() {
    a_stop_ends_an_observer_restart_asked(RestartAsked::BetweenTheCancelAndTheSignal);
}

/// Before the stop held its run's observer restarts, a judge restarted here was
/// in no tree the stop looked at, so the stop answered clean and left it running.
#[cfg(unix)]
#[test]
fn a_stop_ends_an_observer_restart_asked_after_its_signals_listing() {
    a_stop_ends_an_observer_restart_asked(RestartAsked::AfterTheSignalsListing);
}

/// A run whose observer's judge is a long-lived command, let settle `failing`
/// or not with no stop, on a driver that is `detached` or attached: once that
/// driver has exited, no judge any of its observers started is still running —
/// and another run's observer judge, on the same host and still watching its own
/// run, is left as it was.
///
/// The worker turn is held until both observers' judges are up, so the judge
/// is running before the run it watches settles rather than started late or
/// never. The gates are the double's own, released by the journey.
#[cfg(unix)]
fn a_settled_run_ends_its_observers_command_judge(failing: bool, detached: bool) {
    use crate::harness::process_ended;

    let (world, path, judges) = observed_by_a_command_judge(&format!(
        "observer-command-settles-{}-{}",
        if failing { "failed" } else { "done" },
        if detached { "detached" } else { "attached" }
    ));
    // The neighbour: a second run on the same host and the same graph store,
    // its observer's judge as long-lived as the first's, and its own worker
    // turn held on gates of its own so nothing this journey releases ends it.
    world.script("turn.gates", "Do work. turn\nDo neighbour. neighbour");
    if failing {
        world.script("harness.fail", "1");
    }
    let neighbour_path = world.plan(
        "neighbour",
        &plan_of("neighbour", vec![agent("neighbour", &[])]),
    );
    let mut neighbour = world
        .agentgraph_cmd(&[
            "start",
            &neighbour_path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the neighbour's attached engine starts");
    world.until("the neighbour's observer judge to start", |_| {
        !judges_started(&judges).is_empty()
    });
    let neighbours = judges_started(&judges);
    let mode = if detached { "--detach" } else { "--attach" };
    let mut start =
        world.agentgraph_cmd(&["start", &path, mode, "--dag-graph", &world.dag_graph()]);
    start
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut owner = start.spawn().expect("the engine starts");
    let driver = if detached {
        let announced = owner
            .wait_with_output()
            .expect("the detached launch announces its driver");
        let announced: Value = serde_json::from_slice(&announced.stdout)
            .expect("a detached launch announces its driver as JSON");
        let pid = announced["pid"]
            .as_u64()
            .expect("the announcement names a pid");
        u32::try_from(pid).expect("a pid fits")
    } else {
        let pid = owner.id();
        std::thread::spawn(move || owner.wait());
        pid
    };
    world.until("this run's observer judge to start", |_| {
        judges_started(&judges).len() > neighbours.len()
    });
    for gate in ["turn.go", "turn.settle"] {
        world.script(gate, "");
    }
    world.until("this run's driver to settle the run and exit", |world| {
        world.run_file("command-stop", "result.json").is_file() && process_ended(driver)
    });
    let ours: Vec<u32> = judges_started(&judges)
        .into_iter()
        .filter(|pid| !neighbours.contains(pid))
        .collect();
    let surviving: Vec<u32> = ours
        .iter()
        .copied()
        .filter(|pid| !process_ended(*pid))
        .collect();
    let neighbour_left = neighbours.iter().all(|pid| !process_ended(*pid));
    // Only what this journey's own runs started, and only by recorded pid: the
    // survivors here, and the neighbour through its own stop.
    for pid in &surviving {
        end_process(*pid);
    }
    let reaped = std::thread::spawn(move || neighbour.wait());
    let stopped = world.run_on_agentgraph(&["stop", "neighbour"]);
    let neighbour_judges_left = end_judges_surviving_the_stop(&judges);
    reaped
        .join()
        .expect("the neighbour's reaper finishes")
        .expect("the neighbour's engine exits");
    let state = if failing { "failed" } else { "done" };
    assert_eq!(
        world.run_json("command-stop", "result.json")["nodes"][0]["status"],
        state,
        "the run did not settle {state}:\n{}",
        world.dump()
    );
    assert!(
        surviving.is_empty(),
        "observer command judge(s) {surviving:?} of {ours:?} outlived the driver of a run \
         that settled {state}"
    );
    assert!(
        neighbour_left,
        "ending one run ended another run's observer judge {neighbours:?}"
    );
    stopped.exited(0);
    assert!(
        neighbour_judges_left.is_empty(),
        "the neighbour's stop left its judge(s) {neighbour_judges_left:?} running"
    );
}

/// Before a run's end waited for its observer graph to stop, a run that settled
/// on its own left its observer's command judge running, re-parented to init.
#[cfg(unix)]
#[test]
fn an_attached_run_that_settles_done_ends_its_observers_command_judge() {
    a_settled_run_ends_its_observers_command_judge(false, false);
}

#[cfg(unix)]
#[test]
fn an_attached_run_that_settles_failed_ends_its_observers_command_judge() {
    a_settled_run_ends_its_observers_command_judge(true, false);
}

/// The same for a detached run's driver, whose observer is a process of its own.
#[cfg(unix)]
#[test]
fn a_detached_run_that_settles_done_ends_its_observers_command_judge() {
    a_settled_run_ends_its_observers_command_judge(false, true);
}

#[cfg(unix)]
#[test]
fn a_detached_run_that_settles_failed_ends_its_observers_command_judge() {
    a_settled_run_ends_its_observers_command_judge(true, true);
}

/// An attached run whose observer's own cancel is delayed past the teardown
/// patience still has no judge of that observer running once its driver exits:
/// the driver ends what the graph started rather than leaving on the patience.
///
/// The delay is the relay's, held at its private ordering gate between being
/// asked to cancel and passing the ask on — the window a driver that exited on
/// its cancel alone lost the judge in. It is never released.
#[cfg(unix)]
#[test]
fn a_delayed_observer_teardown_still_ends_its_judge_before_the_driver_exits() {
    use crate::harness::process_ended;

    let (world, path, judges) = observed_by_a_command_judge("settled-delayed-observer");
    // llmlint: ignore-block[tests_mirror_real_usage] how late the relay passes
    // the cancel on is the property, and no user-facing input can place it. The
    // failpoint only orders the real binary's relay; the launch, the graph, the
    // judge and every outcome asserted are the binary's own.
    let relay = crate::harness::Rendezvous::failpoint();
    let mut start = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    start
        .env("ONEPIPELINE_TEST_RELAYED_CANCEL_GATE", relay.address())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let owner = start.spawn().expect("the attached engine starts");
    world.until("the observer command provider to start", |_| {
        !judges_started(&judges).is_empty()
    });
    for gate in ["turn.go", "turn.settle"] {
        world.script(gate, "");
    }
    let settled = std::thread::scope(|scope| {
        let exited = scope.spawn(|| owner.wait_with_output().expect("the attached engine exits"));
        let _delayed = relay.arrived();
        exited.join().expect("the engine's reaper finishes")
    });
    let started = judges_started(&judges);
    let surviving: Vec<u32> = started
        .iter()
        .copied()
        .filter(|pid| !process_ended(*pid))
        .collect();
    for pid in &surviving {
        end_process(*pid);
    }
    let said = String::from_utf8_lossy(&settled.stderr);
    assert_eq!(
        world.run_json("command-stop", "result.json")["state"],
        "complete",
        "{said}"
    );
    assert!(
        surviving.is_empty(),
        "observer command judge(s) {surviving:?} of {started:?} outlived a driver whose \
         observer teardown was delayed:\n{said}"
    );
    assert!(
        said.contains("the processes it started are ended"),
        "the teardown was not delayed past the patience, so nothing here waited it out:\n{said}"
    );
}

/// A settled run whose observer graph cannot be signalled — a file stands where
/// its signal directory belongs, so neither the driver nor the graph's own relay
/// can write its stop — still has no judge of that observer running once its
/// driver exits, and the driver says the cancel failed.
#[cfg(unix)]
#[test]
fn a_settled_runs_observer_that_cannot_be_signalled_still_has_its_judge_ended() {
    settled_unsignalled_observer(false);
}

/// Force the judge's PID to arrive before the driver's observer identity does.
#[cfg(unix)]
#[test]
fn an_unsignalled_observer_started_before_its_launch_record_still_has_its_judge_ended() {
    settled_unsignalled_observer(true);
}

#[cfg(unix)]
fn settled_unsignalled_observer(delay_record: bool) {
    use crate::harness::process_ended;

    let (world, path, judges) = observed_by_a_command_judge("settled-observer-unsignalled");
    let unrecorded = crate::harness::Rendezvous::failpoint();
    let mut start = world.agentgraph_cmd(&[
        "start",
        &path,
        "--attach",
        "--dag-graph",
        &world.dag_graph(),
    ]);
    // llmlint: ignore-block[tests_mirror_real_usage] Hold only the real driver's
    // launch-record write, forcing the CI interleaving without a timed sleep.
    if delay_record {
        start.env(
            "ONEPIPELINE_TEST_OBSERVER_UNRECORDED_GATE",
            unrecorded.address(),
        );
    }
    let owner = start
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the attached engine starts");
    let mut pending = delay_record.then(|| {
        unrecorded.arrived_within_a_step(&world, "the observer's launch record to be held")
    });
    world.until("the observer command provider to start", |_| {
        !judges_started(&judges).is_empty()
    });
    // A judge's PID does not fence the driver's later launch-record write.
    world.until("the observer run to be recorded", |world| {
        let recorded = world.run_json("command-stop", "launch.json")["graph_run"]
            .as_str()
            .is_some_and(|id| !id.is_empty());
        if let Some(held) = pending.take() {
            assert!(!recorded, "the held driver already recorded its graph ID");
            held.release();
        }
        recorded
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    let graph = world.run_json("command-stop", "launch.json")["graph_run"]
        .as_str()
        .expect("the observer has an ID")
        .to_owned();
    let root = world.graph_state().join(graph);
    let signals = root.join(oneagentgraph::run::SIGNAL_DIR);
    // llmlint: ignore-block[tests_mirror_real_usage] an observer store the
    // sibling cannot write its stop signal into is a host-filesystem failure no
    // verb manufactures. A real file is put where the real directory was; the
    // launch, the graph, the judge and the outcome are the binary's own.
    std::fs::remove_dir_all(&signals).expect("the signal directory is removed");
    std::fs::write(&signals, "not a directory").expect("the signal cannot be written");
    // llmlint: ignore-end[tests_mirror_real_usage]
    for gate in ["turn.go", "turn.settle"] {
        world.script(gate, "");
    }
    let settled = owner.wait_with_output().expect("the attached engine exits");
    let started = judges_started(&judges);
    let surviving: Vec<u32> = started
        .iter()
        .copied()
        .filter(|pid| !process_ended(*pid))
        .collect();
    for pid in &surviving {
        end_process(*pid);
    }
    let said = String::from_utf8_lossy(&settled.stderr);
    assert!(
        surviving.is_empty(),
        "observer command judge(s) {surviving:?} of {started:?} outlived the driver:\n{said}"
    );
    assert!(
        said.contains("cancel observer") && said.contains("ending its processes"),
        "the driver did not say its cancel failed:\n{said}"
    );
    assert_eq!(
        std::fs::read_to_string(&signals).expect("the file is still there"),
        "not a directory"
    );
}

/// A missing observer record cannot create a replacement graph directory or
/// prevent the engine's existing process-tree teardown.
#[cfg(unix)]
#[test]
fn stopping_with_a_missing_observer_record_does_not_recreate_it() {
    stop_with_observer_record_fault(true);
}

/// An unwritable signal directory is reported without preventing OS teardown.
#[cfg(unix)]
#[test]
fn stopping_with_an_observer_cancellation_error_reports_it_and_continues() {
    stop_with_observer_record_fault(false);
}

#[cfg(unix)]
fn stop_with_observer_record_fault(missing: bool) {
    let world = World::new(if missing {
        "stop-missing-observer-record"
    } else {
        "stop-observer-cancellation-error"
    });
    world.write_graphs();
    world.script("turn.hold", "hold");
    world.script("observer.wait", "hold");
    let run = "missing-observer";
    let path = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    let mut owner = world
        .agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the attached engine starts");
    world.until("the observer to take its turn", |world| {
        !world.observer_saw().is_empty()
    });
    world.until("the observer run to be recorded", |world| {
        world.run_json(run, "launch.json")["graph_run"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    });
    let graph = world.run_json(run, "launch.json")["graph_run"]
        .as_str()
        .expect("the observer has an ID")
        .to_owned();
    let root = world.graph_state().join(graph);
    let record = root.join(oneagentgraph::run::RECORD_FILE);
    let signals = root.join(oneagentgraph::run::SIGNAL_DIR);
    if missing {
        // llmlint: ignore[tests_mirror_real_usage] A lost persisted record is a host-filesystem failure, with no CLI verb that manufactures it. Remove the real file, then exercise only the public stop verb and assert that it leaves this unproven graph untouched.
        std::fs::remove_file(&record).expect("the observer record is absent");
    } else {
        // llmlint: ignore-block[tests_mirror_real_usage] Force a real OS write refusal in this world's own graph store, not a mocked cancellation result. A public verb cannot manufacture a non-directory where the producer's signal directory belongs; stop must still report this filesystem failure and end its processes.
        std::fs::remove_dir_all(&signals).expect("the world's signal directory is removed");
        std::fs::write(&signals, "not a directory").expect("cancellation cannot create its signal");
        // llmlint: ignore-end[tests_mirror_real_usage]
    }
    let reaped = std::thread::spawn(move || owner.wait());
    let stopped = world.run_on_agentgraph(&["stop", run]);
    stopped.exited(0);
    reaped
        .join()
        .expect("the reaper finishes")
        .expect("the engine ends");
    if missing {
        assert!(!record.exists(), "stop recreated the missing record");
        assert!(
            !signals.join("stop").exists(),
            "stop wrote a signal into an unproven graph"
        );
    } else {
        stopped
            .err_has("cancel observer")
            .err_has("continuing process-tree teardown");
        assert_eq!(std::fs::read_to_string(signals).unwrap(), "not a directory");
    }
}

/// A pre-turn command can be stuck before the member's cancellation loop is
/// running. Stop must bound its cooperative wait and continue tree teardown.
#[cfg(unix)]
#[test]
fn stopping_with_an_unresponsive_observer_bounds_the_cooperative_wait() {
    use crate::harness::process_ended;

    let world = World::new("stop-unresponsive-observer");
    world.write_graphs();
    world.script("turn.hold", "hold");
    let pid_file = world.root.join("pre-turn.pid");
    let script = world.root.join("pre-turn.sh");
    std::fs::write(
        &script,
        format!(
            "exec '{}' outlive-the-graph '{}'\n",
            crate::harness::double("fake-claude").display(),
            pid_file.display(),
        ),
    )
    .expect("the blocking pre-turn command is written");
    let mut graph: Value = onepipeline_testfakes::yaml::from_str(
        &std::fs::read_to_string(world.dag_graph()).expect("the observer graph exists"),
    )
    .expect("the observer graph parses");
    graph["version"] = json!(oneagentgraph::config::SCHEMA_VERSION);
    graph["members"]["monitor"]["pre_turn"] = json!([{
        "command": ["sh", script.to_str().expect("the command path is text")],
        "timeout": 120,
    }]);
    std::fs::write(
        world.dag_graph(),
        serde_json::to_string_pretty(&graph).unwrap(),
    )
    .expect("the observer declares its pre-turn command");
    let run = "unresponsive-observer";
    let path = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    let mut owner = world
        .agentgraph_cmd(&[
            "start",
            &path,
            "--attach",
            "--dag-graph",
            &world.dag_graph(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the attached engine starts");
    world.until("the pre-turn command to start", |_| pid_file.is_file());
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(!process_ended(pid), "the pre-turn command is held");
    let owner_pid = owner.id();
    let reaped = std::thread::spawn(move || owner.wait());
    let started = std::time::Instant::now();
    let stopped = world.run_on_agentgraph(&["stop", run]);
    let elapsed = started.elapsed();
    let owner_ended = process_ended(owner_pid);
    let provider_ended = process_ended(pid);
    // The command resists TERM to prove the fallback's partial-stop verdict;
    // clean up only the PID this command recorded before asserting the result.
    if !provider_ended {
        end_process(pid);
    }
    if !owner_ended {
        end_process(owner_pid);
    }
    reaped
        .join()
        .expect("the reaper finishes")
        .expect("the engine ends");
    stopped.exited(REFUSED).err_has("partly stopped");
    assert!(
        owner_ended,
        "the engine was not ended after the cooperative bound"
    );
    assert!(
        !provider_ended,
        "the pre-turn command did not hold past cancellation"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(25),
        "stop waited past its bounded fallback: {elapsed:?}"
    );
    let graph = world.run_json(run, "launch.json")["graph_run"]
        .as_str()
        .expect("the observer has an ID")
        .to_owned();
    assert!(
        world
            .graph_state()
            .join(graph)
            .join(oneagentgraph::run::SIGNAL_DIR)
            .join("stop")
            .is_file(),
        "stop never requested cooperative cancellation"
    );
}

/// Launch, adoption, cached summaries and grouping all expose the same opaque metadata.
#[test]
fn run_labels_survive_real_start_and_adopt() {
    use onepipeline::views::{Listing, Projects, RunSummary, SUMMARY_SCHEMA_VERSION};
    let world = World::new("launch-labels");
    world.write_graphs();
    let project = world.plan(
        "labelled",
        &plan_of(
            "labelled",
            vec![human("approve", &[]), agent("build", &["approve"])],
        ),
    );
    world
        .run_on_agentgraph(&[
            "start",
            &project,
            "--attach",
            "--label",
            "kind=spikes",
            "--group",
            "authoring:example",
        ])
        .exited(0);
    // The driver the paused launch handed its run to is ended, as a host going down
    // would end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended("labelled");
    let launch = world.run_json("labelled", "launch.json");
    assert_eq!(launch["labels"], json!({"kind":"spikes"}));
    assert_eq!(launch["group"], "authoring:example");
    world.run(&["attest", "labelled", "approve"]).exited(0);
    world
        .run_on_agentgraph(&["adopt", "labelled", "--attach"])
        .exited(0);
    let adopted = world.run_json("labelled", "launch.json");
    for key in ["labels", "group", "project_origin"] {
        assert_eq!(adopted[key], launch[key]);
    }
    assert!(
        world
            .turns()
            .iter()
            .any(|turn| turn.prompt.contains("Do build.")),
        "the real agent never ran"
    );
    let status = world.run(&["status", "labelled", "--json"]);
    status.exited(0);
    let reading: Value = serde_json::from_str(&status.stdout).unwrap();
    assert_eq!(reading["labels"], launch["labels"]);
    assert_eq!(reading["group"], launch["group"]);
    let paths = onepipeline::views::RunPaths::under(&world.runs, "labelled");
    let summary = RunSummary::of(&paths).unwrap();
    assert_eq!(summary.schema_version, SUMMARY_SCHEMA_VERSION);
    assert_eq!(SUMMARY_SCHEMA_VERSION, 11);
    assert_eq!(summary.labels["kind"], "spikes");
    assert_eq!(summary.group.as_deref(), Some("authoring:example"));
    let listing = Listing::of(&world.runs);
    assert_eq!(listing.summaries[0].labels, summary.labels);
    assert_eq!(listing.summaries[0].group, summary.group);
    let projects = Projects::of(&listing);
    assert_eq!(projects.groups[0].project, summary.group);
    assert_eq!(projects.groups[0].name.as_deref(), Some("example"));
    assert_eq!(projects.groups[0].runs[0].labels, summary.labels);
    assert_eq!(
        world.run_json("labelled", "summary.json")["labels"],
        launch["labels"]
    );
}

/// A real local plan-store copy groups beside an explicitly grouped planning run.
#[test]
fn run_labels_copy_origin_resolves_group_and_name() {
    use onepipeline::views::{Listing, Projects};
    let world = World::new("origin-labels");
    let authoring = world.store_apart("authoring");
    let newer = world.store_apart("newer");
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__AUTHORING__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__AUTHORING__CONFIG__ROOT",
            authoring.to_str().unwrap(),
        )
        .with_env("ONETASKGRAPH_SOURCES__NEWER__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__NEWER__CONFIG__ROOT",
            newer.to_str().unwrap(),
        );
    world.write_graphs();
    let copy = world.plan("copied", &plan_of("copied", vec![agent("build", &[])]));
    let file = world.store().join("projects/copied-board.md");
    let text = std::fs::read_to_string(&file).unwrap();
    for invalid in ["unqualified", "42"] {
        std::fs::write(
            &file,
            text.replacen(
                "metadata:",
                &format!("metadata:\n  onetaskgraph.origin: {invalid}"),
                1,
            ),
        )
        .unwrap();
        world
            .run_on_agentgraph(&["start", &copy, "--attach"])
            .exited(REFUSED)
            .err_has("onetaskgraph.origin");
        assert!(!world.run_file("copied", "launch.json").exists());
    }
    std::fs::write(&file, &text).unwrap();
    world.plan_in(&authoring, "example", &plan_of("copied", vec![]));
    world.copy_project_metadata("authoring:example-board", crate::harness::STORE_SOURCE);
    world
        .run_on_agentgraph(&["start", &copy, "--attach"])
        .exited(0);
    let launch = world.run_json("copied", "launch.json");
    assert_eq!(launch["project_origin"], "authoring:example-board");
    let newest = world.plan_in(
        &newer,
        "newest-copy",
        &plan_of("newest-copy", vec![agent("build", &[])]),
    );
    world.plan_in(&authoring, "example", &plan_of("newest-copy", vec![]));
    world.copy_project_metadata("authoring:example-board", "newer");
    let newest = newest.replacen(crate::harness::STORE_SOURCE, "newer", 1);
    world
        .run_on_agentgraph(&["start", &newest, "--attach"])
        .exited(0);
    // New activity on the earlier run must not rename a project after its newest launch.
    world
        .run_on_agentgraph(&["adopt", "copied", "--attach"])
        .exited(0);
    let planning = world.plan(
        "planning",
        &plan_of("planning", vec![human("approve", &[])]),
    );
    world
        .run(&[
            "start",
            &planning,
            "--attach",
            "--group",
            "authoring:example-board",
        ])
        .exited(0);
    let projects = Projects::of(&Listing::of(&world.runs));
    assert_eq!(projects.groups.len(), 1);
    assert_eq!(
        projects.groups[0].project.as_deref(),
        Some("authoring:example-board")
    );
    assert_eq!(projects.groups[0].name.as_deref(), Some("newest-copy"));
    assert_eq!(projects.groups[0].runs.len(), 3);
    let status = world.run(&["status", "copied", "--json"]);
    status.exited(0);
    assert_eq!(
        serde_json::from_str::<Value>(&status.stdout).unwrap()["group"],
        "authoring:example-board"
    );
    world
        .run_on_agentgraph(&["start", &copy, "--attach", "--group", "authoring:override"])
        .exited(0);
    let override_launch = world.run_json("copied-2", "launch.json");
    assert_eq!(override_launch["project_origin"], "authoring:example-board");
    assert_eq!(override_launch["group"], "authoring:override");
    assert_eq!(
        world.run(&["status", "copied-2", "--json"]).json()["group"],
        "authoring:override"
    );
    assert!(Projects::of(&Listing::of(&world.runs))
        .groups
        .iter()
        .any(|group| group.project.as_deref() == Some("authoring:override")));
}

/// Whole replacement removes only named launch keys, and explicit null suppresses inference.
#[test]
fn run_labels_overlay_replaces_and_selectively_removes_launch_values() {
    use onepipeline::views::{Listing, Projects};
    let world = World::new("overlay-labels");
    let project = world.plan("overlay", &plan_of("overlay", vec![human("approve", &[])]));
    world
        .run(&[
            "start",
            &project,
            "--attach",
            "--label",
            "kind=main",
            "--label",
            "owner=kept",
        ])
        .exited(0);
    let launch = std::fs::read(world.run_file("overlay", "launch.json")).unwrap();
    let journal = std::fs::read(world.run_file("overlay", "events.jsonl")).unwrap();
    let labelled = world.run(&[
        "label",
        "overlay",
        "--unlabel",
        "kind",
        "--label",
        "phase=design",
        "--no-group",
    ]);
    labelled.exited(0);
    let written = world.run_json("overlay", "labels.json");
    assert_eq!(
        labelled.stdout.lines().count(),
        1,
        "label must print one JSON line"
    );
    assert_eq!(
        labelled.json(),
        written,
        "label must state the whole overlay it wrote"
    );
    assert_eq!(written["set_by"]["session"], world.session);
    assert_eq!(
        written["set_by"]["launcher"],
        world.run_json("overlay", "launch.json")["launcher"]
    );
    let stamp = written["set_at"].as_str().unwrap();
    onepipeline::verbs::LabelTimestamp::try_from(stamp.to_owned()).unwrap();
    assert!(
        stamp
            >= world.run_json("overlay", "launch.json")["started_at"]
                .as_str()
                .unwrap()
    );
    let listing = Listing::of(&world.runs);
    assert_eq!(
        listing.summaries[0].labels,
        std::collections::BTreeMap::from([
            ("owner".into(), "kept".into()),
            ("phase".into(), "design".into())
        ])
    );
    assert_eq!(listing.summaries[0].group, None);
    assert_eq!(Projects::of(&listing).groups[0].project, None);
    let status = world.run(&["status", "overlay", "--json"]);
    status.exited(0);
    let status: Value = serde_json::from_str(&status.stdout).unwrap();
    assert_eq!(status["labels"], json!({"owner":"kept","phase":"design"}));
    assert!(status["group"].is_null());
    assert!(world.run_json("overlay", "labels.json")["group"].is_null());
    world.run(&["runs"]).exited(0).out_has("(no project)");
    world
        .run(&[
            "label",
            "overlay",
            "--label",
            "kind=spikes",
            "--unlabel",
            "kind",
            "--group",
            "authoring:example",
        ])
        .exited(0)
        .out_has("spikes");
    assert_eq!(
        Listing::of(&world.runs).summaries[0].labels,
        std::collections::BTreeMap::from([
            ("owner".into(), "kept".into()),
            ("kind".into(), "spikes".into())
        ])
    );
    world.run(&["label", "overlay"]).exited(0);
    let row = &Listing::of(&world.runs).summaries[0];
    assert_eq!(row.labels["kind"], "main");
    assert_eq!(row.group.as_deref(), Some(project.as_str()));
    assert!(!world
        .run_json("overlay", "labels.json")
        .as_object()
        .unwrap()
        .contains_key("group"));
    assert_eq!(
        std::fs::read(world.run_file("overlay", "launch.json")).unwrap(),
        launch
    );
    assert_eq!(
        std::fs::read(world.run_file("overlay", "events.jsonl")).unwrap(),
        journal
    );
}

/// Invalid and duplicate label keys fail before minting a run or replacing an overlay.
#[test]
fn run_labels_refuse_invalid_inputs_by_name() {
    let world = World::new("invalid-labels");
    let project = world.plan("invalid", &plan_of("invalid", vec![human("approve", &[])]));
    for label in [
        "Kind=spikes",
        "kind=",
        "kind=a\nb",
        "kind",
        "bad_key=x",
        "=x",
        "1kind=x",
        "kind=a\rb",
    ] {
        let key = label.split('=').next().unwrap();
        let expected = if key.is_empty() {
            "invalid label key ''"
        } else {
            key
        };
        world
            .run(&["start", &project, "--attach", "--label", label])
            .exited(REFUSED)
            .err_has(expected);
    }
    world
        .run(&[
            "start", &project, "--label", "kind=one", "--label", "kind=two",
        ])
        .exited(REFUSED)
        .err_has("kind");
    assert!(!world.run_file("invalid", "launch.json").exists());
    world
        .run(&["start", &project, "--group", "unqualified"])
        .exited(REFUSED)
        .err_has("unqualified");
    world.run(&["start", &project, "--attach"]).exited(0);
    let launch_bytes = std::fs::read(world.run_file("invalid", "launch.json")).unwrap();
    let launch = world.run_json("invalid", "launch.json");
    for (field, value, error) in [
        ("labels", json!({"Kind":"main"}), "Kind"),
        ("labels", json!({"kind":""}), "label value"),
        ("group", json!("unqualified"), "unqualified"),
        ("project_origin", json!("unqualified"), "unqualified"),
    ] {
        let mut corrupt = launch.clone();
        corrupt[field] = value;
        std::fs::write(
            world.run_file("invalid", "launch.json"),
            serde_json::to_vec(&corrupt).unwrap(),
        )
        .unwrap();
        world
            .run(&["status", "invalid", "--json"])
            .exited(REFUSED)
            .err_has(error);
    }
    std::fs::write(world.run_file("invalid", "launch.json"), launch_bytes).unwrap();
    for args in [
        vec!["--label", "kind="],
        vec!["--label", "kind=a", "--label", "kind=b"],
        vec!["--unlabel", "Kind"],
    ] {
        let mut command = vec!["label", "invalid"];
        command.extend(args);
        world.run(&command).exited(REFUSED).err_has("ind");
    }
    assert!(!world.run_file("invalid", "labels.json").exists());
    for label in [
        format!("{}=x", "k".repeat(33)),
        format!("kind={}", "x".repeat(256)),
    ] {
        world
            .run(&["label", "invalid", "--label", &label])
            .exited(REFUSED)
            .err_has(label.split('=').next().unwrap());
    }
    world
        .run(&["label", "invalid", "--group", "unqualified"])
        .exited(REFUSED)
        .err_has("unqualified");
    world
        .run(&[
            "label",
            "invalid",
            "--group",
            "authoring:example",
            "--no-group",
        ])
        .exited(REFUSED)
        .err_has("cannot be used");
    let boundary_key = "k".repeat(32);
    world
        .run(&[
            "label",
            "invalid",
            "--label",
            &format!("{boundary_key}=valid"),
        ])
        .exited(0);
    assert_eq!(
        world.run(&["status", "invalid", "--json"]).json()["labels"][&boundary_key],
        "valid"
    );
    let unicode = "é".repeat(255);
    world
        .run(&["label", "invalid", "--label", &format!("kind={unicode}")])
        .exited(0);
    assert_eq!(
        world.run(&["status", "invalid", "--json"]).json()["labels"]["kind"],
        unicode
    );
    let overlay = world.run_json("invalid", "labels.json");
    // A value past the 64-character rule is written at the version that holds it.
    assert_eq!(overlay["schema_version"], 2);
    for (field, value, error) in [
        (
            "schema_version",
            json!(3),
            "unsupported labels schema_version 3: this build reads 2 and 1",
        ),
        (
            "schema_version",
            json!(1),
            "labels schema_version 1 holds label values of 1 to 64 characters",
        ),
        ("labels", json!({"Kind":"spikes"}), "Kind"),
        ("labels", json!({"kind":""}), "label value"),
        ("group", json!("unqualified"), "unqualified"),
        ("set_at", json!("not-a-time"), "set_at"),
        ("unknown", json!(true), "unknown field"),
    ] {
        let mut corrupt = overlay.clone();
        corrupt[field] = value;
        std::fs::write(
            world.run_file("invalid", "labels.json"),
            serde_json::to_vec(&corrupt).unwrap(),
        )
        .unwrap();
        world
            .run(&["status", "invalid", "--json"])
            .exited(REFUSED)
            .err_has(error);
    }
    std::fs::write(world.run_file("invalid", "labels.json"), "{").unwrap();
    world
        .run(&["status", "invalid", "--json"])
        .exited(REFUSED)
        .err_has("labels.json");
    // Replacement is also recovery: the label verb does not depend on the old overlay reading.
    world
        .run(&["label", "invalid", "--label", "kind=recovered"])
        .exited(0);
    assert_eq!(
        world.run(&["status", "invalid", "--json"]).json()["labels"]["kind"],
        "recovered"
    );
}

/// A run launched for another names its parent by label whatever the parent's id length:
/// a parent minted from a long plan title, and an id as long as any the engine can mint.
#[test]
fn a_child_run_labels_a_parent_whose_id_is_as_long_as_any_minted() {
    let world = World::new("parent-labels");
    // A plan title of the length the host mints from today, punctuation and all.
    let title = "Briefs separate the user's exact words from manager guidance, \
                 and task reviewers read sibling tasks";
    let parent_project = world.plan("briefs", &plan_of(title, vec![human("approve", &[])]));
    world.run(&["start", &parent_project, "--attach"]).exited(0);
    let long = "Briefs-separate-the-user-s-exact-words-from-manager-guidance--\
                and-task-reviewers-read-sibling-tasks"
        .to_owned();
    assert!(
        world.run_file(&long, "launch.json").is_file(),
        "the parent's minted id"
    );
    assert_eq!(long.chars().count(), 99);
    let longest = "r".repeat(255);
    for (child, parent) in [("child-of-long", &long), ("child-of-longest", &longest)] {
        let project = world.plan(child, &plan_of(child, vec![human("approve", &[])]));
        world
            .run(&[
                "start",
                &project,
                "--attach",
                "--label",
                &format!("parent={parent}"),
            ])
            .exited(0);
        assert_eq!(
            world.run_json(child, "launch.json")["labels"],
            json!({"parent": parent})
        );
        assert_eq!(
            world.run(&["status", child, "--json"]).json()["labels"],
            json!({"parent": parent})
        );
        world
            .run(&["label", child, "--label", &format!("parent={parent}")])
            .exited(0);
        let written = std::fs::read_to_string(world.run_file(child, "labels.json")).unwrap();
        assert!(
            written.contains(&format!("\"parent\": \"{parent}\"")),
            "labels.json holds the value byte for byte: {written}"
        );
        assert_eq!(world.run_json(child, "labels.json")["schema_version"], 2);
        assert_eq!(
            world.run(&["status", child, "--json"]).json()["labels"]["parent"],
            parent.as_str()
        );
    }
}

/// A run's `summary.json` is written at the lowest version that holds its labels — 11 while
/// every value fits the 64-character rule, so a build reading 11 alone still reads it, and 12
/// once one is longer, which such a build refuses by number and folds — and `runs` reads both
/// as they stand rather than folding either again.
#[test]
fn a_run_summary_is_written_at_the_version_its_labels_need_and_read_at_either() {
    let world = World::new("summary-versions");
    let longest = "r".repeat(255);
    let fits = "p".repeat(64);
    for (run, parent, version) in [("fits", &fits, 11), ("outgrows", &longest, 12)] {
        let project = world.plan(run, &plan_of(run, vec![human("approve", &[])]));
        world
            .run(&[
                "start",
                &project,
                "--attach",
                "--label",
                &format!("parent={parent}"),
            ])
            .exited(0);
        // The first listing brings each run's summary current with its journal.
        world.run(&["runs", "--flat"]).exited(0);
        let path = world.run_file(run, "summary.json");
        let written = std::fs::read_to_string(&path).unwrap();
        let summary: Value = serde_json::from_str(&written).unwrap();
        assert_eq!(summary["schema_version"], version, "{run}");
        assert!(
            written.contains(&format!("\"parent\": \"{parent}\"")),
            "summary.json holds the value byte for byte: {written}"
        );
        // A document this build refused would be folded and written again; one it read is
        // served as it stands, so its bytes and its modification time are both untouched.
        let past = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(past)
            .unwrap();
        let listed = world.run(&["runs", "--flat"]);
        listed.exited(0);
        assert!(listed.stdout.contains(run), "{}", listed.stdout);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "{run}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            past,
            "`runs` folded the version-{version} summary rather than reading it"
        );
        assert_eq!(
            world.run(&["status", run, "--json"]).json()["labels"],
            json!({"parent": parent})
        );
    }
}

/// The recorded pre-label run, planted under a fresh runs root: a real `launch.json` a
/// released build wrote, which declares no version, with the plan and journal beside it.
fn planted_recorded_run(world: &World) -> (&'static str, std::path::PathBuf) {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recorded/run-root/run-labels/ended");
    let run = "nx-heal-removal-revise";
    let dir = world.runs.join(run);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["launch.json", "plan.json", "events.jsonl"] {
        std::fs::copy(fixtures.join(file), dir.join(file)).unwrap();
    }
    (run, dir)
}

/// A golden record, read off `tests/golden`.
fn golden(path: std::path::PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// Each golden these tests read, named whole so the suite that compiles them lists it.
const LAUNCH_V2: &str = "tests/golden/launch-v2.json";
const SUMMARY_V11: &str = "tests/golden/run-summary-v11.json";
const SUMMARY_V12: &str = "tests/golden/run-summary-v12.json";
const SUMMARY_V13: &str = "tests/golden/run-summary-v13.json";

/// `launch.json` declares the version its labels need: none — version 1, the shape every
/// earlier release wrote — while every value fits 64 characters, and 2 once one is longer.
/// A legacy record and the version-2 golden both read through the binary unchanged, and a
/// version this build does not read is refused at the read, naming the two it does.
#[test]
fn a_launch_record_declares_the_version_its_labels_need_and_an_unsupported_one_is_refused() {
    let world = World::new("launch-versions");
    for (run, parent, version) in [
        ("fits", "p".repeat(64), Value::Null),
        ("outgrows", "r".repeat(255), json!(2)),
    ] {
        let project = world.plan(run, &plan_of(run, vec![human("approve", &[])]));
        world
            .run(&[
                "start",
                &project,
                "--attach",
                "--label",
                &format!("parent={parent}"),
            ])
            .exited(0);
        let launch = world.run_json(run, "launch.json");
        assert_eq!(launch["schema_version"], version, "{run}");
        assert_eq!(launch["labels"], json!({"parent": parent}));
        assert_eq!(
            world.run(&["status", run, "--json"]).json()["labels"],
            json!({"parent": parent})
        );
    }

    // A legacy record, as a released build wrote it: no version, read unchanged.
    let (run, dir) = planted_recorded_run(&world);
    let legacy = std::fs::read(dir.join("launch.json")).unwrap();
    assert!(!String::from_utf8_lossy(&legacy).contains("schema_version"));
    world.run(&["status", run, "--json"]).exited(0);
    assert_eq!(std::fs::read(dir.join("launch.json")).unwrap(), legacy);

    // The version-2 golden, read unchanged and its long label served byte for byte.
    let v2 = golden(crate::harness::repo_file(LAUNCH_V2));
    std::fs::write(dir.join("launch.json"), &v2).unwrap();
    let status = world.run(&["status", run, "--json"]);
    status.exited(0);
    let golden_v2: Value = serde_json::from_str(&v2).unwrap();
    assert_eq!(status.json()["labels"], golden_v2["labels"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("launch.json")).unwrap(),
        v2
    );

    // A version this build never wrote is refused rather than read as one it did.
    let mut ahead = golden_v2.clone();
    ahead["schema_version"] = json!(3);
    std::fs::write(dir.join("launch.json"), ahead.to_string()).unwrap();
    let refused = world.run(&["status", run, "--json"]);
    assert_ne!(refused.code, 0, "{}", refused.stdout);
    refused.err_has("unsupported launch schema_version 3: this build reads 2 and 1");
}

/// The summary goldens at 11, 12 and 13, current for a real run's journal, are each served
/// by `runs` as they stand; one at a version this build does not read is folded again.
#[test]
fn summary_goldens_at_every_read_version_are_read_by_runs_and_an_unsupported_one_is_folded() {
    let world = World::new("summary-goldens");
    let (run, dir) = planted_recorded_run(&world);
    let journal = std::fs::metadata(dir.join("events.jsonl")).unwrap();
    let mtime_ms = u64::try_from(
        journal
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let path = dir.join("summary.json");
    let past = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    // Planted as current for this run: the golden's own fields, with its run and its
    // journal stamp made this run's — what the writer would have stamped it with.
    let plant = |document: &Value| {
        let mut current = document.clone();
        current["run_id"] = json!(run);
        current["journal_len"] = json!(journal.len());
        current["journal_mtime_ms"] = json!(mtime_ms);
        let text = serde_json::to_string_pretty(&current).unwrap();
        // With what the writer leaves beside it, of the same journal: a summary alone is one
        // an older build wrote, which is folded once.
        let aim = json!({
            "schema": 1, "journal_len": journal.len(), "journal_mtime_ms": mtime_ms,
            "goal": "Golden", "repositories": [],
        });
        std::fs::write(dir.join("aim.json"), aim.to_string()).unwrap();
        std::fs::write(&path, &text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(past)
            .unwrap();
        text
    };
    let v11 = golden(crate::harness::repo_file(SUMMARY_V11));
    let v12 = golden(crate::harness::repo_file(SUMMARY_V12));
    let v13 = golden(crate::harness::repo_file(SUMMARY_V13));
    for (text, version) in [(&v11, 11), (&v12, 12), (&v13, 13)] {
        let document: Value = serde_json::from_str(text).unwrap();
        assert_eq!(document["schema_version"], version);
        let text = plant(&document);
        let listed = world.run(&["runs", "--flat"]);
        listed.exited(0);
        assert!(listed.stdout.contains(run), "{}", listed.stdout);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text,
            "the version-{version} golden"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            past,
            "`runs` folded the version-{version} golden rather than reading it"
        );
    }

    let mut ahead: Value = serde_json::from_str(&v13).unwrap();
    ahead["schema_version"] = json!(14);
    plant(&ahead);
    world.run(&["runs", "--flat"]).exited(0);
    let folded: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        folded["schema_version"], 11,
        "a version-14 summary was served rather than refused and folded"
    );
    assert_eq!(
        folded["labels"],
        json!({}),
        "the fold reads the run's own launch"
    );
}

/// A label value one character past the longest run id, or on two lines, is refused
/// naming the bound, at launch and by the label verb alike, before anything is written.
#[test]
fn a_label_value_past_the_longest_run_id_or_on_two_lines_is_refused_naming_the_bound() {
    let world = World::new("parent-label-bound");
    let project = world.plan("bounded", &plan_of("bounded", vec![human("approve", &[])]));
    let refusal = "label value must be one line of 1 to 255 characters";
    for value in [
        "r".repeat(256),
        format!("{}\n{}", "r".repeat(10), "r".repeat(10)),
    ] {
        world
            .run(&[
                "start",
                &project,
                "--attach",
                "--label",
                &format!("parent={value}"),
            ])
            .exited(REFUSED)
            .err_has(refusal);
    }
    assert!(!world.run_file("bounded", "launch.json").exists());
    world.run(&["start", &project, "--attach"]).exited(0);
    for value in ["r".repeat(256), "one\ntwo".to_owned()] {
        world
            .run(&["label", "bounded", "--label", &format!("parent={value}")])
            .exited(REFUSED)
            .err_has(refusal);
    }
    assert!(!world.run_file("bounded", "labels.json").exists());
}

/// An overlay is written at the lowest version that holds it, and each round-trips through
/// the binary: 1 while every value fits the 64-character rule, so a release reading only 1
/// still reads it, and 2 once a value is longer.
#[test]
fn a_labels_overlay_is_written_at_the_version_its_values_need_and_round_trips() {
    let world = World::new("overlay-versions");
    let project = world.plan(
        "versioned",
        &plan_of("versioned", vec![human("approve", &[])]),
    );
    world.run(&["start", &project, "--attach"]).exited(0);
    let at_v1_bound = "p".repeat(64);
    let past_it = "é".repeat(65);
    for (value, version) in [(&at_v1_bound, 1), (&past_it, 2), (&at_v1_bound, 1)] {
        world
            .run(&["label", "versioned", "--label", &format!("parent={value}")])
            .exited(0);
        let overlay = world.run_json("versioned", "labels.json");
        assert_eq!(overlay["schema_version"], version, "{value}");
        assert_eq!(overlay["labels"], json!({"parent": value}));
        let before = std::fs::read(world.run_file("versioned", "labels.json")).unwrap();
        assert_eq!(
            world.run(&["status", "versioned", "--json"]).json()["labels"],
            json!({"parent": value})
        );
        assert_eq!(
            std::fs::read(world.run_file("versioned", "labels.json")).unwrap(),
            before,
            "reading the overlay rewrote it"
        );
    }
}

/// The checked-in version-2 overlay, written by this build's `label` verb, reads unchanged.
#[test]
fn a_labels_overlay_at_schema_version_2_reads_unchanged() {
    let world = World::new("recorded-overlay-v2");
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recorded/run-root/run-labels");
    let run = "nx-heal-removal-revise";
    let dir = world.runs.join(run);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["launch.json", "plan.json", "events.jsonl", "summary.json"] {
        std::fs::copy(fixtures.join("ended").join(file), dir.join(file)).unwrap();
    }
    let recorded = fixtures.join("overlay-v2/labels.json");
    std::fs::copy(&recorded, dir.join("labels.json")).unwrap();
    let overlay: Value =
        serde_json::from_str(&std::fs::read_to_string(&recorded).unwrap()).unwrap();
    assert_eq!(overlay["schema_version"], 2);
    assert_eq!(
        overlay["labels"]["parent"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        255
    );
    let status = world.run(&["status", run, "--json"]);
    status.exited(0);
    assert_eq!(status.json()["labels"], overlay["labels"]);
    assert_eq!(status.json()["group"], overlay["group"]);
    assert_eq!(
        std::fs::read(dir.join("labels.json")).unwrap(),
        std::fs::read(&recorded).unwrap(),
        "reading the overlay rewrote it"
    );
}

/// A `labels.json` the 0.121.0 release wrote under the 64-character rule reads unchanged.
#[test]
fn a_labels_overlay_written_under_the_64_character_rule_reads_unchanged() {
    let world = World::new("recorded-overlay");
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recorded/run-root/run-labels");
    let run = "nx-heal-removal-revise";
    let dir = world.runs.join(run);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["launch.json", "plan.json", "events.jsonl", "summary.json"] {
        std::fs::copy(fixtures.join("ended").join(file), dir.join(file)).unwrap();
    }
    let recorded = fixtures.join("overlay-0.121/labels.json");
    std::fs::copy(&recorded, dir.join("labels.json")).unwrap();
    let status = world.run(&["status", run, "--json"]);
    status.exited(0);
    let overlay: Value =
        serde_json::from_str(&std::fs::read_to_string(&recorded).unwrap()).unwrap();
    assert_eq!(status.json()["labels"], overlay["labels"]);
    assert_eq!(status.json()["group"], overlay["group"]);
    assert_eq!(
        overlay["labels"]["parent"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        64
    );
    assert_eq!(
        overlay["labels"]["title"].as_str().unwrap().chars().count(),
        64
    );
    assert_eq!(
        std::fs::read(dir.join("labels.json")).unwrap(),
        std::fs::read(&recorded).unwrap(),
        "reading the overlay rewrote it"
    );
}

/// Real pre-label host records remain readable and the label verb never edits their history.
#[test]
fn run_labels_recorded_host_runs_and_force_authorization() {
    use onepipeline::views::{Listing, Projects};
    let world = World::new("recorded-labels");
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recorded/run-root/run-labels");
    for (fixture, run) in [
        ("ended", "nx-heal-removal-revise"),
        ("driven", "dag-ui-project-centric"),
    ] {
        let dir = world.runs.join(run);
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["launch.json", "plan.json", "events.jsonl", "summary.json"] {
            std::fs::copy(fixtures.join(fixture).join(file), dir.join(file)).unwrap();
        }
    }
    let ended = "nx-heal-removal-revise";
    let original = world.run_json(ended, "launch.json");
    assert!(original.get("labels").is_none());
    let listing = Listing::of(&world.runs);
    let old = listing
        .summaries
        .iter()
        .find(|row| row.run_id == ended)
        .unwrap();
    assert!(old.labels.is_empty());
    assert_eq!(old.group.as_deref(), original["project"].as_str());
    let launch = std::fs::read(world.run_file(ended, "launch.json")).unwrap();
    let journal = std::fs::read(world.run_file(ended, "events.jsonl")).unwrap();
    world
        .run(&[
            "label",
            ended,
            "--label",
            "kind=spikes",
            "--group",
            "authoring:example",
        ])
        .exited(0);
    world.run(&["runs"]).exited(0).out_has("authoring:example");
    let status = world.run(&["status", ended, "--json"]);
    status.exited(0);
    assert_eq!(status.json()["labels"], json!({"kind":"spikes"}));
    assert_eq!(status.json()["group"], "authoring:example");
    let projects = Projects::of(&Listing::of(&world.runs));
    let group = projects
        .groups
        .iter()
        .find(|g| g.project.as_deref() == Some("authoring:example"))
        .unwrap();
    assert_eq!(group.runs[0].labels["kind"], "spikes");
    world
        .run(&["label", ended, "--unlabel", "kind", "--no-group"])
        .exited(0);
    let status = world.run(&["status", ended, "--json"]);
    status.exited(0);
    assert_eq!(status.json()["labels"], json!({}));
    assert!(status.json()["group"].is_null());
    assert_eq!(
        std::fs::read(world.run_file(ended, "launch.json")).unwrap(),
        launch
    );
    assert_eq!(
        std::fs::read(world.run_file(ended, "events.jsonl")).unwrap(),
        journal
    );

    // Replay the captured active claim with a driver this test owns. No dependency on
    // the original host process staying alive, and no signal ever reaches that process.
    let meeting = world.rendezvous("build");
    let project = world.plan("claim", &plan_of("claim", vec![agent("build", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    let arrival = meeting.arrived();
    let status = world.run(&["status", "claim", "--json"]);
    status.exited(0);
    assert_eq!(status.json()["driven"], true);
    world
        .run(&["label", "claim", "--label", "kind=owned"])
        .exited(0);
    let foreign = world.as_session("other-session");
    foreign
        .run(&["label", "claim", "--label", "kind=foreign"])
        .exited(REFUSED)
        .err_has("belongs to");
    foreign
        .run(&["label", "claim", "--label", "kind=forced", "--force"])
        .exited(0);
    assert_eq!(
        world.run_json("claim", "labels.json")["set_by"]["session"],
        "other-session"
    );
    assert_eq!(
        world.run(&["status", "claim", "--json"]).json()["labels"]["kind"],
        "forced"
    );
    let claim = world.run_json("claim", "launch.json");
    let driven = "dag-ui-project-centric";
    let mut recorded = world.run_json(driven, "launch.json");
    // llmlint: ignore[tests_mirror_real_usage] this is a captured external launch record, whose original process claim cannot remain live on another host; only its kernel-specific pid/host/start are rebound to the real driver this test just started and holds. The replay neither touches the original host process nor executes the recorded graph, and the separate real-start ownership assertions above prove same-owner success, foreign refusal and forced success without editing any claim.
    for key in ["pid", "host", "started"] {
        recorded[key] = claim[key].clone();
    }
    // llmlint: ignore[tests_mirror_real_usage] this persists only the captured fixture's pid/host/start transplant above so its foreign ownership can be replayed against a real held driver on this host. The original host process and recorded graph are never run or touched; the preceding real-start journey separately proves ownership refusal and force authorization without rewriting a claim.
    std::fs::write(
        world.run_file(driven, "launch.json"),
        serde_json::to_vec(&recorded).unwrap(),
    )
    .unwrap();
    let before = std::fs::read(world.run_file(driven, "launch.json")).unwrap();
    let journal = std::fs::read(world.run_file(driven, "events.jsonl")).unwrap();
    world
        .run(&["label", driven, "--label", "kind=main"])
        .exited(REFUSED)
        .err_has("belongs to");
    assert!(!world.run_file(driven, "labels.json").exists());
    world
        .run(&["label", driven, "--label", "kind=main", "--force"])
        .exited(0);
    assert_eq!(
        world.run(&["status", driven, "--json"]).json()["labels"],
        json!({"kind":"main"})
    );
    assert_eq!(
        std::fs::read(world.run_file(driven, "launch.json")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(world.run_file(driven, "events.jsonl")).unwrap(),
        journal
    );
    arrival.release();
    world.until("the test's own driver to finish", |world| {
        world.run_file("claim", "result.json").is_file()
    });
}

/// Foreign-host exit evidence permits labelling only after the matching lock is released.
#[test]
fn run_labels_foreign_exit_requires_released_ownership() {
    let world = World::new("labels-foreign-exit");
    let run = "nx-heal-removal-revise";
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recorded/run-root/run-labels/ended");
    let dir = world.runs.join(run);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["launch.json", "plan.json", "events.jsonl", "summary.json"] {
        std::fs::copy(fixture.join(file), dir.join(file)).unwrap();
    }
    let launch = world.run_json(run, "launch.json");
    let foreign_host = format!("reader-{}", launch["host"].as_str().unwrap());
    let on_foreign_host = |args: &[&str]| {
        let mut command = world.cmd(args);
        command.env("HOSTNAME", &foreign_host);
        world.run_on(command, &args.join(" "))
    };
    // llmlint: ignore-block[tests_mirror_real_usage] captured run directories may include an ownership lock. Replaying that external lock state proves that driver-exited alone cannot authorize a label while the same claim still owns the run; no recorded process is signalled or graph executed, and a separate real-start release-gate journey proves the live ordering.
    std::fs::write(
        dir.join("owner.lock"),
        serde_json::to_vec(&json!({
            "host": launch["host"], "pid": launch["pid"], "started": launch["started"],
            "acquired_at": launch["started_at"], "verb": "drive-run"
        }))
        .unwrap(),
    )
    .unwrap();
    // llmlint: ignore-end[tests_mirror_real_usage]
    let before_launch = std::fs::read(dir.join("launch.json")).unwrap();
    let before_journal = std::fs::read(dir.join("events.jsonl")).unwrap();
    on_foreign_host(&["label", run, "--label", "kind=spikes"])
        .exited(REFUSED)
        .err_has("belongs to");
    assert!(!dir.join("labels.json").exists());
    // llmlint: ignore[tests_mirror_real_usage] this releases only the replayed external lock above, never a live driver's lock. The recorded graph must not execute; the separate real-start release-gate journey proves that a real driver holds the same protection until its own release.
    std::fs::remove_file(dir.join("owner.lock")).unwrap();
    on_foreign_host(&["label", run, "--label", "kind=spikes"]).exited(0);
    let reading = on_foreign_host(&["status", run, "--json"]);
    reading.exited(0);
    assert_eq!(reading.json()["labels"]["kind"], "spikes");
    assert_eq!(
        std::fs::read(dir.join("launch.json")).unwrap(),
        before_launch
    );
    assert_eq!(
        std::fs::read(dir.join("events.jsonl")).unwrap(),
        before_journal
    );
}
