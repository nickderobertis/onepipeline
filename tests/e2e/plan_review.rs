//! `onepipeline plan review`: the plan-edit hook driven over every open record of a plan that
//! lacks a valid attestation of a kind under a bar, each pass recorded as that attestation.
//!
//! Each journey drives the compiled binary over a real `local-md` store with a real hook — a
//! shell script this suite writes, which keeps every document it is handed and answers with the
//! exit status a journey arms for the record's node — and reads each attestation back through
//! the linked `onetaskgraph` engine's own check, the one `onetaskgraph project attestation
//! check` makes.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary
// over the real `onetaskgraph` and real folders of Markdown. The hook is the host's own
// command, and this suite supplies a real one. `harness.rs` carries the full rationale.

use std::path::PathBuf;

use onetaskgraph_core::attestation::{AttestationKind, AttestationLabel};
use onetaskgraph_plugin_api::{MetadataKey, MetadataRecord, StatusCategory};
use serde_json::{json, Value};

use crate::harness::{agent, global, plan_of, posix_script, shell_path, World, REFUSED};

/// The attestation kind every journey reviews under.
const KIND: &str = "plan-review";

/// The bar every journey reviews against.
const BAR: &str = "sha256:the-bar";

/// The `--by` every journey attests as.
const BY: &str = "review-plan";

/// What the contract's `generic_primitives` block states about one of its keys.
fn stated(key: &str) -> Value {
    let contract = std::fs::read_to_string(crate::harness::repo_file("docs/contract.md"))
        .expect("the contract ships");
    let block = contract
        .split("```json")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .find(|block| block.contains("\"generic_primitives\""))
        .expect("the contract carries the generic_primitives block");
    serde_json::from_str::<Value>(block).expect("a contract block is JSON")["generic_primitives"]
        [key]
        .clone()
}

/// The exit `plan review` gives `verdict`, as the contract states it.
fn exit(verdict: &str) -> i32 {
    i32::try_from(
        stated("plan_review_exits")[verdict]
            .as_i64()
            .expect("an exit"),
    )
    .expect("a small exit")
}

/// An agent node carrying a title, so a run's write-back leaves its title as it stands.
fn titled(id: &str, deps: &[&str]) -> Value {
    let mut node = agent(id, deps);
    node["title"] = json!(format!("feat: {id}"));
    node
}

/// The hook: it keeps each document under `review.<n>.json`, removes the file
/// `review.remove-<node>` names where there is one, and exits with `review.exit-<node>`'s
/// status — `project` for the project — or `0` where there is none. Refusing, it says `summary
/// for <node>` on stdout and `full reason for <node>` on stderr, or only the second where
/// `review.voice-<node>` says `stderr`, and nothing where it says `silent`.
fn hook(world: &World) -> PathBuf {
    let base = shell_path(&world.root.join("review"));
    posix_script(
        &world.root,
        "review-hook",
        &format!(
            "n=$(( $(cat '{base}.count' 2>/dev/null || echo 0) + 1 ))\n\
             echo $n > '{base}.count'\n\
             cat > '{base}.'$n'.json'\n\
             node=$(sed -n 's/.*\"op\":\"review\",\"node\":{{\"id\":\"\\([^\"]*\\)\".*/\\1/p' '{base}.'$n'.json')\n\
             [ -n \"$node\" ] || node=project\n\
             if [ -f '{base}.remove-'$node ]; then rm -f \"$(cat '{base}.remove-'$node)\"; fi\n\
             code=$(cat '{base}.exit-'$node 2>/dev/null || echo 0)\n\
             voice=$(cat '{base}.voice-'$node 2>/dev/null || echo both)\n\
             if [ \"$code\" = 1 ] && [ \"$voice\" = both ]; then echo; echo \"summary for $node\"; fi\n\
             if [ \"$code\" = 1 ] && [ \"$voice\" != silent ]; then echo \"full reason for $node\" >&2; fi\n\
             exit $code"
        ),
    )
}

/// Arm the hook to exit `code` for `node`'s record — `project` for the project's.
fn arm(world: &World, node: &str, code: i32) {
    std::fs::write(
        world.root.join(format!("review.exit-{node}")),
        code.to_string(),
    )
    .expect("the hook is armed");
}

/// Every document the hook has been handed, in order.
fn documents(world: &World) -> Vec<Value> {
    let count = std::fs::read_to_string(world.root.join("review.count"))
        .map(|count| count.trim().parse::<usize>().expect("the hook counts"))
        .unwrap_or(0);
    (1..=count)
        .map(|n| {
            let path = world.root.join(format!("review.{n}.json"));
            serde_json::from_slice(&std::fs::read(&path).expect("the hook kept its stdin"))
                .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
        })
        .collect()
}

/// Each record the hook was offered, by its qualified id.
fn offered(world: &World) -> Vec<String> {
    documents(world)
        .iter()
        .map(|document| {
            assert_eq!(document["op"], "review", "{document}");
            document["record"]["id"]
                .as_str()
                .expect("a record id")
                .to_owned()
        })
        .collect()
}

/// The qualified id of the task carrying `node` in `project`.
fn task_id(world: &World, project: &str, node: &str) -> String {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .and_then(|task| task["id"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("the board holds no item for {node}"))
}

/// Move the task carrying `node` into `category`, through the store, as a person would.
fn set_status(world: &World, project: &str, node: &str, category: StatusCategory, name: &str) {
    let id = global(&task_id(world, project, node));
    let update = onetaskgraph_plugin_api::TaskUpdate {
        status: Some(onetaskgraph_plugin_api::Status {
            category,
            name: name.to_owned(),
        }),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store refused the status: {why}"));
}

/// Close the task carrying `node` as the engine closes one it cancelled itself: cancelled on the
/// board, beside a stored settlement saying so.
fn engine_cancelled(world: &World, project: &str, node: &str) {
    let id = global(&task_id(world, project, node));
    let key = |name| MetadataKey::new(name).expect("a metadata key");
    // llmlint: ignore-block[tests_mirror_real_usage] no CLI path leaves a task the engine
    // cancelled on the board without a run to drive it there — `stop` ends the driver without
    // projecting and a channel cancel parks — so this writes the stored input that state is,
    // exactly as `withdrawn.rs`'s engine-cancelled journey does.
    let update = onetaskgraph_plugin_api::TaskUpdate {
        status: Some(onetaskgraph_plugin_api::Status {
            category: StatusCategory::Cancelled,
            name: "cancelled".to_owned(),
        }),
        metadata_set: std::collections::BTreeMap::from([
            (
                key("onepipeline.settlement"),
                json!({"status": "cancelled"}),
            ),
            (key("onepipeline.projected_status"), json!("cancelled")),
        ]),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    // llmlint: ignore-end[tests_mirror_real_usage]
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store refused the cancellation: {why}"));
}

/// Every key `plan writeback-keys` names, in either list: the exclusions a host passes
/// `onetaskgraph task attest --exclude` today.
fn writeback_keys(world: &World) -> Vec<String> {
    let keys = world.run(&["plan", "writeback-keys", "--json"]).json();
    let mut all: Vec<String> = ["task", "project"]
        .iter()
        .flat_map(|scope| keys[scope].as_array().expect("a key list").clone())
        .map(|key| key.as_str().expect("a key").to_owned())
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Attest `id` as a host does today: through the store's own `attest`, under `bar`, leaving
/// out every key `plan writeback-keys` names.
fn host_attests(world: &World, record: MetadataRecord, id: &str, bar: &str) {
    let request = onetaskgraph_core::AttestRequest {
        id: global(id),
        kind: AttestationKind::new(KIND).expect("a kind"),
        by: AttestationLabel::new("--by", "a-host").expect("a label"),
        bar: AttestationLabel::new("--bar", bar).expect("a label"),
        excludes: writeback_keys(world)
            .iter()
            .map(|key| MetadataKey::new(key.as_str()).expect("a metadata key"))
            .collect(),
        note: None,
        if_version: None,
    };
    world
        .store_call(|engine| async move { engine.attest(record, &request).await })
        .unwrap_or_else(|why| panic!("the store refused the attestation: {why}"));
}

/// What the linked `onetaskgraph` engine's check answers of `id`'s attestation under the bar:
/// `valid`, `void` or `absent`.
fn checked(world: &World, record: MetadataRecord, id: &str) -> String {
    let id = global(id);
    let kind = AttestationKind::new(KIND).expect("a kind");
    let bar = AttestationLabel::new("--bar", BAR).expect("a label");
    let check = world
        .store_call(|engine| async move {
            engine
                .check_attestation(record, &id, &kind, Some(&bar))
                .await
        })
        .unwrap_or_else(|why| panic!("the store could not check the attestation: {why}"));
    serde_json::to_value(check.state)
        .expect("a state")
        .as_str()
        .expect("a word")
        .to_owned()
}

/// `plan review` over `project`, with `extra` flags.
fn review(world: &World, project: &str, extra: &[&str]) -> crate::harness::Run {
    let mut args = vec![
        "plan", "review", project, "--kind", KIND, "--bar", BAR, "--by", BY,
    ];
    args.extend(extra);
    world.run(&args)
}

/// A launch config naming the hook.
fn config(world: &World) -> String {
    let path = world.root.join("review-launch.json");
    std::fs::write(
        &path,
        json!({
            "schema_version": 14,
            "plan_edit_hook": {"command": [hook(world).display().to_string()], "timeout_seconds": 60},
        })
        .to_string(),
    )
    .expect("the launch config is written");
    path.display().to_string()
}

/// Over a plan of open, done and withdrawn tasks, one of the open ones attested beforehand by a
/// host with the exclusions it passes today: the review offers exactly the open tasks lacking a
/// valid attestation, then the project, attests each pass so that the store's own check answers
/// it `valid`, and a second review offers nothing. A run then settles the plan, its write-back
/// writing its keys onto every task, and every pass still checks `valid`.
#[test]
fn a_review_offers_each_open_unattested_record_attests_each_pass_and_offers_it_once() {
    let world = World::new("plan-review-passes");
    let project = world.plan(
        "reviewpass",
        &plan_of(
            "reviewpass",
            vec![
                titled("route", &[]),
                titled("retired", &[]),
                titled("docs", &["route", "retired"]),
                titled("attested", &[]),
                titled("shipped", &[]),
                titled("spike", &[]),
            ],
        ),
    );
    set_status(&world, &project, "shipped", StatusCategory::Done, "done");
    crate::withdrawn::withdraw(&world, &project, "spike");
    engine_cancelled(&world, &project, "retired");
    let id = |node: &str| task_id(&world, &project, node);
    host_attests(&world, MetadataRecord::Task, &id("attested"), BAR);
    assert_eq!(
        checked(&world, MetadataRecord::Task, &id("attested")),
        "valid"
    );
    let launch = config(&world);
    hook(&world);

    let reviewed = review(&world, &project, &["--launch-config", &launch]);
    reviewed.exited(exit("all_valid"));
    assert_eq!(
        offered(&world),
        [id("route"), id("docs"), project.clone()],
        "the review offered other records than the open, unattested ones and the project"
    );
    assert_eq!(
        reviewed.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {}", id("route")),
            format!("attested {}", id("docs")),
            format!("attested {project}"),
            format!(
                "reviewed 3 records of {project}; 1 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    for node in ["route", "docs", "attested"] {
        assert_eq!(
            checked(&world, MetadataRecord::Task, &id(node)),
            "valid",
            "{node}"
        );
    }
    assert_eq!(checked(&world, MetadataRecord::Project, &project), "valid");
    // The plan each record was judged beside holds the open and done tasks alone: the
    // withdrawn task, the one the engine cancelled, and every edge touching either are left out.
    for document in documents(&world) {
        let context = &document["context"];
        let mut held: Vec<&str> = context["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .map(|task| task["node"].as_str().expect("a node"))
            .collect();
        held.sort_unstable();
        assert_eq!(held, ["attested", "docs", "route", "shipped"], "{context}");
        assert_eq!(
            context["edges"],
            json!([{"from": id("route"), "to": id("docs")}]),
            "{context}"
        );
    }
    // The done, withdrawn and engine-cancelled tasks are never offered, and hold nothing.
    for node in ["shipped", "spike", "retired"] {
        assert_eq!(
            checked(&world, MetadataRecord::Task, &id(node)),
            "absent",
            "{node}"
        );
    }
    // Under another bar, every record is offered again.
    let other = AttestationLabel::new("--bar", "sha256:another-bar").expect("a label");
    let route = global(&id("route"));
    let kind = AttestationKind::new(KIND).expect("a kind");
    let moved = world
        .store_call(|engine| async move {
            engine
                .check_attestation(MetadataRecord::Task, &route, &kind, Some(&other))
                .await
        })
        .expect("the store checks it");
    assert!(
        !moved.is_valid(),
        "a pass is valid under a bar it was not recorded against"
    );

    let again = review(&world, &project, &["--launch-config", &launch, "--json"]);
    again.exited(exit("all_valid"));
    assert_eq!(
        offered(&world).len(),
        3,
        "a record already attested was offered again"
    );
    assert_eq!(
        again.json(),
        json!({"project": project, "kind": KIND, "bar": BAR, "records": [],
               "already_valid": 4, "accepted": true})
    );

    // A pass whose content then moves is void, and is offered again — that record alone.
    let moved_route = global(&id("route"));
    let edit = onetaskgraph_plugin_api::TaskUpdate {
        content: Some(
            "## What\nDo route, versioned.\n\n## Acceptance criteria\n- route is done.".to_owned(),
        ),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&moved_route, &edit).await })
        .unwrap_or_else(|why| panic!("the store refused the edit: {why}"));
    assert_eq!(checked(&world, MetadataRecord::Task, &id("route")), "void");
    let before = offered(&world).len();
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    assert_eq!(offered(&world)[before..], [id("route")]);
    assert_eq!(checked(&world, MetadataRecord::Task, &id("route")), "valid");

    // A run settles the plan: its write-back writes the run's keys onto each task, and no
    // pass is voided by them.
    let before: Vec<Value> = world.store_tasks(&project);
    world.run(&["start", &project, "--attach"]).settled();
    let keys = writeback_keys(&world);
    let route = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "route")
        .expect("route is on the board");
    assert!(
        keys.iter()
            .any(|key| route["item"]["metadata"].get(key).is_some()),
        "the run wrote none of its keys onto route: {route}"
    );
    assert_ne!(before, world.store_tasks(&project), "the run wrote nothing");
    for node in ["route", "docs", "attested"] {
        assert_eq!(
            checked(&world, MetadataRecord::Task, &id(node)),
            "valid",
            "the run's write-back voided {node}'s pass"
        );
    }
}

/// A refused task records nothing, the next task is still offered, and the project is left
/// unoffered; the report names each outcome, the full reason is on stderr, and the verb exits
/// with its refusal. A record the hook cannot judge stops the review there — nothing after it
/// is offered — and the verb exits as not answered.
#[test]
fn a_refusal_records_nothing_and_holds_the_project_and_an_unjudged_record_stops_the_review() {
    let world = World::new("plan-review-refusals");
    let nodes = || {
        vec![
            titled("route", &[]),
            titled("docs", &[]),
            titled("check", &[]),
        ]
    };
    let project = world.plan("reviewrefuse", &plan_of("reviewrefuse", nodes()));
    let id = |node: &str| task_id(&world, &project, node);
    let path = hook(&world).display().to_string();
    arm(&world, "docs", 1);

    let refused = review(&world, &project, &["--plan-edit-hook", &path]);
    refused.exited(exit("record_refused"));
    assert_eq!(offered(&world), [id("route"), id("docs"), id("check")]);
    assert_eq!(
        refused.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {}", id("route")),
            format!("refused {}: summary for docs", id("docs")),
            format!("attested {}", id("check")),
            format!("not offered {project}: a task of the plan was refused"),
            format!(
                "reviewed 3 records of {project}; 0 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    assert!(
        refused.stderr.contains("full reason for docs"),
        "{}",
        refused.stderr
    );
    assert_eq!(checked(&world, MetadataRecord::Task, &id("docs")), "absent");
    assert_eq!(checked(&world, MetadataRecord::Project, &project), "absent");
    assert_eq!(checked(&world, MetadataRecord::Task, &id("check")), "valid");

    // The same refusal, as one object: only the refused task is offered again.
    let json = review(&world, &project, &["--plan-edit-hook", &path, "--json"]);
    json.exited(exit("record_refused"));
    assert_eq!(
        json.json(),
        json!({"project": project, "kind": KIND, "bar": BAR,
               "records": [
                   {"id": id("docs"), "record": "task", "outcome": "refused",
                    "summary": "summary for docs", "full_reason": "full reason for docs\n"},
                   {"id": project, "record": "project", "outcome": "not-offered",
                    "summary": "a task of the plan was refused", "full_reason": null}],
               "already_valid": 2, "accepted": false})
    );
    // A record the hook cannot judge stops the review: on a fresh plan, the first is
    // unjudged and nothing after it is offered.
    let second = world.plan("reviewunjudged", &plan_of("reviewunjudged", nodes()));
    let before = offered(&world).len();
    arm(&world, "route", REFUSED);
    let unjudged = review(&world, &second, &["--plan-edit-hook", &path, "--json"]);
    unjudged.exited(exit("not_answered"));
    let route = task_id(&world, &second, "route");
    assert_eq!(&offered(&world)[before..], std::slice::from_ref(&route));
    let report = unjudged.json();
    assert_eq!(report["accepted"], false);
    assert_eq!(report["records"][0]["id"], route);
    assert_eq!(report["records"][0]["outcome"], "unjudged");
    assert!(
        report["records"][0]["full_reason"]
            .as_str()
            .expect("why")
            .contains(&format!("exited {REFUSED}")),
        "{report}"
    );
    assert_eq!(report["records"][1]["outcome"], "not-offered");
    assert_eq!(report["records"].as_array().expect("records").len(), 2);
    assert_eq!(checked(&world, MetadataRecord::Task, &route), "absent");
    let text = review(&world, &second, &["--plan-edit-hook", &path]);
    text.exited(exit("not_answered"));
    assert!(
        text.stdout.starts_with(&format!(
            "unjudged {route}: the plan-edit hook could not judge it (it exited {REFUSED}"
        )),
        "{}",
        text.stdout
    );
}

/// No hook declared — no flag, and a launch config naming none — a kind no attestation can
/// carry, and a project the store does not hold each exit as not answered before anything is
/// offered, naming why; and `--plan-edit-hook` replaces the launch config's hook entirely.
#[test]
fn no_hook_or_no_plan_is_refused_before_anything_is_offered() {
    let world = World::new("plan-review-refused");
    let project = world.plan(
        "reviewnone",
        &plan_of("reviewnone", vec![titled("route", &[])]),
    );
    let bare = world.root.join("bare-launch.json");
    std::fs::write(&bare, json!({"schema_version": 14}).to_string()).expect("written");
    let bare = bare.display().to_string();
    for extra in [vec![], vec!["--launch-config", bare.as_str()]] {
        let refused = review(&world, &project, &extra);
        refused.exited(exit("not_answered"));
        assert!(
            refused.stderr.contains("plan_edit_hook"),
            "{}",
            refused.stderr
        );
        assert!(refused.stdout.is_empty(), "{}", refused.stdout);
    }
    let path = hook(&world).display().to_string();
    // A kind the store's attestations cannot carry is refused by its flag.
    let bad = world.run(&[
        "plan",
        "review",
        &project,
        "--kind",
        "two words",
        "--bar",
        BAR,
        "--by",
        BY,
        "--plan-edit-hook",
        &path,
    ]);
    bad.exited(exit("not_answered"));
    assert!(bad.stderr.contains("--kind"), "{}", bad.stderr);
    // The flag replaces the launch config's hook: a config whose hook could judge nothing is
    // never run beside the flag, whose hook reviews the plan.
    let ran = world.root.join("never.ran");
    let never = posix_script(
        &world.root,
        "never-hook",
        &format!("echo ran > '{}'\nexit 2", shell_path(&ran)),
    );
    let declared = world.root.join("declared-launch.json");
    std::fs::write(
        &declared,
        json!({"schema_version": 14,
               "plan_edit_hook": {"command": [never.display().to_string()], "timeout_seconds": 5}})
        .to_string(),
    )
    .expect("written");
    let declared = declared.display().to_string();
    review(&world, &project, &["--launch-config", &declared])
        .exited(exit("not_answered"))
        .out_has("unjudged");
    std::fs::remove_file(&ran).expect("the config's hook ran alone");
    assert!(
        documents(&world).is_empty(),
        "the flag's hook ran without the flag"
    );
    review(
        &world,
        &project,
        &["--launch-config", &declared, "--plan-edit-hook", &path],
    )
    .exited(exit("all_valid"));
    assert!(!ran.exists(), "the config's hook ran beside the flag");
    let route = task_id(&world, &project, "route");
    assert_eq!(offered(&world), [route.clone(), project.clone()]);
    assert_eq!(checked(&world, MetadataRecord::Task, &route), "valid");

    let missing = format!("{}-nowhere", project);
    let before = documents(&world).len();
    review(&world, &missing, &["--plan-edit-hook", &path]).exited(exit("not_answered"));
    assert_eq!(
        documents(&world).len(),
        before,
        "a record of no plan was offered"
    );
}

/// A pass whose attestation the store cannot record — its task gone from the board by the
/// time the pass is recorded — stops the review: what was recorded before it stays reported,
/// nothing after it is offered, and the verb exits as not answered, naming the record on
/// stderr. So does a project the store can no longer be asked about once its tasks are
/// reviewed.
#[test]
fn a_pass_whose_attestation_cannot_be_recorded_stops_the_review() {
    let world = World::new("plan-review-unrecorded");
    let name = "reviewunrecorded";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                titled("route", &[]),
                titled("docs", &[]),
                titled("check", &[]),
            ],
        ),
    );
    let id = |node: &str| task_id(&world, &project, node);
    let (route, docs) = (id("route"), id("docs"));
    let board = world
        .store()
        .join("tasks")
        .join(crate::harness::project_id(name));
    let file = board.join("001-docs.md");
    assert!(file.is_file(), "{} is not docs's task", file.display());
    std::fs::write(world.root.join("review.remove-docs"), shell_path(&file))
        .expect("the removal is armed");
    let path = hook(&world).display().to_string();
    let stopped = review(&world, &project, &["--plan-edit-hook", &path, "--json"]);
    stopped.exited(exit("not_answered"));
    assert_eq!(offered(&world), [route.clone(), docs.clone()]);
    assert!(
        stopped.stderr.contains(&docs) && stopped.stderr.contains("could not be recorded"),
        "{}",
        stopped.stderr
    );
    // The one object, still: the pass recorded before it, and not accepted.
    assert_eq!(
        stopped.json(),
        json!({"project": project, "kind": KIND, "bar": BAR,
               "records": [{"id": route, "record": "task", "outcome": "attested",
                            "summary": null, "full_reason": null}],
               "already_valid": 0, "accepted": false})
    );
    assert_eq!(checked(&world, MetadataRecord::Task, &route), "valid");
    assert_eq!(
        checked(&world, MetadataRecord::Task, &id("check")),
        "absent"
    );

    // A task the store cannot answer about by the time its record is checked: the outcomes
    // before it are still the report, and nothing after it is offered.
    let third = world.plan(
        "reviewvanish",
        &plan_of(
            "reviewvanish",
            vec![
                titled("first", &[]),
                titled("second", &[]),
                titled("third", &[]),
            ],
        ),
    );
    let first = task_id(&world, &third, "first");
    let vanishing = world
        .store()
        .join("tasks")
        .join(crate::harness::project_id("reviewvanish"))
        .join("001-second.md");
    assert!(
        vanishing.is_file(),
        "{} is not second's task",
        vanishing.display()
    );
    std::fs::write(
        world.root.join("review.remove-first"),
        shell_path(&vanishing),
    )
    .expect("the removal is armed");
    let before = offered(&world).len();
    let vanished = review(&world, &third, &["--plan-edit-hook", &path]);
    vanished.exited(exit("not_answered"));
    assert_eq!(&offered(&world)[before..], std::slice::from_ref(&first));
    assert_eq!(
        vanished.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {first}"),
            format!(
                "reviewed 1 record of {third}; 0 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    assert!(
        vanished.stderr.contains("001-second"),
        "{}",
        vanished.stderr
    );
    assert_eq!(
        checked(
            &world,
            MetadataRecord::Task,
            &task_id(&world, &third, "third")
        ),
        "absent"
    );

    // A project the store cannot answer about once its tasks are reviewed: the tasks'
    // outcomes are still the report, and the verb exits as not answered.
    let second = world.plan(
        "reviewgone",
        &plan_of("reviewgone", vec![titled("ship", &[])]),
    );
    let ship = task_id(&world, &second, "ship");
    let home = world
        .store()
        .join("projects")
        .join(format!("{}.md", crate::harness::project_id("reviewgone")));
    assert!(home.is_file(), "{} is not the project", home.display());
    std::fs::write(world.root.join("review.remove-ship"), shell_path(&home))
        .expect("the removal is armed");
    let gone = review(&world, &second, &["--plan-edit-hook", &path]);
    gone.exited(exit("not_answered"));
    assert_eq!(
        gone.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {ship}"),
            format!(
                "reviewed 1 record of {second}; 0 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    assert!(gone.stderr.contains(&second), "{}", gone.stderr);
}

/// The project is offered last, once every task passed: a refusal of it records nothing and
/// exits with the refusal, and a project the hook cannot judge exits as not answered — each
/// named in the report — while the tasks it passed stay attested.
#[test]
fn the_project_refused_or_unjudged_records_nothing_and_says_so() {
    let world = World::new("plan-review-project");
    let project = world.plan(
        "reviewproject",
        &plan_of("reviewproject", vec![titled("route", &[])]),
    );
    let route = task_id(&world, &project, "route");
    let path = hook(&world).display().to_string();

    arm(&world, "project", 1);
    let refused = review(&world, &project, &["--plan-edit-hook", &path]);
    refused.exited(exit("record_refused"));
    assert_eq!(offered(&world), [route.clone(), project.clone()]);
    assert_eq!(
        refused.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {route}"),
            format!("refused {project}: summary for project"),
            format!(
                "reviewed 2 records of {project}; 0 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    assert!(
        refused.stderr.contains("full reason for project"),
        "{}",
        refused.stderr
    );
    assert_eq!(checked(&world, MetadataRecord::Project, &project), "absent");
    assert_eq!(checked(&world, MetadataRecord::Task, &route), "valid");

    arm(&world, "project", REFUSED);
    let unjudged = review(&world, &project, &["--plan-edit-hook", &path, "--json"]);
    unjudged.exited(exit("not_answered"));
    let report = unjudged.json();
    assert_eq!(report["already_valid"], 1, "{report}");
    assert_eq!(report["accepted"], false, "{report}");
    assert_eq!(
        report["records"],
        json!([{"id": project, "record": "project", "outcome": "unjudged",
                "summary": "the plan-edit hook could not judge it",
                "full_reason": format!("it exited {REFUSED}")}])
    );
    assert_eq!(checked(&world, MetadataRecord::Project, &project), "absent");
}

/// A refusal is shown by the first non-empty line of the hook's stdout, else of its stderr,
/// else by the words a refusal that said nothing is shown by.
#[test]
fn a_refusal_saying_nothing_on_stdout_is_shown_by_its_stderr_or_by_its_silence() {
    let world = World::new("plan-review-voices");
    let project = world.plan(
        "reviewvoices",
        &plan_of(
            "reviewvoices",
            vec![titled("loud", &[]), titled("quiet", &[])],
        ),
    );
    let id = |node: &str| task_id(&world, &project, node);
    for (node, voice) in [("loud", "stderr"), ("quiet", "silent")] {
        arm(&world, node, 1);
        std::fs::write(world.root.join(format!("review.voice-{node}")), voice)
            .expect("the voice is armed");
    }
    let path = hook(&world).display().to_string();
    let refused = review(&world, &project, &["--plan-edit-hook", &path, "--json"]);
    refused.exited(exit("record_refused"));
    let records = refused.json()["records"].clone();
    assert_eq!(records[0]["id"], id("loud"));
    assert_eq!(records[0]["summary"], "full reason for loud");
    assert_eq!(records[0]["full_reason"], "full reason for loud\n");
    assert_eq!(records[1]["id"], id("quiet"));
    assert_eq!(
        records[1]["summary"],
        "it refused and said nothing on stderr"
    );
    assert_eq!(records[1]["full_reason"], "");
    assert_eq!(checked(&world, MetadataRecord::Task, &id("loud")), "absent");
}
