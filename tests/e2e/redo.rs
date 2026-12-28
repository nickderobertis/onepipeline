//! `start --redo NODE`: a continuing launch dispatches named nodes again although their
//! lineages settled `done`, each on the branch its settlement records, and continues every
//! other lineage as it would without the flag — and `plan writeback-keys`, which names the
//! store keys that write-back owns.
//!
//! Each journey drives the compiled binary over a real `local-md` store, the real linked
//! `onevcs` over real git and a bare origin on disk, and reads what a redo left off the
//! origin, the store and the run's own views.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is driven as a real compiled
// binary over a real `local-md` store, and `onevcs` is the real library over real git and a
// real origin on disk. `oneagentgraph` is substituted at its subprocess boundary so a
// journey states a dispatch's work rather than paying for a model turn. `harness.rs`
// carries the same suppression and the full rationale.

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] each journey cuts real
// branches through the linked `onevcs` over real git, which is what a redo continuing a
// branch has to be proven against; what they exercise is `continuation`, the launch in
// `driver`, the `engine`'s pinned dispatch and the write-back together, which any change
// under `src/` can move, so they belong to this binary for the reason `mod publish_preserve`
// does.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::continuation::{
    changes_from, created_from, dispatched, held_as_draft, launched_over, sessions_opened, settled,
    stored_claim, stored_settlements, team_world, until_claimed_on, CLAIM_INTERVAL_ENV,
    PATIENT_GRACE,
};
use crate::harness::{agent, git, lifecycle, plan_of, Repository, World};

/// A lifecycle node that keeps its branch on the origin rather than landing it.
fn kept(id: &str) -> Value {
    let mut node = lifecycle(id, &[]);
    node["publish"] = json!("preserve");
    node
}

fn author(world: &World, name: &str, nodes: Vec<Value>) -> String {
    world.plan(name, &plan_of(name, nodes))
}

/// A world on a local repository whose every dispatch of `nodes` writes something the one
/// before it did not, so a redo has new work to commit on the branch it continues.
fn world_of(name: &str, nodes: &[&str]) -> (World, Repository) {
    let world = World::new(name);
    let repo = world.repository("local-direct", &[]);
    for id in nodes {
        world.script(&format!("{id}.work-anew"), &format!("{id}'s change"));
    }
    (world, repo)
}

/// Launch `project` attached, wait for run `run` to settle, and answer what was said.
fn launch(world: &World, run: &str, project: &str, extra: &[&str]) -> crate::harness::Run {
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

/// Three kept nodes run once to `done`, answering the world, its repository, the project
/// and what the store holds for each.
fn three_kept(name: &str) -> (World, Repository, String, BTreeMap<String, Value>) {
    let (world, repo) = world_of(name, &["first", "second", "third"]);
    let project = author(
        &world,
        name,
        vec![kept("first"), kept("second"), kept("third")],
    );
    launch(&world, name, &project, &[]).exited(0);
    let stored = stored_settlements(&world, &project);
    for id in ["first", "second", "third"] {
        let settlement = &stored[id];
        assert_eq!(settlement["status"], "done", "{id}: {settlement}");
        assert_eq!(settlement["outcome"], "preserved", "{id}: {settlement}");
        assert!(settlement["branch"].is_string(), "{id}: {settlement}");
        assert!(settlement["head"].is_string(), "{id}: {settlement}");
    }
    assert!(
        crate::harness::let_go(&stored_claim(&world, &project)),
        "the first run's closeout left its claim standing"
    );
    (world, repo, project, stored)
}

fn run_dirs(world: &World) -> BTreeSet<String> {
    std::fs::read_dir(&world.runs)
        .map(|dirs| {
            dirs.flatten()
                .filter(|dir| dir.path().is_dir())
                .map(|dir| dir.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `ancestor` is `descendant` or one of its ancestors in `repo`.
fn descends(world: &World, repo: &std::path::Path, ancestor: &str, descendant: &str) -> bool {
    git(world, repo, &["rev-list", descendant])
        .lines()
        .any(|commit| commit == ancestor)
}

/// The journey the flag exists for: two of three kept nodes are redone on the branches they
/// settled on — the same name, a head descending from the one each settled at — and the
/// third is continued, by a launch the ended run's released claim admits without
/// `--take-over`. A launch naming nothing afterwards continues all three.
#[test]
fn a_redo_dispatches_each_named_node_again_on_its_settled_branch_and_continues_the_rest() {
    let name = "redo-named";
    let (world, repo, project, before) = three_kept(name);

    let again = format!("{name}-2");
    let launched = launch(
        &world,
        &again,
        &project,
        &["--redo", "first", "--redo", "second"],
    );
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{again}' continues 1 settled node from the store"
    ));

    let mut redone = dispatched(&world, &again);
    redone.sort();
    assert_eq!(redone, vec!["first".to_owned(), "second".to_owned()]);
    let mut branches = sessions_opened(&world, &again);
    branches.sort();
    let mut expected: Vec<String> = ["first", "second"]
        .iter()
        .map(|id| before[*id]["branch"].as_str().expect("a branch").to_owned())
        .collect();
    expected.sort();
    assert_eq!(
        branches, expected,
        "a redone node was not dispatched on the branch it settled on"
    );

    let after = stored_settlements(&world, &project);
    for id in ["first", "second"] {
        let now = settled(&world, &again, id);
        assert!(now.get("continued").is_none(), "{id} was continued: {now}");
        assert_eq!(now["status"], "done", "{id}: {now}");
        assert_eq!(now["branch"], before[id]["branch"], "{id}: {now}");
        let (was, is) = (
            before[id]["head"].as_str().expect("a head"),
            now["head"].as_str().expect("a head"),
        );
        assert_ne!(was, is, "{id}'s redo committed nothing");
        assert!(
            descends(&world, &repo.origin, was, is),
            "{id}'s new head {is} does not descend from {was}"
        );
        assert_eq!(
            after[id], now,
            "{id}'s stored settlement is not the new one"
        );
    }
    let third = settled(&world, &again, "third");
    assert_eq!(third["continued"]["source"], "store", "{third}");
    assert_eq!(after["third"], before["third"]);
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
    assert_eq!(
        world.run_json(&again, "launch.json")["redo"],
        json!(["first", "second"])
    );

    // A continuing launch naming nothing, of a project whose last run has ended, is
    // admitted without `--take-over` as the redo was, and dispatches nothing.
    let third_run = format!("{name}-3");
    launch(&world, &third_run, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &third_run), Vec::<String>::new());
    assert!(world
        .run_json(&third_run, "launch.json")
        .get("redo")
        .is_none());
    assert_eq!(stored_settlements(&world, &project), after);
}

/// Each redo the launch cannot honour is refused before any run exists, naming the node —
/// or the flag it is given beside — and the reason. Every settlement it is refused over is
/// one a real run left: a kept node, a landed one, a direct one with no branch, a dispatch
/// that failed and one a manager cancelled.
#[test]
fn a_redo_that_cannot_be_honoured_is_refused_naming_the_node_and_mints_no_run() {
    let name = "redo-refused";
    let (world, _repo) = world_of(name, &["kept", "landed", "broken", "stopped"]);
    // The cancelled dispatch is ended a second after it is asked to stop.
    let world = world.with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    world.script("broken.fail", "1");
    let stopped = world.rendezvous("stopped");
    let project = author(
        &world,
        name,
        vec![
            kept("kept"),
            lifecycle("landed", &[]),
            agent("direct", &[]),
            kept("broken"),
            kept("stopped"),
        ],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let held = stopped.arrived();
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [{"op": "cancel", "id": "stopped"}]}).to_string(),
        )
        .exited(0);
    world.until("the first run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    drop(held);
    world.unscript("stopped.rendezvous");
    let stored = stored_settlements(&world, &project);
    assert_eq!(stored["kept"]["status"], "done", "{stored:#?}");
    assert_eq!(stored["landed"]["landing"], "landed", "{stored:#?}");
    assert_eq!(stored["direct"]["status"], "done", "{stored:#?}");
    assert!(stored["direct"].get("branch").is_none(), "{stored:#?}");
    assert_eq!(stored["broken"]["status"], "failed", "{stored:#?}");
    assert_eq!(stored["stopped"]["status"], "cancelled", "{stored:#?}");
    // A node a planner added on the board since: its lineage holds no settlement at all.
    world.add_task(name, "005-added", &kept("added"), &[]);
    let runs = run_dirs(&world);

    let refused = |redo: &[&str], says: &[&str]| {
        let mut args = vec!["start", &project, "--attach"];
        args.extend_from_slice(redo);
        let run = world.run_from(&world.project, &args);
        run.exited(2);
        for said in says {
            run.err_has(said);
        }
        assert_eq!(run_dirs(&world), runs, "the refusal minted a run");
    };
    refused(
        &["--redo", "nowhere"],
        &[
            "--redo refused: node 'nowhere'",
            "is not a node of the plan",
        ],
    );
    refused(
        &["--redo", "added"],
        &["--redo refused: node 'added'", "holds no settlement"],
    );
    refused(
        &["--redo", "broken"],
        &[
            "--redo refused: node 'broken'",
            "settled `failed`, not `done`",
        ],
    );
    refused(
        &["--redo", "stopped"],
        &[
            "--redo refused: node 'stopped'",
            "settled `cancelled`, not `done`",
        ],
    );
    refused(
        &["--redo", "direct"],
        &[
            "--redo refused: node 'direct'",
            "settled `done` on no branch",
        ],
    );
    refused(
        &["--redo", "landed"],
        &["--redo refused: node 'landed'", "settled `done` and landed"],
    );
    refused(
        &["--redo", "kept", "--fresh"],
        &["--redo refused: --fresh already dispatches every node"],
    );
}

/// A redone node's dependents follow it: one that settled `done` is redone with it, recorded
/// as its dependent, and one with no settlement waits on it, as any dependent waits, and
/// dispatches once it has settled again.
#[test]
fn a_redone_nodes_done_dependents_are_redone_with_it_and_the_rest_wait_on_it() {
    let name = "redo-dependents";
    let (world, _repo) = world_of(name, &["base", "child", "late"]);
    let mut child = kept("child");
    child["deps"] = json!(["base"]);
    let project = author(&world, name, vec![kept("base"), child]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);
    assert_eq!(before["child"]["status"], "done", "{before:#?}");
    let mut late = kept("late");
    late["deps"] = json!(["base"]);
    world.add_task(name, "002-late", &late, &[("base", "000-base")]);

    let again = format!("{name}-2");
    launch(&world, &again, &project, &["--redo", "base"])
        .exited(0)
        .err_has("redoes node 'child', as a done dependent of redone node 'base'");
    assert_eq!(
        dispatched(&world, &again),
        vec!["base".to_owned(), "child".to_owned(), "late".to_owned()]
    );
    let journal = world.journal(&again);
    let at = |kind: &str, node: &str| {
        journal
            .iter()
            .position(|event| {
                event["kind"] == kind
                    && event["labels"]["node"] == node
                    && event["payload"].get("continued").is_none()
            })
            .unwrap_or_else(|| panic!("no {kind} of {node} in {again}"))
    };
    for dependent in ["child", "late"] {
        assert!(
            at("node-settled", "base") < at("node-dispatched", dependent),
            "{dependent} was dispatched before base settled again"
        );
    }
    assert_eq!(
        world.run_json(&again, "launch.json")["redone"],
        json!([
            {"node": "base", "reason": "named"},
            {"node": "child", "reason": "dependent", "of": "base"},
        ])
    );
    let after = stored_settlements(&world, &project);
    assert_eq!(
        after["child"]["branch"], before["child"]["branch"],
        "{after:#?}"
    );
    assert_ne!(
        after["child"]["head"], before["child"]["head"],
        "{after:#?}"
    );
    assert_eq!(after["late"]["status"], "done", "{after:#?}");
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
}

/// The store task of `node` in `project`, as the store answers it.
fn task_of(world: &World, project: &str, node: &str) -> Value {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("{project} holds no task of node {node}"))
}

/// Write `update` to `node`'s task in `project` through the store's own engine, as a person or
/// a host tool editing the board would.
fn update_task(
    world: &World,
    project: &str,
    node: &str,
    update: onetaskgraph_plugin_api::TaskUpdate,
) {
    let id = crate::harness::global(
        task_of(world, project, node)["id"]
            .as_str()
            .expect("a task id"),
    );
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store takes the edit of {node}: {why}"));
}

/// Revise what `node`'s task asks, by adding a sentence to its body.
fn revise(world: &World, project: &str, node: &str, sentence: &str) {
    let task = task_of(world, project, node);
    let body = task["item"]["content"].as_str().unwrap_or_default();
    update_task(
        world,
        project,
        node,
        onetaskgraph_plugin_api::TaskUpdate {
            content: Some(format!("{body}\n\n{sentence}")),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
}

fn metadata_key(key: &str) -> onetaskgraph_plugin_api::MetadataKey {
    onetaskgraph_plugin_api::MetadataKey::new(key).expect("a metadata key")
}

/// Whether `run`'s projection record holds a landed attempt, started no earlier than `since`,
/// that wrote metadata on `node`'s item: the write-back appends each attempt's line once the
/// store has answered it.
fn projected_metadata_since(world: &World, run: &str, node: &str, since: &str) -> bool {
    let since = crate::harness::epoch_millis(since);
    std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|attempt| {
            attempt["outcome"] == "projected"
                && attempt["at"]
                    .as_str()
                    .is_some_and(|at| crate::harness::epoch_millis(at) >= since)
                && attempt["items"]
                    .as_array()
                    .is_some_and(|items| items.contains(&json!(node)))
                && attempt["updated_fields"].get("metadata").is_some()
        })
}

/// Each `(node, reason, of)` the run's launch record says it redid, in its order.
fn redone(world: &World, run: &str) -> Vec<Value> {
    world.run_json(run, "launch.json")["redone"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The redo of changed work, end to end: a lifecycle chain `a → b → c` each kept on a branch
/// as a draft nothing has landed, a direct node `d` on `a`, and a lifecycle node `l` in another
/// repository whose work landed. A launch with no edit — and one after a run-written key, an
/// attestation and a copy link land on tasks — redoes nothing; once `a`'s and `l`'s tasks are
/// revised, `--keep-changed` redoes nothing either, and a launch without it redoes `a` on its
/// branch and `b`, `c` and `d` as its dependents — `d` afresh — leaves `l` settled and says why, and records on each new settlement the digest of
/// the task it was dispatched with. A settlement stripped of its digest counts as unchanged,
/// `--redo b` redoes `b` and `c` and continues `a`, and a task revised while its node runs is
/// redone by the next launch.
#[test]
fn a_launch_redoes_each_node_whose_task_changed_and_its_done_dependents() {
    let name = "redo-changed";
    let base = team_world(name);
    for id in ["a", "b", "c", "d", "l"] {
        base.script(&format!("{id}.work-anew"), &format!("{id}'s change"));
    }
    // A second repository whose work lands: the team's own opens drafts nothing merges.
    base.extra_repository("engine");
    std::fs::write(
        base.onevcs_home().join("rules.yml"),
        "version: 3\nrules:\n  - match: {name: engine}\n    publication: local-direct\n    \
         approvals: none\ndefault:\n  publication: change-open\n  approvals: required\n",
    )
    .expect("the rules file is written");
    let origin = base.root.join("origin.git");
    // A second `local-md` source a task is copied into, so its copy link is a real one.
    let elsewhere = base.store_apart("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("the second source's root");
    let world = base
        .with_env("ONETASKGRAPH_SOURCES__ELSEWHERE__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__ELSEWHERE__CONFIG__ROOT",
            elsewhere.to_str().expect("a path"),
        );
    let mut landed = lifecycle("l", &[]);
    landed["repo"] = json!("engine");
    let project = author(
        &world,
        name,
        vec![
            lifecycle("a", &[]),
            lifecycle("b", &["a"]),
            lifecycle("c", &["b"]),
            agent("d", &["a"]),
            landed,
        ],
    );
    launch(&world, name, &project, &[]).exited(0);
    let first = stored_settlements(&world, &project);
    for id in ["a", "b", "c", "d", "l"] {
        assert_eq!(first[id]["status"], "done", "{id}: {first:#?}");
        let digest = first[id]["task_digest"]
            .as_str()
            .unwrap_or_else(|| panic!("{id}'s settlement records no task digest: {first:#?}"));
        assert!(
            digest.starts_with("sha256:") && digest.len() == 71,
            "{id}: {digest}"
        );
        assert_eq!(
            json!(digest),
            world.run_json(name, "launch.json")["task_digests"][id],
            "{id}'s settlement is not the digest of the task it was dispatched with"
        );
    }
    assert_eq!(first["l"]["landing"], "landed", "{first:#?}");
    for id in ["a", "b", "c"] {
        assert_eq!(first[id]["landing"], "unlanded", "{id}: {first:#?}");
        assert!(first[id]["branch"].is_string(), "{id}: {first:#?}");
    }
    assert!(first["d"].get("branch").is_none(), "{first:#?}");

    // Nothing edited: the write-back's own keys, written by the run just ended, change nothing.
    let unedited = format!("{name}-2");
    launch(&world, &unedited, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &unedited), Vec::<String>::new());
    assert!(redone(&world, &unedited).is_empty());

    // A run-written key, an attestation and a copy link: none is a change to a task.
    update_task(
        &world,
        &project,
        "b",
        onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: [(
                metadata_key("onepipeline.amendment"),
                json!("Keep the export format stable."),
            )]
            .into_iter()
            .collect(),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    let attested = crate::harness::global(
        task_of(&world, &project, "c")["id"]
            .as_str()
            .expect("an id"),
    );
    world
        .store_call(|engine| async move {
            engine
                .attest(
                    onetaskgraph_plugin_api::MetadataRecord::Task,
                    &onetaskgraph_core::AttestRequest {
                        id: attested,
                        kind: onetaskgraph_core::attestation::AttestationKind::new("review")
                            .expect("a kind"),
                        by: onetaskgraph_core::attestation::AttestationLabel::new("by", "reviewer")
                            .expect("a label"),
                        bar: onetaskgraph_core::attestation::AttestationLabel::new("bar", "bar-1")
                            .expect("a label"),
                        excludes: Vec::new(),
                        note: None,
                        if_version: None,
                    },
                )
                .await
        })
        .expect("the store records the attestation");
    let copied = crate::harness::global(
        task_of(&world, &project, "d")["id"]
            .as_str()
            .expect("an id"),
    );
    world.store_call(|engine| async move {
        engine
            .copy(&onetaskgraph_core::CopyRequest {
                items: onetaskgraph_core::CopyItems::new(vec![copied]).expect("one item"),
                scope: onetaskgraph_core::CopyScope::Tasks,
                destination: onetaskgraph_plugin_api::SourceName::new("elsewhere")
                    .expect("a source"),
                status_policy: onetaskgraph_core::StatusPolicy::Source,
                target_task: None,
                into: None,
                match_by: None,
                recreate: false,
                create: true,
                dry_run: false,
                comments: false,
                no_link: false,
                expect: None,
                statuses: Vec::new(),
                conditions: onetaskgraph_core::CopyConditions::default(),
            })
            .await
            .expect("the store copies the task")
    });
    let linked = task_of(&world, &project, "d");
    assert!(
        linked["item"]["metadata"]
            .get("onetaskgraph.copies")
            .is_some(),
        "the copy left no link on its source: {linked}"
    );
    let bystanders = format!("{name}-3");
    launch(&world, &bystanders, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &bystanders), Vec::<String>::new());

    // `a`'s and `l`'s tasks are revised: kept with `--keep-changed`, and without it `a` is
    // reworked in place, the unchanged drafts stacked on it are restacked rather than redone,
    // its direct dependent is redone, and `l`, whose work landed, is carried on as a follow-on
    // change.
    revise(&world, &project, "a", "Also cover the export.");
    revise(&world, &project, "l", "Also cover the engine.");
    let keeping = format!("{name}-4");
    launch(&world, &keeping, &project, &["--keep-changed"]).exited(0);
    assert_eq!(dispatched(&world, &keeping), Vec::<String>::new());
    assert_eq!(
        world.run_json(&keeping, "launch.json")["keep_changed"],
        json!(true)
    );
    world
        .run_from(
            &world.project,
            &["start", &project, "--keep-changed", "--fresh"],
        )
        .exited(2)
        .err_has("--keep-changed refused: --fresh");
    // A config declaring a schema before the key's is refused by the key's name.
    let early = world.root.join("keep-changed-early.yaml");
    std::fs::write(&early, "schema_version: 14\nkeep_changed: true\n")
        .expect("the launch config is written");
    world
        .run_from(
            &world.project,
            &[
                "start",
                &project,
                "--launch-config",
                &early.to_string_lossy(),
            ],
        )
        .exited(2)
        .err_has("`keep_changed` is a schema 15 key");
    // The launch config's `keep_changed` says the same, and is refused beside `--fresh` too.
    let config = world.root.join("keep-changed.yaml");
    std::fs::write(&config, "schema_version: 15\nkeep_changed: true\n")
        .expect("the launch config is written");
    let config = config.to_string_lossy().into_owned();
    let configured = format!("{name}-5");
    launch(&world, &configured, &project, &["--launch-config", &config]).exited(0);
    assert_eq!(dispatched(&world, &configured), Vec::<String>::new());
    assert_eq!(
        world.run_json(&configured, "launch.json")["keep_changed"],
        json!(true)
    );
    world
        .run_from(
            &world.project,
            &["start", &project, "--launch-config", &config, "--fresh"],
        )
        .exited(2)
        .err_has("--keep-changed refused: --fresh");

    let before = stored_settlements(&world, &project);
    let changed = format!("{name}-6");
    let launched = launch(&world, &changed, &project, &[]);
    launched
        .exited(0)
        .err_has(&format!(
            "launch '{changed}' redoes node 'a', as its task changed since it settled"
        ))
        .err_has("restacks node 'b' onto redone node 'a'")
        .err_has("restacks node 'c' onto redone node 'a'")
        .err_has("redoes node 'd', as a done dependent of redone node 'a'")
        .err_has(
            "redoes node 'l' as a follow-on change, because its task changed after its change \
             landed",
        );
    let mut redispatched = dispatched(&world, &changed);
    redispatched.sort();
    assert_eq!(redispatched, ["a", "d", "l"]);
    assert_eq!(
        redone(&world, &changed),
        [
            json!({"node": "a", "reason": "changed"}),
            json!({"node": "d", "reason": "dependent", "of": "a"}),
            json!({"node": "l", "reason": "changed", "follow_on": true}),
        ]
    );
    assert_eq!(
        world.run_json(&changed, "launch.json")["restacked"],
        json!([{"node": "b", "of": "a"}, {"node": "c", "of": "a"}])
    );
    // The drafts continue the branches they settled on, `a` reworked and `b` and `c`
    // restacked; the direct node has none, and `l` cuts a branch of its own.
    let sessions = sessions_opened(&world, &changed);
    for id in ["a", "b", "c"] {
        let branch = before[id]["branch"].as_str().expect("a branch");
        assert!(
            sessions.iter().any(|opened| opened == branch),
            "{id}: {sessions:?}"
        );
    }
    let l_branch = before["l"]["branch"].as_str().expect("l's branch");
    assert!(
        !sessions.iter().any(|opened| opened == l_branch),
        "{sessions:?}"
    );
    let after = stored_settlements(&world, &project);
    let digests = world.run_json(&changed, "launch.json")["task_digests"].clone();
    for id in ["a", "d", "l"] {
        assert_eq!(after[id]["status"], "done", "{id}: {after:#?}");
        assert_eq!(
            after[id]["task_digest"], digests[id],
            "{id}'s new settlement is not the digest of the task it was dispatched with"
        );
        assert_eq!(
            settled(&world, &changed, id)["task_digest"],
            digests[id],
            "{id}"
        );
    }
    // Each settled again in this run: `a` on its rework, and `b` and `c` on their restacks — which
    // a clean restack never writes to the board, so they are read off the run's record.
    for id in ["a", "b", "c"] {
        let now = settled(&world, &changed, id);
        assert!(
            now.get("continued").is_none(),
            "{id} was not settled again: {now}"
        );
        let (was, is) = (
            before[id]["head"].as_str().expect("a head"),
            now["head"].as_str().expect("a head"),
        );
        assert_ne!(was, is, "{id}'s redo committed nothing");
        assert!(descends(&world, &origin, was, is), "{id}: {is} from {was}");
        assert_eq!(now["change_url"], before[id]["change_url"], "{id}");
    }
    // Each restacked draft now carries the reworked draft's new head, with no worker.
    let onto = after["a"]["head"].as_str().expect("a's head");
    for id in ["b", "c"] {
        let is = settled(&world, &changed, id)["head"]
            .as_str()
            .expect("a head")
            .to_owned();
        assert!(
            descends(&world, &origin, onto, &is),
            "{id}: {is} carries no {onto}"
        );
    }
    assert_ne!(after["a"]["task_digest"], before["a"]["task_digest"]);
    assert_ne!(
        after["l"]["branch"], before["l"]["branch"],
        "the follow-on reused its branch"
    );

    // A settlement recording no digest was written before digests were: unchanged, however
    // its task reads now.
    // llmlint: ignore-block[tests_mirror_real_usage] the settlement an earlier build stored, with
    // no `task_digest` — no verb of this build writes one without it, and the store is where such
    // a record reaches a launch; the launch that reads it is the compiled CLI's own.
    let mut stripped = after["b"].clone();
    stripped
        .as_object_mut()
        .expect("a settlement")
        .remove("task_digest");
    update_task(
        &world,
        &project,
        "b",
        onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: [(metadata_key("onepipeline.settlement"), stripped)]
                .into_iter()
                .collect(),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    revise(&world, &project, "b", "Name the columns.");
    let stripped_run = format!("{name}-7");
    launch(&world, &stripped_run, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &stripped_run), Vec::<String>::new());

    // `--redo b` redoes `b` and its dependent `c`, and continues `a`.
    let named = format!("{name}-8");
    launch(&world, &named, &project, &["--redo", "b"]).exited(0);
    let mut redispatched = dispatched(&world, &named);
    redispatched.sort();
    assert_eq!(redispatched, ["b", "c"]);
    assert_eq!(settled(&world, &named, "a")["continued"]["source"], "store");

    // A task revised while its node runs: the settlement records the task as dispatched, so
    // the next launch redoes it.
    let held = world.rendezvous("c");
    let during = format!("{name}-9");
    world
        .run_from(
            &world.project,
            &["start", &project, "--detach", "--redo", "c"],
        )
        .exited(0);
    let running = held.arrived();
    // Revised only once the run's write-back of the dispatch is recorded — the attempt that
    // put the dispatch on `c`'s task appended to the run's projection record, which the
    // write-back does after the store has answered — so the edit lands on the task as that
    // write-back left it rather than beside it.
    world.until("the dispatch's write-back to be recorded", |world| {
        task_of(world, &project, "c")["item"]["metadata"]["onepipeline.dispatch"]["opened_at"]
            .as_str()
            .is_some_and(|opened| projected_metadata_since(world, &during, "c", opened))
    });
    revise(&world, &project, "c", "Also index the export.");
    drop(running);
    // And the next launch only once this run's driver has recorded its exit, which it writes
    // after its closeout's write-back: a launch beside that write-back would read the store as
    // it moved.
    world.until("the run's driver to record its exit", |world| {
        !world.events_of(&during, "driver-exited").is_empty()
    });
    world.unscript("c.rendezvous");
    let next = format!("{name}-10");
    launch(&world, &next, &project, &[])
        .exited(0)
        .err_has("redoes node 'c', as its task changed since it settled");
    assert_eq!(dispatched(&world, &next), ["c"]);
}

/// While a redo run drives the project, a launch with or without `--redo` is refused naming
/// it. A live amendment on the redone node, the branch it is pinned to and its settlement
/// land on its task, and the claim on the project: every key that write-back leaves which
/// the plan did not author is one `plan writeback-keys` names, in its scope.
#[test]
fn a_driven_project_refuses_every_launch_and_writeback_keys_names_what_its_run_wrote() {
    let name = "redo-driven";
    let (world, _repo) = world_of(name, &["first", "second"]);
    let project = author(&world, name, vec![kept("first"), kept("second")]);
    let authored = |world: &World| -> BTreeMap<String, BTreeSet<String>> {
        world
            .store_tasks(&project)
            .into_iter()
            .map(|task| {
                let metadata = task["item"]["metadata"].as_object().expect("metadata");
                let id = metadata["onepipeline.id"]
                    .as_str()
                    .expect("an id")
                    .to_owned();
                (id, metadata.keys().cloned().collect())
            })
            .collect()
    };
    let project_keys = |world: &World| -> BTreeSet<String> {
        world.store_project(&project)["items"][0]["item"]["metadata"]
            .as_object()
            .expect("project metadata")
            .keys()
            .cloned()
            .collect()
    };
    let (task_keys_before, project_keys_before) = (authored(&world), project_keys(&world));
    launch(&world, name, &project, &[]).exited(0);

    world.script("first.wait", "hold");
    let again = format!("{name}-2");
    world
        .run_from(
            &world.project,
            &["start", &project, "--detach", "--redo", "first"],
        )
        .exited(0);
    world.until("the redone node to be running", |world| {
        world
            .run(&["status", &again])
            .stdout
            .contains("first: running")
    });
    assert_eq!(stored_claim(&world, &project)["run"], json!(again));
    let runs = run_dirs(&world);
    for redo in [&[][..], &["--redo", "second"][..]] {
        let mut args = vec!["start", &project, "--attach"];
        args.extend_from_slice(redo);
        let refused = world.run_from(&world.project, &args);
        refused.exited(2);
        refused.err_has("project driven elsewhere refused:");
        refused.err_has(&format!("run '{again}'"));
        assert_eq!(run_dirs(&world), runs, "the refusal minted a run");
    }

    world
        .run_with_stdin(
            &["reply", &again],
            &json!({"version": 2, "commands": [
                {"op": "amend", "id": "first", "text": "Keep the measured row."}
            ]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the amendment to be committed", |world| {
        world
            .events_of(&again, "edit-committed")
            .iter()
            .any(|event| event["payload"]["command"]["op"] == "amend")
    });
    world.release("first.go");
    world.until("the redo run to settle", |world| {
        world.run_file(&again, "result.json").is_file()
    });
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");

    let listed = world.run(&["plan", "writeback-keys", "--json"]);
    listed.exited(0);
    let keys = listed.json();
    let scope = |name: &str| -> BTreeSet<String> {
        keys[name]
            .as_array()
            .unwrap_or_else(|| panic!("no {name} array: {keys}"))
            .iter()
            .map(|key| key.as_str().expect("a key").to_owned())
            .collect()
    };
    let (task, on_project) = (scope("task"), scope("project"));

    let written = authored(&world);
    let first = &written["first"];
    for key in [
        "onepipeline.settlement",
        "onepipeline.branch",
        "onepipeline.amendment",
    ] {
        assert!(
            first.contains(key),
            "the run left no {key} on first: {first:?}"
        );
    }
    for (id, now) in &written {
        let left: Vec<&String> = now.difference(&task_keys_before[id]).collect();
        assert!(!left.is_empty(), "the run wrote nothing onto {id}");
        for key in left {
            assert!(
                task.contains(key),
                "{key} on {id} is not a write-back key: {task:?}"
            );
        }
    }
    let left: Vec<String> = project_keys(&world)
        .difference(&project_keys_before)
        .cloned()
        .collect();
    assert!(
        left.contains(&"onepipeline.driver".to_owned()),
        "the run left no claim key on the project: {left:?}"
    );
    for key in &left {
        assert!(
            on_project.contains(key),
            "{key} on the project is not a write-back key: {on_project:?}"
        );
    }
}

/// `plan writeback-keys` prints exactly the engine's projection-only keys and live-edit
/// fields, each array sorted and once, and the same keys one `<scope> <key>` line each.
#[test]
fn writeback_keys_states_the_projection_only_keys_and_the_live_edit_fields() {
    let world = World::new("writeback-keys");
    let listed = world.run(&["plan", "writeback-keys", "--json"]);
    listed.exited(0);
    assert_eq!(
        listed.json(),
        json!({
            "task": [
                "onepipeline.amendment",
                "onepipeline.body_digest",
                "onepipeline.branch",
                "onepipeline.change_url",
                "onepipeline.context",
                "onepipeline.dispatch",
                "onepipeline.inputs",
                "onepipeline.landing",
                "onepipeline.landing_commit",
                "onepipeline.landing_evidence",
                "onepipeline.node",
                "onepipeline.parked",
                "onepipeline.projected_status",
                "onepipeline.resume",
                "onepipeline.rework",
                "onepipeline.settlement",
                "onepipeline.supersedes",
                "onepipeline.withdrawal",
            ],
            "project": ["onepipeline.driver", "onepipeline.publishing"],
        })
    );
    let lines = world.run(&["plan", "writeback-keys"]);
    lines.exited(0);
    let keys = listed.json();
    let expected: String = ["task", "project"]
        .iter()
        .flat_map(|scope| {
            keys[*scope]
                .as_array()
                .expect("an array")
                .iter()
                .map(move |key| format!("{scope} {}\n", key.as_str().expect("a key")))
        })
        .collect();
    assert_eq!(lines.stdout, expected);
}

/// Every `status <RUN> --json` reading `node`'s dispatches took while they ran, oldest first,
/// as the dispatch double recorded them.
fn status_reads(world: &World, node: &str) -> Vec<Value> {
    std::fs::read_to_string(world.fakes.join(format!("{node}.status-reads")))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("a reading is one JSON line"))
        .collect()
}

/// `node`'s entry in a run reading.
fn reading_of<'a>(reading: &'a Value, node: &str) -> &'a Value {
    reading["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|entry| entry["id"] == node))
        .unwrap_or_else(|| panic!("the reading lists no {node}: {reading}"))
}

/// What `node`'s entry in `run`'s reading says now, through the real `status --json`.
fn status_of(world: &World, run: &str, node: &str) -> Value {
    let read = world.run(&["status", run, "--json"]);
    read.exited(0);
    reading_of(&read.json(), node).clone()
}

/// The redone-changed-work journey a host replacing its own spike fingerprints relies on: two
/// preserved spikes `spike-a` and `spike-b` and a direct `finalize` built on both. `finalize`'s
/// dispatch reads, through `status "$ONEPIPELINE_RUN_ID" --json` while it runs, which of its
/// dependencies changed since it last settled `done`: both on its first dispatch; only
/// `spike-a` once `spike-a`'s task is edited and the relaunch redoes it, continues `spike-b`
/// and redoes `finalize`; and still `spike-a` on the relaunch after one that redid `spike-a`
/// and was stopped before `finalize` settled `done` again — which continues both spikes and
/// redoes `finalize` for that alone. The reading names each node's provenance, and an
/// unchanged relaunch after it all dispatches nothing.
#[test]
fn a_redone_node_reads_which_of_its_dependencies_changed_since_it_last_settled_done() {
    let name = "redo-inputs";
    let (world, _repo) = world_of(name, &["spike-a", "spike-b"]);
    world.script("finalize.reads-status", "read");
    let project = author(
        &world,
        name,
        vec![
            kept("spike-a"),
            kept("spike-b"),
            agent("finalize", &["spike-a", "spike-b"]),
        ],
    );
    let public = |run: &str| world.run_json(run, "launch.json")["public_id"].clone();
    let changed = |reading: &Value| reading["changed_dependencies"].clone();

    // The first dispatch: `finalize` never settled `done`, so both spikes are changed for it.
    launch(&world, name, &project, &[]).exited(0);
    let reads = status_reads(&world, "finalize");
    assert_eq!(reads.len(), 1, "{reads:#?}");
    assert_eq!(reads[0]["schema_version"], 5);
    let running = reading_of(&reads[0], "finalize");
    assert_eq!(running["status"], "running", "{running}");
    assert_eq!(changed(running), json!(["spike-a", "spike-b"]), "{running}");
    for spike in ["spike-a", "spike-b"] {
        assert_eq!(
            reading_of(&reads[0], spike)["provenance"],
            json!({"settled": "run", "run": name}),
            "{spike}"
        );
    }
    let first = stored_settlements(&world, &project);
    assert_eq!(first["finalize"]["run"], public(name), "{first:#?}");
    assert_eq!(
        first["finalize"]["inputs"],
        json!({"spike-a": public(name), "spike-b": public(name)}),
        "{first:#?}"
    );

    // `spike-a`'s task is edited: it is redone, `spike-b` continued, and `finalize` redone with
    // only `spike-a` changed for it.
    revise(&world, &project, "spike-a", "Also measure the cold start.");
    let second = format!("{name}-2");
    launch(&world, &second, &project, &[]).exited(0);
    let mut redispatched = dispatched(&world, &second);
    redispatched.sort();
    assert_eq!(redispatched, ["finalize", "spike-a"]);
    assert_eq!(
        redone(&world, &second),
        [
            json!({"node": "spike-a", "reason": "changed"}),
            json!({"node": "finalize", "reason": "dependent", "of": "spike-a"}),
        ]
    );
    let reads = status_reads(&world, "finalize");
    assert_eq!(reads.len(), 2, "{reads:#?}");
    assert_eq!(
        changed(reading_of(&reads[1], "finalize")),
        json!(["spike-a"])
    );
    // The reading after the run says the same, with where each node settled.
    let finalize = status_of(&world, &second, "finalize");
    assert_eq!(finalize["status"], "done", "{finalize}");
    assert_eq!(changed(&finalize), json!(["spike-a"]), "{finalize}");
    assert_eq!(
        finalize["provenance"],
        json!({"settled": "run", "run": second})
    );
    assert_eq!(
        status_of(&world, &second, "spike-a")["provenance"],
        json!({"settled": "run", "run": second})
    );
    let spike_b = status_of(&world, &second, "spike-b");
    assert_eq!(
        spike_b["provenance"],
        json!({"settled": "store", "run": public(name)}),
        "{spike_b}"
    );
    assert!(spike_b.get("changed_dependencies").is_none(), "{spike_b}");

    // `spike-a` is edited again, and the run redoing it is stopped while `finalize` is still
    // dispatched, once `spike-a`'s new settlement is on the store: `finalize` never settles
    // `done` over it.
    revise(&world, &project, "spike-a", "And the warm one.");
    world.script("finalize.wait", "hold");
    let third = format!("{name}-3");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("finalize to be dispatched again", |world| {
        world.run_file(&third, "events.jsonl").is_file()
            && dispatched(world, &third).contains(&"finalize".to_owned())
    });
    world.until("spike-a's new settlement to reach the store", |world| {
        stored_settlements(world, &project)
            .get("spike-a")
            .is_some_and(|settlement| settlement["run"] == public(&third))
    });
    world.run(&["stop", &third]).exited(0);
    world.unscript("finalize.wait");
    // What `finalize`'s last `done` consumed is still on its task, whatever its settlement is.
    let stopped = task_of(&world, &project, "finalize")["item"]["metadata"].clone();
    assert_ne!(
        stopped["onepipeline.settlement"]["run"],
        public(&third),
        "finalize settled again in the stopped run: {stopped:#?}"
    );
    assert_eq!(
        stopped["onepipeline.inputs"],
        json!({"spike-a": public(&second), "spike-b": public(name)}),
        "{stopped:#?}"
    );

    // The next launch continues both spikes and dispatches `finalize` again — its stopped redo
    // left it no settlement, so it is run rather than continued, and the launch record's
    // `redone` names nothing — and `finalize` still reads `spike-a` as changed: the `spike-a`
    // its last `done` consumed is not the one the store holds now.
    let fourth = format!("{name}-4");
    launch(&world, &fourth, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &fourth), ["finalize"]);
    assert!(redone(&world, &fourth).is_empty());
    for spike in ["spike-a", "spike-b"] {
        assert_eq!(
            settled(&world, &fourth, spike)["continued"]["source"],
            "store",
            "{spike}"
        );
    }
    assert!(settled(&world, &fourth, "finalize")
        .get("continued")
        .is_none());
    let reads = status_reads(&world, "finalize");
    assert_eq!(
        changed(reading_of(reads.last().expect("a read"), "finalize")),
        json!(["spike-a"]),
        "{reads:#?}"
    );
    for (spike, from) in [("spike-a", &third), ("spike-b", &name.to_owned())] {
        assert_eq!(
            status_of(&world, &fourth, spike)["provenance"],
            json!({"settled": "store", "run": public(from)}),
            "{spike}"
        );
    }
    let finalize = status_of(&world, &fourth, "finalize");
    assert_eq!(changed(&finalize), json!(["spike-a"]), "{finalize}");
    assert_eq!(
        stored_settlements(&world, &project)["finalize"]["inputs"],
        json!({"spike-a": public(&third), "spike-b": public(name)})
    );

    // Nothing changed since: nothing is dispatched, and every node reads as continued.
    let fifth = format!("{name}-5");
    launch(&world, &fifth, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &fifth), Vec::<String>::new());
    let finalize = status_of(&world, &fifth, "finalize");
    assert!(finalize.get("changed_dependencies").is_none(), "{finalize}");
    assert_eq!(
        finalize["provenance"],
        json!({"settled": "store", "run": public(&fourth)})
    );
}

/// Every path-valued key the plan loader resolves — a node's `agent_graph` and a step's, made
/// absolute against the launch directory by `driver::resolve_node_graphs` — authored relative,
/// on a direct node and on a lifecycle node's steps. The write-back after the launch leaves each
/// stored value byte-identical to what the plan authored, so every task's content digest is the
/// one the launch read, and an unchanged relaunch dispatches nothing.
#[test]
fn the_writeback_leaves_every_resolved_path_as_the_plan_authored_it() {
    let name = "redo-authored-paths";
    let (world, _repo) = world_of(name, &["direct", "stepped.implement"]);
    let graphs = world.project.join("graphs");
    std::fs::create_dir_all(&graphs).expect("the graphs directory");
    for file in ["planner.yaml", "stepped.yaml", "review.yaml"] {
        std::fs::copy(
            crate::harness::repo_file("graphs/node-scope.yaml"),
            graphs.join(file),
        )
        .expect("a graph the plan names relatively");
    }
    let mut direct = agent("direct", &[]);
    direct["agent_graph"] = json!("graphs/planner.yaml");
    let mut stepped = lifecycle("stepped", &[]);
    stepped["publish"] = json!("preserve");
    let fields = stepped.as_object_mut().expect("a node");
    fields.remove("persona");
    fields.remove("task");
    stepped["agent_graph"] = json!("./graphs/stepped.yaml");
    stepped["steps"] = json!([
        {"id": "implement", "persona": "engineer",
         "task": "## What\nimplement\n\n## Acceptance criteria\n- It is done."},
        {"id": "review", "persona": "reviewer",
         "task": "## What\nreview\n\n## Acceptance criteria\n- It is done.",
         "deps": ["implement"], "agent_graph": "graphs/review.yaml"},
    ]);
    let project = author(&world, name, vec![direct, stepped]);
    let authored = |node: &str| task_of(&world, &project, node)["item"]["metadata"].clone();
    let before: BTreeMap<&str, Value> = ["direct", "stepped"]
        .into_iter()
        .map(|node| (node, authored(node)))
        .collect();
    assert_eq!(
        before["direct"]["onepipeline.agent_graph"],
        "graphs/planner.yaml"
    );

    launch(&world, name, &project, &[]).exited(0);
    // The launch kept each value it resolved beside the spelling the plan authored.
    let record = world.run_json(name, "launch.json");
    assert_eq!(
        record["authored"]["direct"]["/agent_graph"]["authored"], "graphs/planner.yaml",
        "{record}"
    );
    assert_eq!(
        record["authored"]["stepped"]["/steps/1/agent_graph"]["authored"], "graphs/review.yaml",
        "{record}"
    );
    for node in ["direct", "stepped"] {
        let after = authored(node);
        assert_eq!(after["onepipeline.settlement"]["status"], "done", "{after}");
        for key in ["onepipeline.agent_graph", "onepipeline.steps"] {
            assert_eq!(
                serde_json::to_string(&after[key]).expect("a value"),
                serde_json::to_string(&before[node][key]).expect("a value"),
                "{node}'s {key} is not the value its plan authored"
            );
        }
    }

    let again = format!("{name}-2");
    launch(&world, &again, &project, &[]).exited(0);
    assert_eq!(
        world.run_json(&again, "launch.json")["task_digests"],
        record["task_digests"],
        "the write-back changed a task's content digest"
    );
    assert_eq!(dispatched(&world, &again), Vec::<String>::new());
    assert!(redone(&world, &again).is_empty());
}

/// An `adopt` of a redo run whose driver is gone after a named node settled again replays
/// the run from its journal: that node is not dispatched a third time, and its stored
/// settlement is still the one the redo wrote.
#[test]
fn an_adopted_redo_run_does_not_redo_a_node_that_already_settled_again() {
    let name = "redo-adopted";
    let (world, _repo) = world_of(name, &["first", "second"]);
    let project = author(&world, name, vec![kept("first"), kept("second")]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);

    world.script("second.wait", "hold");
    let again = format!("{name}-2");
    world
        .run_from(
            &world.project,
            &[
                "start", &project, "--detach", "--redo", "first", "--redo", "second",
            ],
        )
        .exited(0);
    // Until first's redo settles, its task carries its open dispatch and no settlement.
    world.until("first's redo to land on the store", |world| {
        stored_settlements(world, &project)
            .get("first")
            .is_some_and(|settlement| settlement["head"] != before["first"]["head"])
    });
    let redone = stored_settlements(&world, &project)["first"].clone();
    assert_eq!(redone["status"], "done", "{redone}");
    let shutdown = world.run(&["shutdown", &again, "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);

    world.unscript("second.wait");
    world.run(&["adopt", &again, "--attach"]).exited(0);
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
    let firsts = dispatched(&world, &again)
        .into_iter()
        .filter(|node| node == "first")
        .count();
    assert_eq!(firsts, 1, "the adoption dispatched first again");
    let after = stored_settlements(&world, &project);
    assert_eq!(
        after["first"], redone,
        "the adoption changed first's settlement"
    );
    assert_eq!(after["second"]["status"], "done", "{after:#?}");
    assert_eq!(after["second"]["branch"], before["second"]["branch"]);
}

/// An `adopt` replays the redo its launch recorded and detects no changed work of its own:
/// a launch redoes `first`, whose task changed, and `second` as its done dependent, and its
/// driver is shut down with `second` dispatched once `first` has settled again. `first`'s task
/// is then revised a second time and `third`'s for the first time, and the adoption dispatches
/// `second` alone — the one redo its launch recorded and had not finished — leaving `first` and
/// `third` as they stood, with the launch's record of what it redid unchanged.
#[test]
fn an_adoption_replays_the_redo_its_launch_recorded_and_reads_no_later_task_edit() {
    let name = "redo-replayed";
    let (world, _repo) = world_of(name, &["first", "second", "third"]);
    let mut second = kept("second");
    second["deps"] = json!(["first"]);
    let project = author(&world, name, vec![kept("first"), second, kept("third")]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);

    revise(&world, &project, "first", "Also cover the export.");
    world.script("second.wait", "hold");
    let again = format!("{name}-2");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("first's redo to land on the store", |world| {
        stored_settlements(world, &project)
            .get("first")
            .is_some_and(|settlement| settlement["head"] != before["first"]["head"])
    });
    world.until("second's redo to be dispatched", |world| {
        dispatched(world, &again).contains(&"second".to_owned())
    });
    let recorded = redone(&world, &again);
    assert_eq!(
        recorded,
        [
            json!({"node": "first", "reason": "changed"}),
            json!({"node": "second", "reason": "dependent", "of": "first"}),
        ]
    );
    let shutdown = world.run(&["shutdown", &again, "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    let redone_first = stored_settlements(&world, &project)["first"].clone();

    revise(&world, &project, "first", "And the import.");
    revise(&world, &project, "third", "Also cover the archive.");
    world.unscript("second.wait");
    let adopted = world.run(&["adopt", &again, "--attach"]);
    adopted.exited(0);
    assert!(
        !adopted.stderr.contains("redoes node"),
        "the adoption decided a redo of its own: {}",
        adopted.stderr
    );
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
    assert_eq!(
        dispatched(&world, &again),
        ["first", "second", "second"],
        "the adoption dispatched other than the second its launch had not finished"
    );
    assert_eq!(redone(&world, &again), recorded);
    let after = stored_settlements(&world, &project);
    assert_eq!(
        after["first"], redone_first,
        "the adoption redid first on its later edit"
    );
    assert_eq!(after["third"], before["third"], "the adoption redid third");
    assert_eq!(after["second"]["status"], "done", "{after:#?}");
    assert_eq!(after["second"]["branch"], before["second"]["branch"]);
    assert_ne!(after["second"]["head"], before["second"]["head"]);
}

/// A `done` node whose change request is open as a draft and unlanded is redone on its
/// branch, and its publication adopts that change request: the host is asked to open none,
/// and the draft is still the one change request from the branch.
#[test]
fn a_redone_draft_continues_its_branch_and_adopts_its_open_change_request() {
    let world = team_world("redo-draft");
    world.script("a.work-anew", "a's change");
    let name = "drafted";
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project)["a"].clone();
    assert_eq!(before["status"], "done", "{before}");
    assert_eq!(before["outcome"], "change-review-draft", "{before}");
    assert_eq!(before["landing"], "unlanded", "{before}");
    let branch = before["branch"].as_str().expect("a branch").to_owned();
    let created = created_from(&world);
    assert_eq!(created, vec![branch.clone()]);

    let again = format!("{name}-2");
    launch(&world, &again, &project, &["--redo", "a"]).exited(0);
    assert_eq!(dispatched(&world, &again), vec!["a".to_owned()]);
    assert_eq!(sessions_opened(&world, &again), vec![branch.clone()]);
    assert_eq!(
        created_from(&world),
        created,
        "a second change request was opened"
    );
    let a = settled(&world, &again, "a");
    assert!(a.get("continued").is_none(), "{a}");
    assert_eq!(a["outcome"], "change-review-draft", "{a}");
    assert_eq!(a["branch"], json!(branch), "{a}");
    assert_eq!(a["change_url"], before["change_url"], "{a}");
    assert_ne!(a["head"], before["head"], "the redo committed nothing: {a}");
    let held = changes_from(&world, &branch);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held_as_draft(&world, &held[0]["number"]), "{held:?}");
    assert_eq!(stored_settlements(&world, &project)["a"], a);
    assert_eq!(world.run_json(&again, "result.json")["state"], "complete");
}

/// A `--redo` that takes the project over from a live driver on another host is checked and
/// continued again from the store as it stands once that driver has let go: a node the
/// displaced run settled during the handover is continued rather than dispatched, and the
/// named node is still redone on the branch it settled on.
#[test]
fn a_redo_taking_a_live_project_over_redoes_what_the_store_holds_once_it_is_handed_over() {
    let name = "redo-takeover";
    let (base, _repo) = world_of(name, &["first", "second"]);
    let world = base
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, &PATIENT_GRACE.to_string());
    let project = author(&world, name, vec![kept("first"), kept("second")]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);

    // A planner adds a node, and a continuing run on this host dispatches it and is held.
    let hold = world.rendezvous("hold");
    world.add_task(name, "002-hold", &agent("hold", &[]), &[]);
    let displaced = format!("{name}-2");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let holding = hold.arrived();
    assert!(
        !stored_settlements(&world, &project).contains_key("hold"),
        "the held node settled before the takeover read the store"
    );

    let successor = world.on_host("host-b");
    let taking = take_over_in_background_redoing(&successor, &project, "first");
    let claim = until_claimed_on(&world, &project, "host-b");
    assert_eq!(claim["host"], "host-b", "{claim}");
    // The displaced run settles its held node and closes out, acknowledging the takeover.
    holding.release();
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");
    world.until("the displaced run to settle", |world| {
        world.run_file(&displaced, "result.json").is_file()
    });
    assert_eq!(dispatched(&world, &displaced), vec!["hold".to_owned()]);

    successor.until("the adopter to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(successor.run_json(name, "result.json")["state"], "complete");
    assert_eq!(dispatched(&successor, name), vec!["first".to_owned()]);
    assert_eq!(
        settled(&successor, name, "hold")["continued"]["source"],
        "store",
        "the adopter did not continue what the displaced run settled during the handover"
    );
    assert_eq!(
        settled(&successor, name, "second")["continued"]["source"],
        "store"
    );
    let first = settled(&successor, name, "first");
    assert!(first.get("continued").is_none(), "{first}");
    assert_eq!(first["branch"], before["first"]["branch"], "{first}");
    assert_ne!(first["head"], before["first"]["head"], "{first}");
    assert_eq!(
        successor.run_json(name, "launch.json")["redo"],
        json!(["first"])
    );
    drop(successor);
}

/// A `--redo` the first read admits is held to the store as it stands once the displaced
/// driver has let go: a planner removes the named node from the board during the handover,
/// so the takeover is refused naming it, and dispatches nothing.
#[test]
fn a_redo_the_handover_leaves_unredoable_is_refused_and_dispatches_nothing() {
    let name = "redo-takeover-refused";
    let (base, _repo) = world_of(name, &["first", "second"]);
    let world = base
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, &PATIENT_GRACE.to_string());
    let project = author(&world, name, vec![kept("first"), kept("second")]);
    launch(&world, name, &project, &[]).exited(0);

    // A planner adds a node, and a continuing run on this host dispatches it and is held.
    let hold = world.rendezvous("hold");
    world.add_task(name, "002-hold", &agent("hold", &[]), &[]);
    let displaced = format!("{name}-2");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let holding = hold.arrived();
    assert_eq!(
        stored_settlements(&world, &project)["first"]["status"],
        "done"
    );

    let successor = world.on_host("host-b");
    let runs = run_dirs(&successor);
    let taking = take_over_in_background_redoing(&successor, &project, "first");
    // The takeover has read the store and admitted the redo; the planner then removes it.
    until_claimed_on(&world, &project, "host-b");
    let task = world
        .store()
        .join("tasks")
        .join(crate::harness::project_id(name))
        .join("000-first.md");
    std::fs::remove_file(&task).expect("the planner removes first's task");
    holding.release();
    let answered = taking.wait_with_output().expect("the takeover answers");
    let said = String::from_utf8_lossy(&answered.stderr);
    assert_eq!(answered.status.code(), Some(2), "{said}");
    assert!(
        said.contains("--redo refused: node 'first'") && said.contains("is not a node of the plan"),
        "{said}"
    );
    world.until("the displaced run to settle", |world| {
        world.run_file(&displaced, "result.json").is_file()
    });
    assert_eq!(dispatched(&world, &displaced), vec!["hold".to_owned()]);
    assert_eq!(
        run_dirs(&successor),
        runs,
        "the refused takeover minted a run"
    );
    drop(successor);
}

/// `continuation`'s `take_over_in_background`, naming `node` to `--redo`.
fn take_over_in_background_redoing(
    host: &World,
    project: &str,
    node: &str,
) -> onepipeline_testfakes::profile::process::Child {
    let mut command = host.cmd(&["start", project, "--detach", "--take-over", "--redo", node]);
    command
        .current_dir(&host.project)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command.spawn().expect("the takeover starts")
}

/// A node whose task changed is not redone onto a branch that is gone: a person discarded the
/// branch it settled on, so the launch leaves it settled, says why on stderr, and dispatches
/// nothing.
#[test]
fn a_changed_node_whose_branch_is_gone_stays_settled_and_says_why() {
    let name = "redo-gone";
    let (world, _repo) = world_of(name, &["solo"]);
    let project = author(&world, name, vec![kept("solo")]);
    launch(&world, name, &project, &[]).exited(0);
    let branch = stored_settlements(&world, &project)["solo"]["branch"]
        .as_str()
        .expect("a branch")
        .to_owned();
    // The person discards the work the node kept, everywhere this host holds it.
    let discarded = world
        .cmd_on(
            &crate::harness::onevcs_binary(),
            &["reclaim", &branch, "--repo", "service", "--discard"],
        )
        .output()
        .expect("onevcs runs");
    assert!(
        discarded.status.success(),
        "{}",
        String::from_utf8_lossy(&discarded.stderr)
    );

    revise(&world, &project, "solo", "Also cover the export.");
    let again = format!("{name}-2");
    launch(&world, &again, &project, &[])
        .exited(0)
        .err_has(&format!(
            "leaves node 'solo' settled rather than redoing it as its task changed since it \
             settled: the branch it settled on, {branch}, is gone"
        ));
    assert_eq!(dispatched(&world, &again), Vec::<String>::new());
    assert!(redone(&world, &again).is_empty());
    assert_eq!(
        settled(&world, &again, "solo")["continued"]["source"],
        "store"
    );
}

/// What a task's digest reads, end to end: a node a live edit added records no digest, which a
/// later launch reads as unchanged; a task nobody titled reads the same after the write-back
/// titles it by its id, so an unedited relaunch redoes nothing; and a dependency a person adds to
/// a task is a change to it, so the node is redone.
#[test]
fn a_digest_reads_a_tasks_edges_not_its_projected_title_and_a_live_added_node_records_none() {
    let name = "redo-edges";
    let world = World::new(name);
    let project = author(&world, name, vec![agent("p", &[]), agent("q", &[])]);
    // `p`'s dispatch is held, so the run is still going when a node is added to it live.
    let held = world.rendezvous("p");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let holding = held.arrived();
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [{"op": "add", "node": agent("z", &[])}]})
                .to_string(),
        )
        .exited(0);
    drop(holding);
    world.unscript("p.rendezvous");
    assert_eq!(world.until_continued(name), "complete");
    world.until("the run to release the project", |world| {
        crate::harness::let_go(&stored_claim(world, &project))
    });
    let stored = stored_settlements(&world, &project);
    for id in ["p", "q"] {
        assert!(stored[id]["task_digest"].is_string(), "{id}: {stored:#?}");
    }
    assert!(stored["z"].get("task_digest").is_none(), "{stored:#?}");
    // Authored with no title, and titled by its id by the write-back.
    assert_eq!(task_of(&world, &project, "p")["item"]["title"], "p");

    let unedited = format!("{name}-2");
    launch(&world, &unedited, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &unedited), Vec::<String>::new());

    // A person makes `q` depend on `p`: the task is re-authored with the edge, keeping every
    // metadata key it held.
    let held = task_of(&world, &project, "q")["item"]["metadata"].clone();
    world.add_task(name, "001-q", &agent("q", &["p"]), &[("p", "000-p")]);
    update_task(
        &world,
        &project,
        "q",
        onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: held
                .as_object()
                .expect("metadata")
                .iter()
                .map(|(key, value)| (metadata_key(key), value.clone()))
                .collect(),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    // The unedited run's close-out has released its claim on the project.
    world.until("the unedited run to release the project", |world| {
        crate::harness::let_go(&stored_claim(world, &project))
    });
    let edged = format!("{name}-3");
    launch(&world, &edged, &project, &[])
        .exited(0)
        .err_has("redoes node 'q', as its task changed since it settled");
    assert_eq!(dispatched(&world, &edged), ["q"]);
}

/// The `task_digest` the engine recorded for [`pinned_fixture`]'s one task while it linked
/// onetaskgraph 0.18.5 (and, unchanged, 0.19.3), captured from each build's settlement. Every
/// settlement a finished run stored carries a digest like it, and a relaunch redoes any node whose
/// digest moved — so a linked store that changed `content_digest`'s bytes would redo every
/// completed node.
const PINNED_TASK_DIGEST: &str =
    "sha256:cd6a47f276da029b97e23fb2d1c2d04c7183aef5167ab661bc77e76dd2b00bfc";

/// The committed fixture task the pin above is the digest of. Written out here rather than
/// built by a harness helper, so an edit to a helper cannot move the pin.
fn pinned_fixture() -> Value {
    json!({
        "id": "pinned",
        "persona": "engineer",
        "task": "## What\nKeep the pinned task.\n\n## Why\nSo a relaunch reads it unchanged.\n\n\
                 ## Acceptance criteria\n- pinned is done.",
        "deps": [],
    })
}

/// A settled node's digest does not move with the linked store: the digest the engine records
/// for an unchanged fixture task is the literal an earlier engine recorded for it, and a relaunch
/// of its plan leaves the node done rather than redoing it.
#[test]
fn a_settled_nodes_task_digest_is_the_one_an_earlier_engine_recorded_and_a_relaunch_keeps_it() {
    let name = "redo-pinned-digest";
    let world = World::new(name);
    let project = author(&world, name, vec![pinned_fixture()]);
    launch(&world, name, &project, &[]).exited(0);
    let stored = stored_settlements(&world, &project);
    assert_eq!(stored["pinned"]["status"], "done", "{stored:#?}");
    assert_eq!(
        stored["pinned"]["task_digest"], PINNED_TASK_DIGEST,
        "the engine's settlement digest moved from the one an earlier engine recorded"
    );

    let relaunched = format!("{name}-2");
    launch(&world, &relaunched, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &relaunched), Vec::<String>::new());
    assert!(redone(&world, &relaunched).is_empty());
    assert_eq!(
        stored_settlements(&world, &project)["pinned"]["status"],
        "done"
    );
}

/// Replace `from` with `to` in what `node`'s task asks, as a person editing the board would.
fn edit_sentence(world: &World, project: &str, node: &str, from: &str, to: &str) {
    let task = task_of(world, project, node);
    let body = task["item"]["content"].as_str().unwrap_or_default();
    assert!(
        body.contains(from),
        "{node}'s task does not say {from:?}: {body}"
    );
    update_task(
        world,
        project,
        node,
        onetaskgraph_plugin_api::TaskUpdate {
            content: Some(body.replace(from, to)),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
}

/// The tasks `node`'s dispatches of persona `persona` were handed in `run`, in order.
fn handed(world: &World, run: &str, node: &str, persona: &str) -> Vec<String> {
    crate::stacked_drafts::tasks_of(world, run, node, persona)
}

/// The text of `task` from its `## Task change` heading on, after asserting it is the task's
/// last section.
fn task_change(task: &str) -> &str {
    let heading = format!("\n{}\n", onepipeline::plan::TASK_CHANGE_HEADING);
    let at = task
        .find(&heading)
        .unwrap_or_else(|| panic!("the task carries no task change section:\n{task}"));
    let section = &task[at + 1..];
    assert!(
        !section[heading.len()..].contains("\n## "),
        "the task change section is not the task's last:\n{task}"
    );
    section
}

/// The edit a draft in review is reworked for, end to end: a lifecycle node settles as an
/// unlanded review draft, one sentence of its task is edited on the board, and the project is
/// launched again with nothing named. Only that node is dispatched, on the branch it settled
/// on; its task ends with the `## Task change` section, whose diff takes the old sentence out
/// and puts the new one in and which carries the branch's net diff against its base; the host is
/// asked for no second change request and the draft stays a draft; and its publication is
/// drafted as a rework's is, `## Title check` and all, so the drafter's `replaced` subject is the
/// title the change request carries.
#[test]
fn an_edited_review_draft_is_reworked_in_place_on_its_branch_and_change_request() {
    const REPLACED: &str = "feat(a): ship a today";
    let world = team_world("redo-in-place");
    world.script("a.work-anew", "a's change");
    world.script(
        "pr-author.title-check",
        &json!({"verdict": "replaced", "title": REPLACED}).to_string(),
    );
    let drafter = world.pr_author_graph();
    let name = "in-place";
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &["--pr-author-graph", &drafter]).exited(0);
    let before = stored_settlements(&world, &project)["a"].clone();
    assert_eq!(before["outcome"], "change-review-draft", "{before}");
    let branch = before["branch"].as_str().expect("a branch").to_owned();
    let created = created_from(&world);

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    let launched = launch(&world, &again, &project, &["--pr-author-graph", &drafter]);
    launched.exited(0);
    launched.err_has(&format!(
        "onepipeline: launch '{again}' redoes node 'a', as its task changed since it settled"
    ));
    assert_eq!(dispatched(&world, &again), vec!["a".to_owned()]);
    assert_eq!(sessions_opened(&world, &again), vec![branch.clone()]);

    let tasks = handed(&world, &again, "a", "engineer");
    assert_eq!(tasks.len(), 1, "{tasks:#?}");
    let section = task_change(&tasks[0]);
    assert!(section.contains("draft in review"), "{section}");
    assert!(section.contains("```diff"), "{section}");
    assert!(section.contains("\n-Users need it.\n"), "{section}");
    assert!(section.contains("\n+Users need it today.\n"), "{section}");
    assert!(
        section.contains("against its base `main`") && section.contains("a's change"),
        "the section carries no net diff of the branch: {section}"
    );

    assert_eq!(
        created_from(&world),
        created,
        "a second change request was opened"
    );
    let held = changes_from(&world, &branch);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held_as_draft(&world, &held[0]["number"]), "{held:?}");
    let drafting = handed(&world, &again, "a", "pr-author");
    assert!(
        drafting
            .iter()
            .any(|task| task.contains("\n## Title check\n")),
        "the publication was not drafted as a rework's: {drafting:#?}"
    );
    assert_eq!(
        crate::stacked_drafts::change_from(&world, &branch)["title"],
        REPLACED
    );
    // Republished as a rework's replacement is, its checks' verdict deferred to the next read.
    let a = settled(&world, &again, "a");
    assert!(
        a["outcome"]
            .as_str()
            .is_some_and(|outcome| outcome.starts_with("change-review-draft")),
        "{a}"
    );
    assert_eq!(a["branch"], json!(branch), "{a}");
    assert_eq!(a["change_url"], before["change_url"], "{a}");
    assert_ne!(a["head"], before["head"], "the redo committed nothing: {a}");
}

/// A launch config setting `resume_compact_above_tokens`, so a journey proves a dispatch that
/// is no redone draft continues nothing even with continuation configured.
pub(crate) fn compact_config(world: &World) -> String {
    let path = world.root.join("resume-compact.yaml");
    std::fs::write(
        &path,
        "schema_version: 17\nresume_compact_above_tokens: 1000\n",
    )
    .expect("the launch config is written");
    path.to_string_lossy().into_owned()
}

/// The argv of each graph run launched for `node` of run `run`, in order.
pub(crate) fn graph_launches(world: &World, run: &str, node: &str) -> Vec<Vec<String>> {
    // Each label is spelled `<namespace>.<key>=<value>` on the double's argv.
    let (run, node) = (format!(".run_id={run}"), format!(".node={node}"));
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .map(|call| {
            call["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|args| {
            args.iter().any(|arg| arg.ends_with(&run))
                && args.iter().any(|arg| arg.ends_with(&node))
        })
        .collect()
}

/// Assert `node` of run `run` named no earlier session's directory and continued no
/// conversation: what every dispatch but a redone draft's does.
pub(crate) fn continued_nothing(world: &World, run: &str, node: &str) {
    for event in world.journal(run) {
        if event["source"] == "vcs"
            && event["kind"] == "session-opened"
            && event["labels"]["node"] == node
        {
            assert!(
                event["payload"].get("worktree_reuse").is_none(),
                "{node} named an earlier directory: {event}"
            );
        }
    }
    let launches = graph_launches(world, run, node);
    let ran = world
        .events_of(run, "node-dispatched")
        .iter()
        .any(|event| event["labels"]["node"] == node);
    assert_eq!(
        ran,
        !launches.is_empty(),
        "{node}'s graph launches are not the dispatches the run recorded: {launches:#?}"
    );
    assert!(
        launches
            .iter()
            .all(|args| !args.iter().any(|arg| arg == "--continues")),
        "{node} continued a conversation: {launches:#?}"
    );
}

/// Whether `run` journalled any publication of `node`'s branch.
fn published(world: &World, run: &str, node: &str) -> bool {
    world
        .journal(run)
        .iter()
        .any(|event| event["kind"] == "published" && event["labels"]["node"] == node)
}

/// Two stacked drafts of one repository, `b` on `a`, settled; then only `a`'s task is edited.
/// The relaunch dispatches a worker for `a` alone: `b` keeps its change request and is
/// restacked onto `a`'s new head with no worker, named in the launch record's `restacked` and
/// on stderr, and not in `redone`.
#[test]
fn an_unchanged_draft_stacked_on_an_edited_one_is_restacked_rather_than_redone() {
    let world = team_world("redo-restacked");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "restacked";
    let project = author(
        &world,
        name,
        vec![lifecycle("a", &[]), lifecycle("b", &["a"])],
    );
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);
    assert_eq!(
        before["b"]["stack"]["parents"][0]["node"], "a",
        "{}",
        before["b"]
    );

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    let config = compact_config(&world);
    let launched = launch(&world, &again, &project, &["--launch-config", &config]);
    launched.exited(0);
    // The reworked draft's graph run was asked to continue its earlier conversation, compacted
    // above the configured size; the restack started no graph run, so continued nothing.
    let a_launches = graph_launches(&world, &again, "a");
    assert!(
        a_launches.iter().any(|args| {
            args.iter().any(|arg| arg == "--continues")
                && args
                    .windows(2)
                    .any(|pair| pair[0] == "--compact-above-tokens" && pair[1] == "1000")
        }),
        "a's graph run was not asked to continue: {a_launches:#?}"
    );
    continued_nothing(&world, &again, "b");
    launched.err_has(&format!(
        "onepipeline: launch '{again}' restacks node 'b' onto redone node 'a'"
    ));
    assert_eq!(dispatched(&world, &again), vec!["a".to_owned()]);
    assert!(
        handed(&world, &again, "b", "engineer").is_empty(),
        "b's restack spent a worker"
    );
    let record = world.run_json(&again, "launch.json");
    assert_eq!(record["restacked"], json!([{"node": "b", "of": "a"}]));
    assert_eq!(
        record["redone"],
        json!([{"node": "a", "reason": "changed"}])
    );
    let (a, b) = (settled(&world, &again, "a"), settled(&world, &again, "b"));
    assert!(b.get("continued").is_none(), "b was not restacked: {b}");
    assert_eq!(b["status"], "done", "{b}");
    assert_eq!(b["change_url"], before["b"]["change_url"], "{b}");
    let origin = world.root.join("origin.git");
    assert!(
        descends(
            &world,
            &origin,
            a["head"].as_str().expect("a's head"),
            b["head"].as_str().expect("b's head")
        ),
        "b's branch does not descend from a's new head: {a} {b}"
    );

    // A further launch with nothing changed redoes nothing: the restacked draft's record of
    // `a`'s result moved with its restack.
    let third = format!("{name}-3");
    launch(&world, &third, &project, &[]).exited(0);
    assert!(
        dispatched(&world, &third).is_empty(),
        "{:?}",
        dispatched(&world, &third)
    );
    assert!(
        redone(&world, &third).is_empty(),
        "{:?}",
        redone(&world, &third)
    );
}

/// Both stacked drafts edited: each is a changed node of its own, so each is dispatched.
#[test]
fn stacked_drafts_both_edited_are_both_redone() {
    let world = team_world("redo-both");
    world.script("a.work-anew", "a's change");
    world.script("b.work-anew", "b's change");
    let name = "both";
    let project = author(
        &world,
        name,
        vec![lifecycle("a", &[]), lifecycle("b", &["a"])],
    );
    launch(&world, name, &project, &[]).exited(0);
    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    edit_sentence(
        &world,
        &project,
        "b",
        "Users need it.",
        "Users need it tomorrow.",
    );
    let again = format!("{name}-2");
    launch(&world, &again, &project, &[]).exited(0);
    assert_eq!(
        dispatched(&world, &again),
        vec!["a".to_owned(), "b".to_owned()]
    );
    assert!(world
        .run_json(&again, "launch.json")
        .get("restacked")
        .is_none());
    assert_eq!(
        redone(&world, &again),
        [
            json!({"node": "a", "reason": "changed"}),
            json!({"node": "b", "reason": "changed"}),
        ]
    );
}

/// A draft edited whose `done` dependent is in another repository: that dependent is no draft
/// stacked on it, so it is dispatched a worker and named in `redone` as a dependent, and nothing
/// restacks it.
#[test]
fn a_done_dependent_in_another_repository_is_redone_not_restacked() {
    let world = team_world("redo-elsewhere");
    world.extra_repository("engine");
    world.script("a.work-anew", "a's change");
    world.script("x.work-anew", "x's change");
    let name = "elsewhere";
    let mut x = lifecycle("x", &["a"]);
    x["repo"] = json!("engine");
    let project = author(&world, name, vec![lifecycle("a", &[]), x]);
    launch(&world, name, &project, &[]).exited(0);
    assert_eq!(
        stored_settlements(&world, &project)["x"]["landing"],
        "unlanded"
    );
    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    let launched = launch(&world, &again, &project, &[]);
    launched.exited(0);
    launched.err_has("redoes node 'x', as a done dependent of redone node 'a'");
    assert!(
        !launched.stderr.contains("restacks node"),
        "{}",
        launched.stderr
    );
    let mut ran = dispatched(&world, &again);
    ran.sort();
    assert_eq!(ran, ["a", "x"]);
    assert_eq!(
        redone(&world, &again),
        [
            json!({"node": "a", "reason": "changed"}),
            json!({"node": "x", "reason": "dependent", "of": "a"}),
        ]
    );
    assert!(world
        .run_json(&again, "launch.json")
        .get("restacked")
        .is_none());
}

/// A node whose change landed is edited: the relaunch carries it on as a follow-on change, on a
/// branch other than the one that landed and descending from the commit it landed at, opening a
/// new change request; its `redone` entry says so, and its task's `## Task change` names the
/// landing commit and gives no net diff. `--redo` naming it with its task unchanged is still
/// refused, before any run exists.
#[test]
fn an_edited_node_whose_change_landed_is_carried_on_as_a_follow_on_change() {
    let world = World::new("redo-follow-on");
    world.repository("change-auto", &[]);
    world.script("gh.checks", crate::draft_lifecycle::GREEN);
    world.script("gh.merged", "");
    world.script("gh.real-merge-commit", "");
    world.script("a.work-anew", "a's change");
    let name = "follow-on";
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project)["a"].clone();
    assert_eq!(before["landing"], "landed", "{before}");
    let earlier = before["branch"].as_str().expect("a branch").to_owned();
    let landed_at = task_of(&world, &project, "a")["item"]["metadata"]
        ["onepipeline.landing_commit"]
        .as_str()
        .expect("a landing commit")
        .to_owned();
    let created = created_from(&world);
    assert_eq!(created.len(), 1, "{created:?}");

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    let config = compact_config(&world);
    let launched = launch(&world, &again, &project, &["--launch-config", &config]);
    launched.exited(0);
    continued_nothing(&world, &again, "a");
    launched.err_has(&format!(
        "onepipeline: launch '{again}' redoes node 'a' as a follow-on change, because its task \
         changed after its change landed"
    ));
    assert_eq!(dispatched(&world, &again), vec!["a".to_owned()]);
    assert_eq!(
        redone(&world, &again),
        [json!({"node": "a", "reason": "changed", "follow_on": true})]
    );
    let sessions = sessions_opened(&world, &again);
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_ne!(
        sessions[0], earlier,
        "the follow-on reused the landed branch"
    );
    let a = settled(&world, &again, "a");
    let origin = world.root.join("origin.git");
    assert!(
        descends(
            &world,
            &origin,
            &landed_at,
            a["head"].as_str().expect("a head")
        ),
        "the follow-on does not descend from the landing commit {landed_at}: {a}"
    );
    let now = created_from(&world);
    assert_eq!(now.len(), 2, "no new change request was opened: {now:?}");
    assert_eq!(now[1], sessions[0]);
    let tasks = handed(&world, &again, "a", "engineer");
    let section = task_change(&tasks[0]);
    assert!(
        section.contains("landed") && section.contains(&landed_at),
        "the section names no landing commit: {section}"
    );
    assert!(section.contains("\n+Users need it today.\n"), "{section}");
    assert!(
        !section.contains("against its base"),
        "a follow-on carried a net diff: {section}"
    );

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it today.",
        "Users need it today.",
    );
    let runs = run_dirs(&world);
    world
        .run_from(&world.project, &["start", &project, "--redo", "a"])
        .exited(2)
        .err_has("--redo refused: node 'a'")
        .err_has("settled `done` and landed");
    assert_eq!(run_dirs(&world), runs, "a refused redo minted a run");
}

/// A launch with an unchanged review draft and an edited `publish: preserve` node: the draft is
/// continued with no dispatch and no publication, and the preserve node is redone on its kept
/// branch exactly as before — no `## Task change`.
#[test]
fn an_edited_preserve_node_keeps_its_redo_beside_an_unchanged_draft() {
    let world = team_world("redo-preserve");
    world.script("d.work-anew", "d's change");
    world.script("p.work-anew", "p's change");
    let name = "preserve";
    let project = author(&world, name, vec![lifecycle("d", &[]), kept("p")]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project);
    assert_eq!(before["p"]["outcome"], "preserved", "{}", before["p"]);

    edit_sentence(
        &world,
        &project,
        "p",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    let config = compact_config(&world);
    launch(&world, &again, &project, &["--launch-config", &config]).exited(0);
    continued_nothing(&world, &again, "p");
    assert_eq!(dispatched(&world, &again), vec!["p".to_owned()]);
    assert!(settled(&world, &again, "d").get("continued").is_some());
    assert!(
        !published(&world, &again, "d"),
        "the unchanged draft was published"
    );
    assert_eq!(
        sessions_opened(&world, &again),
        vec![before["p"]["branch"]
            .as_str()
            .expect("p's branch")
            .to_owned()]
    );
    let tasks = handed(&world, &again, "p", "engineer");
    assert!(
        !tasks[0].contains(onepipeline::plan::TASK_CHANGE_HEADING),
        "the preserve node's redo carried a task change: {}",
        tasks[0]
    );
    assert!(world
        .run_json(&again, "launch.json")
        .get("carried")
        .is_none());
}

/// Each `conversation-fresh` `run` journalled, its payload.
fn fresh_conversations(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "conversation-fresh")
        .into_iter()
        .map(|event| event["payload"].clone())
        .collect()
}

/// A reworked draft whose settling run's record names no dispatch to continue: its journal gone
/// but its plan kept, and — on a further edit — a settlement naming no run at all. Each relaunch
/// reworks the draft in place with a fresh conversation, journals `conversation-fresh` saying
/// why, names no earlier directory and passes no `continues`; the first still gives the task
/// diff, the second says the earlier task is unavailable.
#[test]
fn a_reworked_draft_whose_earlier_dispatch_cannot_be_named_starts_a_fresh_conversation() {
    let world = team_world("redo-unnamed");
    world.script("a.work-anew", "a's change");
    let name = "unnamed";
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &[]).exited(0);
    std::fs::remove_file(world.run_file(name, "events.jsonl")).expect("the journal is removed");

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let journalless = format!("{name}-2");
    let config = compact_config(&world);
    launch(
        &world,
        &journalless,
        &project,
        &["--launch-config", &config],
    )
    .exited(0);
    assert_eq!(dispatched(&world, &journalless), vec!["a".to_owned()]);
    let fresh = fresh_conversations(&world, &journalless);
    assert_eq!(fresh.len(), 1, "{fresh:#?}");
    assert_eq!(fresh[0]["node"], "a");
    assert!(
        fresh[0]["reason"].as_str().is_some_and(|reason| {
            reason.contains(&format!(
                "the journal of run '{name}' names no worker dispatch"
            ))
        }),
        "{fresh:#?}"
    );
    continued_nothing(&world, &journalless, "a");
    let section = task_change(&handed(&world, &journalless, "a", "engineer")[0]).to_owned();
    assert!(section.contains("\n+Users need it today.\n"), "{section}");

    // llmlint: ignore-block[tests_mirror_real_usage] a settlement naming no run is one an earlier
    // build stored, which no verb of this build writes; the store is where such a record reaches a
    // launch, and the launch that reads it is the compiled CLI's own.
    let mut runless = stored_settlements(&world, &project)["a"].clone();
    runless.as_object_mut().expect("a settlement").remove("run");
    update_task(
        &world,
        &project,
        "a",
        onetaskgraph_plugin_api::TaskUpdate {
            metadata_set: [(metadata_key("onepipeline.settlement"), runless)]
                .into_iter()
                .collect(),
            ..onetaskgraph_plugin_api::TaskUpdate::default()
        },
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it today.",
        "Users need it now.",
    );
    let runless_run = format!("{name}-3");
    launch(
        &world,
        &runless_run,
        &project,
        &["--launch-config", &config],
    )
    .exited(0);
    let fresh = fresh_conversations(&world, &runless_run);
    assert_eq!(fresh.len(), 1, "{fresh:#?}");
    assert!(
        fresh[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("names no run that settled it")),
        "{fresh:#?}"
    );
    continued_nothing(&world, &runless_run, "a");
    let section = task_change(&handed(&world, &runless_run, "a", "engineer")[0]).to_owned();
    assert!(
        section.contains("The earlier task text is unavailable on this host"),
        "{section}"
    );
}

/// A draft reworked in place whose base moved with a change conflicting with its branch: the
/// session it opens before its first step stops on the merge, its worker is handed the conflict
/// to conclude beside the `## Task change`, and the draft settles on its change request.
#[test]
fn a_reworked_draft_whose_base_conflicts_hands_its_worker_the_merge() {
    let world = team_world("redo-conflicted");
    world.script("a.work-anew", "a's change");
    let name = "conflicted";
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &[]).exited(0);
    let before = stored_settlements(&world, &project)["a"].clone();

    // The base takes the file the draft wrote another way.
    let checkout = world.root.join("service");
    git(&world, &checkout, &["checkout", "main"]);
    git(&world, &checkout, &["pull", "--ff-only", "origin", "main"]);
    std::fs::write(checkout.join("a.md"), "the base wrote this instead\n")
        .expect("the base's version");
    git(&world, &checkout, &["add", "-A"]);
    git(
        &world,
        &checkout,
        &["commit", "-m", "feat: take a another way"],
    );
    git(&world, &checkout, &["push", "origin", "main"]);
    world.script("a.resolves-merge", "reconciled with the base");

    edit_sentence(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    let again = format!("{name}-2");
    launch(&world, &again, &project, &[]).exited(0);
    let tasks = handed(&world, &again, "a", "engineer");
    assert!(
        tasks[0].contains(onepipeline::plan::MERGE_RESOLUTION_HEADING),
        "the worker was not handed the merge: {}",
        tasks[0]
    );
    assert!(
        tasks[0].contains("opened with a merge in progress"),
        "{}",
        tasks[0]
    );
    assert!(
        tasks[0].contains(onepipeline::plan::TASK_CHANGE_HEADING),
        "{}",
        tasks[0]
    );
    let a = settled(&world, &again, "a");
    assert_eq!(a["status"], "done", "{a}");
    assert_eq!(a["change_url"], before["change_url"], "{a}");
}
