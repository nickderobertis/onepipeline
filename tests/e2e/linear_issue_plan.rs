//! A plan kept in one Linear issue, launched like any other plan: a `linear` source configured
//! `plans: issue` reads the plan from the issue `start` names, its tasks from that issue's
//! sub-issues, and a sub-issue titled `DESIGN: …` as a document of the plan rather than a task.
//! The run writes each settlement, the change a task published and the plan's own status back
//! to those issues through the Linear plugin the engine links.
//!
//! Linear is `tests/e2e/linear_loopback.rs`, holding plans as issues
//! (`Linear::hold_plans_as_issues`).

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// Linear is the loopback endpoint beside this file — real HTTP on a real socket, reached by the
// real Linear plugin — because an offline check may not reach the hosted API. `harness.rs`
// carries the same suppression and the full rationale.

use serde_json::{json, Value};

use crate::harness::World;
use crate::linear_loopback::{described, metadata_of, Linear, Operation};
use crate::linear_writeback::{
    configuration, from_the_launch_directory, KEY_ENV, SETTLEMENT, SOURCE, STATES, STATUSES,
};

/// The plan's name: its issue's title, and the name its run takes.
const NAME: &str = "issue-plan";

/// The task that publishes a change, and the one beside it that publishes none.
const SHIP: &str = "ship";
const FOLLOW: &str = "follow";

/// The title of the plan's design document, as its sub-issue spells it.
const DESIGN: &str = "DESIGN: The approach";

/// The metadata key a published task's change is written under.
const CHANGE_URL: &str = "onepipeline.change_url";

/// One task's sub-issue text: its What, Why and criteria.
fn task_text(id: &str) -> String {
    format!(
        "## What\nShip {id}.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- {id} is done."
    )
}

/// A plan held as one issue in the loopback Linear — its tasks two sub-issues, `ship` publishing
/// a change of the world's repository and `follow` beside it publishing none, and a design
/// document beside them as a third — launched from a directory configuring that Linear with
/// `plans: issue`, and run to settlement. A task's and the plan's statuses on Linear follow the
/// run, `ship`'s issue carries the change it published, and the document is never dispatched.
#[test]
fn a_plan_kept_in_one_linear_issue_launches_runs_and_settles_there() {
    let world = World::new(NAME).with_env(KEY_ENV, "a-loopback-key");
    // A change left open for a person, so `ship` settles with a change a reviewer opens.
    world.repository("change-open", &[]);
    world.script(&format!("{SHIP}.work"), "the worker wrote this\n");

    let linear = Linear::serve(STATES, STATUSES, "the Linear project", "", "Planned");
    linear.hold_plans_as_issues();
    let plan = linear.file(
        NAME,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {NAME}")},
            }),
        ),
        "Todo",
    );
    let ship = linear.file_under(
        &plan,
        &format!("feat: ship {SHIP}"),
        &described(
            &task_text(SHIP),
            &json!({
                "onepipeline.id": SHIP,
                "onepipeline.persona": "engineer",
                "onepipeline.repo": "service",
            }),
        ),
        "Todo",
    );
    let follow = linear.file_under(
        &plan,
        &format!("chore: {FOLLOW}"),
        &described(
            &task_text(FOLLOW),
            &json!({
                "onepipeline.id": FOLLOW,
                "onepipeline.persona": "engineer",
            }),
        ),
        "Todo",
    );
    // A document of the plan: titled as one, and carrying a node's id and persona, so a reader
    // that took it for a task would have a node to dispatch.
    let design_text = described(
        "## Approach\nShip it in two steps.",
        &json!({"onepipeline.id": "design", "onepipeline.persona": "engineer"}),
    );
    let design = linear.file_under(&plan, DESIGN, &design_text, "Todo");
    let design_held = linear.description_of(&design);

    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!("{}      plans: issue\n", configuration(&linear)),
    )
    .expect("the launch directory's store configuration");
    let project = format!("{SOURCE}:{plan}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    world.run_on(start, "start --detach").exited(0);

    world.until("the run to settle", |world| {
        world.run_file(NAME, "result.json").is_file()
    });
    let result = world.run_json(NAME, "result.json");
    let nodes = result["nodes"].as_array().expect("the result's nodes");
    let ids: Vec<&str> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert_eq!(ids, [SHIP, FOLLOW], "the run's nodes: {result}");
    for node in nodes {
        assert_eq!(node["status"], "done", "{result}");
    }
    let published = nodes[0]["change_url"]
        .as_str()
        .unwrap_or_else(|| panic!("{SHIP} published no change: {result}"))
        .to_owned();
    assert!(published.contains("/pull/"), "{published}");
    let dispatched: Vec<String> = world
        .events_of(NAME, "node-dispatched")
        .iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
        .collect();
    assert!(
        dispatched.iter().any(|node| node == SHIP) && dispatched.iter().any(|node| node == FOLLOW),
        "a task was never dispatched: {dispatched:?}"
    );
    assert!(
        !dispatched.iter().any(|node| node == "design"),
        "the design document was dispatched as a node: {dispatched:?}"
    );

    // Every settlement, the change `ship` published and the plan's own end reach their issues.
    let settled = |issue: &str| {
        linear.state_of(issue) == "Done"
            && metadata_of(&linear.description_of(issue))
                .get(SETTLEMENT)
                .is_some_and(|settlement| settlement["status"] == "done")
    };
    world.until("the settlements and the plan's end to reach Linear", |_| {
        settled(&ship) && settled(&follow) && linear.state_of(&plan) == "Done"
    });
    assert_eq!(
        metadata_of(&linear.description_of(&ship))[CHANGE_URL],
        Value::String(published.clone()),
        "{SHIP}'s issue does not carry the change it published"
    );
    assert!(
        metadata_of(&linear.description_of(&follow))
            .get(CHANGE_URL)
            .is_none_or(Value::is_null),
        "{FOLLOW} published nothing and its issue names a change"
    );
    // Each task stays a sub-issue of the plan, and the document is as it was filed: no write
    // of the run named it.
    for issue in [&ship, &follow, &design] {
        assert_eq!(linear.parent_of(issue).as_deref(), Some(plan.as_str()));
    }
    assert_eq!(linear.state_of(&design), "Todo");
    assert_eq!(linear.description_of(&design), design_held);
    let wrote_design: Vec<Operation> = linear
        .log()
        .iter()
        .filter(|request| request.operation.writes() && request.variables["id"] == design)
        .map(|request| request.operation)
        .collect();
    assert!(
        wrote_design.is_empty(),
        "the run wrote the design document: {wrote_design:?}"
    );
}
