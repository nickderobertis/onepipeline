//! A project continued from its store alone, and the best-effort claim on who drives it.
//!
//! A host holding none of a run's local state — its runs root gone, a fresh `onevcs`
//! state root — launches a project again and carries it on from what the plans store
//! holds: each lineage's `onepipeline.settlement`, a node's open `onepipeline.dispatch`,
//! and the project's `onepipeline.driver`. Entry 119 of `docs/contract-divergences.md`.
//!
//! Each journey drives the compiled binary over a real `local-md` store, the real linked
//! `onevcs` over a real origin on disk, and GitHub at `onevcs`'s own `ONEVCS_GH` seam —
//! the `fake-gh` double every host here shares, as every host shares the one GitHub. A
//! second host is [`World::on_host`]: the same store, origin and GitHub. Its independent
//! repository registration is one-time host setup, as portable launch requires; it carries
//! none of A's session, worktree or branch records, run ledgers, history or drafts (ruling a16).

// llmlint: ignore-file[e2e_not_mocked] the crate under test is driven as a real compiled
// binary over a real `local-md` store, and `onevcs` is the real library over real git and a
// real origin on disk. `oneagentgraph` is substituted at its subprocess boundary so a
// journey states a dispatch outcome rather than paying for a model turn, and GitHub at
// `onevcs`'s own `ONEVCS_GH` override so a change request's draft state can be read back
// offline. `harness.rs` carries the same suppression and the full rationale.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::draft_lifecycle::{rules, team_repository, GREEN};
use crate::harness::{agent, held_publication, let_go, lifecycle, plan_of, process_ended, World};

/// The host's branch prefix every team journey here runs under.
const PREFIX: &str = "me/";

/// A required check the host reports red.
const RED: &str = "lint completed failure required";

/// Take this host's runs root away, as a host that never held it would find it.
///
/// A run that has settled is waited on until its driver has exited, rather than only until
/// its result is written: the driver records its exit in the run's journal after
/// `result.json`, releases the run, and then seals the run's summary beside it, so a removal
/// racing that closeout finds a file recreated under it. A run still in flight is taken away
/// as it stands, which is the host a journey means when it leaves a dispatch on the store.
fn remove_the_runs_root(world: &World) {
    world.until("every settled run's driver to have exited", |world| {
        std::fs::read_dir(&world.runs).map_or(true, |runs| {
            runs.flatten().all(|run| {
                if !run.path().join("result.json").exists() {
                    return true;
                }
                let exits = world.events_of(&run.file_name().to_string_lossy(), "driver-exited");
                !exits.is_empty()
                    && exits.iter().all(|exit| {
                        exit["payload"]["pid"]
                            .as_u64()
                            .and_then(|pid| u32::try_from(pid).ok())
                            .is_some_and(process_ended)
                    })
            })
        })
    });
    std::fs::remove_dir_all(&world.runs).expect("the runs root is removed");
}

/// A world on a team repository — `change-open`, approvals required — so a published
/// node settles `change-review-draft` with its change request held as a draft.
pub(crate) fn team_world(name: &str) -> World {
    let world = World::new(name).with_env("ONEVCS_BRANCH_PREFIX", PREFIX);
    team_repository(&world);
    world.script("gh.checks", GREEN);
    world
}

/// Author `nodes` as project `name` on the world's store, one dispatch at a time, and
/// answer the project's qualified id.
fn author(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let mut plan = plan_of(name, nodes);
    plan["concurrency"] = json!(1);
    world.plan(name, &plan)
}

/// Launch `project` attached from `world`'s project directory and wait for its result.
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

/// Each node's `onepipeline.settlement` as the store holds it, by node id.
pub(crate) fn stored_settlements(world: &World, project: &str) -> BTreeMap<String, Value> {
    world
        .store_tasks(project)
        .into_iter()
        .filter_map(|task| {
            let metadata = &task["item"]["metadata"];
            let id = metadata["onepipeline.id"].as_str()?.to_owned();
            let settlement = metadata.get("onepipeline.settlement")?.clone();
            Some((id, settlement))
        })
        .collect()
}

/// The project's `onepipeline.driver`, as the store holds it: `null` where it holds none.
pub(crate) fn stored_claim(world: &World, project: &str) -> Value {
    world.store_project(project)["items"][0]["item"]["metadata"]
        .get("onepipeline.driver")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Every `gh pr create` the shared host was asked, by head branch.
pub(crate) fn created_from(world: &World) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh")
        .filter_map(|call| {
            let args: Vec<&str> = call["args"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            (args.first() == Some(&"pr") && args.get(1) == Some(&"create")).then(|| {
                args.iter()
                    .position(|arg| *arg == "--head")
                    .and_then(|at| args.get(at + 1))
                    .map(|head| (*head).to_owned())
                    .unwrap_or_default()
            })
        })
        .collect()
}

/// Whether the shared host holds change request `number` as a draft.
pub(crate) fn held_as_draft(world: &World, number: &Value) -> bool {
    std::fs::read_to_string(world.fakes.join("gh").join(number.to_string()))
        .is_ok_and(|state| state.trim() == "draft")
}

/// The change requests the shared host holds from `branch`.
pub(crate) fn changes_from(world: &World, branch: &str) -> Vec<Value> {
    world
        .changes_opened()
        .into_iter()
        .filter(|change| change["head"] == branch)
        .collect()
}

/// The newest settlement `node` journalled in `run`.
pub(crate) fn settled(world: &World, run: &str, node: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .rev()
        .find(|event| event["labels"]["node"] == node)
        .map(|event| event["payload"].clone())
        .unwrap_or_else(|| panic!("{node} never settled: {:#?}", world.journal(run)))
}

/// `settlement` without the key a continuation adds.
fn as_stored(settlement: &Value) -> Value {
    let mut stored = settlement.clone();
    if let Some(fields) = stored.as_object_mut() {
        fields.remove("continued");
    }
    stored
}

/// The nodes `run` dispatched, in order.
pub(crate) fn dispatched(world: &World, run: &str) -> Vec<String> {
    world
        .events_of(run, "node-dispatched")
        .iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
        .collect()
}

/// The branches `run`'s dispatches opened sessions on, each once: the sibling's own
/// `session-opened` and the copy the engine relays beside it describe one session.
pub(crate) fn sessions_opened(world: &World, run: &str) -> Vec<String> {
    world
        .journal(run)
        .iter()
        .filter(|event| event["source"] == "vcs" && event["kind"] == "session-opened")
        .filter_map(|event| event["payload"]["branch"].as_str().map(str::to_owned))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A three-node stack drafted on a team identity, read back off the store, and launched
/// again from a cold host: nothing is dispatched, no branch is cut, no change request
/// opened, and every node is settled from what the store held — the same branch, change
/// request, landing, base, head and stack — under `continued`, which `status` and
/// `results` say.
#[test]
fn a_cold_host_continues_a_drafted_stack_from_the_store_and_dispatches_none_of_it() {
    let world = team_world("continue-cold");
    for id in ["a", "b", "c"] {
        world.script(&format!("{id}.work"), &format!("{id}'s change\n"));
    }
    let run = "drafts";
    let project = author(
        &world,
        run,
        vec![
            lifecycle("a", &[]),
            lifecycle("b", &["a"]),
            lifecycle("c", &["b"]),
        ],
    );
    launch(&world, run, &project, &[]);
    let stored = stored_settlements(&world, &project);
    for id in ["a", "b", "c"] {
        let settlement = &stored[id];
        assert_eq!(settlement["status"], "done", "{id}: {settlement}");
        assert_eq!(
            settlement["outcome"], "change-review-draft",
            "{id}: {settlement}"
        );
        assert_eq!(settlement["landing"], "unlanded", "{id}: {settlement}");
        for field in ["branch", "change_url", "base", "head"] {
            assert!(
                settlement[field].is_string(),
                "{id} stored no {field}: {settlement}"
            );
        }
    }
    for (id, parent) in [("b", "a"), ("c", "b")] {
        assert_eq!(stored[id]["base"], stored[parent]["branch"], "{stored:#?}");
        assert_eq!(
            stored[id]["stack"]["parents"][0]["branch"], stored[parent]["branch"],
            "{stored:#?}"
        );
    }
    assert!(
        let_go(&stored_claim(&world, &project)),
        "the closeout left the claim standing"
    );
    let created = created_from(&world);
    assert_eq!(created.len(), 3, "{created:?}");
    // Each published node's item carries the write-back's landing keys beside its settlement,
    // and the project still reads as a plan.
    for id in ["a", "b", "c"] {
        let item = item_metadata(&world, &project, id);
        assert_eq!(
            item["onepipeline.change_url"], stored[id]["change_url"],
            "{item}"
        );
        assert_eq!(item["onepipeline.landing"], "unlanded", "{item}");
    }
    world
        .run_from(&world.project, &["plan", "check", &project])
        .exited(0);
    // Each waits on its author's review, which is what its task reads.
    for id in ["a", "b", "c"] {
        crate::harness::reads_on_its_board(&world, run, id, "in-review");
    }

    // The host that ran it is gone: its runs root with it, and the cold host has its own.
    remove_the_runs_root(&world);
    let cold = world.on_host("host-b");
    let launched = launch(&cold, run, &project, &[]);
    launched.exited(0);
    // The launch says what it took from the store, and pins nothing it did not.
    launched.err_has(&format!(
        "onepipeline: launch '{run}' continues 3 settled nodes from the store\n"
    ));

    assert_eq!(
        dispatched(&cold, run),
        Vec::<String>::new(),
        "a continued node was dispatched"
    );
    assert_eq!(
        sessions_opened(&cold, run),
        Vec::<String>::new(),
        "a branch was cut"
    );
    assert_eq!(created_from(&world), created, "a change request was opened");
    for id in ["a", "b", "c"] {
        let continued = settled(&cold, run, id);
        assert_eq!(
            continued["continued"],
            json!({"source": "store", "run": run}),
            "{id}: {continued}"
        );
        assert_eq!(
            as_stored(&continued),
            stored[id],
            "{id} is not what the store held"
        );
    }
    assert_eq!(cold.run_json(run, "result.json")["state"], "complete");
    // An `in-review` task is kept as a node and continued, and its board still reads it so.
    for id in ["a", "b", "c"] {
        crate::harness::reads_on_its_board(&cold, run, id, "in-review");
    }

    let status = cold.run(&["status", run]);
    status.exited(0);
    status.out_has("launched on this host from the store: 3 nodes continued from run 'drafts', 0 nodes dispatched");
    let results = cold.run(&["results", run]);
    results.exited(0);
    results.out_has("launched on this host from the store: 3 nodes continued from run 'drafts', 0 nodes dispatched");
    for id in ["a", "b", "c"] {
        let branch = stored[id]["branch"].as_str().expect("a branch");
        let url = stored[id]["change_url"].as_str().expect("a change request");
        status.out_has(&format!(
            "  {id}: continued from the store on {branch} — {url}"
        ));
        let line = results
            .stdout
            .lines()
            .find(|line| line.trim_start().starts_with(&format!("{id} ")))
            .unwrap_or_else(|| panic!("results names no {id}:\n{}", results.stdout));
        assert!(
            line.contains(&format!("continued from the store on {branch}")) && line.contains(url),
            "{line}"
        );
    }
    // The drafts reviewers are reading are the ones still open, and still drafts.
    for change in world.changes_opened() {
        assert!(held_as_draft(&world, &change["number"]), "{change}");
    }
    drop(cold);
}

/// A drafted three-node stack the cold host continues, with a fourth node a planner added
/// on the board depending on its top: only the new node is dispatched, its session is cut
/// from the top node's recorded branch, and its change request is drafted against it.
#[test]
fn a_node_added_on_a_continued_node_is_drafted_on_its_recorded_branch() {
    let world = team_world("continue-added");
    for id in ["a", "b", "c", "d"] {
        world.script(&format!("{id}.work"), &format!("{id}'s change\n"));
    }
    world.script("d.requires-file", "c.md");
    let run = "added";
    let project = author(
        &world,
        run,
        vec![
            lifecycle("a", &[]),
            lifecycle("b", &["a"]),
            lifecycle("c", &["b"]),
        ],
    );
    launch(&world, run, &project, &[]);
    let stored = stored_settlements(&world, &project);
    let created = created_from(&world);
    world.add_task(run, "003-d", &lifecycle("d", &["c"]), &[("c", "002-c")]);

    remove_the_runs_root(&world);
    let cold = world.on_host("host-b");
    launch(&cold, run, &project, &[]).exited(0);

    assert_eq!(dispatched(&cold, run), vec!["d".to_owned()]);
    let d = settled(&cold, run, "d");
    assert_eq!(d["outcome"], "change-review-draft", "{d}");
    assert_eq!(
        d["base"], stored["c"]["branch"],
        "d was not placed on c's branch: {d}"
    );
    assert_eq!(
        d["stack"]["parents"][0]["branch"], stored["c"]["branch"],
        "{d}"
    );
    let d_branch = d["branch"].as_str().expect("d's branch");
    let mut now = created.clone();
    now.push(d_branch.to_owned());
    assert_eq!(
        created_from(&world),
        now,
        "a change request other than d's was opened"
    );
    let opened = changes_from(&world, d_branch);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_eq!(opened[0]["base"], stored["c"]["branch"], "{opened:?}");
    for id in ["a", "b", "c"] {
        assert_eq!(as_stored(&settled(&cold, run, id)), stored[id], "{id}");
    }
    let line = "launched on this host from the store: 3 nodes continued from run 'added', 1 node dispatched";
    cold.run(&["status", run]).exited(0).out_has(line);
    cold.run(&["results", run]).exited(0).out_has(line);
    drop(cold);
}

/// `a → b` drafted on a team identity whose host reports `b`'s checks red, publishing once:
/// `a` settles `change-review-draft` and `b` `failed`, holding its branch and its draft.
/// Answers the world, the project and the settlements the store holds.
fn a_failed_draft(name: &str, run: &str) -> (World, String, BTreeMap<String, Value>) {
    let world = team_world(name).with_env("ONEPIPELINE_PUBLICATION_ATTEMPTS", "1");
    world.script("a.work", "a's change\n");
    world.script("b.work-anew", "b's change");
    // `b`'s change request is the second the host opens; its checks fail.
    world.script("gh.checks.2", RED);
    let project = author(
        &world,
        run,
        vec![lifecycle("a", &[]), lifecycle("b", &["a"])],
    );
    launch(&world, run, &project, &[]);
    let stored = stored_settlements(&world, &project);
    assert_eq!(stored["b"]["status"], "failed", "{stored:#?}");
    for field in ["branch", "change_url"] {
        assert!(
            stored["b"][field].is_string(),
            "b stored no {field}: {stored:#?}"
        );
    }
    (world, project, stored)
}

/// Write `value` under `key` on the task carrying node `node`, as a driver on another host
/// would have written it.
fn restate(world: &World, project: &str, node: &str, key: &str, value: Value) {
    let task = world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("the board holds no item for {node}"));
    let id: onetaskgraph_core::GlobalId = task["id"]
        .as_str()
        .expect("an item id")
        .parse()
        .expect("a qualified id");
    let key = onetaskgraph_plugin_api::MetadataKey::new(key.to_owned()).expect("a key");
    world
        .store_call(|engine| async move { engine.set_task_metadata(&id, &key, &value).await })
        .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
}

/// A cold host continues `a` and dispatches `b` pinned to the branch its stored
/// settlement left — no new branch — and `b`'s publication, through the engine's ordinary
/// path, adopts the change request already open from it: the host is asked to open none,
/// and that change request is still the one draft on the branch.
fn the_pinned_node_continues_its_branch_and_its_draft(
    world: &World,
    project: &str,
    run: &str,
    stored: &BTreeMap<String, Value>,
) {
    let branch = stored["b"]["branch"]
        .as_str()
        .expect("b's branch")
        .to_owned();
    let created = created_from(world);
    // The red checks were the reason it failed; a reviewer's fix has turned them green.
    world.script("gh.checks.2", GREEN);
    remove_the_runs_root(world);
    let cold = world.on_host("host-b");
    launch(&cold, run, project, &[]).exited(0).err_has(&format!(
        "onepipeline: launch '{run}' continues 1 settled node from the store"
    ));
    assert_eq!(dispatched(&cold, run), vec!["b".to_owned()]);
    assert_eq!(
        sessions_opened(&cold, run),
        vec![branch.clone()],
        "b was not dispatched on the branch it left"
    );
    assert_eq!(created_from(world), created, "a change request was opened");
    let b = settled(&cold, run, "b");
    assert_eq!(b["status"], "done", "{b}");
    assert_eq!(b["outcome"], "change-review-draft", "{b}");
    assert_eq!(b["branch"], json!(branch), "{b}");
    assert_eq!(b["change_url"], stored["b"]["change_url"], "{b}");
    let held = changes_from(world, &branch);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held_as_draft(world, &held[0]["number"]), "{held:?}");
    assert_eq!(
        settled(&cold, run, "a")["continued"]["source"],
        "store",
        "a was not continued"
    );
    drop(cold);
}

/// A node its last driver settled `failed` with a branch and a draft is continued on that
/// branch, and its draft adopted.
#[test]
fn a_failed_node_is_continued_pinned_to_its_branch_and_adopts_its_draft() {
    let run = "failed";
    let (world, project, stored) = a_failed_draft("continue-failed", run);
    the_pinned_node_continues_its_branch_and_its_draft(&world, &project, run, &stored);
}

/// A node a manager cancelled while its publication was being retried — its draft already
/// open, its checks red — settles `cancelled` with its branch and that draft, and the board
/// shows it `parked`: a cold host continues it pinned to that branch, and its draft adopted.
#[test]
fn a_cancelled_node_is_continued_pinned_to_its_branch_and_adopts_its_draft() {
    cancelled_node_continuation(false);
}

/// A person closing a task after the engine parked it withdraws it from the next graph.
#[test]
fn a_persons_close_after_a_real_engine_park_withdraws_the_task() {
    cancelled_node_continuation(true);
}

fn cancelled_node_continuation(withdrawn: bool) {
    let run = "cancelled";
    let world = team_world("continue-cancelled")
        .with_env("ONEPIPELINE_PUBLICATION_ATTEMPTS", "2")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    world.script("a.work", "a's change\n");
    world.script("b.work-anew", "b's change");
    world.script("gh.checks.2", RED);
    let b_dispatches = world.rendezvous("b");
    let project = author(
        &world,
        run,
        vec![lifecycle("a", &[]), lifecycle("b", &["a"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    // The first dispatch publishes, its checks red; the retry is held, and cancelled.
    b_dispatches.arrived().release();
    let retry = b_dispatches.arrived();
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "cancel", "id": "b"}]}).to_string(),
        )
        .exited(0);
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    drop(retry);
    let stored = stored_settlements(&world, &project);
    assert_eq!(stored["b"]["status"], "cancelled", "{stored:#?}");
    for field in ["branch", "change_url"] {
        assert!(
            stored["b"][field].is_string(),
            "b stored no {field}: {stored:#?}"
        );
    }
    let item = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "b")
        .expect("b's item");
    assert_eq!(item["item"]["status"]["name"], "parked", "{item}");
    assert_eq!(
        item["item"]["metadata"]["onepipeline.projected_status"], "parked",
        "{item}"
    );
    if withdrawn {
        crate::withdrawn::withdraw(&world, &project, "b");
    }
    world.unscript("b.rendezvous");

    // The park is the manager's, and the board carries it: a host continuing the project
    // leaves the node parked until somebody requeues it — and then continues its branch.
    let branch = stored["b"]["branch"]
        .as_str()
        .expect("b's branch")
        .to_owned();
    let created = created_from(&world);
    world.script("gh.checks.2", GREEN);
    remove_the_runs_root(&world);
    let cold = world.on_host("host-b");
    let continued = cold.run_from(&cold.project, &["start", &project, "--attach"]);
    assert!(
        cold.run_file(run, "result.json").is_file(),
        "the continuation did not settle: {}",
        continued.stderr
    );
    assert_eq!(
        dispatched(&cold, run),
        Vec::<String>::new(),
        "a parked node was dispatched"
    );
    assert_eq!(settled(&cold, run, "a")["continued"]["source"], "store");
    if withdrawn {
        let result = cold.run_json(run, "result.json");
        assert_eq!(
            result["nodes"].as_array().expect("nodes").len(),
            1,
            "{result}"
        );
        assert_eq!(result["nodes"][0]["id"], "a", "{result}");
        assert_eq!(
            crate::withdrawn::stored_status(&cold, &project, "b")["category"],
            "cancelled"
        );
        return;
    }
    cold.run_with_stdin(
        &["reply", run],
        &json!({"version": 2, "commands": [{"op": "requeue", "id": "b"}]}).to_string(),
    )
    .exited(0);
    cold.run_from(&cold.project, &["adopt", run]).settled();
    assert_eq!(dispatched(&cold, run), vec!["b".to_owned()]);
    assert_eq!(sessions_opened(&cold, run), vec![branch.clone()]);
    assert_eq!(created_from(&world), created, "a change request was opened");
    let b = settled(&cold, run, "b");
    assert_eq!(b["outcome"], "change-review-draft", "{b}");
    assert_eq!(b["change_url"], stored["b"]["change_url"], "{b}");
    let held = changes_from(&world, &branch);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held_as_draft(&world, &held[0]["number"]), "{held:?}");
    drop(cold);
}

/// A node whose stored settlement says `parked` with a branch and a draft is continued the
/// same way.
// llmlint: ignore-block[tests_mirror_real_usage] no build of this crate settles a node
// `parked` — a park is derived, and the dispatch a `cancel` ends settles `cancelled`, which
// the journey above produces through the CLI — so the one way a store holds a `parked`
// settlement is a writer other than this build: the store is external input, and stating the
// document that writer left is the journey's whole subject.
#[test]
fn a_parked_node_is_continued_pinned_to_its_branch_and_adopts_its_draft() {
    let run = "parked";
    let (world, project, mut stored) = a_failed_draft("continue-parked", run);
    let b = stored.get_mut("b").expect("b's settlement");
    b["status"] = json!("parked");
    b.as_object_mut().expect("a settlement").remove("outcome");
    restate(&world, &project, "b", "onepipeline.settlement", b.clone());
    the_pinned_node_continues_its_branch_and_its_draft(&world, &project, run, &stored);
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The claim the store holds for `project`, once it names `run`: read back off the board,
/// as a host that holds none of the run's state would read it.
fn until_claimed_by(world: &World, project: &str, run: &str) -> Value {
    world.until(
        &format!("the store to name {run} as the project's driver"),
        |world| stored_claim(world, project)["run"] == run,
    );
    stored_claim(world, project)
}

/// The metadata the board's item for node `node` carries.
fn item_metadata(world: &World, project: &str, node: &str) -> Value {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .map(|task| task["item"]["metadata"].clone())
        .unwrap_or_else(|| panic!("the board holds no item for {node}"))
}

/// A run continuing `a → b` dispatches `b` on its branch, and the board says so while it
/// works — `onepipeline.dispatch` naming the branch and the base, its stale settlement gone,
/// and the run's claim. A host shutdown leaves both on the board. A cold host is refused the
/// claimed project, naming the run that holds it and `--take-over`; taking it over journals
/// the claim it passed and adopts the draft already open from `b`, without another
/// dispatch or delivery. Its adopted settlement removes the stale dispatch key.
#[test]
fn an_in_flight_dispatch_left_on_the_store_is_continued_by_a_host_that_takes_the_project_over() {
    let run = "inflight";
    let (world, project, stored) = a_failed_draft("continue-dispatch", run);
    // The terms its claim states, which a host taking the project over waits out.
    let world = world
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let branch = stored["b"]["branch"]
        .as_str()
        .expect("b's branch")
        .to_owned();
    world.script("b.wait", "hold");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let held = format!("{run}-2");
    let claim = until_claimed_by(&world, &project, &held);
    let launched = world.run_json(&held, "launch.json");
    assert_eq!(claim["host"], launched["host"], "{claim}");
    assert_eq!(claim["pid"], launched["pid"], "{claim}");
    assert_eq!(claim["session"], json!(world.session), "{claim}");
    assert!(claim["claimed_at"].is_string(), "{claim}");
    assert_eq!(
        claim["lease"],
        json!({"interval_seconds": 5, "cancel_grace_seconds": 1}),
        "{claim}"
    );
    world.until("b's dispatch to reach the board", |world| {
        item_metadata(world, &project, "b")
            .get("onepipeline.dispatch")
            .is_some()
    });
    let b = item_metadata(&world, &project, "b");
    let dispatch = &b["onepipeline.dispatch"];
    assert_eq!(dispatch["branch"], json!(branch), "{dispatch}");
    assert_eq!(dispatch["base"], stored["a"]["branch"], "{dispatch}");
    assert!(dispatch["opened_at"].is_string(), "{dispatch}");
    assert!(
        b.get("onepipeline.settlement").is_none(),
        "the board still holds the settlement b's dispatch superseded: {b}"
    );

    let shutdown = world.run(&["shutdown", &held, "--grace", "1"]);
    assert!(
        [0, 2].contains(&shutdown.code),
        "the shutdown failed: {}\n{}",
        shutdown.stdout,
        shutdown.stderr
    );
    assert_eq!(
        stored_claim(&world, &project),
        claim,
        "the shutdown released the claim"
    );
    assert_eq!(
        item_metadata(&world, &project, "b")["onepipeline.dispatch"],
        *dispatch,
        "the shutdown took b's dispatch off the board"
    );

    world.unscript("b.wait");
    world.script("gh.checks.2", GREEN);
    let created = created_from(&world);
    remove_the_runs_root(&world);
    // Its driver is gone, which nothing on this host can prove: the takeover waits out the
    // wait its claim states, shortened there through that host's cancel grace.
    let cold = world.on_host("host-b");
    let refused = cold.run_from(&cold.project, &["start", &project, "--attach"]);
    refused.exited(2);
    assert!(
        refused
            .stderr
            .contains("onepipeline: project driven elsewhere refused:"),
        "{}",
        refused.stderr
    );
    for named in [format!("run '{held}'"), "--take-over".to_owned()] {
        assert!(refused.stderr.contains(&named), "{}", refused.stderr);
    }
    assert!(!refused.stderr.contains("adopt"), "{}", refused.stderr);
    assert!(
        !cold.run_file(run, "launch.json").exists(),
        "the refusal minted a run"
    );

    launch(&cold, run, &project, &["--take-over"]).exited(0);
    let taken = cold.events_of(run, "driver-taken-over");
    assert_eq!(taken.len(), 1, "{taken:?}");
    assert_eq!(taken[0]["payload"]["previous"], claim);
    assert!(dispatched(&cold, run).is_empty());
    assert!(sessions_opened(&cold, run).is_empty());
    assert_eq!(created_from(&world), created, "a change request was opened");
    let opened = changes_from(&world, &branch);
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(held_as_draft(&world, &opened[0]["number"]), "{opened:?}");
    let b = settled(&cold, run, "b");
    assert_eq!(b["outcome"], "change-review-draft", "{b}");
    // What it continued, it continued from the run whose claim it took over.
    cold.run(&["status", run]).exited(0).out_has(&format!(
        "launched on this host from the store: 2 nodes continued from run '{held}', 0 nodes \
         dispatched"
    ));
    let item = item_metadata(&world, &project, "b");
    assert!(
        item.get("onepipeline.dispatch").is_none(),
        "b's settlement left its dispatch on the board: {item}"
    );
    assert_eq!(item["onepipeline.settlement"]["status"], "done", "{item}");
    assert!(let_go(&stored_claim(&world, &project)));
    drop(cold);
}

/// Launch `nodes` as project `name`, detached, and answer the project's id.
fn launch_detached(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let project = world.plan(name, &plan_of(name, nodes));
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    project
}

/// The claim interval and the cancel grace a host that sets neither ships with, in seconds:
/// the suite's copies of `continuation::CLAIM_INTERVAL` and
/// `engine::DEFAULT_CANCEL_GRACE_SECONDS`, which are private. The journey below holds a real
/// build to both, at the shipped time scale, and
/// `the_claim_interval_is_five_minutes_unless_set_to_a_positive_whole_number_up_to_a_day`
/// holds the first at its declaration.
const SHIPPED_CLAIM_INTERVAL_SECONDS: u64 = 300;
const SHIPPED_CANCEL_GRACE_SECONDS: u64 = 300;

/// A run's claim is on the store while its driver drives it — naming the run, this host,
/// its launching session and its driver's pid — and is gone once the run closes out, and
/// once a `stop` ends a run before it settles.
///
/// Its `lease` states the terms the driver applies where its host sets neither: the shipped
/// claim interval and cancel grace at the world's time scale — the value a takeover of it
/// waits out, read off the claim the real store holds — and, at the shipped time scale, the
/// shipped five minutes of each.
#[test]
fn the_claim_is_held_while_a_run_drives_and_released_at_closeout_and_at_stop() {
    let world = World::new("claim-lifecycle");
    world.script("closes.wait", "hold");
    let closes = launch_detached(&world, "closes", vec![agent("closes", &[])]);
    let claim = until_claimed_by(&world, &closes, "closes");
    let launched = world.run_json("closes", "launch.json");
    assert_eq!(claim["host"], launched["host"], "{claim}");
    assert_eq!(claim["pid"], launched["pid"], "{claim}");
    assert_eq!(claim["session"], json!(world.session), "{claim}");
    assert_eq!(
        claim["lease"],
        json!({
            "interval_seconds": world.scaled_secs(SHIPPED_CLAIM_INTERVAL_SECONDS),
            "cancel_grace_seconds": world.scaled_secs(SHIPPED_CANCEL_GRACE_SECONDS),
        }),
        "the claim does not state the shipped terms at the world's time scale: {claim}"
    );
    let shipped = World::new("claim-lifecycle-shipped").at_shipped_time();
    shipped.script("shipped.wait", "hold");
    let at_shipped = launch_detached(&shipped, "shipped", vec![agent("shipped", &[])]);
    let shipped_claim = until_claimed_by(&shipped, &at_shipped, "shipped");
    assert_eq!(
        shipped_claim["lease"],
        json!({
            "interval_seconds": SHIPPED_CLAIM_INTERVAL_SECONDS,
            "cancel_grace_seconds": SHIPPED_CANCEL_GRACE_SECONDS,
        }),
        "the claim does not state the shipped terms at the shipped time scale: {shipped_claim}"
    );
    shipped.run(&["stop", "shipped"]).exited(0);
    drop(shipped);
    world.release("closes.go");
    world.until("the run to close out", |world| {
        world.run_file("closes", "result.json").is_file()
    });
    world.until("the closeout to release the claim", |world| {
        let_go(&stored_claim(world, &closes))
    });

    world.script("stopped.wait", "hold");
    let stopped = launch_detached(&world, "stopped", vec![agent("stopped", &[])]);
    let mut acknowledged = until_claimed_by(&world, &stopped, "stopped");
    let answer = json!({"run": "older", "host": "old-host", "at": "2026-12-16T00:00:00Z"});
    acknowledged["acknowledged"] = answer.clone();
    let key =
        onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned()).expect("key");
    let id: onetaskgraph_core::GlobalId = stopped.parse().expect("project");
    world
        .store_call(
            |engine| async move { engine.set_project_metadata(&id, &key, &acknowledged).await },
        )
        .expect("acknowledge");
    world.run(&["stop", "stopped"]).exited(0);
    assert!(
        let_go(&stored_claim(&world, &stopped)),
        "the stop left the claim standing"
    );
    assert_eq!(stored_claim(&world, &stopped)["acknowledged"], answer);
}

/// A run whose driver a shutdown ended keeps its claim, so it stays the run to adopt; a reply
/// that then ends it — its remaining work dropped, applied by the reply as the run's writer,
/// since nothing drives it — lets go of the project as a closeout does, so the next launch of
/// the project is admitted rather than refused over a run that is over.
#[test]
fn a_reply_ending_a_run_nothing_drives_releases_its_claim_on_the_project() {
    let world = World::new("claim-reply-ends");
    world.script("work.wait", "hold");
    let project = launch_detached(
        &world,
        "ends",
        vec![agent("work", &[]), agent("after", &["work"])],
    );
    let claim = until_claimed_by(&world, &project, "ends");
    let shutdown = world.run(&["shutdown", "ends", "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    assert_eq!(stored_claim(&world, &project), claim);

    world
        .run_with_stdin(
            &["reply", "ends"],
            &json!({"version": 3, "commands": [
                {"op": "drop", "id": "work", "dependents": "drop",
                 "reason": "Superseded by a later launch"}]})
            .to_string(),
        )
        .exited(0);
    assert!(
        let_go(&stored_claim(&world, &project)),
        "the reply that ended the run left its claim standing"
    );
    world.unscript("work.wait");
    world
        .run_from(&world.project, &["start", &project, "--attach"])
        .exited(0);
    assert_eq!(world.run_json("ends-2", "result.json")["state"], "complete");
}

/// A claim naming a run of **this** host refuses a launch whether that run's driver is
/// live or gone, naming the run to `adopt` and `--take-over`; and `--take-over` passes the
/// claim of a run whose driver a shutdown ended, journalling the claim it passed.
#[test]
fn a_claim_of_this_hosts_own_run_refuses_a_launch_naming_adopt_live_or_gone() {
    let world = World::new("claim-this-host");
    world.script("work.wait", "hold");
    let project = launch_detached(&world, "mine", vec![agent("work", &[])]);
    let claim = until_claimed_by(&world, &project, "mine");
    let said = |refused: &crate::harness::Run| {
        refused.exited(2);
        for named in [
            "onepipeline: project driven elsewhere refused:",
            "run 'mine'",
            "`onepipeline adopt mine`",
            "--take-over",
        ] {
            assert!(
                refused.stderr.contains(named),
                "{named}: {}",
                refused.stderr
            );
        }
    };
    // Live: its driver is driving it now.
    said(&world.run_from(&world.project, &["start", &project, "--attach"]));
    assert!(
        !world.run_file("mine-2", "launch.json").exists(),
        "the refusal minted a run"
    );

    // Gone: a shutdown ended its driver and kept the claim, so the run stays adoptable.
    let shutdown = world.run(&["shutdown", "mine", "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    assert_eq!(stored_claim(&world, &project), claim);
    said(&world.run_from(&world.project, &["start", &project, "--attach"]));

    world.unscript("work.wait");
    // A run of this host nothing drives has let go, which this host's own records prove:
    // the takeover writes nothing first and waits on nothing.
    let taken = world.run_from(
        &world.project,
        &["start", &project, "--attach", "--take-over"],
    );
    taken.exited(0);
    assert!(
        !taken.stderr.contains("--take-over claimed"),
        "{}",
        taken.stderr
    );
    let taken = world.events_of("mine-2", "driver-taken-over");
    assert_eq!(taken.len(), 1, "{taken:?}");
    assert_eq!(taken[0]["payload"]["previous"], claim);
    assert_eq!(world.run_json("mine-2", "result.json")["state"], "complete");
    assert!(let_go(&stored_claim(&world, &project)));
}

/// A store that cannot be read refuses the launch rather than reading it as unclaimed.
#[test]
fn a_launch_whose_store_cannot_be_read_is_refused_rather_than_read_as_unclaimed() {
    let world = World::new("claim-unreadable").through_scripted_source();
    let project = world.plan("unread", &plan_of("unread", vec![agent("work", &[])]));
    world.store_refuses(
        "get_project",
        &json!({"kind": "unavailable", "message": "the board is down"}),
    );
    let refused = world.run_from(&world.project, &["start", &project, "--attach"]);
    refused.exited(2);
    assert!(
        refused.stderr.contains("the board is down"),
        "{}",
        refused.stderr
    );
    assert!(
        !world.run_file("unread", "launch.json").exists(),
        "the refusal minted a run"
    );
}

/// After a host takes the project over, the run it took it from neither closes out nor
/// stops over the successor's claim: its closeout and a `stop` of it each leave that claim
/// on the store, acknowledged — the run has nothing left in progress — and a third launch
/// while the successor waits is refused naming the successor's run.
#[test]
fn a_successors_claim_survives_the_closeout_and_the_stop_of_the_run_it_took_over() {
    let world = World::new("claim-successor")
        .with_env(CLAIM_INTERVAL_ENV, "10")
        .with_env(crate::harness::CANCEL_GRACE_ENV, &PATIENT_GRACE.to_string());
    let first = world.rendezvous("first");
    let closes = launch_detached(&world, "closes", vec![agent("first", &[])]);
    let mine = first.arrived();
    until_claimed_by(&world, &closes, "closes");
    // llmlint: ignore-block[tests_mirror_real_usage] the successor has nothing left to
    // dispatch, so on a fast host it starts, closes out and releases its claim before the
    // claim the displaced run's closeout left can be read. Its takeover's reads while it waits
    // are held, and only ordered: the takeover, both closeouts and the claim asserted are the
    // binaries' own.
    let successor_reads = crate::harness::Rendezvous::failpoint();
    let successor = world.on_host("host-b").with_env(
        "ONEPIPELINE_TEST_TAKEOVER_READ_GATE",
        &successor_reads.address(),
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    let taking = take_over_in_background(&successor, &closes);
    let claimed = until_claimed_on(&world, &closes, "host-b");
    let third = world.on_host("host-c");
    let refused = third.run_from(&third.project, &["start", &closes, "--attach"]);
    refused.exited(2);
    assert!(
        refused
            .stderr
            .contains("project driven elsewhere refused: run 'closes' on host 'host-b'"),
        "{}",
        refused.stderr
    );
    // The run taken over finishes its one dispatch, which publishes nothing, and closes out:
    // its release finds the successor's claim and acknowledges it, and only then does the
    // successor start.
    let reading =
        successor_reads.arrived_within("the takeover to read the claim", || successor.dump());
    mine.release();
    world.until("the run taken over to close out", |world| {
        world.run_file("closes", "result.json").is_file()
    });
    let now = stored_claim(&world, &closes);
    assert_eq!(
        (&now["run"], &now["host"]),
        (&claimed["run"], &claimed["host"]),
        "the closeout took the claim"
    );
    assert_eq!(now["acknowledged"]["run"], "closes", "{now}");
    // The takeover's held read, and every one after it, goes on.
    drop(reading);
    drop(successor_reads);
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");
    successor.until("the successor to close out", |world| {
        world.run_file("closes", "result.json").is_file()
    });
    assert!(dispatched(&successor, "closes").is_empty());
    world.until("the successor to release its claim", |world| {
        let_go(&stored_claim(world, &closes))
    });
    drop(third);
    drop(successor);

    // And one stopped while its successor waits on it: the stop leaves the successor's
    // claim, acknowledging it — the stopped run has nothing left running — and the
    // successor starts on that rather than waiting out the wait the stopped run's claim
    // states.
    let world = World::new("claim-successor-stop")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, &PATIENT_GRACE.to_string());
    let held = world.rendezvous("held");
    let stops = launch_detached(&world, "stops", vec![agent("held", &[])]);
    let mine = held.arrived();
    until_claimed_by(&world, &stops, "stops");
    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let taking = take_over_in_background(&successor, &stops);
    let claimed = until_claimed_on(&world, &stops, "host-b");
    let since = std::time::Instant::now();
    world.run(&["stop", "stops"]).exited(0);
    let mut left = stored_claim(&world, &stops);
    let acknowledged = left
        .as_object_mut()
        .and_then(|claim| claim.remove("acknowledged"))
        .unwrap_or(Value::Null);
    assert_eq!(left, claimed, "the stop took the claim");
    assert_eq!(acknowledged["run"], "stops", "{acknowledged}");
    drop(mine);
    let said = launched_over(taking);
    assert!(
        said.contains("run 'stops' on host") && said.contains("acknowledged the takeover"),
        "{said}"
    );
    assert!(
        since.elapsed() < takeover_wait(PATIENT_GRACE),
        "the successor waited {:?} on a run the stop had acknowledged it over",
        since.elapsed()
    );
    held.arrived().release();
    successor.until("the successor to close out", |world| {
        world.run_file("stops", "result.json").is_file()
    });
    world.until("the successor to release its claim", |world| {
        let_go(&stored_claim(world, &stops))
    });
    drop(successor);
}

/// A project whose published node landed carries the landing keys the write-back projects
/// — `onepipeline.landing`, `onepipeline.landing_commit` — and a relaunch reads past them
/// rather than refusing them as node fields, continuing the landed node; `--fresh` runs it
/// again, since nothing it holds is a change request a second run would duplicate.
#[test]
fn a_landed_project_relaunches_continuing_it_and_runs_afresh_with_fresh() {
    let world = World::new("continue-landed");
    world.repository("local-direct", &[]);
    world.script("work.work-anew", "the work");
    let run = "landed";
    let project = author(&world, run, vec![lifecycle("work", &[])]);
    launch(&world, run, &project, &[]);
    let item = item_metadata(&world, &project, "work");
    assert_eq!(item["onepipeline.landing"], "landed", "{item}");
    assert!(item["onepipeline.landing_commit"].is_string(), "{item}");

    let again = format!("{run}-2");
    launch(&world, &again, &project, &[]).exited(0);
    assert_eq!(dispatched(&world, &again), Vec::<String>::new());
    assert_eq!(
        settled(&world, &again, "work")["continued"]["source"],
        "store"
    );

    // A dispatch the store still holds is part of what `--fresh` ignores: the node is cut a
    // branch of its own rather than pinned to the stale one.
    restate(
        &world,
        &project,
        "work",
        "onepipeline.dispatch",
        json!({"branch": "stale/work", "base": "main", "opened_at": "2026-10-11T00:00:00.000Z"}),
    );
    let fresh = format!("{run}-3");
    launch(&world, &fresh, &project, &["--fresh"]).exited(0);
    assert_eq!(dispatched(&world, &fresh), vec!["work".to_owned()]);
    let opened = sessions_opened(&world, &fresh);
    assert!(
        !opened.is_empty() && !opened.contains(&"stale/work".to_owned()),
        "--fresh pinned the node to the stored dispatch: {opened:?}"
    );
    assert!(settled(&world, &fresh, "work").get("continued").is_none());
    assert_eq!(world.run_json(&fresh, "result.json")["state"], "complete");
}

/// `--fresh` over a project holding a draft nothing has landed is refused, naming the node
/// and its change request, before anything is minted: running it again would open a second.
#[test]
fn fresh_is_refused_while_a_node_holds_a_change_request_nothing_has_landed() {
    let world = team_world("continue-fresh-refused");
    world.script("a.work", "a's change\n");
    let run = "unlanded";
    let project = author(&world, run, vec![lifecycle("a", &[])]);
    launch(&world, run, &project, &[]);
    let url = stored_settlements(&world, &project)["a"]["change_url"]
        .as_str()
        .expect("a's change request")
        .to_owned();
    let refused = world.run_from(&world.project, &["start", &project, "--attach", "--fresh"]);
    refused.exited(2);
    assert!(
        refused.stderr.contains("--fresh refused:")
            && refused.stderr.contains(&format!("'a' ({url})")),
        "{}",
        refused.stderr
    );
    assert!(
        !world.run_file("unlanded-2", "launch.json").exists(),
        "the refusal minted a run"
    );
}

/// The claim the store holds for `project` once the host `host` has written it.
pub(crate) fn until_claimed_on(world: &World, project: &str, host: &str) -> Value {
    world.until(&format!("{host}'s claim to reach the store"), |world| {
        stored_claim(world, project)["host"] == host
    });
    stored_claim(world, project)
}

/// What a superseded driver recorded: the one `driver-superseded`, naming the claim that
/// superseded it, and the non-blocking surface beside it.
fn superseded_by(world: &World, run: &str, claim: &Value) {
    let surfaced = |world: &World| -> Vec<Value> {
        world
            .events_of(run, "planner-surface-queued")
            .into_iter()
            .filter(|event| event["payload"]["kind"] == "driver-superseded")
            .collect()
    };
    // The record first and the surface after it, so a reader holding one may not hold the
    // other yet.
    world.until("the superseded driver to raise its surface", |world| {
        !surfaced(world).is_empty()
    });
    let records = world.events_of(run, "driver-superseded");
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["payload"]["by"], *claim, "{records:?}");
    let surfaced = surfaced(world);
    assert_eq!(surfaced.len(), 1, "{surfaced:?}");
    assert_eq!(surfaced[0]["payload"]["blocking"], false, "{surfaced:?}");
}

/// Every branch the shared host was asked to open a change request from, at most once.
fn one_change_request_per_branch(world: &World) {
    let created = created_from(world);
    let distinct: std::collections::BTreeSet<&String> = created.iter().collect();
    assert_eq!(
        distinct.len(),
        created.len(),
        "a branch got two change requests: {created:?}"
    );
}

/// A pass that dispatches three nodes asks the store nothing for them: no dispatch reads the
/// claim, so the store is asked for the project not once between the moment they became
/// ready and the moment all three were dispatched.
#[test]
fn a_pass_that_dispatches_three_nodes_reads_the_store_for_none_of_them() {
    let world = World::new("claim-read-none").through_scripted_source();
    for id in ["x", "y", "z"] {
        world.script(&format!("{id}.wait"), "hold");
    }
    let gate = world.rendezvous("gate");
    let mut plan = plan_of(
        "once",
        vec![
            agent("gate", &[]),
            agent("x", &["gate"]),
            agent("y", &["gate"]),
            agent("z", &["gate"]),
        ],
    );
    plan["concurrency"] = json!(3);
    let project = world.plan("once", &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let held = gate.arrived();
    until_claimed_by(&world, &project, "once");
    let before = world.store_asked("get_project");
    held.release();
    world.until("x, y and z to be dispatched", |world| {
        dispatched(world, "once").len() == 4
    });
    assert_eq!(
        world.store_asked("get_project") - before,
        0,
        "the store was read for the claim to dispatch three nodes"
    );
    for id in ["x", "y", "z"] {
        world.release(&format!("{id}.go"));
    }
    world.until("the run to settle", |world| {
        world.run_file("once", "result.json").is_file()
    });
}

/// A takeover of a live driver mid-dispatch hands the project over safely. The displaced
/// driver reads nothing while its dispatch runs; once that dispatch has finished, the read
/// before its publication finds the takeover, so it withholds the publication — its branch
/// kept — starts nothing more, and acknowledges once nothing of its own is in progress. The
/// adopter, which started nothing until then, continues the node on its branch, drafts the
/// only change request from it, and drafts what is left; no publication of the two overlaps.
#[test]
fn a_driver_taken_over_mid_dispatch_withholds_its_publication_and_hands_over() {
    let world = patient_world("takeover-mid-dispatch");
    world.script("x.work", "x's change\n");
    world.script("y.work", "y's change\n");
    let x = world.rendezvous("x");
    let run = "middispatch";
    let project = author(
        &world,
        run,
        vec![lifecycle("x", &[]), lifecycle("y", &["x"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    world.until("x's dispatch to reach the board", |world| {
        item_metadata(world, &project, "x")
            .get("onepipeline.dispatch")
            .is_some()
    });
    let branch = item_metadata(&world, &project, "x")["onepipeline.dispatch"]["branch"]
        .as_str()
        .expect("x's branch")
        .to_owned();
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    // While x runs the displaced driver reads nothing, so it has not noticed, and the
    // adopter, waiting on it, has minted nothing.
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        world.events_of(run, "driver-superseded").is_empty(),
        "the displaced driver read its claim while it was dispatching"
    );
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run while the displaced driver was dispatching"
    );

    mine.release();
    world.until("the displaced driver to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    superseded_by(&world, run, &claim);
    let withheld = settled(&world, run, "x");
    assert_eq!(withheld["status"], "cancelled", "{withheld}");
    assert!(
        withheld["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("not published")),
        "{withheld}"
    );
    assert_eq!(dispatched(&world, run), vec!["x".to_owned()]);
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");

    x.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert!(
        sessions_opened(&successor, run).contains(&branch),
        "the adopter did not continue x on its branch"
    );
    for node in ["x", "y"] {
        assert_eq!(
            settled(&successor, run, node)["outcome"],
            "change-review-draft",
            "{node}"
        );
    }
    assert_eq!(changes_from(&world, &branch).len(), 1);
    in_turn(&world, &successor, run);
    one_change_request_per_branch(&world);
    assert_eq!(created_from(&world).len(), 2);
    drop(successor);
}

/// Which of the displaced run's names a successor on its host would repeat, unchecked, when it
/// mints from a runs root of its own.
#[derive(Clone, Copy)]
enum Repeats {
    /// Its run id: a plan whose name passes the public-output check is named by its run id,
    /// so the successor's first run-id candidate is the displaced claim's run.
    RunId,
    /// Its public id: a plan named after a private repository is named by the hashed form of
    /// its run id, which the successor's first candidate decides as its public id too.
    PublicId,
}

/// A takeover on the displaced driver's own host, from a second runs root, of a driver still
/// mid-dispatch: the successor's first candidate repeats the displaced run's name, yet the
/// successor's claim names a run of its own, so the displaced driver reads it as another's,
/// records `driver-superseded` naming it, and acknowledges, and the successor starts on that
/// acknowledgement under a run id and public id that differ from both of the displaced run's.
fn a_same_host_takeover_from_a_second_runs_root(name: &str, repeats: Repeats) {
    let world = patient_world(name).with_env("HOSTNAME", "host-a");
    let run = match repeats {
        Repeats::RunId => "rooted",
        Repeats::PublicId => {
            // `zephyrine` is a repository of this host's that it declares private, so a plan
            // named after it is named publicly by its run id's hashed form.
            world.extra_repository("zephyrine");
            std::fs::write(
                world.onevcs_home().join("rules.yml"),
                "version: 4\nrules:\n  - match: {owner: owner}\n    visibility: private\n\
                 default:\n  publication: change-open\n  approvals: required\n",
            )
            .expect("the rules file is written");
            "zephyrine-rooted"
        }
    };
    world.script("x.work", "x's change\n");
    world.script("y.work", "y's change\n");
    let x = world.rendezvous("x");
    let project = author(
        &world,
        run,
        vec![lifecycle("x", &[]), lifecycle("y", &["x"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    let named = match repeats {
        Repeats::RunId => run.to_owned(),
        Repeats::PublicId => crate::harness::hashed(run),
    };
    let displaced = until_claimed_by(&world, &project, &named);
    let displaced_reading = world.run(&["status", run, "--json"]).json();
    assert_eq!(displaced_reading["run_id"], run, "{displaced_reading}");
    assert_eq!(displaced_reading["public_id"], named, "{displaced_reading}");

    let successor = world.in_runs_root("second-runs");
    let taking = take_over_in_background(&successor, &project);
    world.until("the successor's claim to reach the store", |world| {
        stored_claim(world, &project)["pid"] != displaced["pid"]
    });
    let claim = stored_claim(&world, &project);
    assert_eq!(claim["host"], displaced["host"], "{claim}");
    mine.release();
    world.until("the displaced driver to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    superseded_by(&world, run, &claim);
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");

    let minted: Vec<String> = std::fs::read_dir(&successor.runs)
        .expect("the successor's runs root")
        .flatten()
        .filter(|entry| entry.path().join("launch.json").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let [adopter] = minted.as_slice() else {
        panic!("the successor minted {minted:?}, not one run");
    };
    let reading = successor.run(&["status", adopter, "--json"]).json();
    assert_eq!(reading["run_id"], adopter.as_str(), "{reading}");
    assert_eq!(claim["run"], reading["public_id"], "{claim}\n{reading}");
    for own in [&reading["run_id"], &reading["public_id"]] {
        for theirs in [
            &displaced_reading["run_id"],
            &displaced_reading["public_id"],
        ] {
            assert_ne!(own, theirs, "{reading}\n{displaced_reading}");
        }
    }
    x.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(adopter, "result.json").is_file()
    });
    assert!(
        !successor.events_of(adopter, "node-dispatched").is_empty(),
        "the adopter drove nothing"
    );
    drop(successor);
}

/// A same-host takeover from a second runs root whose first run-id candidate is the displaced
/// run's own id gets the displaced driver's acknowledgement and starts under another.
#[test]
fn a_same_host_takeover_from_a_second_runs_root_repeating_the_run_id_is_acknowledged() {
    a_same_host_takeover_from_a_second_runs_root("takeover-rooted-run", Repeats::RunId);
}

/// A same-host takeover from a second runs root whose first public-id candidate is the
/// displaced run's public id gets the displaced driver's acknowledgement and starts under
/// another.
#[test]
fn a_same_host_takeover_from_a_second_runs_root_repeating_the_public_id_is_acknowledged() {
    a_same_host_takeover_from_a_second_runs_root("takeover-rooted-public", Repeats::PublicId);
}

/// The setting naming the claim interval every host of a journey is given, in whole seconds:
/// what paces a takeover's reads of the claim while it waits, and nothing a running driver
/// does.
pub(crate) const CLAIM_INTERVAL_ENV: &str = "ONEPIPELINE_CLAIM_INTERVAL_SECONDS";

/// The failpoint met at the moment a dispatch of the node [`BEGIN_NODE`] names would start.
const BEGIN_GATE: &str = "ONEPIPELINE_TEST_DISPATCH_BEGIN_GATE";
const BEGIN_NODE: &str = "ONEPIPELINE_TEST_DISPATCH_BEGIN_NODE";

/// A team world whose every host has a takeover read the claim every tenth of `interval`
/// seconds, at least one apart, and gives a cancelled dispatch one second, so a takeover
/// nothing acknowledges waits [`takeover_wait`]`(1)`: that second and ten seconds' slack.
fn takeover_world(name: &str, interval: u64) -> World {
    team_world(name)
        .with_env(CLAIM_INTERVAL_ENV, &interval.to_string())
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1")
}

/// A displaced host's cancel grace long enough that a takeover of it waits out none of a
/// journey: it starts on that host's acknowledgement.
pub(crate) const PATIENT_GRACE: u64 = 120;

/// A [`team_world`] whose every host gives a cancelled dispatch [`PATIENT_GRACE`] seconds,
/// so a takeover of one of its drivers starts only on that driver's acknowledgement.
fn patient_world(name: &str) -> World {
    team_world(name)
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, &PATIENT_GRACE.to_string())
}

/// How long a takeover nothing acknowledges waits over a displaced host given a cancel
/// grace of `grace` seconds: that grace, which a journey names and so is applied as named,
/// and the ten seconds' shipped slack at the suite's time scale, which the binary scales.
fn takeover_wait(grace: u64) -> std::time::Duration {
    std::time::Duration::from_secs(grace) + shipped_scaled(10)
}

/// `seconds` of a shipped fixed wait as every world here applies it: at
/// [`crate::harness::TIME_SCALE`].
fn shipped_scaled(seconds: u64) -> std::time::Duration {
    crate::harness::scaled_by(
        crate::harness::TIME_SCALE,
        std::time::Duration::from_secs(seconds),
    )
}

/// The line a claim read the store has not answered inside its shipped twenty-second
/// deadline, at the suite's time scale, is given up on with.
fn claim_read_unanswered() -> String {
    format!(
        "did not answer within {} seconds",
        shipped_scaled(20).as_secs()
    )
}

/// `host` taking `project` over, in the background: the launch returns only once the driver
/// it displaces has let go, which is what a journey arranges while it waits.
fn take_over_in_background(
    host: &World,
    project: &str,
) -> onepipeline_testfakes::profile::process::Child {
    let mut command = host.cmd(&["start", project, "--detach", "--take-over"]);
    command
        .current_dir(&host.project)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command.spawn().expect("the takeover starts")
}

/// A background takeover's answer: it launched, and what it said on its way.
pub(crate) fn launched_over(taking: onepipeline_testfakes::profile::process::Child) -> String {
    let answered = taking.wait_with_output().expect("the takeover answers");
    let said = String::from_utf8_lossy(&answered.stderr).into_owned();
    assert_eq!(
        answered.status.code(),
        Some(0),
        "the takeover failed:\n{said}"
    );
    said
}

/// Move `world`'s journey clock past the whole wait the takeover under way scheduled, and on
/// through `polls` of its reads after it. A takeover still held past its wait schedules its
/// next poll only once it has read the claim and found it must go on waiting, so each poll
/// passed here is a read it made past the wait. Hands back the wait it scheduled.
fn past_the_takeover_wait(world: &World, polls: usize) -> crate::harness::ScheduledWait {
    let clock = world.clock();
    let wait = clock.last_for("takeover-wait");
    clock.advance_to(wait.due_ms());
    for _ in 0..polls {
        clock.pass(&["wait:takeover"]);
    }
    wait
}

/// `args` run on `host` from `dir`, within `patience`: [`World::run_on_within`], which fails
/// naming the command and what it had printed if it has not answered by then.
fn ran_within(
    host: &World,
    dir: &std::path::Path,
    args: &[&str],
    patience: std::time::Duration,
) -> crate::harness::Run {
    let mut command = host.cmd(args);
    command.current_dir(dir);
    host.run_on_within(command, &args.join(" "), patience)
}

/// The record of a takeover, out of both drivers' journals of `run`: [`in_turn`], and no
/// node dispatched by both.
fn handed_over(displaced: &World, adopter: &World, run: &str) {
    in_turn(displaced, adopter, run);
    let mut both = dispatched(displaced, run);
    both.extend(dispatched(adopter, run));
    let distinct: std::collections::BTreeSet<&String> = both.iter().collect();
    assert_eq!(
        distinct.len(),
        both.len(),
        "a node was dispatched twice: {both:?}"
    );
}

/// Every dispatch the displaced driver started settled before the first one the adopter
/// started — so at no moment did both have a dispatch, or the publication a dispatch makes,
/// in progress — and the displaced driver started none after it read the takeover.
///
/// Within the displaced driver's journal, "after" is its order of appends rather than its
/// times: the host's wall clock can step back between two of its records (a Lima guest's
/// time sync steps it every ten seconds, by up to ~200ms), and did, stamping a settlement
/// 87ms before the dispatch it settled. Only the two hosts' journals are compared by time.
fn in_turn(displaced: &World, adopter: &World, run: &str) {
    let at = |event: &Value| event["ts"].as_str().expect("a record's time").to_owned();
    let node = |event: &Value| event["labels"]["node"].as_str().map(str::to_owned);
    let journal = displaced.journal(run);
    let dispatches: Vec<(usize, &Value)> = journal
        .iter()
        .enumerate()
        .filter(|(_, event)| event["kind"] == "node-dispatched")
        .collect();
    let mut ended = String::new();
    for (began, dispatch) in &dispatches {
        let settled = journal[began + 1..]
            .iter()
            .find(|settled| settled["kind"] == "node-settled" && node(settled) == node(dispatch))
            .map(at)
            .unwrap_or_else(|| {
                panic!(
                    "the displaced driver's dispatch of {:?} never settled: {journal:#?}",
                    node(dispatch)
                )
            });
        ended = ended.max(settled);
    }
    if let Some(read) = journal
        .iter()
        .position(|event| event["kind"] == "driver-superseded")
    {
        for (began, dispatch) in &dispatches {
            assert!(
                *began < read,
                "the displaced driver dispatched {:?} after it read the takeover",
                node(dispatch)
            );
        }
    }
    if let Some(began) = adopter
        .events_of(run, "node-dispatched")
        .iter()
        .map(at)
        .min()
    {
        assert!(
            ended <= began,
            "the adopter dispatched at {began}, before the displaced driver's last dispatch \
             settled at {ended}"
        );
    }
}

/// A takeover of a driver whose dispatch has nothing to publish starts on the acknowledgement
/// that driver's closeout writes: it reads no claim while it runs, and its release, finding
/// the adopter's claim, acknowledges it rather than releasing — well inside the wait the
/// displaced claim states. The adopter launches from the project origin the store names when
/// it starts, not the one the displaced driver launched from, and continues what that driver
/// settled rather than dispatching it again.
#[test]
fn a_takeover_of_a_driver_with_nothing_to_publish_starts_on_the_acknowledgement_its_closeout_writes(
) {
    let base = patient_world("takeover-idle").through_scripted_source();
    let successor = base.on_host("host-b");
    let x = base.rendezvous("x");
    let run = "idle";
    let project = author(&base, run, vec![agent("x", &[])]);
    let authoring = base.store_apart("authoring");
    let world = base
        .with_env("ONETASKGRAPH_SOURCES__AUTHORING__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__AUTHORING__CONFIG__ROOT",
            authoring.to_str().unwrap(),
        );
    let origin = |name: &str| {
        let mut plan = world.store_project(&project)["items"][0]["item"].clone();
        // Use the launched plan's current metadata so copying the replacement origin
        // preserves its active claim and the driver's projection.
        let file = authoring.join("projects").join(format!("{name}.md"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        plan["title"] = json!("idle");
        std::fs::write(
            &file,
            format!(
                "---\n{}---\n",
                serde_saphyr::to_string(&json!({
                    "title": plan["title"], "metadata": plan["metadata"]
                }))
                .unwrap()
            ),
        )
        .unwrap();
        world.copy_project_metadata(&format!("authoring:{name}"), crate::harness::STORE_SOURCE);
    };
    origin("before");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    // The successor has read the old origin and written its claim, but cannot yet launch.
    origin("after");
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run before the driver it displaced had let go"
    );
    let landed = std::time::Instant::now();
    mine.release();
    let said = launched_over(taking);
    assert!(
        landed.elapsed() < takeover_wait(PATIENT_GRACE),
        "the adopter started {:?} after its claim landed, not on the acknowledgement",
        landed.elapsed()
    );
    assert!(said.contains("acknowledged the takeover"), "{said}");
    world.until_run_file_holds(run, "driver.log", "acknowledged the run that took it over");
    assert_eq!(
        world.run_json(run, "launch.json")["project_origin"],
        "authoring:before"
    );
    assert_eq!(
        successor.run_json(run, "launch.json")["project_origin"],
        "authoring:after"
    );
    assert_eq!(
        successor.run(&["status", run, "--json"]).json()["group"],
        "authoring:after"
    );
    assert!(
        world.events_of(run, "driver-superseded").is_empty(),
        "the displaced driver read its claim while it was dispatching"
    );
    assert_eq!(claim["host"], "host-b", "{claim}");

    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(dispatched(&world, run), vec!["x".to_owned()]);
    assert!(dispatched(&successor, run).is_empty());
    assert_eq!(
        settled(&successor, run, "x")["continued"]["source"],
        "store"
    );
    handed_over(&world, &successor, run);
    drop(successor);
}

/// The project's `onepipeline.publishing`, as the store holds it: `null` where it holds none.
fn stored_publishing(world: &World, project: &str) -> Value {
    world.store_project(project)["items"][0]["item"]["metadata"]
        .get("onepipeline.publishing")
        .cloned()
        .unwrap_or(Value::Null)
}

/// A publication the displaced driver has under way — its push held at the host — for
/// longer than the **whole** takeover wait holds the takeover with it: the driver named it
/// on the project before it started, so the adopter, finding it named once the wait has
/// passed, mints nothing and says what it waits on, and starts only once the publication has
/// finished. The wait is the displaced driver's own — its claim states a longer cancel grace
/// than the adopter was given, so the adopter's own terms would have had it start while the
/// publication was still held — and no dispatch or publication of the two drivers overlapped.
#[test]
fn a_publication_held_past_the_whole_takeover_wait_holds_the_takeover_until_it_has_finished() {
    // The displaced host's terms, which its claim states: a wait of 12 + 10.
    let (interval, grace) = (8, 12);
    let theirs = takeover_wait(grace);
    let world = World::new("takeover-fenced")
        .on_journey_clock()
        .with_env("ONEVCS_BRANCH_PREFIX", PREFIX)
        .with_env(CLAIM_INTERVAL_ENV, &interval.to_string())
        .with_env(crate::harness::CANCEL_GRACE_ENV, &grace.to_string());
    let go = world.fakes.join("push.go");
    let held = held_publication(&world, &go);
    world.repository("change-open", &held.argv());
    rules(&world, "change-open", "required", None);
    world.script("gh.checks", GREEN);
    world.script("x.work", "x's change\n");
    // The adopter's own terms wait 1 + 10: shorter than the displaced driver's.
    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let run = "fenced";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("x's publication to be under way", |_| held.holding());
    // Named on the project before it started, by the driver that started it.
    let fence = stored_publishing(&world, &project);
    assert_eq!(fence["run"], run, "{fence}");
    assert_eq!(fence["nodes"], json!(["x"]), "{fence}");
    let displaced = stored_claim(&world, &project);
    assert_eq!(
        displaced["lease"],
        json!({"interval_seconds": interval, "cancel_grace_seconds": grace}),
        "{displaced}"
    );

    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    // Held past the whole wait — the displaced driver's, longer than the adopter's own — and
    // a few polls more, on the journey's clock: the adopter has minted nothing, and the
    // publication is still held.
    let waited = past_the_takeover_wait(&world, 3);
    assert_eq!(
        waited.ms,
        u64::try_from(theirs.as_millis()).expect("a wait"),
        "the takeover did not wait the displaced driver's own terms"
    );
    assert!(
        held.holding(),
        "the publication was ended while it was held"
    );
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run past its whole wait, while the displaced driver's \
         publication was still under way"
    );
    assert_eq!(stored_publishing(&world, &project)["nodes"], json!(["x"]));
    held.release();
    let said = launched_over(taking);
    assert!(
        said.contains(&format!(
            "has not acknowledged in {}s, and its publication fence still names 'x', set at",
            theirs.as_secs()
        )),
        "{said}"
    );
    let x = settled(&world, run, "x");
    assert_eq!(x["outcome"], "change-review-draft", "{x}");
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(dispatched(&world, run), vec!["x".to_owned()]);
    assert!(dispatched(&successor, run).is_empty());
    assert_eq!(settled(&successor, run, "x")["change_url"], x["change_url"]);
    handed_over(&world, &successor, run);
    one_change_request_per_branch(&world);
    assert_eq!(created_from(&world).len(), 1);
    // Each driver cleared what it named once its publications had settled.
    assert_eq!(stored_publishing(&world, &project), Value::Null);
    drop(successor);
    drop(held);
}

/// A required check that has started and has not finished.
const CHECKS_RUNNING: &str = "lint in_progress - required";

/// The number of the change request the host opened from `node`'s branch.
fn change_of(world: &World, node: &str) -> u64 {
    let opened = world.changes_opened();
    opened
        .iter()
        .find(|change| {
            change["head"]
                .as_str()
                .is_some_and(|head| head.ends_with(&format!("/{node}")))
        })
        .and_then(|change| change["number"].as_u64())
        .unwrap_or_else(|| panic!("no change request from {node}'s branch: {opened:?}"))
}

/// Two of the displaced driver's publications overlap and one settles first: its fence goes
/// on naming both until it names none, rather than being written again without the one
/// that settled. The adopter is held exactly as long as the exact fence would hold it —
/// until the publication still under way has finished — and says that the fence still
/// names both and when it was set, rather than that both are under way.
#[test]
fn a_fence_still_naming_a_settled_publication_holds_the_takeover_as_the_exact_one_would() {
    let (interval, grace) = (8, 12);
    let theirs = takeover_wait(grace);
    let world = team_world("takeover-superset")
        .on_journey_clock()
        .with_env(CLAIM_INTERVAL_ENV, &interval.to_string())
        .with_env(crate::harness::CANCEL_GRACE_ENV, &grace.to_string())
        // Long enough that y's checks are still being watched when the journey concludes them.
        .with_env("ONEVCS_CHECKS_TIMEOUT_SECONDS", "300");
    // Both changes' checks run until the journey concludes each.
    world.script("gh.checks", CHECKS_RUNNING);
    world.script("x.work", "x's change\n");
    world.script("y.work", "y's change\n");
    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let run = "superset";
    let mut plan = plan_of(run, vec![lifecycle("x", &[]), lifecycle("y", &[])]);
    plan["concurrency"] = json!(2);
    let project = world.plan(run, &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("both publications to be fenced", |world| {
        stored_publishing(world, &project)["nodes"] == json!(["x", "y"])
            && world.changes_opened().len() == 2
    });
    let set_at = stored_publishing(&world, &project)["at"].clone();

    // x's checks conclude: x settles and its settlement reaches the board, while y's
    // publication goes on.
    world.script(&format!("gh.checks.{}", change_of(&world, "x")), GREEN);
    world.until("x's settlement to reach the store", |world| {
        stored_settlements(world, &project).contains_key("x")
    });
    assert_eq!(settled(&world, run, "x")["outcome"], "change-review-draft");

    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    // Past the whole wait and a few polls more, on the journey's clock, y's publication is
    // still under way: the adopter has minted nothing, as it would not have over a fence
    // naming y alone.
    let waited = past_the_takeover_wait(&world, 3);
    assert_eq!(
        waited.ms,
        u64::try_from(theirs.as_millis()).expect("a wait"),
        "the takeover did not wait the displaced driver's own terms"
    );
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run past its whole wait, while y's publication was still \
         under way"
    );
    // Many passes after x's settlement landed, the fence still names both, as set when the
    // second was named: a superset of the publications under way, empty only when they are.
    let fence = stored_publishing(&world, &project);
    assert_eq!(fence["nodes"], json!(["x", "y"]), "{fence}");
    assert_eq!(fence["at"], set_at, "{fence}");
    world.script(&format!("gh.checks.{}", change_of(&world, "y")), GREEN);
    let said = launched_over(taking);
    assert!(
        said.contains(&format!(
            "has not acknowledged in {}s, and its publication fence still names 'x', 'y', set \
             at {}: run '{run}' starts once that fence clears",
            theirs.as_secs(),
            set_at.as_str().unwrap_or_default()
        )),
        "{said}"
    );
    assert!(!said.contains("under way since"), "{said}");
    assert_eq!(settled(&world, run, "y")["outcome"], "change-review-draft");
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    let mut theirs_dispatched = dispatched(&world, run);
    theirs_dispatched.sort();
    assert_eq!(theirs_dispatched, vec!["x".to_owned(), "y".to_owned()]);
    assert!(dispatched(&successor, run).is_empty());
    one_change_request_per_branch(&world);
    drop(successor);
}

/// The fence left by a killed driver expires on the taking host's clock, even
/// when its timestamp names the future. A changed fence starts a fresh bound.
#[test]
fn a_dead_hosts_publication_fence_expires_after_its_bound() {
    abandoned_fence("takeover-abandoned", false);
}

#[test]
fn a_changed_publication_fence_starts_the_abandonment_bound_again() {
    abandoned_fence("takeover-changing-fence", true);
}

fn abandoned_fence(name: &str, changes: bool) {
    let world = takeover_world(name, 8)
        .through_scripted_source()
        .on_journey_clock();
    world.script("x.work", "x's change\n");
    let y = world.rendezvous("y");
    let run = "abandoned";
    let project = author(
        &world,
        run,
        vec![lifecycle("x", &[]), lifecycle("y", &["x"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let old = y.arrived();
    world.until("x's settlement on the store", |world| {
        stored_settlements(world, &project).contains_key("x")
    });
    let old_host = stored_claim(&world, &project)["host"]
        .as_str()
        .expect("old host")
        .to_owned();
    let mut fence = stored_publishing(&world, &project);
    assert_eq!(fence["nodes"], json!(["x"]), "{fence}");
    crate::harness::end_driver(&world, run);
    drop(old);
    // A remote timestamp cannot extend a wait measured on this host's clock.
    fence["at"] = json!("2099-01-01T01:00:00.123456789+01:00");
    restate_publishing(&world, &project, fence.clone());
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    past_the_takeover_wait(&world, 2);
    let clock = world.clock();
    let first = clock.last_for("takeover-fence");
    assert!(!successor.run_file(run, "launch.json").exists());
    if changes {
        fence["at"] = json!("2099-01-01T01:00:01.123456789+01:00");
        restate_publishing(&world, &project, fence);
        clock.pass(&["wait:takeover"]);
        world.until("the changed fence to schedule a fresh bound", |_| {
            clock.waits_for("takeover-fence").len() == 2
        });
        let renewed = clock.last_for("takeover-fence");
        assert!(renewed.due_ms() > first.due_ms());
        clock.advance_to(first.due_ms());
        clock.pass(&["wait:takeover"]);
        assert!(!successor.run_file(run, "launch.json").exists());
        clock.advance_to(renewed.due_ms());
    } else {
        clock.advance_to(first.due_ms());
    }
    clock.settle();
    let said = launched_over(taking);
    assert!(
        said.contains(&old_host) && said.contains("judged abandoned") && said.contains("at most"),
        "{said}"
    );
    let resumed = y.arrived();
    resumed.release();
    successor.until("the adopter to finish", |world| {
        world.run_file(run, "result.json").exists()
    });
    assert_eq!(dispatched(&successor, run), vec!["y".to_owned()]);
    one_change_request_per_branch(&world);
}

/// Hold the successor's adopted settlement before it reaches the store.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OffTheStore {
    Held,
    HeldPastTheWait,
}

/// The old driver acknowledges after publication ends, without projecting over its
/// replacement. The successor adopts origin delivery and retains custody of the fence
/// until its own settlement lands.
#[test]
fn a_takeover_adopts_origin_delivery_while_its_settlement_projection_is_held() {
    takeover_adopts_with_a_held_settlement("takeover-unlanded", OffTheStore::Held);
}

#[test]
fn an_adopted_settlement_held_past_the_former_wait_keeps_its_fence_without_redispatch() {
    takeover_adopts_with_a_held_settlement("takeover-unlanded-late", OffTheStore::HeldPastTheWait);
}

fn takeover_adopts_with_a_held_settlement(name: &str, off: OffTheStore) {
    let world = World::new(name)
        .with_env("ONEVCS_BRANCH_PREFIX", PREFIX)
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let go = world.fakes.join("push.go");
    let held = held_publication(&world, &go);
    world.repository("change-open", &held.argv());
    rules(&world, "change-open", "required", None);
    world.script("gh.checks", GREEN);
    world.script("x.work", "x's change\n");
    world.script("z.work", "z's change\n");
    let z = world.rendezvous("z");
    let projecting = crate::harness::Rendezvous::failpoint();
    let successor = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "x")
        .with_env(
            "ONEPIPELINE_TEST_PROJECTION_SETTLED_GATE",
            &projecting.address(),
        );
    let run = "unlanded";
    let mut plan = plan_of(run, vec![lifecycle("x", &[]), lifecycle("z", &[])]);
    plan["concurrency"] = json!(2);
    let project = world.plan(run, &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = z.arrived();
    world.until("x's publication to be under way", |_| held.holding());
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    mine.release();
    world.until("the displaced driver to read the takeover", |world| {
        !world.events_of(run, "driver-superseded").is_empty()
    });
    superseded_by(&world, run, &claim);
    held.release();
    let projection = projecting.arrived();
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");
    assert!(successor.run_file(run, "launch.json").is_file());
    assert_eq!(stored_publishing(&world, &project)["nodes"], json!(["x"]));
    assert!(!stored_settlements(&world, &project).contains_key("x"));
    if off == OffTheStore::HeldPastTheWait {
        // The former twenty-second settlement wait cannot allow a duplicate dispatch.
        onepipeline_testfakes::profile::thread::sleep(shipped_scaled(21));
        assert_eq!(stored_publishing(&world, &project)["nodes"], json!(["x"]));
    }
    assert!(!dispatched(&successor, run).contains(&"x".to_owned()));
    projection.release();
    z.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(dispatched(&successor, run), vec!["z".to_owned()]);
    assert_eq!(settled(&successor, run, "x")["status"], "done");
    assert_eq!(
        settled(&successor, run, "x")["continued"]["source"],
        "store"
    );
    one_change_request_per_branch(&world);
    assert_eq!(created_from(&world).len(), 2);
    assert_eq!(stored_publishing(&world, &project), Value::Null);
}

/// Write `value` as the project's `onepipeline.publishing`, as somebody other than a driver
/// would.
fn restate_publishing(world: &World, project: &str, value: Value) {
    let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.publishing".to_owned())
        .expect("a key");
    let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
    world
        .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &value).await })
        .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
}

/// A publication whose fence the board refuses to take starts nothing: the driver says so,
/// writes the fence again a few seconds later, and publishes once that write lands — one
/// change request — and clears it once the publication has settled.
///
/// Nothing reads the claim on a timer, so nothing but the retry wakes the driver to write it
/// again: the retry is due on its own clock, not at once — and a pass something else wakes
/// inside that window, here a surface queued on the run's channel, writes nothing.
#[test]
fn a_publication_whose_fence_the_board_refuses_starts_once_a_later_write_lands() {
    let world = takeover_world("fence-refused", 60).through_scripted_source();
    world.script("x.work", "x's change\n");
    let x = world.rendezvous("x");
    let run = "fence-refused";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    // The next project write the board is asked for is the fence x's publication needs.
    world.store_refuses_once("set_project_metadata", &board_down());
    mine.release();
    world.until_run_file_holds(
        run,
        "driver.log",
        "could not write its publications under way",
    );
    let refused_at = std::time::Instant::now();
    let refused = world.store_asked("set_project_metadata");
    world
        .run(&[
            "surface",
            run,
            "--kind",
            "check-in",
            "--message",
            "a pass inside the fence's retry",
        ])
        .exited(0);
    world.until("the fence to be written again", |world| {
        world.store_asked("set_project_metadata") > refused
    });
    let retried_after = refused_at.elapsed();
    assert!(
        retried_after >= shipped_scaled(3),
        "the fence was written again {retried_after:?} after the refusal, before its retry was due"
    );
    // Before the shipped five-second retry would have come due: the scaled retry is the one
    // the driver applied, and a build that read no scale would write it again only at five.
    assert!(
        retried_after < std::time::Duration::from_secs(5),
        "the fence was written again only {retried_after:?} after the refusal, which is no \
         sooner than the shipped retry"
    );
    // The run is over and its driver ends of itself — which is when a profiled driver writes
    // the `wait:fence` span that
    // `profiling::a_profiled_journeys_waits_are_recorded_under_what_they_waited_on` reads: its
    // lock is let go before that, and teardown would otherwise end the driver first.
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    world.until_driver_exited(run);
    let x = settled(&world, run, "x");
    assert_eq!(x["outcome"], "change-review-draft", "{x}");
    assert_eq!(created_from(&world).len(), 1);
    assert_eq!(stored_publishing(&world, &project), Value::Null);
}

/// A pass the driver takes inside a refused fence's retry — here the one a second node's
/// finished turn wakes, which makes its publication due beside the first — writes the fence
/// no sooner: both publications wait for the retry's own clock, and both start once it lands.
#[test]
fn a_pass_inside_a_refused_fences_retry_does_not_write_it_early() {
    let world = takeover_world("fence-woken", 60).through_scripted_source();
    world.script("x.work", "x's change\n");
    world.script("y.work", "y's change\n");
    let x = world.rendezvous("x");
    let y = world.rendezvous("y");
    let run = "fence-woken";
    // Both in flight at once, so the second turn can end while the first waits on its fence.
    let mut plan = plan_of(run, vec![lifecycle("x", &[]), lifecycle("y", &[])]);
    plan["concurrency"] = json!(2);
    let project = world.plan(run, &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let first = x.arrived();
    let second = y.arrived();
    until_claimed_by(&world, &project, run);
    world.store_refuses_once("set_project_metadata", &board_down());
    first.release();
    world.until_run_file_holds(
        run,
        "driver.log",
        "could not write its publications under way",
    );
    let refused_at = std::time::Instant::now();
    let refused = world.store_asked("set_project_metadata");
    // y's turn ends inside the retry: its settlement wakes the driver, and its publication
    // is due on that same pass.
    second.release();
    world.until("the fence to be written again", |world| {
        world.store_asked("set_project_metadata") > refused
    });
    let retried_after = refused_at.elapsed();
    assert!(
        retried_after >= shipped_scaled(3),
        "the fence was written again {retried_after:?} after the refusal, before its retry was due"
    );
    world.until("the driver to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    for node in ["x", "y"] {
        let settled = settled(&world, run, node);
        assert_eq!(settled["outcome"], "change-review-draft", "{settled}");
    }
    assert_eq!(created_from(&world).len(), 2);
    assert_eq!(stored_publishing(&world, &project), Value::Null);
}

/// A takeover past its wait that finds the project's `onepipeline.publishing` holding
/// something that is not a driver's publications cannot tell whether the displaced driver
/// — here one a shutdown ended — has one under way, so it starts nothing and says why;
/// once that is cleared, it starts.
#[test]
fn a_takeover_finding_a_fence_it_cannot_read_waits_until_it_is_cleared() {
    a_takeover_waits_until_a_fence_it_cannot_read_is_cleared("fence-unreadable", |_| {
        json!("x is publishing")
    });
}

/// The same for a fence shaped as a driver's publications that names none: the displaced
/// run and its host, publishing no node, which no driver writes.
#[test]
fn a_takeover_finding_a_fence_naming_no_publication_waits_until_it_is_cleared() {
    a_takeover_waits_until_a_fence_it_cannot_read_is_cleared("fence-no-nodes", |claim| {
        assert!(
            claim["run"].is_string()
                && claim["host"].is_string()
                && claim["claimed_at"].is_string(),
            "{claim}"
        );
        json!({
            "run": claim["run"],
            "host": claim["host"],
            "nodes": [],
            "at": claim["claimed_at"],
        })
    });
}

/// After takeover has claimed a stopped driver, make its fence unreadable and show
/// the already-waiting takeover starting nothing until the fence is cleared.
fn a_takeover_waits_until_a_fence_it_cannot_read_is_cleared(
    name: &str,
    stored: impl FnOnce(&Value) -> Value,
) {
    let world = takeover_world(name, 5);
    world.script("x.work", "x's change\n");
    let x = world.rendezvous("x");
    let run = "unreadable";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    let shutdown = world.run(&["shutdown", run, "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    drop(mine);
    let fence = stored(&stored_claim(&world, &project));
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    restate_publishing(&world, &project, fence);
    onepipeline_testfakes::profile::thread::sleep(
        takeover_wait(1) + std::time::Duration::from_secs(5),
    );
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run past a fence it could not read"
    );
    restate_publishing(&world, &project, Value::Null);
    let said = launched_over(taking);
    assert!(
        said.contains("is not a driver's publications") && said.contains("may be under way"),
        "{said}"
    );
    assert!(
        said.contains("and none of its publications is under way"),
        "{said}"
    );
    x.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        settled(&successor, run, "x")["outcome"],
        "change-review-draft"
    );
    one_change_request_per_branch(&world);
    drop(successor);
}

/// A claim stating no lease — as a build that kept none wrote it — names a driver whose
/// fence this build cannot vouch for, so its takeover starts only on that driver's
/// acknowledgement: well past the wait the adopter's own terms would give, while the
/// displaced driver's dispatch is still running, it has minted nothing; once the dispatch
/// has settled the driver closes out, acknowledging, and the adopter starts on that.
#[test]
fn a_takeover_over_a_claim_stating_no_lease_starts_only_on_an_acknowledgement() {
    let world = World::new("takeover-unleased")
        .with_env(CLAIM_INTERVAL_ENV, "30")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let x = world.rendezvous("x");
    let run = "unleased";
    let project = launch_detached(&world, run, vec![agent("x", &[])]);
    let mine = x.arrived();
    let mut claim = until_claimed_by(&world, &project, run);
    claim
        .as_object_mut()
        .expect("a claim")
        .remove("lease")
        .expect("this build's claim states its lease");
    let key =
        onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned()).expect("a key");
    let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
    let written = claim.clone();
    world
        .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &written).await })
        .unwrap_or_else(|why| panic!("the store refused the write: {why}"));

    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    onepipeline_testfakes::profile::thread::sleep(
        takeover_wait(1) + std::time::Duration::from_secs(5),
    );
    assert!(
        successor.run_file(run, "launch.json").metadata().is_err(),
        "the adopter minted its run over a claim stating no lease, which nothing acknowledged"
    );
    mine.release();
    let said = launched_over(taking);
    assert!(
        said.contains(&format!(
            "run '{run}' on host '{}' states no lease, so no wait outlasts it",
            claim["host"].as_str().expect("a host")
        )),
        "{said}"
    );
    assert!(said.contains("acknowledged the takeover"), "{said}");
    assert!(!said.contains("has not acknowledged in"), "{said}");
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(dispatched(&world, run), vec!["x".to_owned()]);
    assert!(dispatched(&successor, run).is_empty());
    handed_over(&world, &successor, run);
    drop(successor);
}

/// A live displaced driver that has not read the takeover by the time its wait has passed
/// may still start a dispatch after the adopter has begun — no dispatch reads the claim —
/// but that dispatch publishes nothing: the read before its publication finds the adopter's
/// claim, so the driver withholds it with its branch kept, stops, and acknowledges. The
/// adopter's publication of that node is the only change request opened.
#[test]
fn a_displaced_driver_that_has_not_read_the_takeover_publishes_nothing_it_starts_after_it() {
    let world = takeover_world("takeover-unread", 5);
    world.script("y.work", "y's change\n");
    let x = world.rendezvous("x");
    let y = world.rendezvous("y");
    let run = "unread";
    let project = author(&world, run, vec![agent("x", &[]), lifecycle("y", &["x"])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let theirs_x = x.arrived();
    until_claimed_by(&world, &project, run);
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    // Nothing of the displaced driver's is fenced, so the adopter starts once its wait has
    // passed, while the displaced driver's x still runs.
    let said = launched_over(taking);
    assert!(
        said.contains(&format!(
            "has not acknowledged in {}s, and none of its publications is under way",
            takeover_wait(1).as_secs()
        )),
        "{said}"
    );
    let adopters_x = x.arrived();
    let began = successor
        .events_of(run, "node-dispatched")
        .first()
        .map(|event| event["ts"].as_str().expect("a record's time").to_owned())
        .expect("the adopter dispatched x");

    // The displaced driver goes on: x finishes, and it starts y after the adopter began.
    theirs_x.release();
    let theirs_y = y.arrived();
    let started = world
        .events_of(run, "node-dispatched")
        .into_iter()
        .find(|event| event["labels"]["node"] == "y")
        .map(|event| event["ts"].as_str().expect("a record's time").to_owned())
        .expect("the displaced driver dispatched y");
    assert!(
        started >= began,
        "the displaced driver dispatched y at {started}, before the adopter began at {began}"
    );
    theirs_y.release();
    world.until("the displaced driver to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    // By then the adopter's driver has written its own claim over the takeover's.
    let read = world.events_of(run, "driver-superseded");
    assert_eq!(read.len(), 1, "{read:?}");
    let by = &read[0]["payload"]["by"];
    assert_eq!(
        (&by["run"], &by["host"]),
        (&claim["run"], &claim["host"]),
        "{by}"
    );
    let withheld = settled(&world, run, "y");
    assert_eq!(withheld["status"], "cancelled", "{withheld}");
    assert!(
        withheld["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("not published")),
        "{withheld}"
    );
    assert!(
        created_from(&world).is_empty(),
        "the displaced driver opened a change request"
    );

    adopters_x.release();
    y.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        settled(&successor, run, "y")["outcome"],
        "change-review-draft"
    );
    one_change_request_per_branch(&world);
    assert_eq!(created_from(&world).len(), 1);
    drop(successor);
}

/// A takeover recorded before the displaced driver's ownership read starts no fence or
/// publication, even when the board does not answer that read:
/// the publication waits for a read that is answered, which finds the takeover.
#[test]
fn a_takeover_recorded_before_an_unanswered_read_ahead_of_a_publication_publishes_nothing_of_the_displaced_driver(
) {
    // llmlint: ignore-block[tests_mirror_real_usage] only holds the real driver between its
    // publication becoming ready and its claim read while the real takeover lands its claim. No user
    // input fixes this interleaving; what each driver publishes is asserted through both
    // binaries' journals and the store's and host's own records.
    let gate = crate::harness::Rendezvous::failpoint();
    let world = patient_world("takeover-before-publication-read")
        .through_scripted_source()
        .with_env(
            "ONEPIPELINE_TEST_BEFORE_PUBLICATION_CLAIM_GATE",
            &gate.address(),
        );
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.script("x.work", "x's change\n");
    let x = world.rendezvous("x");
    let run = "beforeread";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let theirs = x.arrived_within("x to be dispatched", || world.dump());
    until_claimed_by(&world, &project, run);
    theirs.release();
    let reading = gate.arrived_within("x's publication to reach its claim read", || world.dump());
    assert_eq!(
        stored_publishing(&world, &project),
        Value::Null,
        "ownership is read before writing a publication fence"
    );

    // The takeover is recorded before the displaced driver's read, which the board then
    // does not answer.
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    world.store_refuses("get_project", &board_down());
    reading.release();
    drop(gate);
    world.until_run_file_holds(run, "driver.log", "before it publishes");
    world.store_stops_refusing("get_project");

    world.until("the displaced driver to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    let withheld = settled(&world, run, "x");
    assert_eq!(withheld["status"], "cancelled", "{withheld}");
    assert!(
        withheld["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("not published")),
        "{withheld}"
    );
    assert!(
        world.events_of(run, "change-opened").is_empty(),
        "the displaced driver published after the takeover was recorded"
    );
    assert!(
        created_from(&world).is_empty(),
        "the displaced driver opened a change request"
    );
    superseded_by(&world, run, &claim);
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");

    x.arrived().release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        settled(&successor, run, "x")["outcome"],
        "change-review-draft"
    );
    one_change_request_per_branch(&world);
    assert_eq!(created_from(&world).len(), 1);
    drop(successor);
}

/// A displaced driver that died without acknowledging — a shutdown ended it mid-dispatch,
/// leaving its claim — holds the adopter only until the takeover's wait has passed with no
/// publication of it under way; the adopter then continues the node on the branch its
/// dispatch was on.
#[test]
fn a_takeover_whose_displaced_driver_died_proceeds_once_its_wait_has_passed() {
    let world = takeover_world("takeover-died", 5);
    world.script("x.work", "x's change\n");
    let x = world.rendezvous("x");
    let run = "died";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    let claim = until_claimed_by(&world, &project, run);
    world.until("x's dispatch to reach the board", |world| {
        item_metadata(world, &project, "x")
            .get("onepipeline.dispatch")
            .is_some()
    });
    let branch = item_metadata(&world, &project, "x")["onepipeline.dispatch"]["branch"]
        .as_str()
        .expect("x's branch")
        .to_owned();
    let shutdown = world.run(&["shutdown", run, "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    assert_eq!(stored_claim(&world, &project), claim, "the shutdown let go");
    drop(mine);

    let successor = world.on_host("host-b");
    let since = std::time::Instant::now();
    let taking = take_over_in_background(&successor, &project);
    // A claim somebody clears while it waits is no answer: it goes on waiting.
    until_claimed_on(&world, &project, "host-b");
    let key =
        onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned()).expect("a key");
    let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
    world
        .store_call(
            |engine| async move { engine.set_project_metadata(&id, &key, &Value::Null).await },
        )
        .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
    let said = launched_over(taking);
    assert!(
        since.elapsed() >= takeover_wait(1),
        "the adopter started {:?} after it launched, inside the wait",
        since.elapsed()
    );
    assert!(
        said.contains(&format!(
            "run '{run}' on host '{}' has not acknowledged in {}s, and none of its \
             publications is under way",
            claim["host"].as_str().expect("a host"),
            takeover_wait(1).as_secs()
        )),
        "{said}"
    );
    let theirs = x.arrived();
    theirs.release();
    successor.until("the adopter to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(sessions_opened(&successor, run), vec![branch.clone()]);
    assert_eq!(
        settled(&successor, run, "x")["outcome"],
        "change-review-draft"
    );
    assert_eq!(changes_from(&world, &branch).len(), 1);
    one_change_request_per_branch(&world);
    drop(successor);
}

/// A takeover whose claim a second takeover replaces while it waits is refused, naming the
/// run that replaced it, and starts nothing; the displaced driver, reading the claim it
/// finds before its publication, withholds it, acknowledges the second, and the second
/// starts on that.
#[test]
fn a_takeover_replaced_while_it_waits_is_refused_and_the_one_that_replaced_it_starts() {
    let world = patient_world("takeover-replaced");
    world.script("x.work", "x's change\n");
    let first = world.on_host("host-b");
    let second = world.on_host("host-c");
    let x = world.rendezvous("x");
    let run = "replaced";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    let refused = take_over_in_background(&first, &project);
    until_claimed_on(&world, &project, "host-b");
    let taking = take_over_in_background(&second, &project);
    let claim = until_claimed_on(&world, &project, "host-c");
    let answered = refused
        .wait_with_output()
        .expect("the first takeover answers");
    let said = String::from_utf8_lossy(&answered.stderr);
    assert_eq!(answered.status.code(), Some(2), "{said}");
    assert!(
        said.contains(&format!(
            "project driven elsewhere refused: run '{run}' on host 'host-c'"
        )),
        "{said}"
    );
    assert!(
        first.run_file(run, "launch.json").metadata().is_err(),
        "the refused takeover minted a run"
    );
    mine.release();
    world.until("the driver to read the takeover", |world| {
        !world.events_of(run, "driver-superseded").is_empty()
    });
    superseded_by(&world, run, &claim);
    let said = launched_over(taking);
    assert!(said.contains("acknowledged the takeover"), "{said}");
    x.arrived().release();
    second.until("the second takeover to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(dispatched(&second, run), vec!["x".to_owned()]);
    assert!(first.run_file(run, "launch.json").metadata().is_err());
    in_turn(&world, &second, run);
    one_change_request_per_branch(&world);
    drop(first);
    drop(second);
}

/// Whether the scripted store still holds the one-shot refusal of `method` a journey scripted:
/// it takes the file away once a call has been refused by it.
fn refusal_pending(world: &World, method: &str) -> bool {
    world
        .fakes
        .join(format!(
            "{}.{method}.refuse.once",
            crate::harness::SCRIPTED_KEY
        ))
        .exists()
}

/// The board's refusal a journey scripts.
fn board_down() -> Value {
    json!({"kind": "unavailable", "message": "the board is down"})
}

/// A takeover whose own claim the board refuses is refused, naming why, before anything is
/// minted: it has displaced nobody.
#[test]
fn a_takeover_whose_claim_the_board_refuses_is_refused_before_anything_is_minted() {
    let world = World::new("takeover-unwritten").through_scripted_source();
    let run = "unwritten";
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    let stranger = json!({"run": "elsewhere", "host": "builder", "session": null, "pid": 7,
                          "claimed_at": "2026-10-11T00:00:00.000Z"});
    let key =
        onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned()).expect("a key");
    let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
    world
        .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &stranger).await })
        .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
    world.store_refuses("set_project_metadata", &board_down());
    let refused = world.run_from(
        &world.project,
        &["start", &project, "--attach", "--take-over"],
    );
    refused.exited(2);
    assert!(
        refused
            .stderr
            .contains("--take-over could not write its claim")
            && refused.stderr.contains("the board is down"),
        "{}",
        refused.stderr
    );
    assert!(
        !world.run_file(run, "launch.json").exists(),
        "the refused takeover minted a run"
    );
    assert_eq!(stored_claim(&world, &project)["run"], "elsewhere");
}

/// A takeover goes on waiting through a poll the board refuses, and a displaced driver
/// that cannot write its acknowledgement says so: the adopter then starts once its wait
/// has passed with none of that driver's publications under way.
#[test]
fn a_takeover_waits_out_a_board_that_refuses_a_poll_and_the_acknowledgement() {
    // A displaced host's grace long enough that its withheld publication has settled well
    // inside the wait.
    let grace = 15;
    let base = takeover_world("takeover-unanswered", 5)
        .on_journey_clock()
        .through_scripted_source()
        .with_env(crate::harness::CANCEL_GRACE_ENV, &grace.to_string());
    base.script("x.work", "x's change\n");
    let successor = base
        .on_host("host-b")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    // llmlint: ignore-block[tests_mirror_real_usage] the property is the displaced driver's
    // acknowledgement failing, which only a board refusing that one write shows, and no
    // user-facing input places a refusal on it: the failpoint holds the ownership read
    // before acknowledgement while the refusal is arranged. It only orders the real binary
    // over the real store, origin and GitHub double, and every outcome is asserted on the
    // binary's own records.
    let projecting = crate::harness::Rendezvous::failpoint();
    let world = base.with_env(
        "ONEPIPELINE_TEST_BEFORE_PUBLICATION_CLAIM_GATE",
        &projecting.address(),
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    let x = world.rendezvous("x");
    let run = "unanswered";
    let project = author(&world, run, vec![lifecycle("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let mine = x.arrived();
    until_claimed_by(&world, &project, run);
    let taking = take_over_in_background(&successor, &project);
    let claim = until_claimed_on(&world, &project, "host-b");
    world.store_refuses_once("get_project", &board_down());
    world.until("the takeover's poll to be refused", |world| {
        !refusal_pending(world, "get_project")
    });
    // The next metadata write after this read is the acknowledgement; the retired
    // writer neither projects its withheld settlement nor writes a publication fence.
    mine.release();
    let reading = projecting.arrived();
    assert_eq!(stored_publishing(&world, &project), Value::Null);
    world.store_refuses_once("set_project_metadata", &board_down());
    reading.release();
    superseded_by(&world, run, &claim);
    world.until_run_file_holds(run, "driver.log", "could not acknowledge run 'unanswered'");
    // No acknowledgement comes, so the takeover sits out its whole wait — on the journey's
    // clock, moved to the end of the wait it scheduled.
    let waited = past_the_takeover_wait(&world, 0);
    assert_eq!(
        waited.ms,
        u64::try_from(takeover_wait(grace).as_millis()).expect("a wait"),
        "the takeover did not wait the displaced driver's own terms"
    );
    let said = launched_over(taking);
    assert!(
        said.contains("could not read the claim") && said.contains("it goes on waiting"),
        "{said}"
    );
    assert!(
        said.contains(&format!(
            "has not acknowledged in {}s, and none of its publications is under way",
            takeover_wait(grace).as_secs()
        )),
        "{said}"
    );
    assert!(!refusal_pending(&world, "set_project_metadata"));
    in_turn(&world, &successor, run);
    drop(successor);
}

/// How the store answers a driver's reads of its claim, from a moment a dispatch is in
/// flight.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClaimAnswer {
    /// Every read is refused: the board is down.
    Fails,
    /// Every read is held past its twenty-second deadline.
    TimesOut,
    /// Every read is refused as rate limited.
    RateLimited,
    /// Every write of the claim is refused, so every read finds none on the project.
    NoClaim,
    /// The claim lands, and every read from then on answers without it.
    ClaimGone,
}

/// A claim read that fails ends no dispatch: with `x` in flight for longer than the lapse the
/// claim's old lease had — two of the intervals the setting still names and a read's deadline
/// — `x` finishes, the next dispatch starts, and only its publication waits, until a read
/// answers; while it waits, another dispatch starts and settles.
#[test]
fn a_claim_read_that_fails_ends_no_dispatch_and_holds_only_its_publication() {
    a_claim_read_answering("claim-read-fails", ClaimAnswer::Fails);
}

/// The same for a claim read the store holds past its deadline.
#[test]
fn a_claim_read_that_times_out_ends_no_dispatch_and_holds_only_its_publication() {
    a_claim_read_answering("claim-read-times-out", ClaimAnswer::TimesOut);
}

/// The same for a claim read the store refuses as rate limited, whose publication is read for
/// again only once the wait the store named has passed.
#[test]
fn a_rate_limited_claim_read_ends_no_dispatch_and_holds_only_its_publication() {
    a_claim_read_answering("claim-read-rate-limited", ClaimAnswer::RateLimited);
}

/// A claim read that finds no claim — as one whose board update never landed would — ends
/// no dispatch either, and lets the publication it was made for go ahead.
#[test]
fn a_claim_read_finding_no_claim_ends_no_dispatch_and_publishes() {
    a_claim_read_answering("claim-read-no-claim", ClaimAnswer::NoClaim);
}

/// The same once the claim has landed: a board that reads back without the claim this
/// driver landed on it ends no dispatch, keeps none from starting, and lets the publication
/// go ahead.
#[test]
fn a_claim_read_finding_its_landed_claim_gone_ends_no_dispatch_and_publishes() {
    a_claim_read_answering("claim-read-claim-gone", ClaimAnswer::ClaimGone);
}

/// The close-out's window, in milliseconds: the write-back's `CLOSEOUT_WAIT`, which no scale
/// shortens.
const CLOSEOUT_WINDOW_MS: u64 = 2_250;

/// Move the journey's clock past the close-out's window the driver scheduled, and then past the
/// deadline of the projection's write the journey is holding, which the close-out waits on
/// before the driver releases its claim itself: both bounds the driver chose, neither sat out.
fn past_the_closeout_and_its_held_write(world: &World) {
    let clock = world.clock();
    let held = clock.last_for("deadline:store-call");
    let window = clock.pass(&["deadline:close-out"]);
    assert_eq!(window.ms, CLOSEOUT_WINDOW_MS, "{window:?}");
    clock.advance_to(held.due_ms());
}

/// Wait until the driver's write-back last said it was at rest, so a journey moving its clock
/// moves it past no store call's deadline.
fn write_back_at_rest(world: &World) {
    let clock = world.clock();
    world.until("the write-back to come to rest", |_| {
        clock
            .waits()
            .iter()
            .rev()
            .find(|wait| wait.wait == "wait:write-back-idle" || wait.wait.starts_with("deadline:"))
            .is_some_and(|wait| wait.wait == "wait:write-back-idle")
    });
}

/// The wait a rate-limited claim read names: well past the three five-second retries — at the
/// suite's time scale — the journey passes on its clock watching for a read inside it.
const RATE_LIMIT_WAIT: std::time::Duration = std::time::Duration::from_secs(25);

/// Drive `answer` on a run of `x` and then `y`, which publishes, beside `w` and then `z`, from
/// the moment `x` is in flight: `w` is held until `y`'s publication is waiting, so `z` starts
/// while it waits.
fn a_claim_read_answering(name: &str, answer: ClaimAnswer) {
    use std::time::Duration;
    // The interval the claim's old lease ran on: it lapsed at two of them and a read's
    // twenty-second deadline, which `x` is held well past.
    let interval = 2;
    let lapsed = Duration::from_secs(2 * interval + 20);
    // A read held past its deadline is given up on at a deadline measured on the journey's
    // clock, which this journey moves rather than sits out; every other journey here leaves
    // its store calls' deadlines on the host's.
    let world = takeover_world(name, interval);
    let world = if matches!(answer, ClaimAnswer::TimesOut) {
        world.on_journey_clock_with_backstops()
    } else {
        world.on_journey_clock()
    }
    .through_scripted_source();
    let clock = world.clock();
    world.script("y.work", "y's change\n");
    let x = world.rendezvous("x");
    let w = world.rendezvous("w");
    let run = "answered";
    let mut plan = plan_of(
        run,
        vec![
            agent("x", &[]),
            lifecycle("y", &["x"]),
            agent("w", &[]),
            agent("z", &["w"]),
        ],
    );
    plan["concurrency"] = json!(3);
    let project = world.plan(run, &plan);
    if matches!(answer, ClaimAnswer::NoClaim) {
        // The board refuses every write of the claim, as the plan store's write screening
        // refused the update carrying it, while the publication's fence still lands.
        world.store_refuses_key(
            "onepipeline.driver",
            &json!({"kind": "refused",
                    "message": "the update names a reference the screening cannot classify"}),
        );
    }
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let in_flight = x.arrived_within("x to be dispatched", || world.dump());
    let beside = w.arrived_within("w to be dispatched", || world.dump());
    if matches!(answer, ClaimAnswer::NoClaim) {
        // The write carrying the claim was made and refused, so the board holds none.
        world.until_run_file_holds(run, "driver.log", "the screening cannot classify");
        assert_eq!(
            stored_claim(&world, &project),
            Value::Null,
            "the claim landed"
        );
    } else {
        until_claimed_by(&world, &project, run);
    }
    let held = match answer {
        ClaimAnswer::Fails => {
            world.store_refuses("get_project", &board_down());
            None
        }
        ClaimAnswer::TimesOut => Some(world.store_holds("get_project")),
        ClaimAnswer::RateLimited => {
            world.store_refuses(
                "get_project",
                &json!({"kind": "rate-limited", "retry_after_seconds": RATE_LIMIT_WAIT.as_secs(),
                        "message": "You have exceeded a secondary rate limit"}),
            );
            None
        }
        ClaimAnswer::NoClaim => None,
        ClaimAnswer::ClaimGone => {
            world.store_reads_without_key("onepipeline.driver");
            // The board still holds the claim; it is only read back without it.
            assert_eq!(stored_claim(&world, &project)["run"], run);
            None
        }
    };
    // `x` runs well past the old lapse, on the journey's clock, and nothing ends it. The
    // write-back comes to rest first, so the clock moves past no store call's deadline.
    write_back_at_rest(&world);
    clock.advance(lapsed + Duration::from_secs(6));
    clock.settle();
    clock.settle();
    let ended = |world: &World| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "x")
    };
    assert!(!ended(&world), "{answer:?}: x was ended while it ran");
    in_flight.release();
    world.until("x to settle", ended);
    assert_eq!(settled(&world, run, "x")["status"], "done", "{answer:?}");
    world.until("y to be dispatched", |world| {
        dispatched(world, run).contains(&"y".to_owned())
    });
    let published = |world: &World| {
        world
            .journal(run)
            .iter()
            .any(|event| event["kind"] == "change-opened")
    };
    // While y's publication waits, w finishes and z starts and settles beside it.
    let z_settled = |world: &World| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "z")
    };
    match (answer, held) {
        (ClaimAnswer::NoClaim | ClaimAnswer::ClaimGone, _) => {
            beside.release();
            world.until("z to settle", z_settled);
        }
        (ClaimAnswer::TimesOut, Some(held)) => {
            // y's publication waits on the read that does not answer, and on no other.
            let read = held.arrived();
            // Given up on at its deadline, which the driver scheduled and the journey's clock
            // is moved to.
            let deadline = clock.last_for("deadline:claim-read");
            assert_eq!(
                deadline.ms,
                u64::try_from(shipped_scaled(20).as_millis()).expect("a deadline")
            );
            clock.advance_to(deadline.due_ms());
            beside.release();
            world.until("z to settle", z_settled);
            world.until_run_file_holds(run, "driver.log", &claim_read_unanswered());
            assert!(
                !published(&world),
                "y published on a read that did not answer"
            );
            world.store_stops_holding("get_project");
            read.release();
        }
        (_, _) => {
            world.until_run_file_holds(run, "driver.log", "before it publishes");
            if matches!(answer, ClaimAnswer::RateLimited) {
                // The held publication reads again no sooner than the store asked: across
                // more than two of the five-second retries — at the suite's time scale, each
                // passed on the journey's clock as the driver schedules it — a read the store
                // named no wait for is made after, it asks the store nothing.
                let asked = world.store_asked("get_project");
                for _ in 0..3 {
                    let retry = clock.pass(&["wait:fence"]);
                    assert!(
                        retry.ms <= u64::try_from(shipped_scaled(5).as_millis()).expect("a wait"),
                        "the held publication was not retried on its own schedule: {retry:?}"
                    );
                }
                clock.settle();
                assert_eq!(
                    world.store_asked("get_project"),
                    asked,
                    "the claim was read again inside the store's wait"
                );
            }
            beside.release();
            world.until("z to settle", z_settled);
            assert!(
                !published(&world),
                "{answer:?}: y published on a read that did not answer"
            );
            world.store_stops_refusing("get_project");
            if matches!(answer, ClaimAnswer::RateLimited) {
                // What is left of the wait the store named, passed on the journey's clock: the
                // instant it kept, before which nothing asks the store.
                let kept: Value = serde_json::from_str(
                    &std::fs::read_to_string(world.run_file(run, "writeback-wait.json"))
                        .expect("the store's wait is kept"),
                )
                .expect("a kept wait");
                clock.advance_to(kept["not_before_unix_ms"].as_u64().expect("an instant"));
            }
        }
    }
    // The held publication reads again on its retry, passed on the journey's clock.
    let retrying = clock.passing(&["wait:fence"]);
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    drop(retrying);
    assert!(published(&world), "{answer:?}");
    let mut started = dispatched(&world, run);
    started.sort();
    assert_eq!(started, ["w", "x", "y", "z"], "{answer:?}");
    assert_eq!(settled(&world, run, "z")["status"], "done", "{answer:?}");
    assert_eq!(
        settled(&world, run, "y")["outcome"],
        "change-review-draft",
        "{answer:?}"
    );
    assert!(
        world.events_of(run, "driver-superseded").is_empty(),
        "{answer:?}"
    );
    let log = std::fs::read_to_string(world.run_file(run, "driver.log")).unwrap_or_default();
    assert!(
        !log.contains("ends its dispatches in progress"),
        "{answer:?}: {log}"
    );
    one_change_request_per_branch(&world);
}

/// A running driver reads its claim only immediately before a publication, however long it
/// runs and however many passes it makes: across a dispatch held for ten of the intervals
/// it once read on, woken five times a second, it reads it not once — counted both by the
/// driver's own report and by the store's own record of the project reads it was asked for
/// — and once the dispatch has finished it reads it once, before that dispatch's
/// publication.
#[test]
fn a_running_driver_reads_its_claim_only_immediately_before_a_publication() {
    use std::time::Duration;
    let interval = 1;
    let world = takeover_world("claim-reads", interval)
        .on_journey_clock()
        .through_scripted_source()
        .with_env(crate::harness::LOOP_STATS_ENV, "1");
    world.script("chatty.work", "chatty's change\n");
    // A dispatch narrating five times a second: a pass for every beat.
    world.script("chatty.heartbeat", "200");
    world.script("chatty.wait", "hold");
    let run = "reads";
    let project = author(&world, run, vec![lifecycle("chatty", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    until_claimed_by(&world, &project, run);
    world.until("chatty to be dispatched", |world| {
        dispatched(world, run) == vec!["chatty".to_owned()]
    });
    crate::harness::reporting(&world, run);

    let before = crate::harness::counts(&world, run);
    let asked = world.store_asked("get_project");
    // Ten of the intervals pass on the journey's clock; the passes are the heartbeat's, which
    // the host paces.
    world.clock().advance(Duration::from_secs(10 * interval));
    world.until("ten passes across the ten intervals", |world| {
        crate::harness::counts(world, run).since(before).passes >= 10
    });
    let did = crate::harness::counts(&world, run).since(before);
    let store = world.store_asked("get_project") - asked;
    assert_eq!(did.claim_reads, 0, "the driver read its claim: {did:?}");
    assert_eq!(
        store, 0,
        "the store was asked for the project {store} times"
    );
    assert!(
        did.passes >= 10,
        "the loop ran too few passes for its reads to say anything: {did:?}"
    );
    eprintln!(
        "claim reads across ten of the old intervals: {} by the driver's count, {store} by the \
         store's, over {} passes",
        did.claim_reads, did.passes
    );

    world.release("chatty.go");
    world.until("the publication to be read for", |world| {
        world
            .journal(run)
            .iter()
            .any(|event| event["kind"] == "change-opened")
    });
    world.until("the driver to report its read", |world| {
        crate::harness::counts(world, run).claim_reads > before.claim_reads
    });
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    let all = crate::harness::counts(&world, run).since(before);
    assert_eq!(
        all.claim_reads, 1,
        "the driver read its claim other than once before its publication: {all:?}"
    );
    assert_eq!(
        settled(&world, run, "chatty")["outcome"],
        "change-review-draft"
    );
}

/// A publication starting soon after the last one settled replaces the fence in one write
/// rather than one clearing it and one naming the next, as a restack's drafts do one after
/// the other; a fence left naming a settled publication is still cleared once its linger has
/// passed while the driver goes on dispatching, and a closeout leaves none.
#[test]
fn a_publication_soon_after_the_last_replaces_its_fence_in_one_write() {
    let world = takeover_world("fence-linger", 300).through_scripted_source();
    for id in ["first", "second", "third"] {
        world.script(&format!("{id}.work"), &format!("{id}'s change\n"));
    }
    world.script("second.wait", "hold");
    world.script("third.wait", "hold");
    let run = "linger";
    let project = author(
        &world,
        run,
        vec![
            lifecycle("first", &[]),
            lifecycle("second", &[]),
            lifecycle("third", &[]),
        ],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let has_settled = |world: &World, node: &str| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == node)
    };
    let opened = |world: &World, node: &str| {
        world
            .journal(run)
            .iter()
            .any(|event| event["kind"] == "change-opened" && event["labels"]["node"] == node)
    };
    world.until("first's publication to open its change request", |world| {
        opened(world, "first")
    });
    let fenced_first = world.store_asked("set_project_metadata");
    world.until("first to settle and second to be dispatched", |world| {
        has_settled(world, "first") && dispatched(world, run).contains(&"second".to_owned())
    });
    world.release("second.go");
    world.until("second's publication to open its change request", |world| {
        opened(world, "second")
    });
    let writes = world.store_asked("set_project_metadata") - fenced_first;
    assert_eq!(
        writes, 1,
        "between first's publication and second's the project was written {writes} times, \
         where one write naming second replaces the fence naming first"
    );

    world.until("second to settle and third to be dispatched", |world| {
        has_settled(world, "second") && dispatched(world, run).contains(&"third".to_owned())
    });
    world.until("the fence to be cleared while third runs", |world| {
        stored_publishing(world, &project).is_null()
    });
    world.release("third.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    for node in ["first", "second", "third"] {
        assert_eq!(
            settled(&world, run, node)["outcome"],
            "change-review-draft",
            "{node}"
        );
    }
    assert_eq!(stored_publishing(&world, &project), Value::Null);
    one_change_request_per_branch(&world);
}

/// A fence left naming a settled publication whose clear the store refuses — asking the
/// driver to wait, as a rate limit does — stays standing, and is cleared once the store takes
/// writes again, while the driver goes on driving; the run then settles with no fence left.
#[test]
fn a_lingering_fence_whose_clear_the_store_defers_is_cleared_once_it_takes_writes() {
    let world = takeover_world("fence-linger-deferred", 300)
        .on_journey_clock()
        .through_scripted_source();
    // The linger, and the retry after the refused clear, pass on the journey's clock as the
    // driver schedules each.
    let lingering = world.clock().passing(&["wait:fence"]);
    world.script("first.work", "first's change\n");
    world.script("hold.wait", "hold");
    let run = "deferred";
    let project = author(
        &world,
        run,
        vec![lifecycle("first", &[]), agent("hold", &[])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("first's publication to open its change request", |world| {
        world
            .journal(run)
            .iter()
            .any(|event| event["kind"] == "change-opened" && event["labels"]["node"] == "first")
    });
    // Refused from inside the publication's linger, so the clear is the write refused.
    world.store_refuses_key(
        "onepipeline.publishing",
        &json!({"kind": "rate-limited", "retry_after_seconds": 3,
                "message": "You have exceeded a secondary rate limit"}),
    );
    world.until("first to settle", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "first")
    });
    world.until_run_file_holds(
        run,
        "driver.log",
        "could not write its publications under way",
    );
    assert_eq!(
        stored_publishing(&world, &project)["nodes"],
        json!(["first"]),
        "the fence was cleared through a refusal"
    );
    world.store_stops_refusing_key("onepipeline.publishing");
    world.until("the deferred clear to land while hold runs", |world| {
        stored_publishing(world, &project).is_null()
    });
    let guards: Vec<_> = world
        .store_operations(run)
        .into_iter()
        .filter(|record| record["phase"] == "ownership-guard" && record["operation"] == "project")
        .collect();
    assert_eq!(guards.len(), 1, "{guards:?}");
    assert!(
        !world.run_file(run, "result.json").is_file(),
        "the run ended before the fence was cleared"
    );
    drop(lingering);
    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
    assert_eq!(
        settled(&world, run, "first")["outcome"],
        "change-review-draft"
    );
    assert_eq!(stored_publishing(&world, &project), Value::Null);
    one_change_request_per_branch(&world);
}

/// Two cold hosts continue one project whose nodes hold open drafts, launched at the same
/// moment over the one store: at least one launches, neither opens a change request, and
/// each draft is still the only one for its branch and still a draft. The claim is not
/// atomic, so both may drive; neither publishes, so neither reads the claim again until it
/// lets go, and the store's claim is then nobody's or one of theirs.
#[test]
fn two_cold_hosts_launching_one_project_at_once_leave_every_draft_alone() {
    let world = team_world("continue-race");
    for id in ["a", "b", "c"] {
        world.script(&format!("{id}.work"), &format!("{id}'s change\n"));
    }
    let run = "race";
    let project = author(
        &world,
        run,
        vec![
            lifecycle("a", &[]),
            lifecycle("b", &["a"]),
            lifecycle("c", &["b"]),
        ],
    );
    launch(&world, run, &project, &[]);
    let drafts = world.changes_opened();
    let created = created_from(&world);
    // A node a planner added that keeps a driver driving, so both are live at once.
    world.add_task(run, "003-hold", &agent("hold", &[]), &[]);
    world.script("hold.wait", "hold");
    remove_the_runs_root(&world);

    let hosts: Vec<World> = ["host-b", "host-c"]
        .into_iter()
        .map(|host| world.on_host(host))
        .collect();
    let launches: Vec<onepipeline_testfakes::profile::process::Child> = hosts
        .iter()
        .map(|host| {
            let mut command = host.cmd(&["start", &project, "--detach"]);
            command
                .current_dir(&host.project)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            command.spawn().expect("the launch starts")
        })
        .collect();
    let answered: Vec<std::process::Output> = launches
        .into_iter()
        .map(|child| child.wait_with_output().expect("the launch answers"))
        .collect();
    let launched: Vec<bool> = answered
        .iter()
        .map(|output| match output.status.code() {
            Some(0) => true,
            Some(2) => {
                let said = String::from_utf8_lossy(&output.stderr);
                assert!(said.contains("project driven elsewhere refused:"), "{said}");
                false
            }
            other => panic!(
                "a launch exited {other:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
        })
        .collect();
    assert!(
        launched.iter().any(|launched| *launched),
        "both launches were refused"
    );
    world.release("hold.go");
    for (host, launched) in hosts.iter().zip(&launched) {
        if *launched {
            host.until("each driver to end", |host| {
                host.run_file(run, "result.json").is_file()
            });
        }
    }
    let claim = stored_claim(&world, &project);
    assert!(
        claim.is_null() || ["host-b", "host-c"].contains(&claim["host"].as_str().unwrap_or("")),
        "the store's claim is neither racing host's: {claim}"
    );
    assert_eq!(created_from(&world), created, "a change request was opened");
    for draft in &drafts {
        let head = draft["head"].as_str().expect("a head");
        assert_eq!(changes_from(&world, head).len(), 1, "{head}");
        assert!(held_as_draft(&world, &draft["number"]), "{draft}");
    }
}

/// What a store holds for a project is external input: a settlement, a dispatch or a claim
/// that is not one refuses the launch before anything is minted, naming the node or the key
/// and what is wrong, rather than being read as absent.
#[test]
fn a_settlement_dispatch_or_claim_that_is_not_one_refuses_the_launch() {
    let run = "malformed";
    let (world, project, stored) = a_failed_draft("continue-malformed", run);
    let refused = |what: &[&str]| {
        let refused = world.run_from(&world.project, &["start", &project, "--attach"]);
        refused.exited(2);
        for named in what {
            assert!(
                refused.stderr.contains(named),
                "{named}: {}",
                refused.stderr
            );
        }
        assert!(
            !world.run_file(&format!("{run}-2"), "launch.json").exists(),
            "the refusal minted a run"
        );
    };
    let settlement = &stored["b"];
    let with = |edit: &dyn Fn(&mut Value)| {
        let mut changed = settlement.clone();
        edit(&mut changed);
        changed
    };
    let settlements = [
        (with(&|s| s["brnach"] = s["branch"].take()), "`brnach`"),
        (json!("failed"), "not a mapping"),
        (
            with(&|s| s["status"] = json!("finished")),
            "unknown variant",
        ),
        (with(&|s| s["remote"] = json!("teleported")), "`remote`"),
        (with(&|s| s["branch"] = json!("me/b\nme/c")), "`branch`"),
        (with(&|s| s["base"] = json!("")), "`base`"),
        (with(&|s| s["head"] = json!("4b82 5dc6")), "`head`"),
        (with(&|s| s["change_url"] = json!("")), "`change_url`"),
        (
            with(&|s| {
                s["base"] = json!("me/a");
                s["stack"] = json!({"parents": [], "stack_base": null});
            }),
            "no usable parent",
        ),
        (
            with(&|s| {
                s["base"] = json!("me/a");
                s["stack"] = json!({"parents": [{"node": "a", "branch": "me/a", "head": "1f2e"}],
                                    "stack_base": null, "root": "main"});
            }),
            "`root`",
        ),
        (
            with(&|s| {
                s["base"] = json!("me/a");
                s["stack"] = json!({"parents": [{"node": "a", "branch": "me/a", "head": "1f2e",
                                                  "tip": "x"}],
                                    "stack_base": null});
            }),
            "`tip`",
        ),
    ];
    for (bad, says) in settlements {
        restate(&world, &project, "b", "onepipeline.settlement", bad);
        refused(&[
            "node 'b'",
            "`onepipeline.settlement` is not a settlement",
            says,
        ]);
    }
    restate(
        &world,
        &project,
        "b",
        "onepipeline.settlement",
        settlement.clone(),
    );

    let at = "2026-10-11T00:00:00.000Z";
    let dispatches = [
        (json!({"branch": settlement["branch"]}), "missing field"),
        (
            json!({"branch": "", "base": stored["a"]["branch"], "opened_at": at}),
            "not one a session can name",
        ),
        (
            json!({"branch": settlement["branch"], "base": stored["a"]["branch"],
                   "opened_at": "this morning"}),
            "not an RFC 3339 instant",
        ),
        (
            json!({"branch": settlement["branch"], "base": stored["a"]["branch"],
                   "opened_at": at, "host": "builder"}),
            "unknown field",
        ),
    ];
    for (bad, says) in dispatches {
        restate(&world, &project, "b", "onepipeline.dispatch", bad);
        refused(&["node 'b'", "`onepipeline.dispatch` is not a dispatch", says]);
    }
    restate(
        &world,
        &project,
        "b",
        "onepipeline.dispatch",
        json!({"branch": settlement["branch"], "base": stored["a"]["branch"], "opened_at": at}),
    );

    let claim = json!({"run": "elsewhere", "host": "builder", "session": null, "pid": 7,
                       "claimed_at": at});
    let mut leased = claim.clone();
    leased["lease"] = json!(30);
    let mut untimed = claim.clone();
    untimed["claimed_at"] = json!("yesterday");
    let mut unnamed = claim.clone();
    unnamed["host"] = json!("");
    let mut unrun = claim.clone();
    unrun["run"] = json!("else\nwhere");
    let mut unsessioned = claim.clone();
    unsessioned["session"] = json!(17);
    let mut unacknowledged = claim.clone();
    unacknowledged["acknowledged"] = json!({"run": "older"});
    let mut untimely = claim.clone();
    untimely["acknowledged"] = json!({"run": "older", "host": "builder", "at": "later"});
    let mut unshaped = claim.clone();
    unshaped["acknowledged"] = json!("yes");
    let mut overlong = claim.clone();
    overlong["acknowledged"] = json!({"run": "older", "host": "builder", "at": at, "pid": 9});
    let mut nameless = claim.clone();
    nameless["acknowledged"] = json!({"run": "", "host": "builder", "at": at});
    let mut instant = claim.clone();
    instant["lease"] = json!({"interval_seconds": 0, "cancel_grace_seconds": 1});
    let mut endless = claim.clone();
    endless["lease"] = json!({"interval_seconds": 86_401, "cancel_grace_seconds": 1});
    let mut graceless = claim.clone();
    graceless["lease"] = json!({"interval_seconds": 5, "cancel_grace_seconds": 0});
    let mut padded = claim.clone();
    padded["lease"] = json!({"interval_seconds": 5, "cancel_grace_seconds": 1, "slack": 9});
    for (fields, says) in [
        (
            json!({"record_version": 2, "released": false, "acknowledged": {"new_shape": true}}),
            "update onepipeline",
        ),
        (
            json!({"record_version": 2, "released": false}),
            "update onepipeline",
        ),
        (json!({"record_version": 1}), "without `released`"),
        (json!({"released": true}), "without `record_version`"),
        (
            json!({"record_version": 1, "released": "yes"}),
            "not true or false",
        ),
        (
            json!({"record_version": "1", "released": false}),
            "not a whole number",
        ),
    ] {
        let mut bad = claim.clone();
        bad.as_object_mut()
            .expect("claim")
            .extend(fields.as_object().expect("fields").clone());
        let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned())
            .expect("key");
        let id: onetaskgraph_core::GlobalId = project.parse().expect("project");
        world
            .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &bad).await })
            .expect("write claim");
        for takeover in [false, true] {
            let mut args = vec!["start", project.as_str(), "--attach"];
            if takeover {
                args.push("--take-over");
            }
            let output = world.run_from(&world.project, &args);
            output.exited(2);
            assert!(output.stderr.contains(says), "{}", output.stderr);
            assert!(!world.run_file(&format!("{run}-2"), "launch.json").exists());
        }
    }
    let claims = [
        (json!({"run": "elsewhere"}), "missing field"),
        (unnamed, "`host`"),
        (unrun, "`run`"),
        (unsessioned, "invalid type"),
        (json!("elsewhere"), "not a mapping"),
        (leased, "its `lease` is 30, not a mapping"),
        (instant, "expected a nonzero"),
        (endless, "a 86401s interval"),
        (graceless, "expected a nonzero"),
        (padded, "its `lease` carries `slack`"),
        (untimed, "not an RFC 3339 instant"),
        (unacknowledged, "its `acknowledged`: missing field"),
        (untimely, "not a run, a host and an instant"),
        (unshaped, "its `acknowledged`: invalid type"),
        (overlong, "its `acknowledged`: unknown field"),
        (nameless, "not a run, a host and an instant"),
    ];
    for (bad, says) in claims {
        let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned())
            .expect("a key");
        let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
        world
            .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &bad).await })
            .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
        refused(&["`onepipeline.driver` is not a claim", says]);
    }
    let invalid_takeover = world.run_from(
        &world.project,
        &["start", &project, "--detach", "--take-over"],
    );
    invalid_takeover.exited(2);
    assert!(
        invalid_takeover.stderr.contains("is not a claim"),
        "{}",
        invalid_takeover.stderr
    );
    assert!(!world.run_file(&format!("{run}-2"), "launch.json").exists());
}

/// The branch a node is pinned to is the latest the store knows it worked on: a dispatch the
/// store still holds opened after the settlement beside it, so its branch wins over the
/// settlement's — and a branch the plan authored on the task wins over both.
#[test]
fn a_dispatchs_branch_wins_over_a_settlements_and_an_authored_branch_over_both() {
    let run = "precedence";
    let (world, project, stored) = a_failed_draft("continue-precedence", run);
    // The branch a failed node preserved is projected as its plan's own `branch`; taken off,
    // what is left to pin it is the store's own record of where it worked.
    restate(&world, &project, "b", "onepipeline.branch", Value::Null);
    restate(
        &world,
        &project,
        "b",
        "onepipeline.dispatch",
        json!({"branch": "me/precedence/b-again", "base": stored["a"]["branch"],
               "opened_at": "2026-10-11T00:00:00.000Z"}),
    );
    world.script("gh.checks.2", GREEN);
    remove_the_runs_root(&world);
    let cold = world.on_host("host-b");
    launch(&cold, run, &project, &[])
        .exited(0)
        .err_has(&format!(
            "onepipeline: launch '{run}' continues 1 settled node from the store and pins 1 node \
         to the branch it left: 'b' on me/precedence/b-again\n"
        ));
    assert_eq!(
        sessions_opened(&cold, run),
        vec!["me/precedence/b-again".to_owned()],
        "b was not dispatched on the branch its dispatch named"
    );

    // Back as it was, a dispatch beside the settlement again, and a branch the plan authored.
    restate(
        &world,
        &project,
        "b",
        "onepipeline.settlement",
        stored["b"].clone(),
    );
    restate(
        &world,
        &project,
        "b",
        "onepipeline.dispatch",
        json!({"branch": "me/precedence/b-again", "base": stored["a"]["branch"],
               "opened_at": "2026-10-11T00:00:00.000Z"}),
    );
    restate(
        &world,
        &project,
        "b",
        "onepipeline.branch",
        json!("me/precedence/authored"),
    );
    let again = format!("{run}-2");
    let colder = world.on_host("host-c");
    // The plan's own branch is the plan's, so the launch names no pin of its own.
    launch(&colder, run, &project, &[])
        .exited(0)
        .err_has(&format!(
            "onepipeline: launch '{run}' continues 1 settled node from the store\n"
        ));
    assert_eq!(
        sessions_opened(&colder, run),
        vec!["me/precedence/authored".to_owned()],
        "b was not dispatched on the branch the plan authored"
    );
    assert!(!colder.run_file(&again, "launch.json").exists());
    drop(colder);
    drop(cold);
}

/// A claim read the store does not answer is given up on at its deadline rather than holding
/// the driver, and says why on its log — and holds nothing else: an adoption whose first
/// read is held goes on driving once it has given up on it, and reads the claim no more.
#[test]
fn an_adoption_whose_claim_read_is_not_answered_goes_on_driving() {
    let world = World::new("claim-read-deadline")
        .through_scripted_source()
        .with_env(CLAIM_INTERVAL_ENV, "30");
    world.script("work.wait", "hold");
    let project = launch_detached(&world, "deadline", vec![agent("work", &[])]);
    until_claimed_by(&world, &project, "deadline");
    world.run(&["stop", "deadline"]).exited(0);
    let held = world.store_holds("get_project");
    let since = std::time::Instant::now();
    world.run(&["adopt", "deadline", "--detach"]).exited(0);
    let read = held.arrived();
    world.until_run_file_holds("deadline", "driver.log", &claim_read_unanswered());
    assert!(
        since.elapsed() >= shipped_scaled(20),
        "the read was given up on {:?} after the adoption began, inside its deadline",
        since.elapsed()
    );
    world.until_run_file_holds("deadline", "driver.log", "it goes on driving");
    world.until(
        "the adoption to dispatch past its unanswered read",
        |world| world.events_of("deadline", "node-dispatched").len() == 2,
    );
    assert!(
        since.elapsed() < std::time::Duration::from_secs(30),
        "the adoption dispatched {:?} after it began, waiting for a read",
        since.elapsed()
    );
    let asked = world.store_asked("get_project");
    world.store_stops_holding("get_project");
    read.release();
    until_claimed_by(&world, &project, "deadline");
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(
        world.store_asked("get_project"),
        asked,
        "the adoption read its claim again"
    );
    world.release("work.go");
    world.until("the adopted run to settle", |world| {
        world.run_file("deadline", "result.json").is_file()
    });
}

/// A closeout whose projection is still in flight when its window ends — the store slow to
/// answer the claim's release — does not leave the claim standing: the driver releases it
/// itself, the same read and the same write, before it lets go of the run.
///
/// Two commands read the claim and then write it once the window has ended: the closeout's
/// retry of its held write, and the driver's own release. Whichever read follows the other's
/// write landing finds the claim no longer this run's and writes nothing, so the journey lets
/// one read through at a time and tells the writes apart by the `deadline:claim-write` that
/// only the driver's release schedules: the retry's is kept held, so the claim is released by
/// the driver's write and no other, whichever command the host ran first.
#[test]
fn a_closeout_still_releasing_when_its_window_ends_releases_the_claim_itself() {
    let world = World::new("claim-slow-closeout")
        .on_journey_clock_with_backstops()
        .through_scripted_source();
    world.script("work.wait", "hold");
    let project = launch_detached(&world, "slowclose", vec![agent("work", &[])]);
    until_claimed_by(&world, &project, "slowclose");
    let writes = world.store_holds("set_project_metadata");
    world.release("work.go");
    // The closeout's own release, held past its window: the window the driver scheduled,
    // passed on the journey's clock.
    let projection = writes.arrived();
    let reads = world.store_holds("get_project");
    past_the_closeout_and_its_held_write(&world);
    let clock = world.clock();
    let mut retried = Vec::new();
    loop {
        // Each command's read is let through alone, so the write that follows it is that
        // command's.
        reads
            .arrived_within_a_step(&world, "the next read of the claim")
            .release();
        let write = writes.arrived_within_a_step(&world, "the write after that read");
        if clock.waits_for("deadline:claim-write").is_empty() {
            retried.push(write);
        } else {
            // The driver's: let through.
            write.release();
            break;
        }
    }
    // Landed before the clock moves, since moving it past the retry's deadline moves it past
    // the driver's write's too.
    world.until("the driver's release to land", |world| {
        let_go(&stored_claim(world, &project))
    });
    // The closeout's retries, where one wrote before the driver did, are held past the
    // driver's release and given up on at their deadline, moved to on the journey's clock.
    if !retried.is_empty() {
        let deadline = clock.last_for("deadline:store-call");
        clock.advance_to(deadline.due_ms());
    }
    world.until("the run to settle", |world| {
        world.run_file("slowclose", "result.json").is_file()
    });
    drop(retried);
    assert!(
        let_go(&stored_claim(&world, &project)),
        "the run let go with its claim standing again"
    );
    world.store_stops_holding("get_project");
    world.store_stops_holding("set_project_metadata");
    projection.release();
}

/// A superseded driver whose withheld node's branch nobody has published yet puts that branch
/// on the origin, and its settlement says so — the work is there for the run that took the
/// project over, and no change request was opened for it.
#[test]
fn a_withheld_publication_puts_its_branch_on_the_origin_when_nothing_else_has() {
    let world = patient_world("superseded-kept");
    world.script("l.work", "l's change\n");
    let l = world.rendezvous("l");
    let project = launch_detached(&world, "kept", vec![lifecycle("l", &[])]);
    let mine = l.arrived();
    until_claimed_by(&world, &project, "kept");
    world.until("l's dispatch to reach the board", |world| {
        item_metadata(world, &project, "l")
            .get("onepipeline.dispatch")
            .is_some()
    });
    let branch = item_metadata(&world, &project, "l")["onepipeline.dispatch"]["branch"]
        .as_str()
        .expect("l's branch")
        .to_owned();
    let successor = world.on_host("host-b");
    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&world, &project, "host-b");
    // l finishes, and the read before its publication finds the takeover.
    mine.release();
    world.until("the first driver to notice the takeover", |world| {
        !world.events_of("kept", "driver-superseded").is_empty()
    });
    world.until("the superseded driver to end", |world| {
        world.run_file("kept", "result.json").is_file()
    });
    let withheld = settled(&world, "kept", "l");
    assert_eq!(withheld["status"], "cancelled", "{withheld}");
    assert_eq!(withheld["remote"], "pushed", "{withheld}");
    let detail = withheld["detail"].as_str().unwrap_or_default();
    assert!(
        detail.starts_with("not published")
            && detail.contains(&format!("kept on {branch} (pushed)")),
        "{withheld}"
    );
    let origin = world.root.join("origin.git");
    let on_origin = crate::harness::git(&world, &origin, &["rev-parse", &branch]);
    assert_eq!(
        on_origin.trim(),
        withheld["head"].as_str().expect("a head"),
        "the origin does not hold the withheld work"
    );
    assert!(
        changes_from(&world, &branch).is_empty(),
        "a change request was opened"
    );
    // The successor, which started nothing until the first driver had let go, continues
    // `l` from that branch; its own dispatch stays held, publishing nothing here.
    launched_over(taking);
    let theirs = l.arrived();
    successor.until("the successor's session to reach its record", |world| {
        !sessions_opened(world, "kept").is_empty()
    });
    assert_eq!(sessions_opened(&successor, "kept"), vec![branch.clone()]);
    successor.run(&["stop", "kept", "--force"]).exited(0);
    drop(theirs);
    drop(successor);
}

/// A claim the closeout's projection and the driver's own release both fail to land in time
/// is left standing, and the driver says so — the next launch elsewhere is refused over it
/// until it is taken over — rather than the run hanging on its store.
#[test]
fn a_claim_neither_release_can_land_is_left_standing_and_said() {
    let world = World::new("claim-unreleased")
        .on_journey_clock_with_backstops()
        .through_scripted_source();
    world.script("work.wait", "hold");
    let project = launch_detached(&world, "unreleased", vec![agent("work", &[])]);
    let claim = until_claimed_by(&world, &project, "unreleased");
    let writes = world.store_holds("set_project_metadata");
    world.release("work.go");
    let projection = writes.arrived();
    // The closeout's window passes, and the driver's own release is held past its deadline:
    // each the bound the driver scheduled, passed on the journey's clock.
    let clock = world.clock();
    past_the_closeout_and_its_held_write(&world);
    let release = writes.arrived();
    let deadline = clock.pass(&["deadline:claim-write"]);
    assert_eq!(
        deadline.ms,
        u64::try_from(shipped_scaled(20).as_millis()).expect("a deadline"),
        "{deadline:?}"
    );
    world.until("the run to settle", |world| {
        world.run_file("unreleased", "result.json").is_file()
    });
    world.until_run_file_holds("unreleased", "driver.log", "could not release its claim on");
    assert_eq!(stored_claim(&world, &project), claim, "the claim moved");
    world.store_stops_holding("set_project_metadata");
    drop(release);
    drop(projection);
}

/// A closeout releasing a claim that is no longer on the store — somebody cleared it — still
/// projects the run's ending, and writes no claim; one finding a claim that is not one leaves
/// it as it stands and writes nothing to the project at all, since it cannot tell whose it is.
#[test]
fn a_closeout_over_a_cleared_or_mangled_claim_writes_no_claim_of_its_own() {
    let world = World::new("claim-cleared-or-mangled");
    let set_claim = |project: &str, value: Value| {
        let key = onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned())
            .expect("a key");
        let id: onetaskgraph_core::GlobalId = project.parse().expect("a qualified project");
        world
            .store_call(
                |engine| async move { engine.set_project_metadata(&id, &key, &value).await },
            )
            .unwrap_or_else(|why| panic!("the store refused the write: {why}"));
    };
    let statuses = |project: &str| -> Vec<Value> {
        world
            .store_tasks(project)
            .iter()
            .map(|task| task["item"]["status"]["name"].clone())
            .collect()
    };

    world.script("cleared.wait", "hold");
    let cleared = launch_detached(&world, "cleared", vec![agent("cleared", &[])]);
    until_claimed_by(&world, &cleared, "cleared");
    set_claim(&cleared, Value::Null);
    world.release("cleared.go");
    world.until("the run to settle", |world| {
        world.run_file("cleared", "result.json").is_file()
    });
    world.until("the closeout to reach the board", |_| {
        statuses(&cleared) == vec![json!("done")]
    });
    world.until("the cleared claim closeout to finish", |world| {
        !world.events_of("cleared", "driver-exited").is_empty()
    });
    assert_eq!(
        stored_claim(&world, &cleared),
        Value::Null,
        "the externally cleared claim stays unowned"
    );

    world.script("mangled.wait", "hold");
    let mangled = launch_detached(&world, "mangled", vec![agent("mangled", &[])]);
    until_claimed_by(&world, &mangled, "mangled");
    let stranger = json!({"run": "mangled", "host": "", "session": null, "pid": 7,
                          "claimed_at": "2026-10-11T00:00:00.000Z"});
    set_claim(&mangled, stranger.clone());
    world.release("mangled.go");
    world.until("the run to settle", |world| {
        world.run_file("mangled", "result.json").is_file()
    });
    let projections =
        std::fs::read_to_string(world.run_file("mangled", "writeback-projections.jsonl"))
            .expect("the run recorded its projections");
    let closeout: Value =
        serde_json::from_str(projections.lines().last().expect("a line")).expect("a record");
    assert_eq!(closeout["items"], json!([]), "{closeout}");
    assert_eq!(closeout["calls"], json!({"project-show": 1}), "{closeout}");
    assert_eq!(
        stored_claim(&world, &mangled),
        stranger,
        "the claim was touched"
    );
}

/// An adoption reads the claim on its first pass, before it claims anything: a run adopted
/// on this host after another host took its project over supersedes at once — it projects nothing onto the
/// store, dispatches nothing, journals `driver-superseded` naming the successor's claim, and
/// lets go with that claim on the store as it was.
#[test]
fn an_adoption_after_a_takeover_supersedes_before_it_projects_or_dispatches() {
    // The terms its claim states are the ones the takeover waits out.
    let world = World::new("adopt-superseded")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    world.script("work.wait", "hold");
    let project = world.plan(
        "adopted",
        &plan_of(
            "adopted",
            vec![agent("work", &[]), agent("after", &["work"])],
        ),
    );
    ran_within(
        &world,
        &world.project,
        &["start", &project, "--detach"],
        crate::harness::ONE_STEP,
    )
    .exited(0);
    let claim = until_claimed_by(&world, &project, "adopted");
    // Its driver ended and its claim kept, so the run is adoptable.
    let shutdown = ran_within(
        &world,
        &world.project,
        &["shutdown", "adopted", "--grace", "1"],
        crate::harness::ONE_STEP,
    );
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    assert_eq!(stored_claim(&world, &project), claim);

    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    ran_within(
        &successor,
        &successor.project,
        &["start", &project, "--detach", "--take-over"],
        takeover_wait(1) + crate::harness::ONE_STEP,
    )
    .exited(0);
    // The successor's driver's own claim, which replaced the one its takeover waited under.
    let driving = successor.run_json("adopted", "launch.json")["pid"].clone();
    world.until(
        "the successor's driver's claim to reach the store",
        |world| {
            let claim = stored_claim(world, &project);
            claim["host"] == "host-b" && claim["pid"] == driving
        },
    );
    let claimed = stored_claim(&world, &project);

    let projections = || {
        std::fs::read_to_string(world.run_file("adopted", "writeback-projections.jsonl"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let projected = projections();
    let dispatched = world.events_of("adopted", "node-dispatched").len();
    let exited = world.events_of("adopted", "driver-exited").len();
    ran_within(
        &world,
        &world.project,
        &["adopt", "adopted", "--detach"],
        crate::harness::ONE_STEP,
    )
    .exited(0);
    world.until("the adopting driver to let go", |world| {
        world.events_of("adopted", "driver-exited").len() > exited
    });

    let superseded = world.events_of("adopted", "driver-superseded");
    assert_eq!(superseded.len(), 1, "{superseded:?}");
    assert_eq!(superseded[0]["payload"]["by"], claimed);
    assert_eq!(
        world.events_of("adopted", "node-dispatched").len(),
        dispatched,
        "the superseded adoption dispatched"
    );
    assert_eq!(
        projections(),
        projected,
        "the superseded adoption projected onto the store"
    );
    assert_eq!(
        stored_claim(&world, &project),
        claimed,
        "the superseded adoption moved the successor's claim"
    );

    world.release("work.go");
    successor.until("the successor to settle", |successor| {
        successor.run_file("adopted", "result.json").is_file()
    });
    drop(successor);
}

/// A host shutdown that reads its run's dispatches while the driver is admitting one — so it
/// names none, asks none to stop and waits for none — and ends the driver once that dispatch
/// has started leaves nothing a takeover waits on past its wait: the takeover starts once the
/// wait has passed, saying the driver it displaced has nothing under way, and the run it
/// starts carries the node through.
///
/// Held rather than raced: the driver at the moment it would start the node, and the
/// shutdown once it has listed what it ends, so the shutdown's reading and the dispatch's
/// start fall on the same sides of each other on any host.
#[test]
fn a_takeover_after_a_shutdown_that_missed_a_dispatch_being_admitted_starts_once_its_wait_has_passed(
) {
    let world = World::new("shutdown-mid-admission")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    world.script("work.wait", "hold");
    let run = "admitting";
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    // llmlint: ignore-block[tests_mirror_real_usage] which side of the shutdown's reading the
    // dispatch starts on is the property, and no user-facing input can place it. The failpoints
    // only order the real binaries; the launch, the shutdown, the takeover and every outcome
    // asserted are the binaries' own.
    let begins = crate::harness::Rendezvous::failpoint();
    let listed = crate::harness::Rendezvous::failpoint();
    // The gates go on these two commands alone, so the run that takes over meets neither.
    let mut start = world.cmd(&["start", &project, "--detach"]);
    start
        .current_dir(&world.project)
        .env(BEGIN_GATE, begins.address())
        .env(BEGIN_NODE, "work");
    world
        .run_on_within(start, "start --detach", crate::harness::ONE_STEP)
        .exited(0);
    let admitting = begins.arrived_within("the driver to come to start 'work'", || world.dump());
    let claim = until_claimed_by(&world, &project, run);
    let mut shutdown = world.cmd(&["shutdown", run, "--grace", "1"]);
    shutdown.env("ONEPIPELINE_TEST_STOP_LISTED_GATE", listed.address());
    let shut = std::thread::scope(|scope| {
        let shutting =
            scope.spawn(|| world.run_on_within(shutdown, "shutdown", crate::harness::ONE_STEP));
        // Its dispatches read — none yet — and its driver listed, before anything is signalled.
        let at_the_listing = listed.arrived_within("the shutdown to list what it ends", || {
            format!(
                "the shutdown had {}returned; the runs root held:\n{}",
                if shutting.is_finished() { "" } else { "not " },
                world.dump()
            )
        });
        admitting.release();
        // Registered as well as journalled, so the shutdown, reading the registry
        // again once its driver is gone, finds it there on any host.
        world.until("the dispatch the driver was admitting to start", |world| {
            !world.events_of(run, "node-dispatched").is_empty()
                && !world.dispatch_records(run).is_empty()
        });
        // Only the first listing is held: the one the shutdown makes to end that
        // dispatch once its driver is gone finds nothing listening and goes on.
        // Closed before the release, so no later listing can reach it first.
        drop(listed);
        at_the_listing.release();
        shutting.join().expect("the shutdown returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    assert!([0, 2].contains(&shut.code), "{}", shut.stderr);
    let recorded = world.events_of(run, "host-shutdown");
    assert_eq!(
        recorded
            .iter()
            .map(|shutdown| shutdown["payload"]["dispatches"].clone())
            .collect::<Vec<_>>(),
        vec![json!(0)],
        "the shutdown was to have read the run before its dispatch started: {recorded:?}"
    );
    assert_eq!(stored_claim(&world, &project), claim, "the shutdown let go");

    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let since = std::time::Instant::now();
    let took = ran_within(
        &successor,
        &successor.project,
        &["start", &project, "--detach", "--take-over"],
        takeover_wait(1) + crate::harness::ONE_STEP,
    );
    took.exited(0);
    let said = &took.stderr;
    assert!(
        since.elapsed() >= takeover_wait(1),
        "the takeover started {:?} after it launched, inside the wait",
        since.elapsed()
    );
    assert!(
        said.contains(&format!(
            "run '{run}' on host '{}' has not acknowledged in {}s",
            claim["host"].as_str().expect("a host"),
            takeover_wait(1).as_secs()
        )) && said.contains("none of its publications is under way"),
        "{said}"
    );

    world.release("work.go");
    successor.until("the run that took over to settle", |successor| {
        successor.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        successor.run_json(run, "result.json")["state"],
        "complete",
        "{}",
        successor.dump()
    );
    drop(successor);
}

/// How a journey launches the project again: as its own continuing launch, or by taking it
/// over from a driver a shutdown left claiming it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Relaunch {
    Continuing,
    TakingOver,
}

/// What became of the template the finished node was rendered from before the relaunch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Finished {
    /// Edited, so the node is no longer its template's rendering.
    Changed,
    /// Edited to ask for an answer the node's stored answers never gave, so it cannot be
    /// rendered again at all.
    Unrenderable,
}

/// [`crate::templates::task_template`] asking for one more answer, `why`, than the one every
/// task here was answered with.
fn template_asking_why() -> String {
    crate::templates::task_template("asks why").replace(
        "variables:\n",
        "variables:\n  why:\n    description: Why the task is wanted.\n    type: text\n",
    )
}

/// A project of two rendered nodes — `finished`, from the host's `follow-up`, and `open`,
/// from its `plan-task` — whose first run settles `finished` done and leaves `open`
/// unfinished. Its `finished` template then goes stale, and the project is launched again
/// by `relaunch` under the rendered-only check: the continuation starts and dispatches
/// `open` alone, since `finished` is inherited and never runs again. Every node the launch
/// could still dispatch is held to its rendering all the same — an unfinished one, a
/// `--fresh` launch's every node, and a finished node redone because its task changed.
fn a_continuation_holds_only_what_it_can_dispatch_to_its_rendering(
    name: &str,
    relaunch: Relaunch,
    finished: Finished,
) {
    use crate::templates::{
        answers, created, host, otg, project, task_template, text, verb, write,
    };
    use onepipeline::templates::{BUILT_IN, RULE_TEMPLATE_CHANGED};

    let world = World::new(name)
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let root = host(&world);
    let follow_up = root.join("follow-up.md.j2");
    let plan_task = root.join("plan-task.md.j2");
    write(&follow_up, &task_template("first"));
    write(&plan_task, &task_template("open"));
    let (project, native) = project(&world, name);
    let resolved = |template: &str| {
        verb(
            &world,
            &world.project,
            &root,
            &["resolve", template, "--json"],
        )
        .exited(0)
        .stdout
        .clone()
    };
    let (finished_id, _) = created(
        &world,
        &native,
        "finished",
        &resolved("follow-up"),
        &answers("Finish it.", &["It is finished."]),
        &[],
    );
    created(
        &world,
        &native,
        "open",
        &resolved(BUILT_IN),
        &answers("Open it.", &["It is open."]),
        &[],
    );
    let root_text = text(&root);
    let checked = |host: &World, extra: &[&str]| {
        let mut args = vec![
            "start",
            project.as_str(),
            "--require-rendered",
            "true",
            "--template-root",
            root_text.as_str(),
        ];
        args.extend_from_slice(extra);
        host.run_from(&host.project, &args)
    };
    let stale = |node: &str| format!("node '{node}': {RULE_TEMPLATE_CHANGED}");

    // The first run: `finished` settles done and `open` is left unfinished — failed, or
    // mid-dispatch under a driver a shutdown ended, whose claim a takeover has to pass.
    let run = name;
    match relaunch {
        Relaunch::Continuing => {
            world.script("open.fail", "1");
            checked(&world, &["--attach"]);
            assert!(
                world.run_file(run, "result.json").is_file(),
                "{}",
                world.dump()
            );
            world.unscript("open.fail");
            assert_eq!(settled(&world, run, "open")["status"], "failed");
        }
        Relaunch::TakingOver => {
            world.script("open.wait", "hold");
            checked(&world, &["--detach"]).exited(0);
            world.until("finished to settle and open to be dispatched", |world| {
                stored_settlements(world, &project).contains_key("finished")
                    && dispatched(world, run).contains(&"open".to_owned())
            });
            let shutdown = world.run(&["shutdown", run, "--grace", "1"]);
            assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
            assert!(
                stored_claim(&world, &project).is_object(),
                "the shutdown let go"
            );
        }
    }
    assert_eq!(settled(&world, run, "finished")["status"], "done");

    // The finished node's template goes stale, and the relaunch's host is ready.
    match finished {
        Finished::Changed => write(&follow_up, &task_template("second")),
        Finished::Unrenderable => {
            write(&follow_up, &template_asking_why());
            let mut render = world.cmd_on(
                &crate::harness::onetaskgraph_binary(),
                &[
                    "task",
                    "render",
                    &finished_id,
                    "--template-loader",
                    "-",
                    "--no-interactive",
                ],
            );
            render.current_dir(&world.project);
            let refused = world.run_with_stdin_on(render, &resolved("follow-up"));
            assert_ne!(
                refused.code, 0,
                "the stored answers still render finished:\n{}",
                refused.stdout
            );
        }
    }
    let successor = (relaunch == Relaunch::TakingOver).then(|| {
        world
            .on_host("host-b")
            .with_env(CLAIM_INTERVAL_ENV, "5")
            .with_env(crate::harness::CANCEL_GRACE_ENV, "1")
    });
    let relauncher = successor.as_ref().unwrap_or(&world);
    // The successor's runs root is its own, so it mints the run id the first run had.
    let (relaunch_flags, again) = match relaunch {
        Relaunch::Continuing => (vec!["--attach"], format!("{run}-2")),
        Relaunch::TakingOver => (vec!["--detach", "--take-over"], run.to_owned()),
    };

    // An unfinished node whose rendering is stale is still refused, by either launch, before
    // anything is taken over or minted; `--fresh`, continuing nothing, still holds every node.
    if finished == Finished::Changed {
        if relaunch == Relaunch::Continuing {
            checked(&world, &["--attach", "--fresh"])
                .exited(crate::harness::REFUSED)
                .err_has(&stale("finished"));
        }
        let claim = stored_claim(&world, &project);
        write(&plan_task, &task_template("stale"));
        checked(relauncher, &relaunch_flags)
            .exited(crate::harness::REFUSED)
            .err_has(&stale("open"));
        assert_eq!(
            stored_claim(&world, &project),
            claim,
            "a refused launch took the claim"
        );
        write(&plan_task, &task_template("open"));
    }

    // The relaunch starts, dispatches `open` alone, and continues `finished` from the store.
    checked(relauncher, &relaunch_flags).exited(0);
    if relaunch == Relaunch::TakingOver {
        world.release("open.go");
    }
    relauncher.until("the relaunch to settle", |host| {
        host.run_file(&again, "result.json").is_file()
    });
    assert_eq!(dispatched(relauncher, &again), vec!["open".to_owned()]);
    assert_eq!(
        settled(relauncher, &again, "finished")["continued"]["source"],
        "store"
    );
    assert_eq!(settled(relauncher, &again, "open")["status"], "done");

    // A finished node redone because its task changed dispatches again, so its rendering is
    // held: re-rendered, then its template edited once more.
    if finished == Finished::Changed {
        otg(
            &world,
            &[
                "task",
                "render",
                &finished_id,
                "--template-loader",
                "-",
                "--no-interactive",
            ],
            Some(&resolved("follow-up")),
        );
        write(&follow_up, &task_template("third"));
        checked(relauncher, &relaunch_flags)
            .exited(crate::harness::REFUSED)
            .err_has(&stale("finished"));
    }
}

#[test]
fn a_continuing_launch_dispatches_past_a_finished_node_whose_template_changed() {
    a_continuation_holds_only_what_it_can_dispatch_to_its_rendering(
        "continue-stale-finished",
        Relaunch::Continuing,
        Finished::Changed,
    );
}

#[test]
fn a_continuing_launch_dispatches_past_a_finished_node_its_answers_no_longer_render() {
    a_continuation_holds_only_what_it_can_dispatch_to_its_rendering(
        "continue-unrenderable-finished",
        Relaunch::Continuing,
        Finished::Unrenderable,
    );
}

#[test]
fn a_takeover_dispatches_past_a_finished_node_whose_template_changed() {
    a_continuation_holds_only_what_it_can_dispatch_to_its_rendering(
        "takeover-stale-finished",
        Relaunch::TakingOver,
        Finished::Changed,
    );
}

#[test]
fn a_takeover_dispatches_past_a_finished_node_its_answers_no_longer_render() {
    a_continuation_holds_only_what_it_can_dispatch_to_its_rendering(
        "takeover-unrenderable-finished",
        Relaunch::TakingOver,
        Finished::Unrenderable,
    );
}

/// How a live edit gave a task the text a second host then reads off the store.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LiveEdit {
    /// A `retry` restating a rendered task that failed.
    Retry,
    /// An `add` of a task no template rendered.
    Add,
}

/// A run under the rendered-only check has the task `edited` given its text by `edit`, and its
/// host is shut down while that text is being worked on. A second host takes the project over
/// under the same check and carries `edited` on with the text the edit wrote, and the task
/// still passes the check once that host has written its own settlement onto it.
fn a_takeover_carries_on_the_text_a_live_edit_wrote(name: &str, edit: LiveEdit) {
    use crate::templates::{answers, created, host, project, task_template, text, verb, write};
    use onepipeline::templates::BUILT_IN;

    const OPENING: &str = "## What\n\nDo it the corrected way.";
    let world = World::new(name)
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let root = host(&world);
    write(&root.join("plan-task.md.j2"), &task_template("host"));
    let (project, native) = project(&world, name);
    let loader = verb(
        &world,
        &world.project,
        &root,
        &["resolve", BUILT_IN, "--json"],
    )
    .exited(0)
    .stdout
    .clone();
    let rendered: &[&str] = match edit {
        LiveEdit::Retry => &["held", "edited"],
        LiveEdit::Add => &["held"],
    };
    for node in rendered {
        let answered = answers(&format!("Do {node}."), &["It is done."]);
        created(&world, &native, node, &loader, &answered, &[]);
    }
    let root_text = text(&root);
    let checked = |host: &World, command: &[&str], extra: &[&str]| {
        let mut args = command.to_vec();
        args.extend([
            project.as_str(),
            "--require-rendered",
            "true",
            "--template-root",
            root_text.as_str(),
        ]);
        args.extend_from_slice(extra);
        host.run_from(&host.project, &args)
    };

    world.script("held.wait", "hold");
    world.script("edited.fail", "1");
    checked(&world, &["start"], &["--detach"]).exited(0);
    let run = name;
    world.until("the first dispatches", |world| {
        let settled = stored_settlements(world, &project);
        dispatched(world, run).contains(&"held".to_owned())
            && (edit == LiveEdit::Add || settled.contains_key("edited"))
    });
    let head = match edit {
        LiveEdit::Retry => "edited-2",
        LiveEdit::Add => "edited",
    };
    world.unscript("edited.fail");
    world.script(&format!("{head}.wait"), "hold");
    let node = json!({"id": head, "persona": "engineer",
        "task": format!("{OPENING}\n\n## Acceptance criteria\n\n- It is corrected.\n")});
    let command = match edit {
        LiveEdit::Retry => json!({"op": "retry", "id": "edited", "node": node}),
        LiveEdit::Add => json!({"op": "add", "node": node}),
    };
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [command]}).to_string(),
        )
        .exited(0);
    let edited = |world: &World| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "edited")
    };
    world.until(
        "the edited text to be worked on and on the board",
        |world| {
            dispatched(world, run).contains(&head.to_owned())
                && edited(world).is_some_and(|task| {
                    task["item"]["status"]["category"] == "in-progress"
                        && task["item"]["content"]
                            .as_str()
                            .is_some_and(|content| content.contains(OPENING))
                })
        },
    );
    let shutdown = world.run(&["shutdown", run, "--grace", "1"]);
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    world.unscript("held.wait");
    world.unscript(&format!("{head}.wait"));

    let successor = world
        .on_host("host-b")
        .with_env(CLAIM_INTERVAL_ENV, "5")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let handed = crate::harness::dispatched_tasks(&successor, OPENING).len();
    checked(&successor, &["start"], &["--detach", "--take-over"]).exited(0);
    successor.until("the takeover to settle", |host| {
        host.run_file(run, "result.json").is_file()
    });
    assert_eq!(settled(&successor, run, "edited")["status"], "done");
    assert!(dispatched(&successor, run).contains(&"edited".to_owned()));
    assert!(
        crate::harness::dispatched_tasks(&successor, OPENING).len() > handed,
        "the second host did not hand its worker the text the edit wrote"
    );

    // The second host read that text rather than writing it, and leaves it accepted.
    successor.until("the second host's settlement to reach the board", |host| {
        stored_settlements(host, &project)
            .get("edited")
            .is_some_and(|settlement| settlement["status"] == "done")
    });
    checked(&successor, &["plan", "check"], &[]).exited(0);
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge of these two is the crate under test: a takeover runs `templates`, `taskgraph`, `driver`, `continuation` and `writeback` together, which any change under `src/` can move, and both share the two-host harness of every journey in this file.
#[test]
fn a_takeover_carries_on_a_task_whose_text_a_live_retry_changed() {
    a_takeover_carries_on_the_text_a_live_edit_wrote("edited-by-retry", LiveEdit::Retry);
}

#[test]
fn a_takeover_carries_on_a_task_a_live_add_created() {
    a_takeover_carries_on_the_text_a_live_edit_wrote("edited-by-add", LiveEdit::Add);
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Ownership identities are printable text; session strings and RFC 3339
/// offsets survive the store boundary without being treated as git references.
#[test]
fn a_legacy_claim_reports_printable_names_and_the_exact_takeover_command() {
    let world = World::new("claim-printable");
    let project = author(&world, "printable", vec![agent("x", &[])]);
    let claim = json!({
        "run": "run with spaces", "host": "old host", "session": "session with spaces",
        "pid": 7, "claimed_at": "2026-12-16T01:00:00+01:00",
        "acknowledged": {"run": "previous run", "host": "older host", "at": "2026-12-16T01:00:00.123456789+01:00"}
    });
    let key =
        onetaskgraph_plugin_api::MetadataKey::new("onepipeline.driver".to_owned()).expect("key");
    let id: onetaskgraph_core::GlobalId = project.parse().expect("project");
    world
        .store_call(|engine| async move { engine.set_project_metadata(&id, &key, &claim).await })
        .expect("claim");
    let config = world.root.join("launch with ' quote.json");
    std::fs::write(&config, json!({"schema_version": 14}).to_string()).expect("launch config");
    let config = config.display().to_string();
    let output = world.run_from(
        &world.project,
        &["start", &project, "--detach", "--launch-config", &config],
    );
    output.exited(2);
    for expected in [
        "old host",
        "run with spaces",
        "2026-12-16T01:00:00+01:00",
        &format!(
            " start {project} --detach --launch-config '{}' --take-over",
            config.replace('\'', "'\\''")
        ),
    ] {
        assert!(output.stderr.contains(expected), "{}", output.stderr);
    }
    assert!(!world.run_file("printable", "launch.json").exists());
}

#[test]
fn abrupt_worker_loss_continues_origin_commits_without_repeating_finished_work() {
    cold_worker_loss("cold-origin-commits", true, "change-open");
}

#[test]
fn abrupt_worker_loss_restarts_an_absent_origin_branch_with_transcript_guidance() {
    cold_worker_loss("cold-origin-absent", false, "change-open");
}

#[test]
fn abrupt_worker_loss_continues_under_local_direct_with_origin() {
    cold_worker_loss("cold-direct", true, "local-direct");
}

#[test]
fn a_takeover_continues_local_commits_ahead_of_origin_without_overwriting_them() {
    cold_worker_loss("local-ahead", true, "change-open");
}

#[test]
fn a_takeover_fast_forwards_a_stale_local_branch() {
    cold_worker_loss("local-behind", true, "change-open");
}

#[test]
fn a_takeover_keeps_both_diverged_tips_and_holds_only_that_task() {
    cold_worker_loss("local-diverged", true, "change-open");
}

#[test]
fn a_takeover_preserves_a_checked_out_stale_branch_and_leaves_it_undecided() {
    cold_worker_loss("local-checked-out", true, "change-open");
}

#[test]
fn an_unsupported_host_leaves_only_its_task_undecided_without_a_github_lookup() {
    cold_worker_loss("unsupported-host", true, "change-open");
}

fn cold_worker_loss(name: &str, saved: bool, policy: &str) {
    let world = takeover_world(name, 1);
    rules(&world, policy, "none", None);
    world.script("finished.work", "already delivered work\n");
    world.script("x.work", "x's delivered work\n");
    let gate = world.rendezvous("x");
    let run = "cold-worker";
    let mut never = lifecycle("never", &["x"]);
    never["branch"] = json!("me/never-started");
    let project = author(
        &world,
        run,
        vec![
            lifecycle("finished", &[]),
            lifecycle("x", &["finished"]),
            never,
        ],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let turn = gate.arrived();
    let holder = world
        .on_onevcs(|| onevcs::session_holders("service").expect("holders"))
        .into_iter()
        .find(|held| held.worktree.is_dir())
        .expect("worker checkout");
    std::fs::write(holder.worktree.join("earlier-work"), "committed on host A")
        .expect("worker work");
    crate::harness::git(&world, &holder.worktree, &["add", "earlier-work"]);
    crate::harness::git(
        &world,
        &holder.worktree,
        &["commit", "-m", "feat: earlier worker work"],
    );
    let head = crate::harness::git(&world, &holder.worktree, &["rev-parse", "HEAD"]);
    if saved {
        crate::harness::git(
            &world,
            &holder.worktree,
            &["push", "origin", &holder.branch],
        );
    }
    world.until("the in-flight dispatch to be projected", |world| {
        item_metadata(world, &project, "x")
            .get("onepipeline.dispatch")
            .is_some()
    });
    let old_host = stored_claim(&world, &project)["host"]
        .as_str()
        .expect("host")
        .to_owned();
    crate::harness::end_driver(&world, run);
    crate::harness::end_process(turn.pid);
    drop(turn);
    let cold = if name == "unsupported-host" {
        world.on_host_with_identity("host-b", "https://gitlab.com/owner/service.git")
    } else {
        world.on_host("host-b")
    };
    let local = cold
        .on_onevcs(|| onevcs::resolve_repository(&onevcs::Providers::real(), "service"))
        .expect("cold registered repository")
        .publication_checkout;
    let mut local_head = None;
    if matches!(
        name,
        "local-ahead" | "local-behind" | "local-diverged" | "local-checked-out"
    ) {
        let start = if name == "local-ahead" {
            head.trim()
        } else {
            "origin/main"
        };
        crate::harness::git(&cold, &local, &["branch", &holder.branch, start]);
        if name == "local-checked-out" {
            crate::harness::git(&cold, &local, &["checkout", &holder.branch]);
            local_head = Some(crate::harness::git(&cold, &local, &["rev-parse", "HEAD"]));
        } else if name != "local-behind" {
            crate::harness::git(&cold, &local, &["checkout", &holder.branch]);
            std::fs::write(local.join("local-only.txt"), "preserved local commits")
                .expect("local work");
            crate::harness::git(&cold, &local, &["add", "local-only.txt"]);
            crate::harness::git(
                &cold,
                &local,
                &["commit", "-m", "fix: preserve returning host work"],
            );
            local_head = Some(crate::harness::git(&cold, &local, &["rev-parse", "HEAD"]));
            crate::harness::git(&cold, &local, &["checkout", "main"]);
        }
    }
    assert!(!cold.run_file(run, "launch.json").exists());
    let output = cold.run_from(
        &cold.project,
        &["start", &project, "--detach", "--take-over"],
    );
    output.exited(0);
    if name == "unsupported-host" {
        assert!(
            output.stderr.contains("cannot ask its host")
                && output.stderr.contains("gitlab.com/owner/service"),
            "{}",
            output.stderr
        );
        assert!(dispatched(&cold, run).is_empty());
        assert!(
            !world
                .invocations()
                .iter()
                .any(|call| call["tool"] == "gh"
                    && call["args"].to_string().contains("state=closed")),
            "unsupported host was routed to GitHub"
        );
        return;
    }
    if matches!(name, "local-diverged" | "local-checked-out") {
        assert!(
            output.stderr.contains(if name == "local-diverged" {
                "diverges from origin"
            } else {
                "checked out"
            }) && output
                .stderr
                .contains(&crate::harness::plain(&local).display().to_string()),
            "{}",
            output.stderr
        );
        assert!(
            !output.stderr.contains(r"\\?\"),
            "a recovery diagnostic printed a verbatim path: {}",
            output.stderr
        );
        assert_eq!(
            crate::harness::git(&cold, &local, &["rev-parse", &holder.branch]),
            local_head.expect("local tip")
        );
        assert_eq!(
            crate::harness::git(
                &cold,
                &local,
                &["rev-parse", &format!("origin/{}", holder.branch)]
            ),
            head
        );
        assert!(dispatched(&cold, run).is_empty());
        assert_eq!(settled(&cold, run, "x")["outcome"], "origin-unanswered");
        return;
    }
    let resumed = gate.arrived_within_a_step(&cold, "the cold worker");
    let continued = cold
        .on_onevcs(|| onevcs::session_holders("service").expect("holders"))
        .into_iter()
        .find(|held| held.worktree.is_dir())
        .expect("cold checkout");
    assert_eq!(continued.worktree.join("earlier-work").exists(), saved);
    if saved {
        assert_eq!(
            crate::harness::git(&cold, &continued.worktree, &["rev-parse", "HEAD"]),
            local_head.unwrap_or(head)
        );
        assert!(
            !output.stderr.contains("restarting task 'x'"),
            "{}",
            output.stderr
        );
    } else {
        for text in ["restarting task 'x'", "task base", &old_host, "transcript"] {
            assert!(output.stderr.contains(text), "{}", output.stderr);
            cold.run(&["status", run]).out_has(text);
        }
    }
    resumed.release();
    cold.until("the cold run to finish", |world| {
        world.run_file(run, "result.json").exists()
    });
    assert_eq!(
        dispatched(&cold, run),
        vec!["x".to_owned(), "never".to_owned()]
    );
    assert_eq!(
        created_from(&world).len(),
        2 * usize::from(policy == "change-open")
    );
    let lookups: Vec<_> = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh" && call["args"].to_string().contains("state=closed"))
        .collect();
    assert_eq!(
        lookups.len(),
        1,
        "only the interrupted task needs a merged lookup: {lookups:?}"
    );
    assert!(
        lookups[0]["args"].to_string().contains("cold-worker%2Fx"),
        "{lookups:?}"
    );
    one_change_request_per_branch(&world);
}

#[test]
fn a_cold_takeover_adopts_an_open_delivery_after_the_publishing_driver_is_killed() {
    accepted_origin_delivery("cold-open-delivery", false, false, false);
}

#[test]
fn a_cold_takeover_verifies_the_known_url_before_a_deleted_merged_branch() {
    accepted_origin_delivery("cold-known-merge", true, true, true);
}

#[test]
fn a_cold_takeover_adopts_a_merged_deleted_branch_with_no_projected_url() {
    accepted_origin_delivery("cold-deleted-merge", true, true, false);
}

#[test]
fn a_cold_takeover_recognizes_a_surviving_squash_merge_from_base_history() {
    accepted_origin_delivery("cold-surviving-squash", true, false, false);
}

#[test]
fn a_cold_takeover_adopts_squash_history_without_a_host_lookup() {
    accepted_origin_delivery("cold-trailer-squash", true, false, false);
}

#[test]
fn a_cold_takeover_keeps_extra_commits_after_history_proves_partial_landing() {
    accepted_origin_delivery("cold-trailer-extra", true, false, false);
}

#[test]
fn a_cold_takeover_keeps_extra_commits_after_an_accepted_squash_merge() {
    accepted_origin_delivery("cold-squash-extra", true, false, false);
}

#[test]
fn an_unanswered_takeover_lookup_holds_only_that_task_without_duplicate_delivery() {
    accepted_origin_delivery("cold-unanswered-merge", true, true, false);
}

#[test]
fn ambiguous_merged_changes_hold_only_that_task_without_duplicate_delivery() {
    accepted_origin_delivery("cold-ambiguous-merge", true, true, false);
}

#[test]
fn a_known_open_change_is_adopted_before_any_branch_lookup() {
    accepted_origin_delivery("cold-known-open", false, false, true);
}

#[test]
fn a_closed_known_change_keeps_only_its_task_undecided() {
    accepted_origin_delivery("cold-closed-known", false, false, true);
}

#[test]
fn invalid_or_unrelated_merge_evidence_never_authorizes_another_delivery() {
    for name in [
        "cold-missing-evidence",
        "cold-inconsistent-evidence",
        "cold-merge-outside-base",
        "cold-head-outside-branch",
    ] {
        accepted_origin_delivery(name, true, name != "cold-head-outside-branch", false);
    }
}

#[test]
fn ambiguous_open_changes_keep_only_their_task_undecided() {
    accepted_origin_delivery("cold-ambiguous-open", false, false, false);
}

#[test]
fn a_takeover_leaves_an_open_change_for_review_where_approval_is_required() {
    interrupted_draft("cold-approval-required", Found::AwaitingApproval);
}

#[test]
fn a_takeover_leaves_an_open_change_for_review_where_the_policy_leaves_it_open() {
    accepted_origin_delivery("cold-policy-open", false, false, true);
}

#[test]
fn a_takeover_leaves_an_open_change_for_review_where_its_task_narrows_the_policy() {
    accepted_origin_delivery("cold-task-narrowed", false, false, false);
}

#[test]
fn a_takeover_leaves_an_open_change_for_review_where_its_task_declares_a_draft() {
    accepted_origin_delivery("cold-task-draft", false, false, false);
}

#[test]
fn a_takeover_lands_the_open_draft_of_a_self_merging_repository() {
    interrupted_draft("cold-self-merging", Found::ByBranch);
}

/// The store names the change request but the new host has no local branch yet: the known
/// URL must still continue the branch that change is from.
#[test]
fn a_takeover_lands_a_known_open_draft_of_a_self_merging_repository() {
    interrupted_draft("cold-self-merging-known", Found::ByUrl);
}

#[test]
fn a_takeover_holds_a_self_merging_task_whose_known_change_is_from_another_branch() {
    interrupted_draft("cold-self-merging-other", Found::FromAnotherBranch);
}

#[test]
fn a_takeover_holds_an_interrupted_publication_whose_policy_now_opens_no_change() {
    interrupted_draft("cold-self-merging-direct", Found::UnderLocalDirect);
}

#[test]
fn a_takeover_lands_a_task_with_an_open_change_where_its_policy_now_lands_directly() {
    interrupted_draft("cold-now-direct", Found::ByUrlUnderLocalDirect);
}

/// What the next host finds the open change request by, or the policy it finds it under.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    ByBranch,
    ByUrl,
    ByUrlUnderLocalDirect,
    FromAnotherBranch,
    UnderLocalDirect,
    AwaitingApproval,
}

/// A `change-auto` driver leaves an open draft: it dies watching the draft's checks, or, where
/// the store is to name the change, settles the task failed on red ones. The next host dispatches
/// the task on the same branch, lands the same change request, and runs what waits on it.
/// Where the record cannot be trusted, it dispatches nothing and says what to check; where
/// approval is required, it leaves the draft for a person.
fn interrupted_draft(name: &str, found: Found) {
    let world = takeover_world(name, 1)
        .on_journey_clock()
        .with_env("ONEPIPELINE_PUBLICATION_ATTEMPTS", "1")
        .with_env("ONEVCS_CHECKS_TIMEOUT_SECONDS", "300");
    let settles_failed = matches!(
        found,
        Found::ByUrl | Found::ByUrlUnderLocalDirect | Found::FromAnotherBranch
    );
    let approvals = if found == Found::AwaitingApproval {
        "required"
    } else {
        "none"
    };
    rules(&world, "change-auto", approvals, None);
    world.script(
        "gh.checks",
        if settles_failed {
            RED
        } else {
            "lint in_progress - required"
        },
    );
    world.script("x.work-anew", "x's work\n");
    let run = "self-merging";
    let project = author(
        &world,
        run,
        vec![lifecycle("x", &[]), agent("next", &["x"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("x's change request to open", |world| {
        !world.changes_opened().is_empty()
    });
    let number = json!(change_of(&world, "x"));
    let change = world.changes_opened().remove(0);
    let branch = change["head"].as_str().expect("branch").to_owned();
    assert!(held_as_draft(&world, &number), "{change}");
    let url = format!("https://github.com/owner/service/pull/{number}");
    if settles_failed {
        world.until("the failed run to settle", |world| {
            world.run_file(run, "result.json").is_file()
        });
        remove_the_runs_root(&world);
        assert_eq!(
            stored_settlements(&world, &project)["x"]["change_url"],
            json!(url)
        );
    } else {
        crate::harness::end_driver(&world, run);
    }
    if found == Found::FromAnotherBranch {
        // A person pins the task to another branch in its plan.
        restate(
            &world,
            &project,
            "x",
            "onepipeline.branch",
            json!("me/another"),
        );
    }
    if matches!(
        found,
        Found::UnderLocalDirect | Found::ByUrlUnderLocalDirect
    ) {
        rules(&world, "local-direct", "none", None);
    }
    world.script("gh.checks", GREEN);
    world.script("gh.merged", "");

    let cold = world.on_host("host-b");
    let said = if settles_failed {
        // Its driver released the project, so nothing holds the takeover.
        launched_over(take_over_in_background(&cold, &project))
    } else {
        let taking = take_over_in_background(&cold, &project);
        until_claimed_on(&world, &project, "host-b");
        past_the_takeover_wait(&world, 2);
        let clock = world.clock();
        clock.advance_to(clock.last_for("takeover-fence").due_ms());
        clock.settle();
        launched_over(taking)
    };
    if matches!(found, Found::FromAnotherBranch | Found::UnderLocalDirect) {
        assert!(said.contains("remains undecided"), "{said}");
        assert_eq!(settled(&cold, run, "x")["outcome"], "origin-unanswered");
        assert!(dispatched(&cold, run).is_empty(), "{said}");
        assert_eq!(created_from(&world), vec![branch]);
        cold.run(&["stop", run]).exited(0);
        return;
    }
    cold.until("the cold run to finish", |world| {
        world.run_file(run, "result.json").exists()
    });
    if found == Found::AwaitingApproval {
        let x = settled(&cold, run, "x");
        assert_eq!(x["status"], "done", "{x}");
        assert_eq!(x["outcome"], "change-review-draft", "{x}");
        assert!(!dispatched(&cold, run).contains(&"x".to_owned()), "{said}");
        assert_eq!(created_from(&world), vec![branch]);
        assert!(held_as_draft(&world, &number), "{x}");
        return;
    }
    assert_eq!(
        dispatched(&cold, run),
        vec!["x".to_owned(), "next".to_owned()],
        "{said}\n{}",
        settled(&cold, run, "x")
    );
    assert!(
        said.contains("continuing task 'x'") && said.contains(&url),
        "{said}"
    );
    assert_eq!(sessions_opened(&cold, run), vec![branch.clone()]);
    let x = settled(&cold, run, "x");
    assert_eq!(x["status"], "done", "{x}");
    assert_eq!(x["outcome"], "merged", "{x}");
    assert_eq!(x["landing"], "landed", "{x}");
    let held = changes_from(&world, &branch);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0]["number"], number, "{held:?}");
    if found == Found::ByUrlUnderLocalDirect {
        // Landed by a push to the base, which asks the host for no merge.
        let origin = world.root.join("origin.git");
        let landed = crate::harness::git(&world, &origin, &["show", "main:x.md"]);
        assert!(landed.contains("x's work"), "{landed}");
        return;
    }
    let state = std::fs::read_to_string(world.fakes.join("gh").join(number.to_string()))
        .expect("the host's record of the change");
    assert_eq!(state.trim(), "merged");
    assert_eq!(settled(&cold, run, "next")["status"], "done");
    assert_eq!(created_from(&world), vec![branch]);
}

fn accepted_origin_delivery(name: &str, merged: bool, deleted: bool, known: bool) {
    let gate = crate::harness::Rendezvous::failpoint();
    let world = takeover_world(name, 1)
        .on_journey_clock()
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "x")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_GATE", &gate.address());
    let policy = match name {
        "cold-policy-open" => Some(("change-open", "none")),
        "cold-task-narrowed" | "cold-task-draft" => Some(("change-auto", "none")),
        _ => None,
    };
    if let Some((publication, approvals)) = policy {
        rules(&world, publication, approvals, None);
    }
    world.script("x.work", "accepted work\n");
    let run = "accepted-origin";
    let undecided = matches!(
        name,
        "cold-unanswered-merge"
            | "cold-ambiguous-merge"
            | "cold-closed-known"
            | "cold-missing-evidence"
            | "cold-inconsistent-evidence"
            | "cold-merge-outside-base"
            | "cold-head-outside-branch"
            | "cold-ambiguous-open"
    );
    let unrelated_gate = undecided.then(|| world.rendezvous("unrelated"));
    let mut nodes = vec![lifecycle("x", &[])];
    match name {
        "cold-task-narrowed" => nodes[0]["merge_policy"] = json!("change-open"),
        "cold-task-draft" => nodes[0]["draft"] = json!(true),
        _ => {}
    }
    if undecided {
        nodes.push(agent("unrelated", &[]));
    }
    let project = author(&world, run, nodes);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let projection = gate.arrived_within_a_step(&world, "the completed publication's board write");
    let number = change_of(&world, "x");
    let opened = world.changes_opened();
    let change = opened
        .iter()
        .find(|change| change["number"] == number)
        .expect("opened change");
    let branch = change["head"].as_str().expect("branch").to_owned();
    if name == "cold-surviving-squash" {
        let refused = std::process::Command::new(crate::harness::double("fake-gh"))
            .args([
                "pr",
                "merge",
                &number.to_string(),
                "--repo",
                "owner/service",
                "--squash",
                "--match-head-commit",
                &"0".repeat(40),
            ])
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("merge with displaced head");
        assert_eq!(refused.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&refused.stderr).contains("head moved"));
    }
    if known {
        restate(
            &world,
            &project,
            "x",
            "onepipeline.change_url",
            json!(format!("https://github.com/owner/service/pull/{number}")),
        );
    }
    let origin = world.root.join("origin.git");
    let before_merge = crate::harness::git(&world, &origin, &["rev-parse", "main"]);
    if name == "cold-closed-known" {
        let result = std::process::Command::new(crate::harness::double("fake-gh"))
            .args(["__person", "close", "owner/service", &number.to_string()])
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("host close");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    if merged {
        let result = std::process::Command::new(crate::harness::double("fake-gh"))
            .args([
                "__person",
                "merge",
                "owner/service",
                &number.to_string(),
                "squash",
                if deleted { "deleted-close" } else { "kept" },
            ])
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("host merge");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    if name.starts_with("cold-trailer-") {
        // The external host's squash commit carries onevcs's durable landing trailer.
        // B has no A records and must recognize this from fetched base history alone.
        let head = crate::harness::git(&world, &origin, &["rev-parse", &branch]);
        let checkout = world.root.join("host-landing");
        crate::harness::git(
            &world,
            &world.root,
            &["clone", "origin.git", "host-landing"],
        );
        let body = crate::harness::git(&world, &checkout, &["log", "-1", "--format=%B"]);
        crate::harness::git(
            &world,
            &checkout,
            &[
                "commit",
                "--amend",
                "-m",
                &format!("{}\n\nOnevcs-Landed-Commit: {}", body.trim(), head.trim()),
            ],
        );
        crate::harness::git(&world, &checkout, &["push", "--force", "origin", "main"]);
    }
    if matches!(name, "cold-missing-evidence" | "cold-inconsistent-evidence") {
        let commit = crate::harness::git(&world, &origin, &["rev-parse", "main"]);
        let response = if name == "cold-missing-evidence" {
            json!({"state":"OPEN", "mergeCommit":null, "closingIssuesReferences":[]})
        } else {
            json!({"state":"MERGED", "mergeCommit":{"oid":commit.trim()}, "headRefOid":"ffffffffffffffffffffffffffffffffffffffff", "closingIssuesReferences":[]})
        };
        world.script("gh.merge-evidence", &response.to_string());
    }
    if name == "cold-merge-outside-base" {
        crate::harness::git(
            &world,
            &origin,
            &["update-ref", "refs/heads/main", before_merge.trim()],
        );
    }
    if name == "cold-head-outside-branch" {
        let base = crate::harness::git(&world, &origin, &["rev-parse", "main"]);
        crate::harness::git(
            &world,
            &origin,
            &["update-ref", &format!("refs/heads/{branch}"), base.trim()],
        );
    }
    if matches!(
        name,
        "cold-unanswered-merge" | "cold-ambiguous-merge" | "cold-ambiguous-open"
    ) {
        let response = if name != "cold-unanswered-merge" {
            let closed = name != "cold-ambiguous-open";
            let path = if closed {
                format!("repos/owner/service/pulls?head=owner:{branch}&base=main&state=closed&per_page=100&page=1")
            } else {
                format!("repos/owner/service/pulls?head=owner:{branch}&base=main&state=open&per_page=100")
            };
            let result = std::process::Command::new(crate::harness::double("fake-gh"))
                .args(["api", &path, "--include"])
                .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
                .output()
                .expect("host list");
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let answer = std::str::from_utf8(&result.stdout).expect("host response text");
            let (_, body) = answer
                .split_once("\r\n\r\n")
                .expect("included response headers");
            let mut pulls: Vec<Value> = serde_json::from_str(body).expect("host pulls");
            assert_eq!(pulls.len(), 1);
            pulls.push(pulls[0].clone());
            json!(pulls)
        } else {
            json!({"unanswered": "host response lost"})
        };
        world.script(
            if name == "cold-ambiguous-open" {
                "gh.open-pulls"
            } else {
                "gh.closed-pulls"
            },
            &response.to_string(),
        );
    }
    if matches!(name, "cold-squash-extra" | "cold-trailer-extra") {
        let extra = world.root.join("extra-work");
        crate::harness::git(&world, &world.root, &["clone", "origin.git", "extra-work"]);
        let checkout = &extra;
        crate::harness::git(&world, checkout, &["checkout", &branch]);
        std::fs::write(checkout.join("extra.txt"), "extra local work\n").expect("extra work");
        crate::harness::git(&world, checkout, &["add", "extra.txt"]);
        crate::harness::git(
            &world,
            checkout,
            &["commit", "-m", "fix: retain extra work"],
        );
        crate::harness::git(&world, checkout, &["push", "origin", &branch]);
    }
    let unrelated_old = unrelated_gate
        .as_ref()
        .map(|gate| gate.arrived_within_a_step(&world, "old unrelated worker"));
    crate::harness::end_driver(&world, run);
    if let Some(old) = &unrelated_old {
        crate::harness::end_process(old.pid);
    }
    drop(unrelated_old);
    drop(projection);
    let cold = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "");
    let taking = take_over_in_background(&cold, &project);
    until_claimed_on(&world, &project, "host-b");
    past_the_takeover_wait(&world, 2);
    let clock = world.clock();
    clock.advance_to(clock.last_for("takeover-fence").due_ms());
    clock.settle();
    let said = launched_over(taking);
    assert!(said.contains("judged abandoned"), "{said}");
    if matches!(name, "cold-squash-extra" | "cold-trailer-extra") {
        assert!(said.contains("extra commits remain on origin"), "{said}");
        let origin = world.root.join("origin.git");
        assert!(
            crate::harness::git(&world, &origin, &["show", &format!("{branch}:extra.txt")])
                .contains("extra local work")
        );
    }
    if undecided {
        assert!(
            said.contains("remains undecided") && said.contains(&branch),
            "{said}"
        );
        unrelated_gate
            .as_ref()
            .expect("unrelated gate")
            .arrived_within_a_step(&cold, "replacement unrelated worker")
            .release();
        cold.until("unrelated work to finish", |world| {
            world.events_of(run, "node-settled").iter().any(|event| {
                event["labels"]["node"] == "unrelated" && event["payload"]["status"] == "done"
            })
        });
        assert_eq!(dispatched(&cold, run), vec!["unrelated"]);
        assert_eq!(created_from(&world), vec![branch]);
        assert_eq!(settled(&cold, run, "x")["outcome"], "origin-unanswered");
        one_change_request_per_branch(&world);
        cold.until("the undecided settlement to reach the store", |world| {
            stored_settlements(world, &project)["x"]["outcome"] == "origin-unanswered"
        });
        cold.run(&["stop", run]).exited(0);
        let later = cold.on_host("host-c");
        later
            .run_from(&later.project, &["start", &project, "--detach"])
            .exited(0);
        assert!(
            dispatched(&later, run).is_empty(),
            "an unanswered settlement was restarted on plain launch"
        );
        assert_eq!(settled(&later, run, "x")["outcome"], "origin-unanswered");
        later.run(&["stop", run]).exited(0);
        return;
    }
    cold.until("origin delivery to finish the cold run", |world| {
        world.run_file(run, "result.json").exists()
    });
    assert!(
        dispatched(&cold, run).is_empty(),
        "a finished task was dispatched twice"
    );
    let settled = settled(&cold, run, "x");
    assert_eq!(settled["status"], "done", "{settled}");
    assert_eq!(
        settled["landing"],
        if merged { "landed" } else { "unlanded" },
        "{settled}"
    );
    assert_eq!(
        settled["outcome"],
        if merged {
            "merged"
        } else {
            "change-review-draft"
        },
        "{settled}"
    );
    assert_eq!(created_from(&world), vec![branch]);
    let lookups = world
        .invocations()
        .iter()
        .filter(|call| call["tool"] == "gh" && call["args"].to_string().contains("state=closed"))
        .count();
    assert_eq!(
        lookups,
        usize::from(!known && !name.starts_with("cold-trailer-")),
        "evidence precedence"
    );
    one_change_request_per_branch(&world);
}

/// A failed settlement has no publication check to discover replacement. Resuming
/// after the successor released still guards the next write by the retained identity.
// SIGCONT is the Unix resumption boundary; the failed-write guard below is platform independent.
#[cfg(unix)]
#[test]
fn a_suspended_driver_sends_no_failed_settlement_after_its_successor_releases() {
    let gate = crate::harness::Rendezvous::failpoint();
    let world = takeover_world("resumed-settlement", 1)
        .through_scripted_source()
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "x")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_GATE", &gate.address());
    world.script("x.fail", "1");
    let run = "resumed-settlement";
    let project = author(&world, run, vec![agent("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let projection = gate.arrived_within_a_step(&world, "the failed settlement's projection");
    until_claimed_by(&world, &project, run);
    let pid = world.run_json(run, "launch.json")["pid"]
        .as_u64()
        .expect("our driver pid");
    assert_eq!(world.run_json(run, "owner.lock")["pid"], pid);
    let signal = |name: &str| {
        let status = std::process::Command::new("kill")
            .args([name, &pid.to_string()])
            .status()
            .expect("signal our driver");
        assert!(status.success());
    };
    signal("-STOP");
    world.unscript("x.fail");
    let successor = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "");
    successor
        .run_from(
            &successor.project,
            &["start", &project, "--take-over", "--detach"],
        )
        .exited(0);
    successor.until("the successor to finish and release", |world| {
        world.run_file(run, "result.json").exists()
            && stored_claim(world, &project)["released"] == true
    });
    let released = stored_claim(&world, &project);
    let finished = stored_settlements(&world, &project);
    assert_eq!(finished["x"]["status"], "done");
    let writes = world.store_asked("update_task");
    signal("-CONT");
    projection.release();
    world.until("the old driver to retire", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_eq!(stored_claim(&world, &project), released);
    assert_eq!(stored_settlements(&world, &project), finished);
    assert_eq!(
        world.store_asked("update_task"),
        writes,
        "old settlement or retry reached the board"
    );
    superseded_by(&world, run, &released);
    assert!(created_from(&world).is_empty());
}

/// The board can admit an old write after our last projection, even after release.
/// Each boundary repairs both tasks together and the next launch trusts settlements.
#[test]
fn stale_statuses_are_repaired_in_boundary_batches_including_after_closeout() {
    boundary_status_repair(false);
}

#[test]
fn a_refused_closeout_status_read_reports_the_discrepancy_and_a_later_launch_repairs_it() {
    boundary_status_repair(true);
}

fn boundary_status_repair(refused: bool) {
    let gate = crate::harness::Rendezvous::failpoint();
    let world = World::new("status-repair-batches")
        .through_scripted_source()
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE",
            &gate.address(),
        );
    let run = "repair-batches";
    let project = author(&world, run, vec![agent("a", &[]), agent("b", &["a"])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let closeout = gate.arrived_within_a_step(&world, "the status repair boundary");
    world.until("both settlements to reach the store", |world| {
        let settled = stored_settlements(world, &project);
        ["a", "b"].iter().all(|node| {
            settled
                .get(*node)
                .is_some_and(|settled| settled["status"] == "done")
        })
    });
    let stale = || {
        for task in world.store_tasks(&project) {
            let id: onetaskgraph_core::GlobalId = task["id"]
                .as_str()
                .expect("id")
                .parse()
                .expect("qualified id");
            let update = onetaskgraph_plugin_api::TaskUpdate {
                status: Some(onetaskgraph_plugin_api::Status {
                    category: onetaskgraph_plugin_api::StatusCategory::Queued,
                    name: "queued".to_owned(),
                }),
                ..Default::default()
            };
            world
                .store_call(|engine| async move { engine.update_task(&id, &update).await })
                .expect("late status admitted");
        }
    };
    let done = |world: &World| {
        world
            .store_tasks(&project)
            .iter()
            .all(|task| task["item"]["status"]["category"] == "done")
    };
    stale();
    if refused {
        world.store_refuses_once("query_tasks", &json!({"kind":"rate-limited", "retry_after_seconds":600, "message":"status read quota spent"}));
    }
    closeout.release();
    world.until("the driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_eq!(done(&world), !refused, "closeout status read outcome");
    if refused {
        world.run(&["status", run]).out_has("2/2 done");
        world.run(&["results", run]).exited(0);
        assert!(
            world
                .events_of(run, "planner-surface-queued")
                .iter()
                .any(|event| event["payload"]["message"]
                    .as_str()
                    .is_some_and(
                        |message| message.contains("status repair remains outstanding")
                            && message.contains("source 'plans'")
                            && message.contains("status read quota spent")
                    )),
            "the outstanding discrepancy was not reported"
        );
    }
    let operations = |world: &World, item: &str| -> Vec<Value> {
        std::fs::read_to_string(world.run_file(run, "store-operations.jsonl"))
            .expect("telemetry")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("record"))
            .filter(|record| record["item"] == item)
            .collect()
    };
    let close = operations(&world, "status-repair-closeout");
    assert_eq!(
        close
            .iter()
            .filter(|record| record["operation"] == "tasks")
            .count(),
        1,
        "{close:?}"
    );
    assert_eq!(
        close
            .iter()
            .filter(|record| record["operation"] == "task-update")
            .count(),
        usize::from(!refused),
        "{close:?}"
    );
    stale();
    let cold = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE", "");
    launch(&cold, run, &project, &[]).exited(0);
    assert!(
        dispatched(&cold, run).is_empty(),
        "settled work dispatched again"
    );
    assert!(done(&cold), "launch left stale statuses");
    let launch = operations(&cold, "status-repair-launch");
    assert_eq!(
        launch
            .iter()
            .filter(|record| record["operation"] == "task-update")
            .count(),
        1,
        "{launch:?}"
    );
    assert!(
        !launch.iter().any(|record| record["operation"] == "tasks"),
        "launch did not reuse its read: {launch:?}"
    );
}

#[test]
fn status_repairs_preserve_manual_terminal_decisions_at_closeout_and_later_launch() {
    use onetaskgraph_plugin_api::{Status, StatusCategory, TaskUpdate};
    let gate = crate::harness::Rendezvous::failpoint();
    let world = World::new("repair-manual-decisions")
        .through_scripted_source()
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE",
            &gate.address(),
        );
    let run = "repair-manual-decisions";
    let cases = [
        (
            "failed-cancelled",
            StatusCategory::Cancelled,
            "cancelled",
            "cancelled",
        ),
        ("failed-done", StatusCategory::Done, "done", "done"),
        ("done-queued", StatusCategory::Queued, "queued", "done"),
        ("done-failed", StatusCategory::Unknown, "failed", "done"),
        ("done-todo", StatusCategory::Todo, "todo", "done"),
        (
            "done-running",
            StatusCategory::InProgress,
            "in-progress",
            "done",
        ),
        ("done-review", StatusCategory::InReview, "in-review", "done"),
        (
            "done-provider-failed",
            StatusCategory::Unknown,
            "provider-failed",
            "done",
        ),
        ("done-parked", StatusCategory::Unknown, "parked", "done"),
        ("done-skipped", StatusCategory::Unknown, "skipped", "done"),
        ("done-draft", StatusCategory::Draft, "draft", "draft"),
        (
            "done-backlog",
            StatusCategory::Backlog,
            "backlog",
            "backlog",
        ),
        (
            "done-cancelled",
            StatusCategory::Cancelled,
            "cancelled",
            "cancelled",
        ),
        ("done-done", StatusCategory::Done, "done", "done"),
        (
            "done-custom",
            StatusCategory::Unknown,
            "waiting for a person",
            "waiting for a person",
        ),
    ];
    for node in ["failed-cancelled", "failed-done"] {
        world.script(&format!("{node}.fail"), "1");
    }
    let project = author(
        &world,
        run,
        cases.iter().map(|(node, ..)| agent(node, &[])).collect(),
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let closing = gate.arrived_within_a_step(&world, "the mixed settlement closeout");
    world.until("all settlements to reach the board", |world| {
        stored_settlements(world, &project).len() == cases.len()
    });
    let edit = |world: &World| {
        for task in world.store_tasks(&project) {
            let node = task["item"]["metadata"]["onepipeline.id"]
                .as_str()
                .expect("node");
            let (_, category, name, _) = cases.iter().find(|(id, ..)| *id == node).expect("case");
            let id = task["id"]
                .as_str()
                .expect("task id")
                .parse()
                .expect("qualified id");
            let update = TaskUpdate {
                status: Some(Status {
                    category: *category,
                    name: (*name).to_owned(),
                }),
                ..Default::default()
            };
            world
                .store_call(|engine| async move { engine.update_task(&id, &update).await })
                .expect("the person's status edit lands");
        }
    };
    let assert_board = |world: &World| {
        for task in world.store_tasks(&project) {
            let node = task["item"]["metadata"]["onepipeline.id"]
                .as_str()
                .expect("node");
            let (_, _, _, wanted) = cases.iter().find(|(id, ..)| *id == node).expect("case");
            assert_eq!(task["item"]["status"]["name"], *wanted, "{node}: {task}");
        }
    };
    let assert_batch = |world: &World, boundary: &str| {
        let operations: Vec<Value> =
            std::fs::read_to_string(world.run_file(run, "store-operations.jsonl"))
                .expect("telemetry")
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).expect("operation"))
                .filter(|entry| entry["item"] == boundary)
                .collect();
        assert_eq!(operations.iter().filter(|entry| entry["operation"] == "task-update").count(), 1,
            "the mixed boundary must correct only the stale done tasks in one batch: {operations:?}");
        assert!(
            world
                .events_of(run, "planner-surface-queued")
                .iter()
                .all(|event| {
                    !event["payload"]["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("status discrepanc"))
                }),
            "manual decisions were reported as discrepancies"
        );
    };
    edit(&world);
    closing.release();
    world.until("the mixed run's driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_board(&world);
    assert_batch(&world, "status-repair-closeout");

    edit(&world);
    let launch_gate = crate::harness::Rendezvous::failpoint();
    world.script("failed-done.wait", "hold");
    let turns = world.turns().len();
    let cold = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE", "")
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_LAUNCH_GATE",
            &launch_gate.address(),
        );
    let mut starting = cold.cmd(&["start", &project, "--detach"]);
    starting
        .current_dir(&cold.project)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let starting = starting.spawn().expect("the cold launch starts");
    let repairing = launch_gate.arrived_within_a_step(&cold, "launch repair before projection");
    assert_board(&cold);
    assert_batch(&cold, "status-repair-launch");
    assert_eq!(
        cold.turns().len(),
        turns,
        "the retry's worker ran before initial repair finished"
    );
    repairing.release();
    launched_over(starting);
    world.release("failed-done.go");
    cold.until("the ordinary retry to finish", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_eq!(
        dispatched(&cold, run),
        ["failed-done"],
        "the failed settlement keeps its existing retry rule; withdrawn tasks stay out"
    );
    let cancelled = cold
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "failed-cancelled")
        .expect("the withdrawn task stays on its board");
    assert_eq!(cancelled["item"]["status"]["name"], "cancelled");
}

#[test]
fn a_reviewed_partial_plan_keeps_its_reviews_and_authored_tampering_voids_them() {
    use onetaskgraph_plugin_api::MetadataRecord;
    let world = takeover_world("reviewed-partial", 1);
    let worker = world.rendezvous("working");
    let run = "reviewed-partial";
    let mut nodes = vec![agent("finished", &[]), agent("working", &["finished"])];
    for node in &mut nodes {
        node["title"] = node["id"].clone();
    }
    let project = author(&world, run, nodes);
    let launch_config = crate::plan_review::config(&world);
    crate::plan_review::review(&world, &project, &["--launch-config", &launch_config]).exited(0);
    assert_eq!(
        crate::plan_review::checked(&world, MetadataRecord::Project, &project),
        "valid"
    );
    let before = item_metadata(&world, &project, "working");
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let old = worker.arrived();
    world.until("the partial status to reach the board", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "working"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });
    assert_eq!(
        crate::plan_review::checked(&world, MetadataRecord::Project, &project),
        "valid"
    );
    crate::harness::end_driver(&world, run);
    crate::harness::end_process(old.pid);
    drop(old);
    let cold = world.on_host("host-b");
    cold.run_from(
        &cold.project,
        &["start", &project, "--take-over", "--detach"],
    )
    .exited(0);
    worker
        .arrived_within_a_step(&cold, "the reviewed partial continuation")
        .release();
    cold.until("the replacement to release", |world| {
        stored_claim(world, &project)["released"] == true
    });
    assert_eq!(dispatched(&cold, run), vec!["working"]);
    assert_eq!(
        crate::plan_review::checked(&cold, MetadataRecord::Project, &project),
        "valid"
    );
    let allowed = cold.run(&["plan", "writeback-keys", "--json"]).json();
    let after = item_metadata(&cold, &project, "working");
    for (key, value) in after.as_object().expect("metadata") {
        if key.starts_with("onepipeline.") && before.get(key) != Some(value) {
            assert!(
                allowed["task"]
                    .as_array()
                    .expect("task keys")
                    .contains(&json!(key)),
                "partial run introduced an unexcluded key: {key}"
            );
        }
    }
    let task = cold
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "working")
        .expect("working task");
    let id: onetaskgraph_core::GlobalId = task["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("qualified id");
    let update = onetaskgraph_plugin_api::TaskUpdate {
        content: Some("an authored task changed after review".into()),
        ..Default::default()
    };
    cold.store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("authored edit");
    assert_eq!(
        crate::plan_review::checked(
            &cold,
            MetadataRecord::Task,
            task["id"].as_str().expect("id")
        ),
        "void"
    );
}

#[test]
fn a_failed_board_write_checks_ownership_before_retry_after_successor_release() {
    let projection_gate = crate::harness::Rendezvous::failpoint();
    let closeout_gate = crate::harness::Rendezvous::failpoint();
    let world = takeover_world("failed-write-return", 1)
        .through_scripted_source()
        .on_journey_clock()
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "x")
        .with_env(
            "ONEPIPELINE_TEST_PROJECTION_SETTLED_GATE",
            &projection_gate.address(),
        )
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE",
            &closeout_gate.address(),
        );
    world.script("x.fail", "1");
    let run = "failed-write-return";
    let project = author(&world, run, vec![agent("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let projecting = projection_gate.arrived_within_a_step(&world, "the failed task projection");
    let closing = closeout_gate.arrived_within_a_step(&world, "the old driver's closeout");
    world.store_refuses_once("update_task", &board_down());
    let guard_gate = world.store_holds("get_project");
    projecting.release();
    let clock = world.clock();
    clock.last_for("wait:write-back-retry");
    world.unscript("x.fail");
    let mut successor = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "")
        .with_env("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE", "");
    successor.scripted = false;
    let taking = take_over_in_background(&successor, &project);
    until_claimed_on(&successor, &project, "host-b");
    past_the_takeover_wait(&world, 0);
    launched_over(taking);
    successor.until("the successor to release", |world| {
        stored_claim(world, &project)["released"] == true
    });
    let released = stored_claim(&successor, &project);
    let finished = stored_settlements(&successor, &project);
    assert_eq!(finished["x"]["status"], "done");
    let writes = world.store_asked("update_task");
    let guarded = guard_gate.arrived_within_a_step(&world, "the failed write's ownership guard");
    world.store_stops_holding("get_project");
    guarded.release();
    world.until("the event guard to observe replacement", |world| {
        world
            .store_operations(run)
            .iter()
            .any(|record| record["phase"] == "ownership-guard" && record["operation"] == "project")
    });
    closing.release();
    world.until("the displaced driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert_eq!(stored_claim(&world, &project), released);
    assert_eq!(stored_settlements(&world, &project), finished);
    assert_eq!(
        world.store_asked("update_task"),
        writes,
        "the queued failed settlement reached the board"
    );
    superseded_by(&world, run, &released);
}

#[test]
fn a_partial_status_batch_retries_only_failed_items_at_the_ceiling_without_holding_work() {
    let world = takeover_world("repair-partial-batch", 1)
        .through_scripted_source()
        .on_journey_clock();
    let worker = world.rendezvous("worker");
    let run = "repair-partial-batch";
    let project = author(
        &world,
        run,
        vec![agent("a", &[]), agent("b", &["a"]), agent("worker", &["b"])],
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let old = worker.arrived();
    world.until("the finished settlements to reach the store", |world| {
        stored_settlements(world, &project).contains_key("b")
    });
    crate::harness::end_driver(&world, run);
    crate::harness::end_process(old.pid);
    drop(old);
    let mut failed_id = None;
    for task in world.store_tasks(&project) {
        let node = task["item"]["metadata"]["onepipeline.id"]
            .as_str()
            .expect("node");
        if node == "worker" {
            continue;
        }
        let id: onetaskgraph_core::GlobalId = task["id"]
            .as_str()
            .expect("id")
            .parse()
            .expect("qualified id");
        if node == "b" {
            failed_id = Some(id.clone());
        }
        let update = onetaskgraph_plugin_api::TaskUpdate {
            status: Some(onetaskgraph_plugin_api::Status {
                category: onetaskgraph_plugin_api::StatusCategory::Queued,
                name: "queued".into(),
            }),
            ..Default::default()
        };
        world
            .store_call(|engine| async move { engine.update_task(&id, &update).await })
            .expect("late status");
    }
    let failed_id = failed_id.expect("b");
    let refusal = format!(
        "store.update_task@{}.refuse",
        onepipeline_testfakes::segment(failed_id.native.as_str())
    );
    world.script(
        &refusal,
        &json!({"kind":"unavailable", "message":"one correction refused"}).to_string(),
    );
    let cold = world.on_host("host-b");
    let taking = take_over_in_background(&cold, &project);
    until_claimed_on(&world, &project, "host-b");
    past_the_takeover_wait(&world, 0);
    launched_over(taking);
    let active = worker.arrived_within_a_step(&cold, "work proceeding beside a refused repair");
    let clock = world.clock();
    let retry = clock.last_for("wait:status-repair");
    assert_eq!(retry.ms, shipped_scaled(60).as_millis() as u64);
    let statuses = || -> BTreeMap<String, String> {
        world
            .store_tasks(&project)
            .into_iter()
            .map(|task| {
                (
                    task["item"]["metadata"]["onepipeline.id"]
                        .as_str()
                        .expect("node")
                        .into(),
                    task["item"]["status"]["name"]
                        .as_str()
                        .expect("status")
                        .into(),
                )
            })
            .collect()
    };
    assert_eq!(statuses()["a"], "done");
    assert_eq!(statuses()["b"], "queued");
    let asked = || {
        world
            .store_calls()
            .iter()
            .filter(|call| {
                call[0] == "update_task"
                    && call
                        .get(1)
                        .is_some_and(|id| id == failed_id.native.as_str())
            })
            .count()
    };
    let failed_calls = asked();
    world.unscript(&refusal);
    clock.advance_to(retry.due_ms() - retry.ms / 2);
    clock.settle();
    assert_eq!(asked(), failed_calls, "repair retried before its ceiling");
    clock.advance_to(retry.due_ms());
    world.until("only b's correction to retry", |_| {
        statuses()["b"] == "done"
    });
    assert_eq!(asked(), failed_calls + 1);
    let batches: Vec<_> = cold
        .store_operations(run)
        .into_iter()
        .filter(|record| {
            record["item"] == "status-repair-launch" && record["operation"] == "task-update"
        })
        .collect();
    assert_eq!(batches.len(), 2, "{batches:?}");
    assert_eq!(dispatched(&cold, run), vec!["worker"]);
    active.release();
    cold.until("the run to close out", |world| {
        stored_claim(world, &project)["released"] == true
    });
}

#[test]
fn an_unregistered_takeover_changes_nothing_then_runs_after_repository_registration() {
    let a = World::new("takeover-unregistered")
        .with_env("ONEVCS_BRANCH_PREFIX", PREFIX)
        .with_env(CLAIM_INTERVAL_ENV, "1")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1")
        .on_journey_clock();
    let b = a.on_host("host-b");
    team_repository(&a);
    a.script("gh.checks", GREEN);
    a.script("x.work", "accepted publication\n");
    let y = a.rendezvous("y");
    let run = "unregistered-takeover";
    let mut nodes = vec![lifecycle("x", &[]), lifecycle("y", &["x"])];
    for node in &mut nodes {
        node["repo"] = json!("github.com/owner/service");
    }
    let project = author(&a, run, nodes);
    a.run_from(&a.project, &["start", &project, "--detach"])
        .exited(0);
    let old = y.arrived_within_a_step(&a, "host A's unfinished task");
    a.until(
        "the accepted settlement and dispatch to reach the board",
        |world| {
            stored_settlements(world, &project).contains_key("x")
                && item_metadata(world, &project, "y")
                    .get("onepipeline.dispatch")
                    .is_some()
        },
    );
    crate::harness::end_driver(&a, run);
    crate::harness::end_process(old.pid);
    drop(old);
    let owner = stored_claim(&a, &project);
    let fence = stored_publishing(&a, &project);
    assert_eq!(fence["nodes"], json!(["x"]));
    let tasks = a.store_tasks(&project);
    let refusal = b.run_from(&b.project, &["start", &project, "--take-over", "--detach"]);
    refusal.exited(2).err_has("onevcs register <PATH>");
    assert_eq!(stored_claim(&a, &project), owner);
    assert_eq!(stored_publishing(&a, &project), fence);
    assert_eq!(
        a.store_tasks(&project),
        tasks,
        "preflight changed task or status state"
    );
    assert!(!b.run_file(run, "launch.json").exists());
    let checkout = a.root.join("hosts/host-b/service-b");
    crate::harness::git(
        &b,
        checkout.parent().expect("host directory"),
        &[
            "clone",
            &a.root.join("origin.git").display().to_string(),
            "service-b",
        ],
    );
    b.register(&checkout, Some("https://github.com/owner/service.git"));
    std::fs::copy(
        a.onevcs_home().join("rules.yml"),
        b.onevcs_home().join("rules.yml"),
    )
    .expect("host policy setup");
    let taking = take_over_in_background(&b, &project);
    until_claimed_on(&a, &project, "host-b");
    past_the_takeover_wait(&a, 2);
    let clock = a.clock();
    clock.advance_to(clock.last_for("takeover-fence").due_ms());
    clock.settle();
    launched_over(taking);
    y.arrived_within_a_step(&b, "the registered host's continuation")
        .release();
    b.until("the registered takeover to finish", |world| {
        world.run_file(run, "result.json").exists()
    });
    assert_eq!(dispatched(&b, run), vec!["y"]);
    assert_eq!(created_from(&a).len(), 1);
    one_change_request_per_branch(&a);
}

/// A refused home-source read cannot prevent a routed member source from repairing
/// its own stale statuses. A later launch uses its already loaded state to repair home.
#[test]
fn status_repair_is_batched_per_source_and_a_refusal_holds_only_its_source() {
    use crate::multi_source::{a_routed_world, filed, on, read_plan_tasks, HOME, ROUTED};
    let gate = crate::harness::Rendezvous::failpoint();
    let world = a_routed_world("repair-multiple-sources")
        .through_scripted_source()
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE",
            &gate.address(),
        );
    world.repository("local-direct", &[]);
    world.extra_repository("engine");
    world.script("home.work", "home source delivered work\n");
    world.script("member.work", "member source delivered work\n");
    let run = "repair-sources";
    let project = filed(
        &world,
        run,
        &plan_of(
            run,
            vec![on(HOME, "home", &[]), on(ROUTED, "member", &["home"])],
        ),
    );
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let closeout = gate.arrived_within_a_step(&world, "multi-source closeout");
    world.until("both source settlements on the store", |world| {
        read_plan_tasks(world, &project)
            .expect("tasks")
            .values()
            .all(|task| task["item"]["metadata"]["onepipeline.settlement"]["status"] == "done")
    });
    for task in read_plan_tasks(&world, &project).expect("tasks").values() {
        let id: onetaskgraph_core::GlobalId = task["id"]
            .as_str()
            .expect("task id")
            .parse()
            .expect("qualified task");
        let update = onetaskgraph_plugin_api::TaskUpdate {
            status: Some(onetaskgraph_plugin_api::Status {
                category: onetaskgraph_plugin_api::StatusCategory::Queued,
                name: "queued".into(),
            }),
            ..Default::default()
        };
        world
            .store_call(|engine| async move { engine.update_task(&id, &update).await })
            .expect("admitted stale status");
    }
    world.store_refuses_once("query_tasks", &json!({"kind":"rate-limited", "retry_after_seconds":600, "message":"home repair quota spent"}));
    closeout.release();
    world.until("the multi-source driver to exit", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    let tasks = read_plan_tasks(&world, &project).expect("tasks");
    assert_eq!(tasks["home"]["item"]["status"]["category"], "queued");
    assert_eq!(tasks["member"]["item"]["status"]["category"], "done");
    assert!(world
        .events_of(run, "planner-surface-queued")
        .iter()
        .any(|event| event["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("source 'plans'")
                && message.contains("home repair quota spent"))));
    let records: Vec<Value> =
        std::fs::read_to_string(world.run_file(run, "store-operations.jsonl"))
            .expect("telemetry")
            .lines()
            .map(|line| serde_json::from_str(line).expect("record"))
            .filter(|record: &Value| record["item"] == "status-repair-closeout")
            .collect();
    assert_eq!(
        records
            .iter()
            .filter(|record| record["operation"] == "tasks")
            .count(),
        2,
        "{records:?}"
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["operation"] == "task-update")
            .count(),
        1,
        "{records:?}"
    );
    remove_the_runs_root(&world);
    let later = world.with_env("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE", "");
    launch(&later, run, &project, &[]).exited(0);
    assert!(read_plan_tasks(&later, &project)
        .expect("tasks")
        .values()
        .all(|task| task["item"]["status"]["category"] == "done"));
    assert!(dispatched(&later, run).is_empty());
}

#[test]
fn a_live_direct_publication_finishing_after_takeover_is_not_delivered_again() {
    direct_publication_fence(false);
}

#[test]
fn a_direct_publication_killed_before_its_board_write_is_not_delivered_again() {
    direct_publication_fence(true);
}

fn direct_publication_fence(killed: bool) {
    let world = World::new("direct-publication-fence")
        .on_journey_clock()
        .with_env("ONEVCS_BRANCH_PREFIX", PREFIX)
        .with_env(CLAIM_INTERVAL_ENV, "1")
        .with_env(crate::harness::CANCEL_GRACE_ENV, "1");
    let held = held_publication(&world, &world.fakes.join("direct-push.go"));
    world.repository("local-direct", &held.argv());
    world.script("x.work", "directly accepted work\n");
    world.script("z.work", "withheld work\n");
    let z = world.rendezvous("z");
    let projection = crate::harness::Rendezvous::failpoint();
    let world = if killed {
        world
            .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "x")
            .with_env(
                "ONEPIPELINE_TEST_PROJECTION_SETTLED_GATE",
                &projection.address(),
            )
    } else {
        world
    };
    let run = "direct-fence";
    let mut nodes = vec![lifecycle("x", &[])];
    if !killed {
        nodes.push(lifecycle("z", &[]));
    }
    let mut plan = plan_of(run, nodes);
    plan["concurrency"] = json!(2);
    let project = world.plan(run, &plan);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    world.until("direct publication under way", |_| held.holding());
    let old_z = (!killed).then(|| z.arrived());
    let cold = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_PROJECTION_SETTLED_NODE", "");
    let taking;
    if killed {
        held.release();
        let pending = projection.arrived_within_a_step(
            &world,
            "accepted direct publication before board projection",
        );
        crate::harness::end_driver(&world, run);
        drop(pending);
        taking = take_over_in_background(&cold, &project);
        until_claimed_on(&world, &project, "host-b");
        past_the_takeover_wait(&world, 2);
        let clock = world.clock();
        clock.advance_to(clock.last_for("takeover-fence").due_ms());
        clock.settle();
    } else {
        taking = take_over_in_background(&cold, &project);
        until_claimed_on(&world, &project, "host-b");
        old_z.expect("old z").release();
        world.until(
            "old driver retired before direct delivery finishes",
            |world| !world.events_of(run, "driver-superseded").is_empty(),
        );
        held.release();
    }
    let said = launched_over(taking);
    assert!(!dispatched(&cold, run).contains(&"x".to_owned()));
    let x = settled(&cold, run, "x");
    assert_eq!(x["outcome"], "origin-unanswered", "{x}\n{said}");
    for guidance in ["host", "repository", "base", "change title"] {
        assert!(said.contains(guidance), "{said}");
    }
    assert_eq!(stored_publishing(&world, &project)["nodes"], json!(["x"]));
    assert!(created_from(&world).is_empty());
    let origin = world.root.join("origin.git");
    let accepted = crate::harness::git(&world, &origin, &["log", "main", "--format=%s"]);
    assert!(accepted.contains("x"), "{accepted}");
    if !killed {
        z.arrived_within_a_step(&cold, "unrelated replacement task")
            .release();
        cold.until("the unrelated replacement settlement to land", |world| {
            stored_settlements(world, &project)
                .get("z")
                .is_some_and(|settled| settled["status"] == "done")
        });
    }
    cold.run(&["stop", run]).exited(0);
    let later = cold.on_host("host-c");
    later
        .run_from(&later.project, &["start", &project, "--detach"])
        .exited(0);
    assert!(!dispatched(&later, run).contains(&"x".to_owned()));
    assert_eq!(settled(&later, run, "x")["outcome"], "origin-unanswered");
    assert!(
        stored_publishing(&world, &project)["nodes"]
            .as_array()
            .expect("retained fence")
            .contains(&json!("x")),
        "an undecided direct publication lost its fence"
    );
    later.run(&["stop", run]).exited(0);
}

#[test]
fn a_missing_recovery_checkout_leaves_only_its_recorded_work_undecided() {
    refused_origin_read("missing-checkout");
}

#[test]
fn a_failed_recovery_fetch_leaves_only_its_recorded_work_undecided() {
    refused_origin_read("failed-fetch");
}

#[test]
fn an_unavailable_default_base_leaves_legacy_recorded_work_undecided() {
    refused_origin_read("missing-default-base");
}

fn refused_origin_read(failure: &str) {
    let run = "refused-origin";
    let (world, project, stored) = a_failed_draft(failure, run);
    if failure == "missing-default-base" {
        let mut legacy = stored["b"].clone();
        legacy.as_object_mut().expect("settlement").remove("base");
        restate(&world, &project, "b", "onepipeline.settlement", legacy);
    }
    let cold = world.on_host("host-b");
    let checkout = cold
        .on_onevcs(|| onevcs::resolve_repository(&onevcs::Providers::real(), "service"))
        .expect("registered checkout")
        .publication_checkout;
    let expected = match failure {
        "missing-checkout" => {
            std::fs::rename(&checkout, cold.root.join("unavailable-checkout"))
                .expect("checkout taken offline");
            "publication checkout"
        }
        "failed-fetch" => {
            std::fs::rename(
                world.root.join("origin.git"),
                world.root.join("offline-origin.git"),
            )
            .expect("origin taken offline");
            "fetch --prune origin failed"
        }
        "missing-default-base" => {
            crate::harness::git(
                &cold,
                &checkout,
                &["config", "remote.origin.followRemoteHEAD", "never"],
            );
            crate::harness::git(
                &cold,
                &checkout,
                &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
            );
            "symbolic-ref --short refs/remotes/origin/HEAD failed"
        }
        _ => unreachable!("the journey names its refusal"),
    };
    cold.run_from(
        &cold.project,
        &["start", &project, "--detach", "--take-over"],
    )
    .exited(0)
    .err_has(expected);
    cold.until("the unaffected settlement to remain done", |world| {
        settled(world, run, "a")["status"] == "done"
    });
    assert_eq!(settled(&cold, run, "b")["outcome"], "origin-unanswered");
    assert!(dispatched(&cold, run).is_empty());
    assert_eq!(created_from(&world).len(), 2, "no second delivery");
    cold.run(&["stop", run]).exited(0);
}

/// A task can disappear from a successful board listing while a run closes out.
/// Restoring it later must use a fresh plan read and repair its stale status.
#[test]
fn an_omitted_settled_task_is_reported_and_a_fresh_read_repairs_it() {
    let gate = crate::harness::Rendezvous::failpoint();
    let world = World::new("repair-omitted-task")
        .through_scripted_source()
        .on_journey_clock()
        .with_env(
            "ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE",
            &gate.address(),
        );
    let run = "omitted-task";
    let project = author(&world, run, vec![agent("x", &[])]);
    world
        .run_from(&world.project, &["start", &project, "--detach"])
        .exited(0);
    let closing = gate.arrived_within_a_step(&world, "closeout before the board listing");
    world.until("x's settlement to reach the board", |world| {
        stored_settlements(world, &project)
            .get("x")
            .is_some_and(|settled| settled["status"] == "done")
    });
    let task = world.store_tasks(&project).pop().expect("x");
    let id: onetaskgraph_core::GlobalId = task["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("qualified id");
    let file = world
        .store()
        .join("tasks")
        .join(format!("{}.md", id.native));
    let update = onetaskgraph_plugin_api::TaskUpdate {
        status: Some(onetaskgraph_plugin_api::Status {
            category: onetaskgraph_plugin_api::StatusCategory::Queued,
            name: "queued".into(),
        }),
        ..Default::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .expect("late queued status");
    let hidden = world.root.join("temporarily-unlisted.md");
    std::fs::rename(&file, &hidden).expect("task removed from the real board's listing");
    closing.release();
    let clock = world.clock();
    clock.last_for("wait:status-repair");
    clock.pass(&["deadline:close-out"]);
    world.until("closeout to report its outstanding discrepancy", |world| {
        !world.events_of(run, "driver-exited").is_empty()
    });
    assert!(world
        .events_of(run, "planner-surface-queued")
        .iter()
        .any(|event| event["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("source 'plans'")
                && message.contains("did not answer task"))));
    std::fs::rename(&hidden, &file).expect("task visible on the board again");
    let later = world
        .on_host("host-b")
        .with_env("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE", "");
    launch(&later, run, &project, &[]).exited(0);
    assert_eq!(
        later.store_tasks(&project)[0]["item"]["status"]["category"],
        "done"
    );
    assert!(dispatched(&later, run).is_empty());
    let operations: Vec<Value> =
        std::fs::read_to_string(later.run_file(run, "store-operations.jsonl"))
            .expect("telemetry")
            .lines()
            .map(|line| serde_json::from_str(line).expect("record"))
            .collect();
    assert_eq!(
        operations
            .iter()
            .filter(|record| record["phase"] == "launch" && record["operation"] == "tasks")
            .count(),
        1,
        "a fresh source read"
    );
    assert_eq!(
        operations
            .iter()
            .filter(|record| record["item"] == "status-repair-launch"
                && record["operation"] == "task-update")
            .count(),
        1,
        "one correction batch"
    );
}

#[test]
fn a_takeover_adopts_a_recorded_open_change_against_its_recorded_base() {
    let run = "recorded-base";
    let (world, project, stored) = a_failed_draft("takeover-recorded-base", run);
    let cold = world.on_host("host-b");
    cold.run_from(
        &cold.project,
        &["start", &project, "--detach", "--take-over"],
    )
    .exited(0);
    assert!(dispatched(&cold, run).is_empty());
    assert_eq!(settled(&cold, run, "b")["status"], "done");
    assert_eq!(settled(&cold, run, "b")["base"], stored["b"]["base"]);
    assert_eq!(
        settled(&cold, run, "b")["change_url"],
        stored["b"]["change_url"]
    );
    assert_eq!(created_from(&world).len(), 2, "no second delivery");
    cold.until("the adopted run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

/// An unreadable publication record authorizes neither a claim nor a takeover; the
/// operator can clear that one key after checking the origin and stopping drivers.
#[test]
fn an_unreadable_publication_record_refuses_before_claiming_and_names_its_recovery() {
    for take_over in [false, true] {
        let world = team_world(if take_over {
            "bad-fence-takeover"
        } else {
            "bad-fence-start"
        });
        let project = author(&world, "bad-fence", vec![agent("x", &[])]);
        restate_publishing(&world, &project, json!({"written": "by a hand edit"}));
        let before = world.store_project(&project)["items"][0].clone();
        let mut args = vec!["start", project.as_str(), "--attach"];
        if take_over {
            args.push("--take-over");
        }
        let refused = world.run_from(&world.project, &args);
        refused.exited(2);
        assert_eq!(world.store_project(&project)["items"][0], before);
        assert!(!world.run_file("bad-fence", "launch.json").exists());
        let command =
            format!("onetaskgraph project metadata set {project} onepipeline.publishing null");
        for advice in [
            "record of publications under way cannot be read",
            "newer engine",
            "hand edit",
            "Update this host's engine",
            "nobody is driving",
            "open and merged changes",
            command.as_str(),
        ] {
            assert!(refused.stderr.contains(advice), "{}", refused.stderr);
        }
        let mut clear = world.cmd_on(
            &crate::harness::onetaskgraph_binary(),
            &[
                "project",
                "metadata",
                "set",
                &project,
                "onepipeline.publishing",
                "null",
            ],
        );
        clear.current_dir(&world.project);
        world.run_on(clear, &command).exited(0);
        assert_eq!(stored_publishing(&world, &project), Value::Null);
        world.run_from(&world.project, &args).exited(0);
        assert!(let_go(&stored_claim(&world, &project)));
    }
}
