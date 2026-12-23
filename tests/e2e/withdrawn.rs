//! A task a person withdrew from a board-backed plan — closed on the store as cancelled — is
//! no node of the graph a launch executes, and a task still depending on it refuses the
//! launch rather than being released. Entry 137 of `docs/contract-divergences.md`.
//!
//! Each journey drives the compiled binary over a real `local-md` store, and closes the
//! task through the store's own targeted update, as a person closing it with `onetaskgraph`
//! or on the board does.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary
// over the real `onetaskgraph` and real folders of Markdown. `harness.rs` carries the full
// rationale.

use serde_json::{json, Value};

use crate::harness::{agent, lifecycle, plan_of, World};

/// Close the task carrying node `node` as cancelled, through the store, as a person would.
/// Answers the task's qualified id.
pub(crate) fn withdraw(world: &World, project: &str, node: &str) -> String {
    let task = world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("the board holds no item for {node}"));
    let whole = task["id"].as_str().expect("an item id").to_owned();
    let id = crate::harness::global(&whole);
    let update = onetaskgraph_plugin_api::TaskUpdate {
        status: Some(onetaskgraph_plugin_api::Status {
            category: onetaskgraph_plugin_api::StatusCategory::Cancelled,
            name: "cancelled".to_owned(),
        }),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store refused the close: {why}"));
    whole
}

pub(crate) fn stored_status(world: &World, project: &str, node: &str) -> Value {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .map(|task| task["item"]["status"].clone())
        .unwrap_or_else(|| panic!("the board holds no item for {node}"))
}

fn dispatched(world: &World, run: &str) -> Vec<String> {
    world
        .events_of(run, "node-dispatched")
        .iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
        .collect()
}

/// `build → ship`, with `spike` beside them withdrawn by a person before the launch: the run
/// executes the two, makes no node of `spike`, and leaves its task cancelled — the launch's
/// projections, which claim every node `queued` before any starts, never touch it.
#[test]
fn a_launch_leaves_out_a_task_a_person_withdrew_and_never_reopens_it() {
    let world = World::new("withdrawn-left-out");
    let project = world.plan(
        "withdrawn",
        &plan_of(
            "withdrawn",
            vec![
                agent("build", &[]),
                agent("spike", &[]),
                agent("ship", &["build"]),
            ],
        ),
    );
    withdraw(&world, &project, "spike");

    world.run(&["start", &project, "--attach"]).settled();
    let mut ran = dispatched(&world, "withdrawn");
    ran.sort();
    assert_eq!(ran, ["build", "ship"]);
    let result = world.run_json("withdrawn", "result.json");
    assert_eq!(result["state"], "complete", "{result:#}");
    let mut nodes: Vec<&str> = result["nodes"]
        .as_array()
        .expect("the result lists its nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    nodes.sort_unstable();
    assert_eq!(
        nodes,
        ["build", "ship"],
        "the launched graph is not the plan less its withdrawn task"
    );
    assert_eq!(
        stored_status(&world, &project, "spike"),
        json!({"category": "cancelled", "name": "cancelled"}),
        "the launch's projection reopened the withdrawn task"
    );
    assert_eq!(
        stored_status(&world, &project, "ship")["category"],
        "done",
        "the run did not project the nodes it executed"
    );
}

/// `ship` still depends on `design`, which a person withdrew: the launch is refused naming both
/// tasks and the status the store reports `design` cancelled under, and nothing is dispatched —
/// releasing `ship` would start it without the work it was written to wait for.
#[test]
fn a_launch_whose_task_depends_on_a_withdrawn_task_is_refused_naming_both() {
    let world = World::new("withdrawn-dependency");
    let project = world.plan(
        "withdrawn-dep",
        &plan_of(
            "withdrawn-dep",
            vec![agent("design", &[]), agent("ship", &["design"])],
        ),
    );
    let before = stored_status(&world, &project, "ship");
    let design = withdraw(&world, &project, "design");
    let ship = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "ship")
        .and_then(|task| task["id"].as_str().map(str::to_owned))
        .expect("ship's item");

    let refused = world.run(&["start", &project, "--attach"]);
    assert_ne!(
        refused.code, 0,
        "the launch was not refused: {}",
        refused.stdout
    );
    refused.err_has(&format!(
        "'{ship}' depends on '{design}', which is withdrawn — the store reports it cancelled, \
         as 'cancelled'"
    ));
    assert!(
        !world.run_file("withdrawn-dep", "events.jsonl").exists(),
        "a refused launch started a run"
    );
    assert!(dispatched(&world, "withdrawn-dep").is_empty());
    assert_eq!(
        stored_status(&world, &project, "ship"),
        before,
        "a refused launch claimed a task"
    );
}

/// An engine cancellation's stored board word keeps the task eligible for a fresh launch.
#[test]
fn an_engine_cancelled_task_resumes_from_the_store() {
    engine_cancelled_continuation(false);
}

/// No current engine writes the legacy shape without a board word; it remains resumable.
#[test]
fn a_legacy_engine_cancelled_task_resumes_without_a_recorded_board_word() {
    engine_cancelled_continuation(true);
}

fn engine_cancelled_continuation(legacy: bool) {
    let world = World::new("withdrawn-engine-cancelled");
    let project = world.plan(
        "engine-cancelled",
        &plan_of("engine-cancelled", vec![agent("build", &[])]),
    );
    let task = withdraw(&world, &project, "build");
    let id = crate::harness::global(&task);
    let key = |name| onetaskgraph_plugin_api::MetadataKey::new(name).expect("a metadata key");
    // llmlint: ignore-block[tests_mirror_real_usage] The projection is private and no CLI
    // path writes this current cancelled board word: stop ends the driver without projecting,
    // channel cancel parks, and retry replaces the lineage head. The manager approved this
    // stored-input fixture; park/person-close and retry cleanup use real engine actions.
    let mut metadata = std::collections::BTreeMap::from([(
        key("onepipeline.settlement"),
        json!({"status": "cancelled"}),
    )]);
    if !legacy {
        metadata.insert(key("onepipeline.projected_status"), json!("cancelled"));
    }
    // llmlint: ignore-end[tests_mirror_real_usage]
    let update = onetaskgraph_plugin_api::TaskUpdate {
        metadata_set: metadata,
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("store the engine cancellation record");
    let cold = world.on_host("host-b");
    cold.run(&["start", &project, "--attach"]).settled();
    assert_eq!(dispatched(&cold, "engine-cancelled"), ["build"]);
    assert_eq!(stored_status(&cold, &project, "build")["category"], "done");
}

/// A person's cancellation after a successful settlement removes that task on continuation.
#[test]
fn a_persons_close_after_a_done_settlement_withdraws_the_task() {
    let world = World::new("withdrawn-done");
    let project = world.plan(
        "withdrawn-done",
        &plan_of(
            "withdrawn-done",
            vec![agent("build", &[]), agent("keep", &[])],
        ),
    );
    world.run(&["start", &project, "--attach"]).settled();
    withdraw(&world, &project, "build");
    let cold = world.on_host("host-b");
    cold.run(&["start", &project, "--attach"]).settled();
    let result = cold.run_json("withdrawn-done", "result.json");
    assert_eq!(
        result["nodes"].as_array().expect("nodes").len(),
        1,
        "{result}"
    );
    assert_eq!(result["nodes"][0]["id"], "keep", "{result}");
    assert_eq!(
        stored_status(&cold, &project, "build")["category"],
        "cancelled"
    );
    assert!(dispatched(&cold, "withdrawn-done").is_empty());
}

/// Metadata is external input: malformed words refuse before the run claims or dispatches.
#[test]
fn a_cancelled_task_with_malformed_projected_status_refuses_launch() {
    for value in [json!(17), json!("canceled"), Value::Null] {
        let world = World::new("withdrawn-malformed");
        let project = world.plan(
            "withdrawn-malformed",
            &plan_of("withdrawn-malformed", vec![agent("build", &[])]),
        );
        let task = withdraw(&world, &project, "build");
        let id = crate::harness::global(&task);
        let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.projected_status")
            .expect("a metadata key");
        world
            .store_call(|engine| async move { engine.set_task_metadata(&id, &key, &value).await })
            .expect("write external metadata");
        let refused = world.run(&["start", &project, "--attach"]);
        assert_ne!(refused.code, 0, "{}", refused.stdout);
        refused.err_has(&task);
        refused.err_has("`onepipeline.projected_status` is not a projected status");
        assert!(dispatched(&world, "withdrawn-malformed").is_empty());
        assert_eq!(
            stored_status(&world, &project, "build")["category"],
            "cancelled"
        );
    }
}

/// A withdrawn board item need not have executable metadata: it claims no ID or edges.
#[test]
fn a_withdrawn_task_without_a_node_id_or_valid_edges_is_left_out() {
    let world = World::new("withdrawn-unplanned");
    let project = world.plan(
        "withdrawn-unplanned",
        &plan_of(
            "withdrawn-unplanned",
            vec![agent("build", &[]), agent("spike", &[])],
        ),
    );
    let task = withdraw(&world, &project, "spike");
    let id = crate::harness::global(&task);
    let key = |name| onetaskgraph_plugin_api::MetadataKey::new(name).expect("a metadata key");
    let update = onetaskgraph_plugin_api::TaskUpdate {
        metadata_remove: std::collections::BTreeSet::from([key("onepipeline.id")]),
        metadata_set: std::collections::BTreeMap::from([(
            key("onepipeline.deps"),
            json!(["missing"]),
        )]),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("leave withdrawn work without executable metadata");
    world.run(&["start", &project, "--attach"]).settled();
    assert_eq!(dispatched(&world, "withdrawn-unplanned"), ["build"]);
    let result = world.run_json("withdrawn-unplanned", "result.json");
    assert_eq!(
        result["nodes"].as_array().expect("nodes").len(),
        1,
        "{result}"
    );
    let stored = world
        .store_tasks(&project)
        .into_iter()
        .find(|item| item["id"] == task)
        .expect("the withdrawn task remains on the board");
    assert_eq!(stored["item"]["status"]["category"], "cancelled");
}

/// A retry clears the old settlement's projected word before its replacement settles.
#[test]
fn a_retry_removes_the_previous_settlements_recorded_board_word() {
    let world = World::new("withdrawn-retry");
    world.script("build.fail", "1");
    let run = "withdrawn-retry";
    let project = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &project, "--attach"]).settled();
    let task = world.store_tasks(&project).remove(0);
    assert_eq!(
        task["item"]["metadata"]["onepipeline.projected_status"],
        "failed"
    );
    world.script("replacement.wait", "hold");
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{
                "op": "retry", "id": "build", "node": {
                    "id": "replacement", "persona": "engineer",
                    "task": "## What\nRetry it.\n\n## Acceptance criteria\n- It is done."
                }
            }]})
            .to_string(),
        )
        .exited(0);
    world.run(&["adopt", run, "--detach"]).exited(0);
    world.until_store(
        "the replacement to reach the board without the old settlement",
        |world| {
            let task = world.store_tasks(&project).remove(0);
            let metadata = &task["item"]["metadata"];
            metadata["onepipeline.node"] == "replacement"
                && metadata.get("onepipeline.settlement").is_none()
        },
    );
    let task = world.store_tasks(&project).remove(0);
    assert!(
        task["item"]["metadata"]
            .get("onepipeline.projected_status")
            .is_none(),
        "{task}"
    );
    world.release("replacement.go");
    world.until_store("the replacement to settle", |world| {
        world.store_tasks(&project)[0]["item"]["metadata"]["onepipeline.projected_status"] == "done"
    });
}

/// Author `nodes` as project `name`, one dispatch at a time so the host numbers change requests
/// in plan order, and answer its qualified id.
fn drafted_plan(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let mut plan = plan_of(name, nodes);
    plan["concurrency"] = json!(1);
    world.plan(name, &plan)
}

/// Launch `project` attached and wait for run `run` to settle, answering what it said.
fn relaunch(world: &World, run: &str, project: &str) -> crate::harness::Run {
    relaunch_with(world, run, project, &[])
}

/// [`relaunch`] with `extra` arguments.
fn relaunch_with(world: &World, run: &str, project: &str, extra: &[&str]) -> crate::harness::Run {
    let mut args = vec!["start", project, "--attach"];
    args.extend_from_slice(extra);
    let launched = world.run_from(&world.project, &args);
    assert!(
        world.run_file(run, "result.json").is_file(),
        "the run did not settle:\n{}\n{}",
        launched.stdout,
        launched.stderr
    );
    launched
}

/// The task metadata `node`'s item holds on the store.
fn task_metadata(world: &World, project: &str, node: &str) -> Value {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .map(|task| task["item"]["metadata"].clone())
        .unwrap_or_else(|| panic!("the board holds no item for {node}"))
}

/// The state the doubled host records for change request `number`.
fn host_state(world: &World, number: &Value) -> String {
    std::fs::read_to_string(world.fakes.join("gh").join(number.to_string()))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Whether `repo` holds `branch` as a local branch or, for a bare origin, at all.
fn holds_branch(world: &World, repo: &std::path::Path, branch: &str) -> bool {
    !crate::harness::git(
        world,
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/heads/{branch}"),
        ],
    )
    .trim()
    .is_empty()
}

/// Every unpublished branch `onepipeline unpublished` names for this world's session.
fn unpublished_branches(world: &World) -> Vec<String> {
    let run = world.run(&["unpublished", "--format", "json"]);
    let document: Value = serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|why| panic!("no document ({why}):\n{}\n{}", run.stdout, run.stderr));
    document["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["branch"].as_str().map(str::to_owned))
        .collect()
}

/// Two independent review drafts settle; one task is withdrawn on the board and the project is
/// launched again. The withdrawn node is not dispatched, its draft is closed on the host and its
/// branch deleted from the origin and the checkout, `unpublished` names nothing of it, the
/// launch record and stderr say so, and the task keeps its cancelled status beside the record of
/// the close. The other draft is continued untouched, and a further launch closes nothing.
#[test]
fn a_withdrawn_draft_is_closed_and_its_branch_deleted_by_the_next_launch() {
    let world = crate::continuation::team_world("withdrawn-draft");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-draft";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let a_branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let b_branch = stored["b"]["branch"]
        .as_str()
        .expect("b's branch")
        .to_owned();
    let a_change = crate::continuation::changes_from(&world, &a_branch);
    let b_change = crate::continuation::changes_from(&world, &b_branch);
    assert_eq!(host_state(&world, &a_change[0]["number"]), "draft");
    let origin = world.root.join("origin.git");
    let checkout = world.root.join("service");
    assert!(holds_branch(&world, &origin, &a_branch));

    withdraw(&world, &project, "a");
    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    assert!(
        dispatched(&world, &again).is_empty(),
        "{:?}",
        dispatched(&world, &again)
    );
    launched.err_has(&format!(
        "onepipeline: launch '{again}' closes the change request of withdrawn node 'a' and \
         deletes its branch"
    ));
    assert_eq!(host_state(&world, &a_change[0]["number"]), "closed-draft");
    assert_eq!(
        host_state(&world, &b_change[0]["number"]),
        "draft",
        "the other draft was touched"
    );
    assert!(
        !holds_branch(&world, &origin, &a_branch),
        "the origin still holds {a_branch}"
    );
    assert!(
        !holds_branch(&world, &checkout, &a_branch),
        "the checkout still holds {a_branch}"
    );
    assert!(
        holds_branch(&world, &origin, &b_branch),
        "the other draft's branch went"
    );
    assert!(
        !unpublished_branches(&world).contains(&a_branch),
        "{a_branch} is still counted unpublished"
    );
    let change_url = stored["a"]["change_url"].clone();
    assert_eq!(
        world.run_json(&again, "launch.json")["withdrawn"],
        json!([{"node": "a", "change_url": change_url, "closed": "closed", "branch": "deleted"}])
    );
    let metadata = task_metadata(&world, &project, "a");
    assert_eq!(
        metadata["onepipeline.withdrawal"],
        json!({"run": again, "change_url": change_url, "closed": "closed", "branch": "deleted"}),
        "{metadata:#}"
    );
    assert_eq!(
        stored_status(&world, &project, "a")["category"],
        "cancelled"
    );
    let b = crate::continuation::settled(&world, &again, "b");
    assert!(b.get("continued").is_some(), "{b}");
    let reason = std::fs::read_to_string(world.fakes.join("gh.close-comments.jsonl"))
        .expect("the close posted its reason");
    assert!(
        reason.contains(&project) && reason.contains("withdrew"),
        "{reason}"
    );

    let third = format!("{name}-3");
    let launched = relaunch(&world, &third, &project);
    launched.exited(0);
    assert!(
        !launched.stderr.contains("withdrawn node"),
        "{}",
        launched.stderr
    );
    assert!(world
        .run_json(&third, "launch.json")
        .get("withdrawn")
        .is_none());
    assert_eq!(
        std::fs::read_to_string(world.fakes.join("gh.close-comments.jsonl"))
            .expect("the comments")
            .lines()
            .count(),
        1,
        "a second close was posted"
    );
}

/// A withdrawn node whose change landed is left alone: nothing is closed, its entry says it
/// landed — naming the commit it landed at, since a change landed through its change request
/// records no URL — and its stderr line says why.
#[test]
fn a_withdrawn_node_whose_change_landed_is_left_alone() {
    let world = World::new("withdrawn-landed");
    world.repository("change-auto", &[]);
    world.script("gh.checks", crate::draft_lifecycle::GREEN);
    world.script("gh.merged", "");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-landed";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    assert_eq!(stored["a"]["landing"], "landed", "{}", stored["a"]);
    // A change that landed through its change request records no URL, and is named by the
    // commit it landed at.
    let landing_commit = task_metadata(&world, &project, "a")["onepipeline.landing_commit"].clone();
    assert!(
        landing_commit.is_string(),
        "{:#}",
        task_metadata(&world, &project, "a")
    );

    withdraw(&world, &project, "a");
    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{again}' leaves withdrawn node 'a', whose change landed"
    ));
    assert_eq!(
        world.run_json(&again, "launch.json")["withdrawn"],
        json!([{"node": "a", "landing_commit": landing_commit, "closed": "landed"}])
    );
    assert!(
        !world.fakes.join("gh.close-comments.jsonl").exists(),
        "something was closed"
    );
    assert!(
        task_metadata(&world, &project, "a")
            .get("onepipeline.withdrawal")
            .is_none(),
        "a landed node's task was written a close"
    );
    assert_eq!(
        stored_status(&world, &project, "a")["category"],
        "cancelled"
    );
}

/// The host refuses the close: the launch goes on, raises a `check-in` naming the change
/// request and the refusal, records nothing on the task and leaves the branch; the next launch,
/// with the host answering, closes it and deletes the branch.
#[test]
fn a_refused_close_raises_a_check_in_and_the_next_launch_closes_it() {
    let world = crate::continuation::team_world("withdrawn-refused");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-refused";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let a_branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let origin = world.root.join("origin.git");

    withdraw(&world, &project, "a");
    world.script("gh.close.fail", "HTTP 502: the host would not close it");
    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has("could not close the change request");
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
    let surfaces = world.queued_surfaces(&again);
    let check_in = surfaces
        .iter()
        .find(|surface| surface["kind"] == "check-in")
        .unwrap_or_else(|| panic!("no check-in was raised: {surfaces:#?}"));
    let message = check_in["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(stored["a"]["change_url"].as_str().expect("a url"))
            && message.contains("the host would not close it"),
        "{message}"
    );
    assert!(world
        .run_json(&again, "launch.json")
        .get("withdrawn")
        .is_none());
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
    assert!(
        holds_branch(&world, &origin, &a_branch),
        "a refused close deleted the branch"
    );

    std::fs::remove_file(world.fakes.join("gh.close.fail")).expect("the refusal is lifted");
    let third = format!("{name}-3");
    let launched = relaunch(&world, &third, &project);
    launched.exited(0);
    launched.err_has("closes the change request of withdrawn node 'a'");
    assert!(
        !holds_branch(&world, &origin, &a_branch),
        "the retried close left the branch"
    );
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "closed"
    );
}

/// A draft a retained draft is stacked on is withdrawn: the launch is refused before any
/// dispatch or close, naming the retained dependent and saying to withdraw it too or keep the
/// parent, and nothing is closed or deleted.
#[test]
fn withdrawing_a_draft_a_retained_draft_is_stacked_on_is_refused() {
    let world = crate::continuation::team_world("withdrawn-stacked");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    world.script("c.work-anew", "c's change");
    let name = "withdrawn-stacked";
    let project = drafted_plan(
        &world,
        name,
        vec![
            lifecycle("a", &[]),
            lifecycle("b", &["a"]),
            lifecycle("c", &["a"]),
        ],
    );
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let a_branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let a_change = crate::continuation::changes_from(&world, &a_branch);
    let origin = world.root.join("origin.git");

    let parent = withdraw(&world, &project, "a");
    let item = |node: &str| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .and_then(|task| task["id"].as_str().map(str::to_owned))
            .unwrap_or_else(|| panic!("{node}'s item"))
    };
    let (b, c) = (item("b"), item("c"));
    let refused = world.run_from(&world.project, &["start", &project, "--attach"]);
    assert_ne!(
        refused.code, 0,
        "the launch was not refused: {}",
        refused.stdout
    );
    // Every retained dependent is named in the one refusal, not only the first.
    for dependent in [&b, &c] {
        refused.err_has(&format!(
            "'{dependent}' depends on '{parent}', which is withdrawn"
        ));
    }
    refused.err_has(&format!(
        "To proceed, withdraw '{b}', '{c}' too, or keep '{parent}': moving a stacked draft off \
         a removed parent is not supported"
    ));
    assert!(!world
        .run_file(&format!("{name}-2"), "events.jsonl")
        .exists());
    assert_eq!(host_state(&world, &a_change[0]["number"]), "draft");
    assert!(holds_branch(&world, &origin, &a_branch));
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
}

/// Put the task carrying node `node` back in the plan, as a person reopening it would.
fn put_back(world: &World, project: &str, node: &str) {
    let task = world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("the board holds no item for {node}"));
    let id = crate::harness::global(task["id"].as_str().expect("an item id"));
    let update = onetaskgraph_plugin_api::TaskUpdate {
        status: Some(onetaskgraph_plugin_api::Status {
            category: onetaskgraph_plugin_api::StatusCategory::Todo,
            name: "todo".to_owned(),
        }),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store refused putting {node} back: {why}"));
}

/// The comments, reopens and updates the doubled host was asked to make on change request
/// `number`.
fn writes_to(world: &World, number: &Value) -> Vec<Value> {
    let number = number.to_string();
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh")
        .filter(|call| {
            let args: Vec<&str> = call["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let names = args.iter().any(|arg| {
                arg.ends_with(&format!("/pulls/{number}"))
                    || arg.ends_with(&format!("/issues/{number}/comments"))
                    || *arg == number
            });
            let writes = args
                .iter()
                .any(|arg| matches!(*arg, "PATCH" | "POST" | "edit" | "ready" | "reopen"));
            names && writes
        })
        .collect()
}

/// A draft withdrawn and closed, then its task put back: the relaunch runs it as new work on a
/// branch other than the deleted one, opening a new draft and leaving the closed change request
/// closed and untouched; no `## Task change` is composed for it; the launch record's `restored`
/// and stderr say so; and once it settles, its task holds the new settlement and no record of the
/// withdrawal. A further launch with nothing changed leaves the new draft as it is.
#[test]
fn a_withdrawn_task_put_back_runs_as_new_work_on_a_new_draft() {
    let world = crate::continuation::team_world("withdrawn-restored");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-restored";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let deleted = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let closed_url = stored["a"]["change_url"].clone();
    let closed = crate::continuation::changes_from(&world, &deleted)[0]["number"].clone();

    withdraw(&world, &project, "a");
    let closing = format!("{name}-2");
    relaunch(&world, &closing, &project).exited(0);
    assert_eq!(host_state(&world, &closed), "closed-draft");
    let before = writes_to(&world, &closed).len();

    put_back(&world, &project, "a");
    let restoring = format!("{name}-3");
    let config = crate::redo::compact_config(&world);
    let launched = relaunch_with(&world, &restoring, &project, &["--launch-config", &config]);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{restoring}' runs restored node 'a' as new work; its withdrawn \
         change request stays closed"
    ));
    assert_eq!(
        world.run_json(&restoring, "launch.json")["restored"],
        json!([{"node": "a", "withdrawn_change_url": closed_url}])
    );
    assert!(world
        .run_json(&restoring, "launch.json")
        .get("redone")
        .is_none());
    assert_eq!(dispatched(&world, &restoring), ["a"]);
    let a = crate::continuation::settled(&world, &restoring, "a");
    assert!(a.get("continued").is_none(), "{a}");
    let branch = a["branch"].as_str().expect("a's new branch").to_owned();
    assert_ne!(
        branch, deleted,
        "the restored task reused the deleted branch"
    );
    assert!(
        branch.contains("withdrawn-restored/a"),
        "not cut from the template: {branch}"
    );
    let opened = crate::continuation::changes_from(&world, &branch);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_ne!(opened[0]["number"], closed);
    assert_eq!(host_state(&world, &opened[0]["number"]), "draft");
    assert_eq!(host_state(&world, &closed), "closed-draft");
    assert_eq!(
        writes_to(&world, &closed).len(),
        before,
        "the closed change request was written to"
    );
    let tasks = crate::stacked_drafts::tasks_of(&world, &restoring, "a", "engineer");
    assert!(
        !tasks[0].contains(onepipeline::plan::TASK_CHANGE_HEADING),
        "a restored task carried a task change: {}",
        tasks[0]
    );
    // No earlier directory, and no earlier conversation: its worker starts a new one.
    crate::redo::continued_nothing(&world, &restoring, "a");
    let metadata = task_metadata(&world, &project, "a");
    assert!(
        metadata.get("onepipeline.withdrawal").is_none(),
        "{metadata:#}"
    );
    assert_eq!(metadata["onepipeline.settlement"]["branch"], json!(branch));

    let quiet = format!("{name}-4");
    relaunch(&world, &quiet, &project).exited(0);
    assert!(dispatched(&world, &quiet).is_empty());
    assert_eq!(host_state(&world, &opened[0]["number"]), "draft");
}

/// Two tasks added after the run ended: `x` on the continued draft `a`, `y` on nothing. Only
/// the two are dispatched, each opening its own change request; `x`'s session starts from `a`'s
/// recorded head and its change request is based on `a`'s branch, `y`'s on the repository's
/// base; `a` is continued untouched.
#[test]
fn nodes_added_after_the_run_ended_run_as_new_work_stacked_where_they_belong() {
    let world = crate::continuation::team_world("added-nodes");
    for id in ["a", "x", "y"] {
        world.script(&format!("{id}.work-anew"), &format!("{id}'s change"));
    }
    let name = "added-nodes";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let a_branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let created = crate::continuation::created_from(&world);

    world.add_task(name, "001-x", &lifecycle("x", &["a"]), &[("a", "000-a")]);
    world.add_task(name, "002-y", &lifecycle("y", &[]), &[]);
    let again = format!("{name}-2");
    let config = crate::redo::compact_config(&world);
    relaunch_with(&world, &again, &project, &["--launch-config", &config]).exited(0);
    crate::redo::continued_nothing(&world, &again, "x");
    crate::redo::continued_nothing(&world, &again, "y");
    let mut ran = dispatched(&world, &again);
    ran.sort();
    assert_eq!(ran, ["x", "y"]);
    let a = crate::continuation::settled(&world, &again, "a");
    assert!(a.get("continued").is_some(), "{a}");
    let (x, y) = (
        crate::continuation::settled(&world, &again, "x"),
        crate::continuation::settled(&world, &again, "y"),
    );
    assert_eq!(x["stack"]["parents"][0]["node"], "a", "{x}");
    assert_eq!(x["stack"]["parents"][0]["head"], stored["a"]["head"], "{x}");
    let x_change = crate::continuation::changes_from(&world, x["branch"].as_str().expect("x"));
    let y_change = crate::continuation::changes_from(&world, y["branch"].as_str().expect("y"));
    assert_eq!(x_change.len(), 1, "{x_change:?}");
    assert_eq!(y_change.len(), 1, "{y_change:?}");
    assert_eq!(x_change[0]["base"], json!(a_branch), "{x_change:?}");
    assert_eq!(y_change[0]["base"], "main", "{y_change:?}");
    assert_eq!(
        crate::continuation::created_from(&world).len(),
        created.len() + 2,
        "not one change request per added node"
    );
    assert_eq!(
        crate::continuation::changes_from(&world, &a_branch).len(),
        1
    );
}

/// Make a person's move on the doubled host: `move_args` after `__person`.
fn person(world: &World, move_args: &[&str]) {
    let output = std::process::Command::new(crate::harness::double("fake-gh"))
        .arg("__person")
        .args(move_args)
        .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
        .output()
        .expect("the host double runs");
    assert!(
        output.status.success(),
        "the person's move was refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A draft a person already closed on the host, its branch deleted everywhere, is then withdrawn:
/// the launch's close finds both done, records them as `already-closed` and `already-gone` on the
/// launch record and on the task, posts no reason, and a further launch closes nothing again.
#[test]
fn a_withdrawn_draft_already_closed_and_gone_is_recorded_as_found() {
    let world = crate::continuation::team_world("withdrawn-found");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-found";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let number = crate::continuation::changes_from(&world, &branch)[0]["number"].to_string();
    person(&world, &["close", "owner/service", &number]);
    // Everywhere includes the pool clone the run's sessions worked in: `a` and `b` share
    // its one slot, which keeps the local head of whichever ran last, and that order is
    // the scheduler's, so a fixture deleting only the origin and the publication checkout
    // leaves `a` held there whenever `a` ran second.
    let clones: Vec<std::path::PathBuf> = world
        .journal(name)
        .iter()
        .filter(|event| event["source"] == "vcs" && event["kind"] == "session-opened")
        .filter_map(|event| event["payload"]["clone"].as_str().map(Into::into))
        .collect();
    assert!(!clones.is_empty(), "the run named no clone it worked in");
    for repo in [world.root.join("origin.git"), world.root.join("service")]
        .into_iter()
        .chain(clones)
    {
        if repo.exists() && holds_branch(&world, &repo, &branch) {
            crate::harness::git(&world, &repo, &["branch", "-D", &branch]);
        }
    }

    withdraw(&world, &project, "a");
    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has("closes the change request of withdrawn node 'a'");
    let change_url = stored["a"]["change_url"].clone();
    assert_eq!(
        world.run_json(&again, "launch.json")["withdrawn"],
        json!([{"node": "a", "change_url": change_url, "closed": "already-closed",
                "branch": "already-gone"}])
    );
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"],
        json!({"run": again, "change_url": change_url, "closed": "already-closed",
               "branch": "already-gone"})
    );
    assert!(
        !world.fakes.join("gh.close-comments.jsonl").exists(),
        "a reason was posted on a change request already closed"
    );
    let third = format!("{name}-3");
    relaunch(&world, &third, &project).exited(0);
    assert!(world
        .run_json(&third, "launch.json")
        .get("withdrawn")
        .is_none());
}

/// A restored task's run stopped before its dispatch settles: the task keeps its stale settlement
/// and its withdrawal record, so the next launch runs it as restored work again.
#[test]
fn a_restored_task_whose_run_stops_before_it_settles_is_restored_again() {
    let world = crate::continuation::team_world("withdrawn-interrupted");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-interrupted";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stale = crate::continuation::stored_settlements(&world, &project)["a"].clone();
    withdraw(&world, &project, "a");
    relaunch(&world, &format!("{name}-2"), &project).exited(0);
    let withdrawal = task_metadata(&world, &project, "a")["onepipeline.withdrawal"].clone();
    assert!(withdrawal.is_object(), "{withdrawal}");

    put_back(&world, &project, "a");
    world.script("a.wait", "hold");
    let stopped = format!("{name}-3");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("the restored task to be dispatched", |world| {
        !dispatched(world, &stopped).is_empty()
    });
    world.run(&["stop", &stopped]).exited(0);
    // The stop signals the driver, which journals `run-stopped` and projects nothing more; the
    // held turn is let go only after it.
    assert!(!world.events_of(&stopped, "run-stopped").is_empty());
    world.release("a.go");
    let metadata = task_metadata(&world, &project, "a");
    assert_eq!(
        metadata["onepipeline.withdrawal"], withdrawal,
        "{metadata:#}"
    );
    assert_eq!(metadata["onepipeline.settlement"], stale, "{metadata:#}");

    world.unscript("a.wait");
    let again = format!("{name}-4");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{again}' runs restored node 'a'"
    ));
    assert_eq!(
        world.run_json(&again, "launch.json")["restored"][0]["node"],
        "a"
    );
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

/// A withdrawal record a launch did not write — a field missing, a close word for a landed
/// change, a run that is no run id, a change request that is no URL — refuses the launch naming
/// the task and the key, before anything is closed or dispatched.
#[test]
fn a_malformed_withdrawal_record_refuses_the_launch() {
    let world = crate::continuation::team_world("withdrawn-malformed-record");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-malformed-record";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let task = withdraw(&world, &project, "a");
    let valid = json!({"run": "r1", "change_url": "https://github.com/owner/service/pull/1",
                       "closed": "closed", "branch": "deleted"});
    let with = |key: &str, value: Value| {
        let mut record = valid.clone();
        record[key] = value;
        record
    };
    for (case, record, says) in [
        (
            "missing",
            json!({"run": "r1", "closed": "closed"}),
            "missing field",
        ),
        ("landed", with("closed", json!("landed")), "unknown variant"),
        ("run", with("run", json!("../elsewhere")), "not a run id"),
        (
            "change",
            with("change_url", json!("not a url")),
            "not a change request",
        ),
    ] {
        let id = crate::harness::global(&task);
        let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.withdrawal")
            .expect("a metadata key");
        // llmlint: ignore[tests_mirror_real_usage] a record nothing of this build writes, which is exactly what the store boundary must refuse; it reaches the launch the way any stray board edit does.
        world
            .store_call(|engine| async move { engine.set_task_metadata(&id, &key, &record).await })
            .expect("write external metadata");
        let refused = world.run_from(&world.project, &["start", &project, "--attach"]);
        assert_ne!(refused.code, 0, "{case}: {}", refused.stdout);
        refused.err_has(&task);
        refused.err_has("`onepipeline.withdrawal` is not a withdrawal");
        refused.err_has(says);
        assert!(
            !world.fakes.join("gh.close-comments.jsonl").exists(),
            "{case}"
        );
        assert!(
            !world
                .run_file(&format!("{name}-2"), "events.jsonl")
                .exists(),
            "{case}"
        );
    }
}

/// A withdrawn task whose settlement records a change request but which a person since left
/// naming no repository: its close is refused saying so, raised as a `check-in`, and the launch
/// goes on with nothing closed or recorded.
#[test]
fn a_withdrawn_task_naming_no_repository_is_refused_its_close() {
    let world = crate::continuation::team_world("withdrawn-no-repo");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "withdrawn-no-repo";
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(&world, name, &project).exited(0);
    let task = withdraw(&world, &project, "a");
    let id = crate::harness::global(&task);
    let update = onetaskgraph_plugin_api::TaskUpdate {
        metadata_remove: std::collections::BTreeSet::from([
            onetaskgraph_plugin_api::MetadataKey::new("onepipeline.repo").expect("a key"),
        ]),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("the store takes the edit");

    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has("its task names no repository to close its change request in");
    let surfaces = world.queued_surfaces(&again);
    assert!(
        surfaces.iter().any(|surface| surface["kind"] == "check-in"
            && surface["message"]
                .as_str()
                .is_some_and(|message| message.contains("names no repository"))),
        "{surfaces:#?}"
    );
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

fn explicit_drop(
    world: &World,
    run: &str,
    id: &str,
    dependents: &str,
    close: Option<bool>,
) -> crate::harness::Run {
    let mut command = json!({"op": "drop", "id": id, "dependents": dependents});
    if let Some(close) = close {
        command["close_change_request"] = json!(close);
    }
    world.run_with_stdin(
        &["reply", run],
        &json!({"version": 4, "commands": [command]}).to_string(),
    )
}

#[test]
fn explicit_drop_preserves_publication_by_default_and_closes_only_when_requested() {
    for close in [None, Some(false), Some(true)] {
        for live in [false, true] {
            let name = "explicit-drop";
            let world = crate::continuation::team_world(name);
            world.script("a.work-anew", "a's change");
            let mut nodes = vec![lifecycle("a", &[])];
            if live {
                world.script("hold.wait", "hold");
                nodes.push(agent("hold", &[]));
            }
            let project = drafted_plan(&world, name, nodes);
            if live {
                world
                    .run_from(&world.project, &["start", &project, "--detach"])
                    .exited(0);
                world.until("the second agent to be running", |world| {
                    world
                        .events_of(name, "node-dispatched")
                        .iter()
                        .any(|event| event["labels"]["node"] == "hold")
                });
            } else {
                relaunch(&world, name, &project).exited(0);
            }
            world.until_store("the draft's settlement to reach the store", |world| {
                task_metadata(world, &project, "a")["onepipeline.settlement"]["change_url"]
                    .is_string()
            });
            let stored = crate::continuation::stored_settlements(&world, &project);
            let branch = stored["a"]["branch"].as_str().expect("a branch");
            let number = crate::continuation::changes_from(&world, branch)[0]["number"].clone();
            if live {
                let mut command = json!({"op":"drop", "id":"a", "dependents":"detach"});
                if let Some(close) = close {
                    command["close_change_request"] = json!(close);
                }
                let receipt = world
                    .reply_sdk(name, &json!({"version":4,"commands":[command]}).to_string())
                    .expect("SDK drop applied");
                assert_eq!(receipt.exit_code(), 0);
            } else {
                explicit_drop(&world, name, "a", "detach", close).exited(0);
            }
            let closes = close == Some(true);
            assert_eq!(
                host_state(&world, &number),
                if closes { "closed-draft" } else { "draft" }
            );
            for repo in [world.root.join("origin.git"), world.root.join("service")] {
                assert_eq!(holds_branch(&world, &repo, branch), !closes);
            }
            let metadata = task_metadata(&world, &project, "a");
            assert_eq!(
                metadata["onepipeline.withdrawal"].is_object(),
                closes,
                "{metadata}"
            );
            if closes {
                assert_eq!(metadata["onepipeline.withdrawal"]["closed"], "closed");
                assert_eq!(metadata["onepipeline.withdrawal"]["branch"], "deleted");
            }
            let changes = world.changes_opened().len();
            world.run_with_stdin(&["reply", name], &json!({"version":4,"commands":[
                {"op":"add","node":lifecycle("unused", &[])},
                {"op":"drop","id":"unused","dependents":"detach","close_change_request":true}
            ]}).to_string()).exited(0);
            assert_eq!(world.changes_opened().len(), changes);
            assert!(world
                .events_of(name, "node-dispatched")
                .iter()
                .all(|event| event["labels"]["node"] != "unused"));
            assert!(world
                .events_of(name, "edit-committed")
                .iter()
                .any(|event| event["payload"]["command"]["op"] == "drop"));
        }
    }
}

#[test]
fn explicit_drop_refuses_a_retained_stack_and_withdraws_the_selected_stack() {
    let name = "explicit-stack";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let project = drafted_plan(
        &world,
        name,
        vec![lifecycle("a", &[]), lifecycle("b", &["a"])],
    );
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let refused = explicit_drop(&world, name, "a", "detach", Some(true));
    refused
        .exited(2)
        .err_has("moving a stacked draft off a removed parent is not supported");
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    for id in ["a", "b"] {
        let branch = stored[id]["branch"].as_str().expect("a branch");
        assert!(holds_branch(&world, &world.root.join("origin.git"), branch));
    }
    explicit_drop(&world, name, "a", "drop", Some(true)).exited(0);
    for id in ["a", "b"] {
        let branch = stored[id]["branch"].as_str().expect("a branch");
        let number = crate::continuation::changes_from(&world, branch)[0]["number"].clone();
        assert_eq!(host_state(&world, &number), "closed-draft");
        assert!(!holds_branch(
            &world,
            &world.root.join("origin.git"),
            branch
        ));
        assert_eq!(
            task_metadata(&world, &project, id)["onepipeline.withdrawal"]["closed"],
            "closed"
        );
    }
    withdraw(&world, &project, "b");
    put_back(&world, &project, "a");
    let config = crate::redo::compact_config(&world);
    relaunch_with(
        &world,
        "explicit-stack-2",
        &project,
        &["--launch-config", &config],
    )
    .exited(0);
    let restored = crate::continuation::settled(&world, "explicit-stack-2", "a");
    assert_ne!(restored["branch"], stored["a"]["branch"]);
    assert_eq!(dispatched(&world, "explicit-stack-2"), ["a"]);
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

#[test]
fn explicit_drop_close_failure_keeps_anchors_and_can_be_retried() {
    let name = "explicit-refused";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let branch = stored["a"]["branch"].as_str().expect("a branch");
    world.script("gh.close.fail", "HTTP 502: close refused");
    explicit_drop(&world, name, "a", "detach", Some(true))
        .exited(2)
        .err_has("graph anchors retained; retry the same drop");
    assert!(world.events_of(name, "edit-committed").is_empty());
    assert!(holds_branch(&world, &world.root.join("origin.git"), branch));
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
    std::fs::remove_file(world.fakes.join("gh.close.fail")).expect("restore host");
    let receipt = world.reply_sdk(name, &json!({"version":4,"commands":[{"op":"drop","id":"a","dependents":"detach","close_change_request":true}]}).to_string()).expect("SDK retry");
    assert_eq!(receipt.exit_code(), 0);
    assert!(!holds_branch(
        &world,
        &world.root.join("origin.git"),
        branch
    ));
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "closed"
    );
}

#[test]
fn explicit_drop_leaves_landed_work_alone() {
    let name = "explicit-landed";
    let world = World::new(name);
    world.repository("change-auto", &[]);
    world.script("gh.checks", crate::draft_lifecycle::GREEN);
    world.script("gh.merged", "");
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(0);
    assert_eq!(
        crate::continuation::stored_settlements(&world, &project)["a"]["landing"],
        "landed"
    );
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

#[test]
fn explicit_drop_partial_and_timeout_after_close_leave_a_retryable_selection() {
    for timeout in [false, true] {
        let name = "explicit-partial";
        let world = crate::continuation::team_world(name);
        world.script("a.work-anew", "a's change");
        world.script("b.work-anew", "b's change");
        let project = drafted_plan(
            &world,
            name,
            vec![
                agent("root", &[]),
                lifecycle("a", &["root"]),
                lifecycle("b", &["root"]),
            ],
        );
        relaunch(&world, name, &project).exited(0);
        let stored = crate::continuation::stored_settlements(&world, &project);
        let b_branch = stored["b"]["branch"].as_str().expect("b branch");
        let b_number = crate::continuation::changes_from(&world, b_branch)[0]["number"].clone();
        if timeout {
            world.script("gh.close.timeout-number", &b_number.to_string());
        } else {
            world.script("gh.close.fail", "HTTP 502: second close refused");
            world.script("gh.close.fail-number", &b_number.to_string());
        }
        explicit_drop(&world, name, "root", "drop", Some(true))
            .exited(2)
            .err_has("graph anchors retained");
        assert!(world.events_of(name, "edit-committed").is_empty());
        assert_eq!(
            task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
            "closed"
        );
        assert!(task_metadata(&world, &project, "b")
            .get("onepipeline.withdrawal")
            .is_none());
        assert!(holds_branch(
            &world,
            &world.root.join("origin.git"),
            b_branch
        ));
        assert_eq!(
            host_state(&world, &b_number),
            if timeout { "closed-draft" } else { "draft" }
        );
        for script in [
            "gh.close.fail",
            "gh.close.fail-number",
            "gh.close.timeout-number",
        ] {
            let path = world.fakes.join(script);
            if path.exists() {
                std::fs::remove_file(path).expect("host recovers");
            }
        }
        explicit_drop(&world, name, "root", "drop", Some(true)).exited(0);
        assert!(!holds_branch(
            &world,
            &world.root.join("origin.git"),
            b_branch
        ));
        assert_eq!(
            task_metadata(&world, &project, "b")["onepipeline.withdrawal"]["closed"],
            if timeout { "already-closed" } else { "closed" }
        );
        let comments = std::fs::read_to_string(world.fakes.join("gh.close-comments.jsonl"))
            .expect("close comments");
        assert_eq!(
            comments.lines().count(),
            2,
            "successful closes must not be repeated: {comments}"
        );
    }
}

#[test]
fn explicit_drop_refuses_a_missing_task_before_closing_its_draft() {
    let name = "explicit-missing";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), agent("kept", &[])]);
    relaunch(&world, name, &project).exited(0);
    let original = task_metadata(&world, &project, "a")["onepipeline.settlement"].clone();
    let task = world.store_tasks(&project)[0]["id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let native = task.split_once(':').expect("qualified").1;
    let document = world.store().join("tasks").join(format!("{native}.md"));
    let backup = world.root.join("task-backup.md");
    std::fs::rename(&document, &backup).expect("the user moves the task away");
    let refused = explicit_drop(&world, name, "a", "detach", Some(true));
    std::fs::rename(&backup, &document).expect("the user restores the task");
    refused
        .exited(2)
        .err_has("no stored task to record its withdrawal");
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    assert!(world.events_of(name, "edit-committed").is_empty());
    for invalid in [
        json!("malformed"),
        json!({"status":"done", "unexpected":true}),
    ] {
        let id = crate::harness::global(&task);
        let update = onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: std::collections::BTreeMap::from([(
                onetaskgraph_plugin_api::MetadataKey::new("onepipeline.settlement").expect("key"),
                invalid,
            )]),
            ..Default::default()
        };
        world
            .store_call(|engine| async move { engine.update_task(&id, &update).await })
            .expect("edit the stored settlement");
        explicit_drop(&world, name, "a", "detach", Some(true))
            .exited(2)
            .err_has("not a settlement");
        assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    }
    let id = crate::harness::global(&task);
    let update = onetaskgraph_plugin_api::TaskUpdate {
        metadata_set: std::collections::BTreeMap::from([(
            onetaskgraph_plugin_api::MetadataKey::new("onepipeline.settlement").expect("key"),
            original,
        )]),
        ..Default::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("restore the valid settlement");
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "closed"
    );
}

#[test]
fn explicit_drop_can_remove_an_unstarted_dependent_with_its_publication_anchor() {
    let name = "explicit-unstarted";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(
        &world,
        name,
        vec![
            lifecycle("a", &[]),
            crate::harness::human("hold", &[]),
            lifecycle("b", &["a", "hold"]),
        ],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("a to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "a")
    });
    explicit_drop(&world, name, "a", "drop", Some(true)).exited(0);
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "closed"
    );
    assert!(world
        .events_of(name, "node-dispatched")
        .iter()
        .all(|event| event["labels"]["node"] != "b"));
    assert!(task_metadata(&world, &project, "b")
        .get("onepipeline.withdrawal")
        .is_none());
}

fn world_with_recording_gate(name: &str) -> (World, std::path::PathBuf) {
    let world = crate::continuation::team_world(name);
    let gates = world.root.join("recording-gates");
    std::fs::create_dir_all(&gates).expect("gates");
    let world = world.with_env(
        "ONEPIPELINE_REVIEW_FAILPOINT",
        gates.to_str().expect("path"),
    );
    (world, gates)
}

fn drop_while_the_task_is_moved(
    world: &World,
    project: &str,
    run: &str,
    gates: &std::path::Path,
    stage: &str,
) -> std::process::Output {
    use std::io::Write;
    use std::process::Stdio;
    let task = world.store_tasks(project)[0]["id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let native = task.split_once(':').expect("qualified").1;
    let document = world.store().join("tasks").join(format!("{native}.md"));
    let backup = world.root.join("task-backup.md");
    std::fs::write(gates.join(stage), "hold").expect("hold recording");
    let mut reply = world
        .cmd(&["reply", run])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("reply");
    reply.stdin.take().expect("stdin").write_all(json!({"version":4,"commands":[{"op":"drop","id":"a","dependents":"detach","close_change_request":true}]}).to_string().as_bytes()).expect("envelope");
    world.until("the store write to be held", |_| {
        gates.join(format!("{stage}.reached")).exists()
    });
    std::fs::rename(&document, &backup).expect("the user moves the store document away");
    std::fs::write(gates.join(format!("{stage}.release")), "go").expect("release recording");
    let output = reply.wait_with_output().expect("reply ended");
    std::fs::rename(&backup, &document).expect("the user restores the store document");
    std::fs::remove_file(gates.join(stage)).expect("remove the hold");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(world.events_of(run, "edit-committed").is_empty());
    assert!(task_metadata(world, project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
    output
}

#[test]
fn explicit_drop_recording_failure_keeps_the_graph_and_retry_records_the_closed_draft() {
    let name = "explicit-recording";
    let (world, gates) = world_with_recording_gate(name);
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(0);
    let output = drop_while_the_task_is_moved(&world, &project, name, &gates, "withdrawal-record");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("closed but withdrawal recording failed"),
        "{output:?}"
    );
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "already-closed"
    );
    assert_eq!(
        std::fs::read_to_string(world.fakes.join("gh.close-comments.jsonl"))
            .expect("comments")
            .lines()
            .count(),
        1
    );
}

#[test]
fn explicit_drop_keeps_every_running_publication_anchor_until_it_can_be_withdrawn() {
    let name = "explicit-running";
    let world = crate::continuation::team_world(name);
    world.script("a.wait", "hold");
    world.script("b.wait", "hold");
    world.script("a.turn-open", "");
    world.script("b.turn-open", "");
    world.script("a.stops-when-interrupted", "");
    world.script("b.stops-when-interrupted", "");
    let mut plan = plan_of(
        name,
        vec![
            agent("root", &[]),
            lifecycle("a", &["root"]),
            lifecycle("b", &["root"]),
        ],
    );
    plan["concurrency"] = json!(3);
    let project = world.plan(name, &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("both lifecycle nodes to dispatch", |world| {
        world.events_of(name, "node-dispatched").len() == 3
    });
    world.until("both workers' turns to be controllable", |world| {
        world.events_of(name, "turn-started").len() == 2
    });
    let refused = explicit_drop(&world, name, "root", "drop", Some(true));
    refused
        .exited(2)
        .err_has("'a', 'b' are still in flight")
        .err_has("cancel them and wait for them to settle or park");
    assert!(world.events_of(name, "edit-committed").is_empty());
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version":4,"commands":[{"op":"cancel","id":"a"},{"op":"cancel","id":"b"}]})
                .to_string(),
        )
        .exited(0);
    world.until("the cancelled nodes to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .filter(|event| [json!("a"), json!("b")].contains(&event["labels"]["node"]))
            .count()
            == 2
    });
    world.script(
        "gh.change-read.fail",
        "the credential cannot read pull requests",
    );
    explicit_drop(&world, name, "root", "drop", Some(true))
        .exited(2)
        .err_has("its change request cannot be established");
    std::fs::remove_file(world.fakes.join("gh.change-read.fail")).expect("host restored");
    explicit_drop(&world, name, "root", "drop", Some(true)).exited(0);
    assert!(world
        .events_of(name, "edit-committed")
        .iter()
        .any(|event| event["payload"]["command"]["op"] == "drop"));
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
}

#[test]
fn explicit_drop_closes_a_cancelled_workers_draft_and_retries_timeout_safely() {
    let name = "explicit-cancel-draft";
    let world = crate::continuation::team_world(name);
    world.script("a.work", "a's change");
    world.script("a.drafts", "wip: a's draft");
    world.script("gh.edit.hold-once", "");
    let drafter = world.pr_author_graph();
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    world
        .run_from(
            &world.project,
            &["start", &project, "--detach", "--pr-author-graph", &drafter],
        )
        .exited(0);
    world.until("the worker's draft to be held during closeout", |world| {
        world.fakes.join("gh.edit.holding").is_file()
    });
    let opened = world.changes_opened();
    assert_eq!(opened.len(), 1);
    let branch = opened[0]["head"].as_str().expect("head branch");
    let number = opened[0]["number"].clone();
    explicit_drop(&world, name, "a", "detach", Some(true))
        .exited(2)
        .err_has("still in flight");
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version":4,"commands":[{"op":"cancel","id":"a"}]}).to_string(),
        )
        .exited(0);
    world.release("gh.edit.go");
    world.until("the cancelled publication to settle", |world| {
        !world.events_of(name, "node-settled").is_empty()
    });
    assert_eq!(host_state(&world, &number), "draft");
    assert!(holds_branch(&world, &world.root.join("origin.git"), branch));
    world.script("gh.close.timeout-number", &number.to_string());
    explicit_drop(&world, name, "a", "detach", Some(true))
        .exited(2)
        .err_has("graph anchors retained");
    assert!(task_metadata(&world, &project, "a")["onepipeline.change_url"].is_string());
    std::fs::remove_file(world.fakes.join("gh.close.timeout-number")).expect("host recovers");
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert_eq!(host_state(&world, &number), "closed-draft");
    assert!(!holds_branch(
        &world,
        &world.root.join("origin.git"),
        branch
    ));
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "already-closed"
    );
}

#[test]
fn explicit_drop_discovers_an_externally_opened_draft_and_retains_its_reference_for_retry() {
    let name = "explicit-external";
    let (world, gates) = world_with_recording_gate(name);
    world.script("a.work", "a's unfinished change");
    world.script("a.fail", "1");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(crate::harness::NOTHING_DRIVING);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let branch = stored["a"]["branch"].as_str().expect("preserved branch");
    assert!(!stored["a"]["change_url"].is_string());
    let checkout = world.root.join("service");
    let recovered = world
        .cmd_on(
            &crate::harness::onevcs_binary(),
            &[
                "recover",
                branch,
                "--repo",
                checkout.to_str().expect("checkout"),
                "--title",
                "feat: recover a's work",
                "--body",
                "Work recovered by a person",
            ],
        )
        .output()
        .expect("a person recovers and publishes the branch");
    assert!(recovered.status.success(), "{recovered:?}");
    let number = crate::continuation::changes_from(&world, branch)[0]["number"].clone();
    let output =
        drop_while_the_task_is_moved(&world, &project, name, &gates, "withdrawal-reference");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("task metadata set"),
        "{output:?}"
    );
    assert_eq!(host_state(&world, &number), "draft");
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    assert!(holds_branch(&world, &world.root.join("origin.git"), branch));
    world.script("gh.close.timeout-number", &number.to_string());
    explicit_drop(&world, name, "a", "detach", Some(true))
        .exited(2)
        .err_has("graph anchors retained");
    assert_eq!(host_state(&world, &number), "closed-draft");
    assert!(task_metadata(&world, &project, "a")["onepipeline.change_url"].is_string());
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
    std::fs::remove_file(world.fakes.join("gh.close.timeout-number")).expect("host recovers");
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert!(!holds_branch(
        &world,
        &world.root.join("origin.git"),
        branch
    ));
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "already-closed"
    );
}

#[test]
fn explicit_drop_of_unpublished_local_work_needs_no_change_request() {
    let name = "explicit-local";
    let world = World::new(name);
    world.repository("local-direct", &[]);
    world.script("a.work", "unfinished local work");
    world.script("a.fail", "1");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(crate::harness::NOTHING_DRIVING);
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert!(world.changes_opened().is_empty());
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

#[test]
fn explicit_drop_of_a_retry_records_withdrawal_on_its_original_task() {
    for added in [false, true] {
        let name = "explicit-lineage";
        let world = crate::continuation::team_world(name);
        world.script("a.work", "a's unfinished change");
        world.script("a.fail", "1");
        let nodes = if added {
            vec![agent("seed", &[])]
        } else {
            vec![lifecycle("a", &[])]
        };
        let project = drafted_plan(&world, name, nodes);
        relaunch(&world, name, &project).exited(if added {
            0
        } else {
            crate::harness::NOTHING_DRIVING
        });
        if added {
            world
                .run_with_stdin(
                    &["reply", name],
                    &json!({"version":4,"commands":[{"op":"add","node":lifecycle("a", &[])}]})
                        .to_string(),
                )
                .exited(0);
            world
                .run(&["adopt", name, "--attach"])
                .exited(crate::harness::NOTHING_DRIVING);
        }
        world.script("a2.work-anew", "a's completed change");
        world.run_with_stdin(&["reply", name], &json!({"version":4,"commands":[{"op":"retry","id":"a","node":lifecycle("a2", &[])}]}).to_string()).exited(0);
        world.run(&["adopt", name, "--attach"]).exited(0);
        let settled = crate::continuation::settled(&world, name, "a2");
        let branch = settled["branch"].as_str().expect("retry branch");
        let number = crate::continuation::changes_from(&world, branch)[0]["number"].clone();
        explicit_drop(&world, name, "a2", "detach", Some(true)).exited(0);
        assert_eq!(host_state(&world, &number), "closed-draft");
        assert!(!holds_branch(
            &world,
            &world.root.join("origin.git"),
            branch
        ));
        assert_eq!(
            task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
            "closed"
        );
        assert_eq!(
            world.store_tasks(&project).len(),
            if added { 2 } else { 1 },
            "retry must keep the original task"
        );
        if added {
            world.script("fresh.work-anew", "fresh work");
            world
                .run_with_stdin(
                    &["reply", name],
                    &json!({"version":4,"commands":[{"op":"add","node":lifecycle("fresh", &[])}]})
                        .to_string(),
                )
                .exited(0);
            world.run(&["adopt", name, "--attach"]).exited(0);
            explicit_drop(&world, name, "fresh", "detach", Some(true)).exited(0);
            assert_eq!(
                task_metadata(&world, &project, "fresh")["onepipeline.withdrawal"]["closed"],
                "closed"
            );
        }
    }
}

#[test]
fn explicit_drop_preserves_work_landed_from_evidence_even_when_the_store_is_stale() {
    let name = "explicit-evidence";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[])]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let branch = stored["a"]["branch"].as_str().expect("draft branch");
    let number = crate::continuation::changes_from(&world, branch)[0]["number"].clone();
    let checkout = world.root.join("service");
    crate::harness::git(&world, &checkout, &["fetch", "origin", branch]);
    crate::harness::git(
        &world,
        &checkout,
        &["cherry-pick", "--no-commit", "FETCH_HEAD"],
    );
    crate::harness::git(
        &world,
        &checkout,
        &["commit", "-m", "feat: land a outside its draft"],
    );
    crate::harness::git(&world, &checkout, &["push", "origin", "main"]);
    let commit = crate::harness::git(&world, &checkout, &["rev-parse", "HEAD"]);
    world.run_with_stdin(&["reply", name], &json!({"version":4,"commands":[{
        "op":"settle", "id":"a", "outcome":"done", "evidence":"a's work was cherry-picked onto main", "landing":commit.trim()
    }]}).to_string()).exited(0);
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.settlement"]["landing"],
        "unlanded",
        "the journey needs the store to lag the journal's landing"
    );
    explicit_drop(&world, name, "a", "detach", Some(true)).exited(0);
    assert_eq!(host_state(&world, &number), "draft");
    assert!(!world.fakes.join("gh.close-comments.jsonl").exists());
    assert!(holds_branch(&world, &world.root.join("origin.git"), branch));
    assert!(task_metadata(&world, &project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

/// `a` settled a draft beside `b`'s; a person withdraws `a` and adds `a2`, pinned to `a`'s
/// branch, to replace it — `b` keeps the plan a member once the replacement goes too. Answers the project, `a`'s branch, its change request's host number and its URL.
fn replaced_draft(world: &World, name: &str) -> (String, String, Value, String) {
    world.script("a.work-anew", "a's change");
    world.script("a2.work-anew", "a2's change");
    world.script("b.work-anew", "b's change");
    let project = drafted_plan(world, name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    relaunch(world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(world, &project);
    let branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let change = crate::continuation::changes_from(world, &branch)[0].clone();
    let change_url = stored["a"]["change_url"]
        .as_str()
        .expect("a's change request")
        .to_owned();
    withdraw(world, &project, "a");
    let mut replacement = lifecycle("a2", &[]);
    replacement["branch"] = json!(branch);
    world.add_task(name, "001-a2", &replacement, &[]);
    (project, branch, change["number"].clone(), change_url)
}

/// The `check-in` surfaces run `run` queued whose message names every one of `words`.
fn check_ins_naming(world: &World, run: &str, words: &[&str]) -> Vec<Value> {
    world
        .queued_surfaces(run)
        .into_iter()
        .filter(|surface| {
            surface["kind"] == "check-in"
                && words.iter().all(|word| {
                    surface["message"]
                        .as_str()
                        .is_some_and(|message| message.contains(word))
                })
        })
        .collect()
}

/// Assert the kept change `number` is still an open draft, its `branch` still on the origin,
/// and nothing closed or recorded on `a`'s task.
fn still_kept(world: &World, project: &str, number: &Value, branch: &str) {
    assert_eq!(host_state(world, number), "draft");
    assert!(
        holds_branch(world, &world.root.join("origin.git"), branch),
        "the origin lost {branch}"
    );
    assert!(
        !world.fakes.join("gh.close-comments.jsonl").exists(),
        "something was closed"
    );
    assert!(task_metadata(world, project, "a")
        .get("onepipeline.withdrawal")
        .is_none());
}

/// A replacement pinned to a withdrawn draft's branch: the launch keeps the draft open and its
/// branch on the origin, says so naming the change, the branch and the replacement on stderr
/// and on a `check-in`, and records no close. The replacement then continues the branch,
/// adopts the same change request and settles `done`, so the next launch hands the change over
/// to it — said the same way — and still closes nothing.
#[test]
fn a_replacement_pinned_to_a_withdrawn_drafts_branch_keeps_it_and_takes_it_over() {
    let name = "withdrawn-replaced";
    let world = crate::continuation::team_world(name);
    let (project, branch, number, change_url) = replaced_draft(&world, name);

    let again = format!("{name}-2");
    let launched = relaunch(&world, &again, &project);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{again}' keeps the change request {change_url} and branch \
         '{branch}' of withdrawn node 'a' open, because node 'a2' still continues that branch"
    ));
    assert_eq!(
        check_ins_naming(&world, &again, &[&change_url, &branch, "'a2'", "kept open"]).len(),
        1,
        "{:#?}",
        world.queued_surfaces(&again)
    );
    assert!(world
        .run_json(&again, "launch.json")
        .get("withdrawn")
        .is_none());
    assert_eq!(dispatched(&world, &again), ["a2"]);
    let a2 = crate::continuation::settled(&world, &again, "a2");
    assert_eq!(a2["status"], "done", "{a2}");
    assert_eq!(a2["branch"], json!(branch), "{a2}");
    assert_eq!(a2["change_url"], json!(change_url), "{a2}");
    still_kept(&world, &project, &number, &branch);

    let third = format!("{name}-3");
    let launched = relaunch(&world, &third, &project);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{third}' leaves the change request {change_url} and branch \
         '{branch}' of withdrawn node 'a' to node 'a2', which settled done with it as its own \
         change"
    ));
    assert_eq!(
        check_ins_naming(
            &world,
            &third,
            &[&change_url, &branch, "'a2'", "handed over"]
        )
        .len(),
        1,
        "{:#?}",
        world.queued_surfaces(&third)
    );
    assert!(dispatched(&world, &third).is_empty());
    still_kept(&world, &project, &number, &branch);
}

/// A replacement that settles `failed` keeps the withdrawn draft and its branch, launch after
/// launch, since a retry continues that branch; once the replacement is withdrawn itself, the
/// next launch closes the draft and deletes the branch by the usual rules.
#[test]
fn a_failed_replacement_keeps_the_withdrawn_draft_until_it_is_withdrawn_itself() {
    let name = "withdrawn-replacement-failed";
    let world = crate::continuation::team_world(name);
    let (project, branch, number, change_url) = replaced_draft(&world, name);
    world.script("a2.fail", "1");

    for run in [format!("{name}-2"), format!("{name}-3")] {
        let launched = relaunch(&world, &run, &project);
        launched.err_has(&format!(
            "keeps the change request {change_url} and branch '{branch}' of withdrawn node 'a' \
             open, because node 'a2' still continues that branch"
        ));
        assert_eq!(
            check_ins_naming(&world, &run, &[&change_url, &branch, "'a2'"]).len(),
            1,
            "{:#?}",
            world.queued_surfaces(&run)
        );
        assert_eq!(
            crate::continuation::settled(&world, &run, "a2")["status"],
            "failed"
        );
        still_kept(&world, &project, &number, &branch);
    }

    withdraw(&world, &project, "a2");
    let fourth = format!("{name}-4");
    let launched = relaunch(&world, &fourth, &project);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{fourth}' closes the change request of withdrawn node 'a' and \
         deletes its branch"
    ));
    assert!(!launched.stderr.contains("keeps the change request"));
    assert_eq!(host_state(&world, &number), "closed-draft");
    assert!(!holds_branch(
        &world,
        &world.root.join("origin.git"),
        &branch
    ));
    assert_eq!(
        task_metadata(&world, &project, "a")["onepipeline.withdrawal"]["closed"],
        "closed"
    );
}

/// An explicit drop asking to close a draft whose branch two remaining nodes are pinned to
/// keeps it as a launch does: the draft, its branch and the draft stacked on it stay open, the drop
/// says so on stderr and on a `check-in`, and nothing is recorded on the dropped task.
#[test]
fn explicit_drop_keeps_a_draft_whose_branch_a_remaining_node_continues() {
    let name = "explicit-replaced";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    world.script("c.work-anew", "c's change");
    let project = drafted_plan(
        &world,
        name,
        vec![lifecycle("a", &[]), lifecycle("c", &["a"])],
    );
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    let branch = stored["a"]["branch"]
        .as_str()
        .expect("a's branch")
        .to_owned();
    let change_url = stored["a"]["change_url"]
        .as_str()
        .expect("a's change")
        .to_owned();
    let number = crate::continuation::changes_from(&world, &branch)[0]["number"].clone();
    let stacked = stored["c"]["branch"]
        .as_str()
        .expect("c's branch")
        .to_owned();
    let stacked_number = crate::continuation::changes_from(&world, &stacked)[0]["number"].clone();
    let replacements: Vec<Value> = ["a2", "a3"]
        .into_iter()
        .map(|id| {
            let mut replacement = lifecycle(id, &[]);
            replacement["branch"] = json!(branch);
            json!({"op": "add", "node": replacement})
        })
        .collect();
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 4, "commands": replacements}).to_string(),
        )
        .exited(0);

    let dropped = explicit_drop(&world, name, "a", "detach", Some(true));
    dropped.exited(0);
    dropped.err_has(&format!(
        "onepipeline: drop keeps the change request {change_url} and branch '{branch}' of \
         withdrawn node 'a' open, because node 'a2', node 'a3' still continue that branch"
    ));
    assert_eq!(
        check_ins_naming(
            &world,
            name,
            &[&change_url, &branch, "node 'a2', node 'a3'", "kept open"]
        )
        .len(),
        1,
        "{:#?}",
        world.queued_surfaces(name)
    );
    still_kept(&world, &project, &number, &branch);
    assert_eq!(host_state(&world, &stacked_number), "draft");
    assert!(holds_branch(
        &world,
        &world.root.join("origin.git"),
        &stacked
    ));
    assert!(world
        .events_of(name, "edit-committed")
        .iter()
        .any(|event| event["payload"]["command"]["op"] == "drop"));
}

/// `a2`, pinned to the branch `a` publishes on, continues it after `a` and adopts its change
/// request: an explicit drop of `a` asking to close it hands the change over to `a2` instead,
/// saying so on stderr and on a `check-in`, and the draft and its branch stay.
#[test]
fn explicit_drop_hands_a_draft_over_to_the_node_that_adopted_it() {
    let name = "explicit-adopted";
    let world = crate::continuation::team_world(name);
    world.script("a.work-anew", "a's change");
    world.script("a2.work-anew", "a2's change");
    // `team_world` cuts each branch as `me/<plan>/<node>`.
    let branch = format!("me/{name}/a");
    // Independent, so `a2` is not stacked on the branch it continues; one dispatch at a time
    // runs it after `a`.
    let mut adopter = lifecycle("a2", &[]);
    adopter["branch"] = json!(branch);
    let project = drafted_plan(&world, name, vec![lifecycle("a", &[]), adopter]);
    relaunch(&world, name, &project).exited(0);
    let stored = crate::continuation::stored_settlements(&world, &project);
    assert_eq!(stored["a"]["branch"], json!(branch));
    assert_eq!(stored["a2"]["change_url"], stored["a"]["change_url"]);
    let change_url = stored["a"]["change_url"]
        .as_str()
        .expect("a's change")
        .to_owned();
    let number = crate::continuation::changes_from(&world, &branch)[0]["number"].clone();

    let dropped = explicit_drop(&world, name, "a", "detach", Some(true));
    dropped.exited(0);
    dropped.err_has(&format!(
        "onepipeline: drop leaves the change request {change_url} and branch '{branch}' of \
         withdrawn node 'a' to node 'a2', which settled done with it as its own change"
    ));
    assert_eq!(
        check_ins_naming(&world, name, &[&change_url, &branch, "'a2'", "handed over"]).len(),
        1,
        "{:#?}",
        world.queued_surfaces(name)
    );
    still_kept(&world, &project, &number, &branch);
}
