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

/// What the contract's `plan_outputs` block states about one of its keys.
fn outputs_stated(key: &str) -> Value {
    let contract = std::fs::read_to_string(crate::harness::repo_file("docs/contract.md"))
        .expect("the contract ships");
    let block = contract
        .split("```json")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .find(|block| block.contains("\"registration_key\": \"plan_output\""))
        .expect("the contract carries the plan_outputs block");
    serde_json::from_str::<Value>(block).expect("a contract block is JSON")["plan_outputs"][key]
        .clone()
}

/// Why an output was left unoffered, as the contract's `not_offered` names it: after a refused
/// task (`0`), after a record left unjudged (`1`), after a refused project (`2`).
fn held_back(why: usize) -> String {
    outputs_stated("not_offered")[why]
        .as_str()
        .expect("a reason")
        .to_owned()
}

/// What an output's review bar starts with, as the contract's `review_bar` composes it from
/// [`BAR`]: everything but the plan digest's hex.
fn bound_prefix() -> String {
    outputs_stated("review_bar")
        .as_str()
        .expect("the composition")
        .replace("<--bar>", BAR)
        .replace("<plan digest>", "sha256:")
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
/// status — `project` for the project, and [`doc_key`] for an output — or `0` where there is
/// none. Refusing, it says `summary for <node>` on stdout and `full reason for <node>` on stderr,
/// or only the second where `review.voice-<node>` says `stderr`, and nothing where it says
/// `silent`.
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
             doc=$(sed -n 's/.*\"record\":{{\"kind\":\"document\",\"id\":\"\\([^\"]*\\)\"}}.*/\\1/p' '{base}.'$n'.json')\n\
             if [ -n \"$doc\" ]; then doc=${{doc##*/}}; node=doc-${{doc##*:}}; fi\n\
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
    checked_version(world, record, id).0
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

/// The `digest_version` of the record the linked engine's check reads for `id`, beside the
/// check's answer.
fn checked_version(world: &World, record: MetadataRecord, id: &str) -> (String, Option<u32>) {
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
    let state = serde_json::to_value(check.state)
        .expect("a state")
        .as_str()
        .expect("a word")
        .to_owned();
    (state, check.record.map(|record| record.digest_version))
}

/// A task whose body carries a bullet list and a fenced block: the presentation a tracker
/// rewrites.
fn formatted(id: &str) -> Value {
    let mut node = titled(id, &[]);
    node["task"] = json!(format!(
        "## What\nDo {id}.\n\n- first step\n- second step\n\n```sh\nrun {id}\n```\n\n\
         ## Acceptance criteria\n- {id} is done."
    ));
    node
}

/// Every record a review attests carries the versioned canonical-Markdown digest — version 2 —
/// and reads valid to the linked engine's check; a tracker that rewrites only each task's Markdown
/// presentation (its bullet characters and its fence) leaves every record valid, so a second
/// review judges none of them again.
#[test]
fn a_review_records_canonical_digests_and_a_presentation_rewrite_is_judged_again_nowhere() {
    let world = World::new("plan-review-canonical");
    let project = world.plan(
        "reviewcanon",
        &plan_of("reviewcanon", vec![formatted("route"), formatted("docs")]),
    );
    let id = |node: &str| task_id(&world, &project, node);
    let launch = config(&world);

    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    assert_eq!(offered(&world), [id("route"), id("docs"), project.clone()]);
    for (record, held) in [
        (MetadataRecord::Task, id("route")),
        (MetadataRecord::Task, id("docs")),
        (MetadataRecord::Project, project.clone()),
    ] {
        assert_eq!(
            checked_version(&world, record, &held),
            ("valid".to_owned(), Some(2)),
            "{held}'s review is not a valid version-2 record"
        );
    }

    // A tracker rewrites each task's Markdown: `*` bullets and a `~~~` fence, the same words.
    for node in ["route", "docs"] {
        let held = world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .expect("the task is on the board");
        let stored = held["item"]["content"].as_str().expect("a body").to_owned();
        let rewritten = stored
            .replace("\n- ", "\n* ")
            .replace("```sh\n", "~~~~sh\n")
            .replace("\n```", "\n~~~~");
        assert!(
            rewritten.contains("* first step") && rewritten.contains("~~~~sh\nrun "),
            "the stored body holds no list and fence to rewrite: {stored}"
        );
        let task = global(&id(node));
        let edit = onetaskgraph_plugin_api::TaskUpdate {
            content: Some(rewritten.clone()),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        };
        world
            .store_call(|engine| async move { engine.update_task(&task, &edit).await })
            .unwrap_or_else(|why| panic!("the store refused the rewrite: {why}"));
        let now = world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .expect("the task is on the board");
        assert_eq!(now["item"]["content"], json!(rewritten), "{node}");
    }

    let before = offered(&world).len();
    let again = review(&world, &project, &["--launch-config", &launch, "--json"]);
    again.exited(exit("all_valid"));
    assert_eq!(
        offered(&world)[before..],
        [] as [String; 0],
        "a record only its presentation moved was judged again"
    );
    assert_eq!(
        again.json(),
        json!({"project": project, "kind": KIND, "bar": BAR, "records": [],
               "already_valid": 3, "accepted": true})
    );
    for node in ["route", "docs"] {
        assert_eq!(
            checked_version(&world, MetadataRecord::Task, &id(node)),
            ("valid".to_owned(), Some(2)),
            "{node}"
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

/// The key the hook arms an output by: `doc-` and the last segment of its qualified id.
fn doc_key(id: &str) -> String {
    format!(
        "doc-{}",
        id.rsplit(['/', ':'])
            .next()
            .expect("a qualified id has a last segment")
    )
}

/// A launch config naming the hook and the host root `root`.
fn config_with_root(world: &World, root: &std::path::Path) -> String {
    let path = world.root.join("review-outputs-launch.json");
    std::fs::write(
        &path,
        json!({
            "schema_version": 14,
            "plan_edit_hook": {"command": [hook(world).display().to_string()], "timeout_seconds": 60},
            "template_root": root.display().to_string(),
        })
        .to_string(),
    )
    .expect("the launch config is written");
    path.display().to_string()
}

/// A plan of `nodes` holding two outputs — a design document and a spike report — and a document
/// that is no output: the project, and each output's id, stored content and title in id order.
fn with_outputs(
    world: &World,
    name: &str,
    nodes: Vec<Value>,
    root: &std::path::Path,
) -> (String, Vec<(String, String, String)>) {
    let project = world.plan(name, &plan_of(name, nodes));
    let mut outputs: Vec<(String, String, String)> =
        [("design-doc", "The design"), ("spike-report", "The spike")]
            .iter()
            .map(|(template, title)| {
                let made = crate::plan_outputs::rendered(world, root, &project, template, title);
                (
                    made["id"].as_str().expect("an id").to_owned(),
                    made["item"]["content"].as_str().expect("a body").to_owned(),
                    (*title).to_owned(),
                )
            })
            .collect();
    crate::plan_outputs::rendered(world, root, &project, "notes", "Some notes");
    outputs.sort();
    (project, outputs)
}

/// What the linked engine's check answers of output `id`'s `plan-review` attestation under the
/// bar it was recorded with — `--bar` bound to the plan — with that recorded bar.
fn output_checked(world: &World, id: &str) -> (String, String) {
    let held = global(id);
    let document = world
        .store_call(|engine| async move { engine.document(&held).await })
        .unwrap_or_else(|why| panic!("the store reads {id}: {why}"));
    let bar = document.items[0].item.metadata["onetaskgraph.attestations"][KIND]["bar"]
        .as_str()
        .unwrap_or_else(|| panic!("{id} holds no {KIND} attestation"))
        .to_owned();
    let checked = world.run_on(
        world.cmd_on(
            &crate::harness::onetaskgraph_binary(),
            &[
                "document",
                "attestation",
                "check",
                id,
                "--kind",
                KIND,
                "--bar",
                &bar,
                "--json",
            ],
        ),
        "document attestation check",
    );
    let state = serde_json::from_str::<Value>(&checked.stdout)
        .unwrap_or_else(|error| panic!("the check printed no JSON ({error}): {}", checked.stdout))
        ["state"]
        .as_str()
        .expect("a state")
        .to_owned();
    (state, bar)
}

/// Whether output `id` holds any `plan-review` attestation at all.
fn output_attested(world: &World, id: &str) -> bool {
    let held = global(id);
    let document = world
        .store_call(|engine| async move { engine.document(&held).await })
        .unwrap_or_else(|why| panic!("the store reads {id}: {why}"));
    document.items[0]
        .item
        .metadata
        .get("onetaskgraph.attestations")
        .is_some_and(|held| held.get(KIND).is_some())
}

/// Each output's `plan-review` attestation, as `plan outputs` answers it from `root` with
/// `extra`: its state and reason, by output id.
fn reviewed_outputs(
    world: &World,
    project: &str,
    root: &std::path::Path,
    extra: &[&str],
) -> Vec<(String, Value, Value)> {
    let root = root.display().to_string();
    let mut args = vec!["--template-root", root.as_str(), "--json"];
    args.extend(extra);
    let listed = crate::plan_outputs::outputs(world, project, &args);
    listed.exited(0);
    crate::plan_outputs::json_of(&listed)["outputs"]
        .as_array()
        .expect("the outputs")
        .iter()
        .map(|output| {
            let review = output["attestations"]
                .as_array()
                .expect("its attestations")
                .iter()
                .find(|attestation| attestation["kind"] == KIND)
                .cloned()
                .unwrap_or(Value::Null);
            (
                output["id"].as_str().expect("an id").to_owned(),
                review["state"].clone(),
                review["reason"].clone(),
            )
        })
        .collect()
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] a plan's outputs are registered
// by `templates`, found and digested by `planoutputs` over `taskgraph`'s reads and `writeback`'s
// keys, and offered by `planreview` through `planedit`'s hook — so the crate is the narrowest edge
// these journeys can honestly sit behind, as `plan_edit_hook`'s in `main.rs`. Each is a few seconds
// with no wait; the hosted ones serve the in-process Linear loopback.
/// Over a plan of tasks and two registered outputs: the review offers each output after the
/// project, in id order, as `record.kind: "document"` with its stored title and content and the
/// context a task's turn carries, and attests each pass so that `onetaskgraph document
/// attestation check` answers it `valid` under the bar it was recorded with — `--bar` bound to
/// the plan. A second review offers nothing and counts each output among the valid.
#[test]
fn a_review_offers_each_output_after_the_project_and_attests_each_pass_once() {
    let world = World::new("plan-review-outputs");
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) = with_outputs(
        &world,
        "reviewoutputs",
        vec![titled("route", &[]), titled("docs", &["route"])],
        &root,
    );
    let id = |node: &str| task_id(&world, &project, node);
    let launch = config_with_root(&world, &root);

    let reviewed = review(&world, &project, &["--launch-config", &launch]);
    reviewed.exited(exit("all_valid"));
    let mut expected = vec![id("route"), id("docs"), project.clone()];
    expected.extend(outputs.iter().map(|(output, _, _)| output.clone()));
    assert_eq!(
        offered(&world),
        expected,
        "the outputs are offered after the project"
    );
    let mut lines: Vec<String> = expected.iter().map(|id| format!("attested {id}")).collect();
    lines.push(format!(
        "reviewed 5 records of {project}; 0 already held a valid {KIND} attestation under the bar"
    ));
    assert_eq!(reviewed.stdout.lines().collect::<Vec<_>>(), lines);
    let handed = documents(&world);
    for (index, (output, body, title)) in outputs.iter().enumerate() {
        let document = &handed[3 + index];
        assert_eq!(
            document["record"],
            json!({"kind": "document", "id": output})
        );
        assert_eq!(document["node"], Value::Null);
        assert_eq!(document["run"], Value::Null);
        assert_eq!(document["op"], "review");
        assert_eq!(document["task"], json!({"title": title, "body": body}));
        assert_eq!(
            document["context"], handed[0]["context"],
            "an output is judged beside the plan a task is"
        );
        let (state, bar) = output_checked(&world, output);
        assert_eq!(state, "valid", "{output}");
        assert!(
            bar.starts_with(&bound_prefix()),
            "{output}'s review is not bound to the plan: {bar}"
        );
    }
    // The document that is no output was never offered, and holds nothing.
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &["--kind", KIND, "--bar", BAR]),
        outputs
            .iter()
            .map(|(output, _, _)| (output.clone(), json!("valid"), Value::Null))
            .collect::<Vec<_>>()
    );

    let again = review(&world, &project, &["--launch-config", &launch, "--json"]);
    again.exited(exit("all_valid"));
    assert_eq!(
        offered(&world).len(),
        5,
        "an output already attested was offered again"
    );
    assert_eq!(
        again.json(),
        json!({"project": project, "kind": KIND, "bar": BAR, "records": [],
               "already_valid": 5, "accepted": true})
    );
}

/// A refused task leaves every output unoffered, named `not-offered` as the project is; a refused
/// output records nothing, the next one is still offered, and the verb exits with the refusal; a
/// refused project holds every output back too; an output the hook cannot judge stops the
/// review, every later output said to be unoffered, and exits as not answered; and so does a task
/// it cannot judge, the project and every output said to be unoffered. Every reason is the
/// contract's.
#[test]
fn a_refused_output_records_nothing_and_a_refused_task_holds_back_every_output() {
    let world = World::new("plan-review-output-refusals");
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) = with_outputs(
        &world,
        "reviewoutrefuse",
        vec![titled("route", &[]), titled("docs", &[])],
        &root,
    );
    let id = |node: &str| task_id(&world, &project, node);
    let launch = config_with_root(&world, &root);
    let (first, second) = (outputs[0].0.clone(), outputs[1].0.clone());

    arm(&world, "docs", 1);
    let held = review(&world, &project, &["--launch-config", &launch, "--json"]);
    held.exited(exit("record_refused"));
    assert_eq!(offered(&world), [id("route"), id("docs")]);
    let not_offered = |id: &str, record: &str, why: &str| {
        json!({"id": id, "record": record, "outcome": "not-offered", "summary": why,
               "full_reason": null})
    };
    assert_eq!(
        held.json()["records"],
        json!([
            {"id": id("route"), "record": "task", "outcome": "attested", "summary": null,
             "full_reason": null},
            {"id": id("docs"), "record": "task", "outcome": "refused",
             "summary": "summary for docs", "full_reason": "full reason for docs\n"},
            not_offered(&project, "project", &held_back(0)),
            not_offered(&first, "document", &held_back(0)),
            not_offered(&second, "document", &held_back(0)),
        ])
    );
    assert!(!output_attested(&world, &first) && !output_attested(&world, &second));

    arm(&world, "docs", 0);
    arm(&world, &doc_key(&first), 1);
    let refused = review(&world, &project, &["--launch-config", &launch]);
    refused.exited(exit("record_refused"));
    assert_eq!(
        offered(&world)[2..],
        [id("docs"), project.clone(), first.clone(), second.clone()]
    );
    assert_eq!(
        refused.stdout.lines().collect::<Vec<_>>(),
        [
            format!("attested {}", id("docs")),
            format!("attested {project}"),
            format!("refused {first}: summary for {}", doc_key(&first)),
            format!("attested {second}"),
            format!(
                "reviewed 4 records of {project}; 1 already held a valid {KIND} attestation \
                 under the bar"
            ),
        ]
    );
    assert!(refused
        .stderr
        .contains(&format!("full reason for {}", doc_key(&first))));
    assert!(
        !output_attested(&world, &first),
        "a refused output was attested"
    );
    assert_eq!(output_checked(&world, &second).0, "valid");

    // A refused project holds every output back, on a plan of its own.
    let (other, others) =
        with_outputs(&world, "reviewoutproject", vec![titled("ship", &[])], &root);
    arm(&world, "project", 1);
    let project_held = review(&world, &other, &["--launch-config", &launch, "--json"]);
    project_held.exited(exit("record_refused"));
    let records = project_held.json()["records"].clone();
    assert_eq!(records[1]["outcome"], "refused", "{records}");
    for (index, (output, _, _)) in others.iter().enumerate() {
        assert_eq!(
            records[2 + index],
            not_offered(output, "document", &held_back(2))
        );
    }
    arm(&world, "project", 0);

    // An output the hook cannot judge stops the review there: once a task's body moves, every
    // output needs review again, the first is unjudged and the second is left unoffered.
    let docs = global(&id("docs"));
    let edit = onetaskgraph_plugin_api::TaskUpdate {
        content: Some("## What\nDo docs, again.\n\n## Acceptance criteria\n- done.".to_owned()),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&docs, &edit).await })
        .unwrap_or_else(|why| panic!("the store refused the edit: {why}"));
    arm(&world, &doc_key(&first), REFUSED);
    let unjudged = review(&world, &project, &["--launch-config", &launch, "--json"]);
    unjudged.exited(exit("not_answered"));
    let report = unjudged.json();
    assert_eq!(report["already_valid"], 2, "{report}");
    assert_eq!(report["accepted"], false, "{report}");
    let records = report["records"].as_array().expect("records");
    assert_eq!(records.len(), 3, "{report}");
    assert_eq!(records[0]["id"], id("docs"));
    assert_eq!(records[0]["outcome"], "attested");
    assert_eq!(
        (
            &records[1]["id"],
            &records[1]["record"],
            &records[1]["outcome"]
        ),
        (&json!(first), &json!("document"), &json!("unjudged"))
    );
    assert_eq!(records[2], not_offered(&second, "document", &held_back(1)));

    // A task the hook cannot judge leaves the project and every output unoffered, on a plan of
    // its own.
    let (third, thirds) = with_outputs(
        &world,
        "reviewoutunjudged",
        vec![titled("probe", &[])],
        &root,
    );
    arm(&world, "probe", REFUSED);
    let held = review(&world, &third, &["--launch-config", &launch, "--json"]);
    held.exited(exit("not_answered"));
    let records = held.json()["records"].clone();
    assert_eq!(records[0]["outcome"], "unjudged", "{records}");
    assert_eq!(records[1], not_offered(&third, "project", &held_back(1)));
    for (index, (output, _, _)) in thirds.iter().enumerate() {
        assert_eq!(
            records[2 + index],
            not_offered(output, "document", &held_back(1))
        );
    }
    assert_eq!(records.as_array().map(Vec::len), Some(2 + thirds.len()));
}

/// An output's review holds only for the plan it was judged against. A change to one task's body,
/// and separately to the project's, leaves every output's review `void` with `plan-changed` —
/// with and without `--kind --bar`, and before the output's own edit's `content-moved` — and the
/// next review offers each again and re-attests it; under another bar the listing answers
/// `bar-moved`, before either. A write-back — a blank title projected as its node id among it —
/// a status move, another record's attestation and a copy of the plan to a second source leave
/// every review `valid`, the copy's listing answering `valid` under the same bar.
#[test]
fn an_output_s_review_holds_only_for_the_plan_it_was_judged_against() {
    let base = World::new("plan-review-output-binding");
    let board = base.store_apart("board");
    std::fs::create_dir_all(&board).expect("the second board");
    let world = base
        .with_env("ONETASKGRAPH_SOURCES__BOARD__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__BOARD__CONFIG__ROOT",
            board.to_str().expect("a path"),
        );
    let root = crate::plan_outputs::outputs_root(&world);
    // `bare` carries no title: the write-back projects its node id as one, which the plan's
    // digest already reads it as.
    let (project, outputs) = with_outputs(
        &world,
        "reviewbinding",
        vec![
            titled("route", &[]),
            titled("docs", &["route"]),
            agent("bare", &[]),
        ],
        &root,
    );
    let id = |node: &str| task_id(&world, &project, node);
    let launch = config_with_root(&world, &root);
    let every = |state: &str, reason: Value| -> Vec<(String, Value, Value)> {
        outputs
            .iter()
            .map(|(output, _, _)| (output.clone(), json!(state), reason.clone()))
            .collect()
    };
    let bound = ["--kind", KIND, "--bar", BAR];
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &[]),
        every("valid", Value::Null)
    );

    // Editing only the output keeps the plan binding and reports the document's own change.
    let design = output_file(&world, &outputs[0].0);
    let written = std::fs::read_to_string(&design).expect("design file");
    std::fs::write(
        &design,
        format!("{written}\nAn unreviewed design change.\n"),
    )
    .expect("edited output");
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &bound)[0].2,
        json!("content-moved")
    );
    std::fs::write(&design, written).expect("restored output");

    // A task's body moves: every output's review is stale, and is offered again with that task.
    let route = global(&id("route"));
    let edit = onetaskgraph_plugin_api::TaskUpdate {
        content: Some("## What\nDo route, rerouted.\n\n## Acceptance criteria\n- done.".to_owned()),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&route, &edit).await })
        .unwrap_or_else(|why| panic!("the store refused the edit: {why}"));
    for extra in [&[][..], &bound[..]] {
        assert_eq!(
            reviewed_outputs(&world, &project, &root, extra),
            every("void", json!("plan-changed")),
            "{extra:?}"
        );
    }
    // The design moves too: a changed plan still answers first, and another bar before both.
    let design = output_file(&world, &outputs[0].0);
    let written = std::fs::read_to_string(&design).expect("the design's file");
    std::fs::write(&design, format!("{written}\nAn edit nobody reviewed.\n")).expect("edited");
    let reasons = |extra: &[&str]| -> Value {
        reviewed_outputs(&world, &project, &root, extra)[0]
            .2
            .clone()
    };
    assert_eq!(reasons(&[]), json!("plan-changed"));
    assert_eq!(reasons(&bound), json!("plan-changed"));
    assert_eq!(
        reasons(&["--kind", KIND, "--bar", "sha256:another-bar"]),
        json!("bar-moved")
    );
    std::fs::write(&design, written).expect("restored");
    let before = offered(&world).len();
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    let mut again = vec![id("route")];
    again.extend(outputs.iter().map(|(output, _, _)| output.clone()));
    assert_eq!(offered(&world)[before..], again);
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &bound),
        every("valid", Value::Null)
    );

    // The project's body moves: the same, with the project offered again in the task's place.
    let file = world.store().join("projects").join(format!(
        "{}.md",
        crate::harness::project_id("reviewbinding")
    ));
    let held = std::fs::read_to_string(&file).expect("the project's file");
    std::fs::write(&file, format!("{held}\nThe plan now ships on Fridays.\n")).expect("edited");
    for extra in [&[][..], &bound[..]] {
        assert_eq!(
            reviewed_outputs(&world, &project, &root, extra),
            every("void", json!("plan-changed")),
            "{extra:?}"
        );
    }
    let before = offered(&world).len();
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    let mut again = vec![project.clone()];
    again.extend(outputs.iter().map(|(output, _, _)| output.clone()));
    assert_eq!(offered(&world)[before..], again);
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &bound),
        every("valid", Value::Null)
    );

    // Under another review bar, every output's review is `bar-moved`.
    assert_eq!(
        reviewed_outputs(
            &world,
            &project,
            &root,
            &["--kind", KIND, "--bar", "sha256:another-bar"]
        ),
        every("void", json!("bar-moved"))
    );

    // A status move, another record's attestation and a run's write-back void none of them.
    set_status(&world, &project, "route", StatusCategory::Done, "done");
    host_attests(
        &world,
        MetadataRecord::Task,
        &id("docs"),
        "sha256:a-host-bar",
    );
    world.run(&["start", &project, "--attach"]).settled();
    let docs = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "docs")
        .expect("docs is on the board");
    assert!(
        writeback_keys(&world)
            .iter()
            .any(|key| docs["item"]["metadata"].get(key).is_some()),
        "the run wrote none of its keys onto docs: {docs}"
    );
    let bare = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "bare")
        .expect("bare is on the board");
    assert_eq!(
        bare["item"]["title"], "bare",
        "the run projected no title onto bare: {bare}"
    );
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &bound),
        every("valid", Value::Null)
    );

    // A copy of the plan, documents and all, on a second board answers the same.
    let copied = crate::templates::otg(
        &world,
        &[
            "project",
            "copy",
            &project,
            "--to",
            "board",
            "--documents",
            "--json",
        ],
        None,
    );
    let copy = world
        .run_on(
            world.cmd_on(
                &crate::harness::onetaskgraph_binary(),
                &["project", "list", "--source", "board", "--json"],
            ),
            "project list",
        )
        .stdout;
    let copy: Value = serde_json::from_str(&copy).expect("the board's projects");
    let copy = copy["items"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the copy made no project on the board: {}", copied.stdout))
        .to_owned();
    let on_board = reviewed_outputs(&world, &copy, &root, &bound);
    assert_eq!(
        on_board.len(),
        outputs.len(),
        "the copy carries every output: {on_board:?}"
    );
    for (output, state, reason) in on_board {
        assert!(output.starts_with("board:"), "{output}");
        assert_eq!((state, reason), (json!("valid"), Value::Null), "{output}");
    }
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &bound),
        every("valid", Value::Null)
    );
}

/// With `--without-outputs`, and for a plan whose template root registers no output, the review is
/// the one the release before made: the tasks and the project offered, nothing else handed the
/// hook or attested, the same lines and the same exit.
#[test]
fn without_outputs_or_with_none_registered_the_review_is_the_one_before() {
    let world = World::new("plan-review-no-outputs");
    let root = crate::plan_outputs::outputs_root(&world);
    // A root registering `design-doc` as a document and no name as a plan output.
    let unregistered = crate::templates::host(&world);
    for (name, flags, template_root) in [
        ("reviewwithout", &["--without-outputs"][..], &root),
        ("reviewnone", &[][..], &unregistered),
    ] {
        // Each plan holds the same documents, rendered from the root registering them as outputs.
        let (project, outputs) = with_outputs(&world, name, vec![titled("route", &[])], &root);
        let route = task_id(&world, &project, "route");
        let launch = config_with_root(&world, template_root);
        let before = offered(&world).len();
        let mut args = vec!["--launch-config", launch.as_str()];
        args.extend(flags);
        let reviewed = review(&world, &project, &args);
        reviewed.exited(exit("all_valid"));
        assert_eq!(
            offered(&world)[before..],
            [route.clone(), project.clone()],
            "{name}"
        );
        assert_eq!(
            reviewed.stdout.lines().collect::<Vec<_>>(),
            [
                format!("attested {route}"),
                format!("attested {project}"),
                format!(
                    "reviewed 2 records of {project}; 0 already held a valid {KIND} attestation \
                     under the bar"
                ),
            ],
            "{name}"
        );
        assert!(
            documents(&world)[before..]
                .iter()
                .all(|document| document["record"]["kind"] != "document"),
            "{name}: an output was handed to the hook"
        );
        for (output, _, _) in &outputs {
            assert!(
                !output_attested(&world, output),
                "{name}: {output} was attested"
            );
        }
        args.push("--json");
        let again = review(&world, &project, &args);
        again.exited(exit("all_valid"));
        assert_eq!(
            again.json(),
            json!({"project": project, "kind": KIND, "bar": BAR, "records": [],
                   "already_valid": 2, "accepted": true}),
            "{name}"
        );
    }
}

/// The file the store keeps output `id` in.
fn output_file(world: &World, id: &str) -> PathBuf {
    let held = global(id);
    let document = world
        .store_call(|engine| async move { engine.document(&held).await })
        .unwrap_or_else(|why| panic!("the store reads {id}: {why}"));
    match &document.items[0].item.location {
        Some(onetaskgraph_plugin_api::Location::Path(path)) => PathBuf::from(path),
        other => panic!("a local-md document is kept in a file, not {other:?}"),
    }
}

/// Every authored part of the plan is judged with its outputs: a task's title, its caller-owned
/// metadata, its repositories, the answers its template was rendered with, the same four of the
/// project, a dependency a task gains, a task added and a task cancelled each leave every output's
/// review `plan-changed`, and the next review re-attests it. An edit to a task already cancelled
/// leaves the outputs' review `valid`: a cancelled task is no part of the plan.
#[test]
fn every_authored_change_to_the_plan_voids_an_output_s_review_and_a_cancelled_task_s_does_not() {
    let world = World::new("plan-review-output-digest");
    let name = "reviewdigest";
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) = with_outputs(
        &world,
        name,
        vec![
            titled("route", &[]),
            titled("docs", &["route"]),
            titled("spare", &[]),
        ],
        &root,
    );
    let id = |node: &str| task_id(&world, &project, node);
    let launch = config_with_root(&world, &root);
    let every = |state: &str, reason: Value| -> Vec<(String, Value, Value)> {
        outputs
            .iter()
            .map(|(output, _, _)| (output.clone(), json!(state), reason.clone()))
            .collect()
    };
    let update = |node: &str, edit: onetaskgraph_plugin_api::TaskUpdate| {
        let task = global(&id(node));
        world
            .store_call(|engine| async move { engine.update_task(&task, &edit).await })
            .unwrap_or_else(|why| panic!("the store refused the edit: {why}"));
    };
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &[]),
        every("valid", Value::Null)
    );
    // Each change, then: stale, offered again with what changed, and valid once re-attested.
    let stale_then_reviewed = |change: &str, reoffered: Vec<String>| {
        assert_eq!(
            reviewed_outputs(&world, &project, &root, &[]),
            every("void", json!("plan-changed")),
            "{change}"
        );
        let before = offered(&world).len();
        review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
        let mut again = reoffered;
        again.extend(outputs.iter().map(|(output, _, _)| output.clone()));
        assert_eq!(offered(&world)[before..], again, "{change}");
        assert_eq!(
            reviewed_outputs(&world, &project, &root, &[]),
            every("valid", Value::Null),
            "{change}"
        );
    };

    update(
        "route",
        onetaskgraph_plugin_api::TaskUpdate {
            title: Some("feat: route, renamed".to_owned()),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    stale_then_reviewed("a title", vec![id("route")]);

    update(
        "docs",
        onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: std::collections::BTreeMap::from([(
                MetadataKey::new("authored.audience").expect("a key"),
                json!("operators"),
            )]),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    stale_then_reviewed("caller metadata", vec![id("docs")]);

    update(
        "route",
        onetaskgraph_plugin_api::TaskUpdate {
            repositories: Some(vec![serde_json::from_value(json!(
                "github.com/acme/elsewhere"
            ))
            .expect("an origin")]),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    stale_then_reviewed("a repository", vec![id("route")]);

    // The answers its template was rendered with, as a re-render records them in the store's own
    // namespace, which no update may write: the task's file, edited in place.
    let docs = world
        .store()
        .join("tasks")
        .join(crate::harness::project_id(name))
        .join(format!(
            "{}.md",
            id("docs").rsplit('/').next().expect("a file name")
        ));
    let held = std::fs::read_to_string(&docs).expect("docs's file");
    assert!(held.contains("\nmetadata:\n"), "{held}");
    std::fs::write(
        &docs,
        held.replacen(
            "\nmetadata:\n",
            &format!(
                "\nmetadata:\n  onetaskgraph.template:\n    template: onepipeline:task\n    \
                 answers_digest: sha256:{}\n",
                "a".repeat(64)
            ),
            1,
        ),
    )
    .expect("edited");
    stale_then_reviewed("template answers", vec![id("docs")]);

    // The project's own authored parts, each edited in its file as a person edits it.
    let file = world
        .store()
        .join("projects")
        .join(format!("{}.md", crate::harness::project_id(name)));
    let edit_project = |change: &str, edit: &dyn Fn(&str) -> String| {
        let held = std::fs::read_to_string(&file).expect("the project's file");
        let edited = edit(&held);
        assert_ne!(edited, held, "{change}: the edit changed nothing");
        std::fs::write(&file, edited).expect("edited");
        stale_then_reviewed(change, vec![project.clone()]);
    };
    edit_project("the project's title", &|held| {
        held.lines()
            .map(|line| {
                if line.starts_with("title:") {
                    "title: The plan, renamed".to_owned()
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    });
    edit_project("the project's caller metadata", &|held| {
        held.replacen(
            "\nmetadata:\n",
            "\nmetadata:\n  authored.audience: operators\n",
            1,
        )
    });
    edit_project("the project's repositories", &|held| {
        held.replacen(
            "\nmetadata:\n",
            "\nrepositories:\n- github.com/acme/elsewhere\nmetadata:\n",
            1,
        )
    });
    edit_project("the project's template answers", &|held| {
        held.replacen(
            "\nmetadata:\n",
            &format!(
                "\nmetadata:\n  onetaskgraph.template:\n    template: onepipeline:project\n    \
                 answers_digest: sha256:{}\n",
                "b".repeat(64)
            ),
            1,
        )
    });

    // `spare` gains a dependency on `route`: its task is written again, as a planner edits it.
    let spare = id("spare");
    let file = spare.rsplit('/').next().expect("a file name").to_owned();
    world.add_task(
        name,
        &file,
        &titled("spare", &["route"]),
        &[("route", "000-route")],
    );
    stale_then_reviewed("a dependency", vec![spare.clone()]);

    world.add_task(name, "003-added", &titled("added", &[]), &[]);
    stale_then_reviewed("a task added", vec![id("added")]);

    set_status(
        &world,
        &project,
        "spare",
        StatusCategory::Cancelled,
        "cancelled",
    );
    stale_then_reviewed("a task cancelled", Vec::new());
    update(
        "spare",
        onetaskgraph_plugin_api::TaskUpdate {
            content: Some("## What\nNever mind.\n".to_owned()),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    assert_eq!(
        reviewed_outputs(&world, &project, &root, &[]),
        every("valid", Value::Null),
        "an edit to a cancelled task moved the plan"
    );
}

/// What `plan review` reads before it offers anything: `ONEPIPELINE_TEMPLATE_ROOT` wins over the
/// launch config's `template_root`, and a relative `template_root` is read against the directory
/// the review runs in. A root that cannot be read, a registration this build refuses, and a
/// `--bar` too long to bind to the plan's digest each exit 2 naming why, nothing offered.
#[test]
fn a_review_s_template_root_is_read_before_anything_is_offered() {
    let world = World::new("plan-review-output-root");
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) = with_outputs(&world, "reviewroot", vec![titled("route", &[])], &root);
    let route = task_id(&world, &project, "route");
    let run_with = |launch: &str, extra: &[&str], env: Option<&std::path::Path>| {
        let mut args = vec![
            "plan",
            "review",
            project.as_str(),
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--by",
            BY,
            "--launch-config",
            launch,
        ];
        args.extend(extra);
        let mut command = world.cmd(&args);
        command.current_dir(&world.root);
        if let Some(env) = env {
            command.env("ONEPIPELINE_TEMPLATE_ROOT", env);
        }
        world.run_on(command, "plan review")
    };
    let not_offered = |run: &crate::harness::Run, says: &str| {
        run.exited(REFUSED).err_has(says);
        assert!(offered(&world).is_empty(), "{says}: something was offered");
        assert!(run.stdout.trim().is_empty(), "{says}: {}", run.stdout);
    };

    // Each refused before the hook is asked anything.
    let missing = world.root.join("no-such-root");
    not_offered(
        &run_with(&config_with_root(&world, &missing), &[], None),
        "cannot be read",
    );
    let bad = world.root.join("bad-host");
    crate::templates::write(
        &bad.join("templates.yaml"),
        "onepipeline_templates: 1\ntemplates:\n  ship:\n    role: task\n    description: d\n    \
         plan_output: true\n",
    );
    not_offered(
        &run_with(&config_with_root(&world, &bad), &[], None),
        "plan_output is only for role document",
    );
    let launch = config_with_root(&world, &root);
    let long = format!("sha256:{}", "b".repeat(180));
    let mut args = vec![
        "plan",
        "review",
        project.as_str(),
        "--kind",
        KIND,
        "--bar",
        long.as_str(),
        "--by",
        BY,
        "--launch-config",
        launch.as_str(),
    ];
    let too_long = world.run(&args);
    not_offered(&too_long, "bound to the plan's digest");
    args.push("--without-outputs");
    world.run(&args).exited(exit("all_valid"));
    assert_eq!(offered(&world), [route.clone(), project.clone()]);

    // The environment's root, registering no output, wins over the launch config's.
    let unregistered = crate::templates::host(&world);
    run_with(&launch, &["--without-outputs"], None).exited(exit("all_valid"));
    let before = offered(&world).len();
    run_with(&launch, &[], Some(&unregistered)).exited(exit("all_valid"));
    assert_eq!(offered(&world).len(), before, "an output was offered");

    // A relative `template_root` is the review's directory's.
    let relative = world.root.join("relative-launch.json");
    std::fs::write(
        &relative,
        json!({
            "schema_version": 14,
            "plan_edit_hook": {"command": [hook(&world).display().to_string()], "timeout_seconds": 60},
            "template_root": "output-host",
        })
        .to_string(),
    )
    .expect("the launch config is written");
    run_with(&relative.display().to_string(), &[], None).exited(exit("all_valid"));
    assert_eq!(
        offered(&world)[before..],
        outputs
            .iter()
            .map(|(output, _, _)| output.clone())
            .collect::<Vec<_>>()
    );
}

/// A passed output whose attestation the store cannot record — its file gone by the time the
/// pass is recorded — stops the review there: the verb exits as not answered naming the output,
/// and the next output is not offered.
#[test]
fn an_output_whose_attestation_cannot_be_recorded_stops_the_review() {
    let world = World::new("plan-review-output-unrecorded");
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) =
        with_outputs(&world, "reviewoutgone", vec![titled("route", &[])], &root);
    let (first, second) = (outputs[0].0.clone(), outputs[1].0.clone());
    let route = task_id(&world, &project, "route");
    std::fs::write(
        world
            .root
            .join(format!("review.remove-{}", doc_key(&first))),
        shell_path(&output_file(&world, &first)),
    )
    .expect("the removal is armed");
    let launch = config_with_root(&world, &root);
    let stopped = review(&world, &project, &["--launch-config", &launch, "--json"]);
    stopped.exited(exit("not_answered"));
    assert_eq!(
        offered(&world),
        [route.clone(), project.clone(), first.clone()]
    );
    assert!(
        stopped.stderr.contains(&first) && stopped.stderr.contains("could not be recorded"),
        "{}",
        stopped.stderr
    );
    let report = stopped.json();
    assert_eq!(report["accepted"], false, "{report}");
    assert_eq!(
        report["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| record["id"].clone())
            .collect::<Vec<_>>(),
        [json!(route), json!(project)]
    );
    assert!(!output_attested(&world, &second), "{second} was attested");
}

/// On a Linear-hosted plan, where the store keeps a document's approval as a comment on it: a
/// project whose documents the store cannot list stops the review before anything is offered;
/// and an output whose `plan-review` record only a comment holds — the content it judged, under
/// `--bar` bound to the plan — is counted valid and not offered again, because the review asks
/// the store's own check, which reads the comment. Two such comments of one kind make that check
/// refuse: the review stops at the output, exiting as not answered, and offers nothing after it.
#[test]
fn a_hosted_output_whose_review_a_comment_holds_is_not_offered_again() {
    use crate::linear_loopback::{metadata_of, Fault, Operation, VIEWER};
    let world = World::new("plan-review-hosted")
        .with_env(crate::linear_writeback::KEY_ENV, "a-loopback-key");
    let root = crate::plan_outputs::outputs_root(&world);
    let hosted = crate::plan_outputs::hosted_plan(&world, "reviewhosted");
    let launch = config_with_root(&world, &root);
    let binary = crate::harness::binary();
    let run = |extra: &[&str]| {
        let mut args = vec![
            "plan",
            "review",
            hosted.project.as_str(),
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--by",
            BY,
            "--launch-config",
            launch.as_str(),
        ];
        args.extend(extra);
        crate::plan_outputs::hosted(&world, &hosted.launch, &binary, &args)
    };
    let design = hosted.outputs[0].clone();
    let native = design.split_once(':').expect("qualified").1.to_owned();
    let stored = || {
        hosted
            .linear
            .documents()
            .into_iter()
            .find(|(id, _)| *id == native)
            .map(|(_, content)| content)
            .expect("the design is held")
    };

    hosted.linear.fail_next(Operation::Documents, Fault::Refuse);
    let unlisted = run(&[]);
    unlisted.exited(exit("not_answered"));
    assert!(offered(&world).is_empty(), "a record was offered");
    assert!(unlisted.stdout.trim().is_empty(), "{}", unlisted.stdout);

    let as_written = stored();
    run(&[]).exited(exit("all_valid"));
    assert_eq!(offered(&world)[2..], hosted.outputs);
    // The bar the review recorded the design under, bound to the plan.
    let bar = metadata_of(&stored())["onetaskgraph.attestations"][KIND]["bar"]
        .as_str()
        .expect("the review recorded the design")
        .to_owned();
    assert!(bar.starts_with(&bound_prefix()), "{bar}");

    // The design's record now held only by a comment the store's own key wrote: its content
    // as the review judged it, and an approval of that content under the bound bar.
    hosted.linear.set_document_content(&native, &as_written);
    assert!(
        metadata_of(&stored())
            .get("onetaskgraph.attestations")
            .is_none(),
        "the design's metadata still holds a record"
    );
    let digest = crate::plan_outputs::hosted_digest(&world, &hosted.launch, &design);
    let approved = crate::plan_outputs::approval(&design, KIND, &digest, &bar);
    hosted
        .linear
        .comment_document(&native, &approved.body("linear"), VIEWER);
    let before = offered(&world).len();
    let again = run(&["--json"]);
    again.exited(exit("all_valid"));
    assert_eq!(
        offered(&world).len(),
        before,
        "an output a comment holds a valid review of was offered again"
    );
    assert_eq!(again.json()["already_valid"], 4, "{}", again.stdout);

    // A second approval of the kind by the store's own key: the store's check of the design
    // refuses, the review stops there exiting as not answered and naming it, and the spike after
    // it — stale once the plan moves — is not offered.
    hosted
        .linear
        .comment_document(&native, &approved.body("linear"), VIEWER);
    let issue = hosted
        .linear
        .issues()
        .into_iter()
        .next()
        .expect("the plan's task")
        .0;
    hosted
        .linear
        .edit_description(&issue, |held| format!("Built with care.\n\n{held}"));
    let before = offered(&world).len();
    let stopped = run(&[]);
    stopped.exited(exit("not_answered"));
    assert!(stopped.stderr.contains(&design), "{}", stopped.stderr);
    assert_eq!(
        offered(&world)[before..].len(),
        1,
        "only the task that moved was offered: {:?}",
        &offered(&world)[before..]
    );
}

/// Reviews made in the authoring source survive Linear's Markdown storage and an unchanged
/// re-copy; the launch gate's output listing and the next review both reuse the approval.
#[test]
fn an_output_review_survives_linear_copy_and_recopy_without_another_judgment() {
    use crate::linear_writeback::{configuration, KEY_ENV};
    let world = World::new("output-review-linear-copy").with_env(KEY_ENV, "a-loopback-key");
    let linear = crate::linear_loopback::Linear::serve_empty(
        crate::linear_writeback::STATES,
        crate::linear_writeback::STATUSES,
    );
    let launch_dir = world.root.join("linear-launch");
    std::fs::create_dir_all(&launch_dir).expect("launch directory");
    std::fs::write(launch_dir.join("onetaskgraph.yaml"), configuration(&linear))
        .expect("Linear configuration");
    let root = crate::plan_outputs::outputs_root(&world);
    let (project, outputs) = with_outputs(
        &world,
        "reviewlinearcopy",
        vec![formatted("route"), formatted("docs")],
        &root,
    );
    let project_file = world.store().join("projects").join(format!(
        "{}.md",
        crate::harness::project_id("reviewlinearcopy")
    ));
    let authored = std::fs::read_to_string(&project_file).expect("project file");
    std::fs::write(
        &project_file,
        format!("{authored}\n## Design\n- Keep the reviewed plan.\n"),
    )
    .expect("project Markdown");
    let launch = config_with_root(&world, &root);
    review(&world, &project, &["--launch-config", &launch]).exited(exit("all_valid"));
    let before = offered(&world);
    for _ in 0..2 {
        let home = crate::linear_launch::copied(
            &world,
            &launch_dir,
            &project,
            onetaskgraph_core::CopyScope::Projects {
                tasks: true,
                documents: true,
            },
        );
        let binary = crate::harness::binary();
        let run = |args: &[&str]| crate::plan_outputs::hosted(&world, &launch_dir, &binary, args);
        let listed = run(&[
            "plan",
            "outputs",
            &home,
            "--template-root",
            root.to_str().expect("path"),
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--json",
        ]);
        listed.exited(0);
        let value = crate::plan_outputs::json_of(&listed);
        let held = value["outputs"].as_array().expect("outputs");
        assert_eq!(held.len(), outputs.len());
        for output in held {
            let attestation = output["attestations"]
                .as_array()
                .expect("attestations")
                .iter()
                .find(|entry| entry["kind"] == KIND)
                .expect("review");
            assert_eq!(attestation["state"], "valid", "{output}");
        }
        run(&[
            "plan",
            "review",
            &home,
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--by",
            BY,
            "--launch-config",
            &launch,
            "--json",
        ])
        .exited(exit("all_valid"));
        assert_eq!(
            offered(&world),
            before,
            "copy triggered another judged review"
        );
    }
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This counting journey drives
// the compiled CLI across templates, planoutputs, planreview, taskgraph and writeback, using
// this tier's real Linear loopback and review hook. The crate is the narrowest honest edge,
// as for the output-review journeys above; the six measured calls take about 11 seconds with
// no scheduled waits. A separate tier would duplicate their shared harness and fixtures.
/// The real engine over a read-counting tracker: a bound output check reuses the listing's
/// project, and a review reuses its loaded plan when listing outputs. Duplicate requested
/// kinds do not repeat checks; each hosted comment check still goes through onetaskgraph.
#[test]
fn output_and_review_reads_reuse_the_plan_for_one_two_and_three_outputs() {
    use crate::linear_loopback::Operation;
    let mut observed = Vec::new();
    for count in 1..=3 {
        let world = World::new(&format!("output-read-counts-{count}"))
            .with_env(crate::linear_writeback::KEY_ENV, "a-loopback-key");
        let root = crate::plan_outputs::outputs_root(&world);
        let hosted = crate::plan_outputs::hosted_plan_with_outputs(&world, "readcounts", count);
        let config = config_with_root(&world, &root);
        let binary = crate::harness::binary();
        let run =
            |args: &[&str]| crate::plan_outputs::hosted(&world, &hosted.launch, &binary, args);
        let review_args = [
            "plan",
            "review",
            &hosted.project,
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--by",
            BY,
            "--launch-config",
            &config,
            "--json",
        ];
        run(&review_args).exited(exit("all_valid"));
        for review in [false, true] {
            let start = hosted.linear.log().len();
            let root = root.display().to_string();
            let result = if review {
                run(&review_args)
            } else {
                run(&[
                    "plan",
                    "outputs",
                    &hosted.project,
                    "--template-root",
                    &root,
                    "--kind",
                    KIND,
                    "--kind",
                    KIND,
                    "--kind",
                    "design-approval",
                    "--bar",
                    BAR,
                    "--json",
                ])
            };
            result.exited(0);
            let log = hosted.linear.log();
            let log = &log[start..];
            let reads = |op| log.iter().filter(|request| request.operation == op).count();
            let kinds = if review { 1 } else { 2 };
            let counts = (
                reads(Operation::Project),
                reads(Operation::Issues),
                reads(Operation::Documents),
                reads(Operation::Document),
                reads(Operation::DocumentComments),
            );
            println!(
                "{} outputs={count}: project, tasks, documents, document, comments = {counts:?}",
                if review { "review" } else { "outputs" }
            );
            // A review also checks the project's own attestation once, independently of loading
            // the plan; output listing has no project-attestation check.
            observed.push((review, count, counts, kinds));
            for output in &hosted.outputs {
                let native = output.split_once(':').expect("qualified output").1;
                for op in [Operation::Document, Operation::DocumentComments] {
                    assert_eq!(
                        log.iter()
                            .filter(|request| request.operation == op
                                && request.variables["id"] == native)
                            .count(),
                        kinds * if op == Operation::Document { 2 } else { 1 },
                        "{op:?} for {output}: {log:?}"
                    );
                }
            }
            let report = result.json();
            if review {
                assert_eq!(report["already_valid"], count + 2);
            } else {
                assert_eq!(report["outputs"].as_array().expect("outputs").len(), count);
                assert!(
                    report["outputs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|output| output["attestations"][0]["state"] == "valid"),
                    "{report}"
                );
            }
        }
    }
    for (review, count, counts, kinds) in observed {
        assert_eq!(
            counts,
            (
                if review { 2 } else { 1 },
                1,
                1,
                2 * count * kinds,
                count * kinds
            )
        );
    }
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
