//! A plan kept in one Linear issue, launched like any other plan: a `linear` source configured
//! `plans: issue` reads the plan from the issue `start` names, its tasks from that issue's
//! sub-issues, and a sub-issue recording a title template as a document of the plan rather than a
//! task, whatever any of them is titled.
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

use std::path::PathBuf;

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

/// The title of the plan's design document, which states no label and so is its issue's too.
const DESIGN: &str = "The approach";

/// The key whose presence makes an issue a document, holding the line it is titled from.
const TITLE_TEMPLATE: &str = "onetaskgraph.title_template";

const CHANGE_URL: &str = "onepipeline.change_url";

fn task_text(id: &str) -> String {
    format!(
        "## What\nShip {id}.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- {id} is done."
    )
}

/// A loopback Linear holding plans as issues, and the plan `name` filed in it with no sub-issue.
fn plan_issue(name: &str) -> (Linear, String) {
    let linear = Linear::serve(STATES, STATUSES, "the Linear project", "", "Planned");
    linear.hold_plans_as_issues();
    let plan = linear.file(
        name,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {name}")},
            }),
        ),
        "Todo",
    );
    (linear, plan)
}

/// File the node `id` of `plan` as a sub-issue titled `title`, recording no title template.
fn file_task(linear: &Linear, plan: &str, id: &str, title: &str) -> String {
    linear.file_under(
        plan,
        title,
        &described(
            &task_text(id),
            &json!({"onepipeline.id": id, "onepipeline.persona": "engineer"}),
        ),
        "Todo",
    )
}

/// File a document of `plan` as a sub-issue titled `title` and recording `template`. It carries a
/// node's id and persona, so a reader that took it for a task would take it for a node.
fn file_document(linear: &Linear, plan: &str, id: &str, title: &str, template: &str) -> String {
    linear.file_under(
        plan,
        title,
        &described(
            "## Approach\nShip it in two steps.",
            &json!({
                "onepipeline.id": id,
                "onepipeline.persona": "engineer",
                TITLE_TEMPLATE: template,
            }),
        ),
        "Todo",
    )
}

/// A directory to launch from whose store configuration reads `linear` with `plans: issue`.
fn launch_directory(world: &World, linear: &Linear) -> PathBuf {
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!("{}      plans: issue\n", configuration(linear)),
    )
    .expect("the launch directory's store configuration");
    launch
}

/// Every node the run `name` dispatched, once per dispatch.
fn dispatched(world: &World, name: &str) -> Vec<String> {
    world
        .events_of(name, "node-dispatched")
        .iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
        .collect()
}

/// Whether `issue` carries its node's `done` settlement, at the state that says so.
fn settled_done(linear: &Linear, issue: &str) -> bool {
    linear.state_of(issue) == "Done"
        && metadata_of(&linear.description_of(issue))
            .get(SETTLEMENT)
            .is_some_and(|settlement| settlement["status"] == "done")
}

/// Every write sent to `linear` that named `issue`.
fn writes_to(linear: &Linear, issue: &str) -> Vec<Operation> {
    linear
        .log()
        .iter()
        .filter(|request| request.operation.writes() && request.variables["id"] == issue)
        .map(|request| request.operation)
        .collect()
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

    let (linear, plan) = plan_issue(NAME);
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
    let follow = file_task(&linear, &plan, FOLLOW, &format!("chore: {FOLLOW}"));
    let design = file_document(&linear, &plan, "design", DESIGN, "{{ title }}");
    let design_held = linear.description_of(&design);

    let launch = launch_directory(&world, &linear);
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
    let dispatched = dispatched(&world, NAME);
    assert!(
        dispatched.iter().any(|node| node == SHIP) && dispatched.iter().any(|node| node == FOLLOW),
        "a task was never dispatched: {dispatched:?}"
    );
    assert!(
        !dispatched.iter().any(|node| node == "design"),
        "the design document was dispatched as a node: {dispatched:?}"
    );

    // Every settlement, the change `ship` published and the plan's own end reach their issues.
    world.until("the settlements and the plan's end to reach Linear", |_| {
        settled_done(&linear, &ship)
            && settled_done(&linear, &follow)
            && linear.state_of(&plan) == "Done"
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
    let wrote_design = writes_to(&linear, &design);
    assert!(
        wrote_design.is_empty(),
        "the run wrote the design document: {wrote_design:?}"
    );
}

/// What an issue is titled never decides what it is: a document titled from its own label, and a
/// report a person retitled with none, are never nodes, while two issues titled `DESIGN: ` and
/// `SPIKE: ` that record no title template run like the plan's other task. The run settles with
/// every task done and no document written to.
#[test]
fn a_linear_issue_is_a_document_by_what_it_records_and_never_by_its_title() {
    const NAME: &str = "titled-plan";
    let world = World::new(NAME).with_env(KEY_ENV, "a-loopback-key");
    let (linear, plan) = plan_issue(NAME);
    let tasks = [
        ("build", "feat: build it"),
        ("draft-design", "DESIGN: Draft the next approach"),
        ("run-spike", "SPIKE: Measure the store"),
    ]
    .map(|(id, title)| (id, file_task(&linear, &plan, id, title)));
    let documents = [
        ("design", "DESIGN: The approach", "DESIGN: {{ title }}"),
        ("report", "SPIKE: What we measured", "SPIKE: {{ title }}"),
        ("renamed", "Findings on the store", "SPIKE: {{ title }}"),
    ]
    .map(|(id, title, template)| file_document(&linear, &plan, id, title, template));
    let held = |issue: &str| {
        linear
            .issues()
            .into_iter()
            .find(|(id, ..)| id == issue)
            .map(|(_, title, description)| (title, description, linear.state_of(issue)))
    };
    let documents_held = documents.each_ref().map(|document| held(document));

    let launch = launch_directory(&world, &linear);
    let project = format!("{SOURCE}:{plan}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    world.run_on(start, "start --detach").exited(0);
    world.until("the run to settle", |world| {
        world.run_file(NAME, "result.json").is_file()
    });

    let result = world.run_json(NAME, "result.json");
    let nodes: Vec<(&str, &str)> = result["nodes"]
        .as_array()
        .expect("the result's nodes")
        .iter()
        .map(|node| {
            (
                node["id"].as_str().expect("a node's id"),
                node["status"].as_str().expect("a node's status"),
            )
        })
        .collect();
    assert_eq!(nodes, tasks.each_ref().map(|(id, _)| (*id, "done")));
    let mut dispatched = dispatched(&world, NAME);
    dispatched.sort();
    dispatched.dedup();
    assert_eq!(dispatched, tasks.each_ref().map(|(id, _)| *id));

    world.until("the settlements and the plan's end to reach Linear", |_| {
        tasks.iter().all(|(_, task)| settled_done(&linear, task))
            && linear.state_of(&plan) == "Done"
    });
    for (document, before) in documents.iter().zip(documents_held) {
        assert_eq!(held(document), before, "a document changed");
        assert_eq!(writes_to(&linear, document), [], "a document was written");
    }
}

/// A document the migration missed — titled `DESIGN: `, recording no title template and carrying
/// no node id — is a task that is no node, so the launch is refused naming its issue before
/// anything is dispatched or written.
#[test]
fn an_unrecorded_document_of_a_linear_issue_plan_refuses_the_launch_by_name() {
    const NAME: &str = "missed-plan";
    let world = World::new(NAME).with_env(KEY_ENV, "a-loopback-key");
    let (linear, plan) = plan_issue(NAME);
    file_task(&linear, &plan, "build", "feat: build it");
    let missed = linear.file_under(
        &plan,
        "DESIGN: The approach",
        "## Approach\nShip it in two steps.",
        "Todo",
    );

    let launch = launch_directory(&world, &linear);
    let project = format!("{SOURCE}:{plan}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    let refused = world.run_on(start, "start --detach");
    refused.exited(2);
    assert!(
        refused.stderr.contains(&format!(
            "{SOURCE}:{missed}: it carries no `onepipeline.id`"
        )),
        "the refusal does not name the missed document: {}",
        refused.stderr
    );
    assert!(
        !world.run_file(NAME, "").exists(),
        "a refused launch left a run: {}",
        world.dump()
    );
    let writes: Vec<Operation> = linear
        .log()
        .iter()
        .map(|request| request.operation)
        .filter(|operation| operation.writes())
        .collect();
    assert_eq!(writes, [], "a refused launch wrote to Linear");
}
