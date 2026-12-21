//! A plan spanning two sources: a home project in the plan's own `local-md` source and the
//! member project the store's routed copy files the routed tasks under in a second one.
//!
//! Every journey drives the compiled binary over the real `onetaskgraph` and two real folders
//! of Markdown. The plan source routes one repository to the second source, and where each task
//! lands is decided by the store's own routing — the journey authors the plan in a draft source
//! and copies it with the store's routed project copy, as an operator's tooling would.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// Both sources are the real `local-md` plugin of the real store the binary links, and the
// routing and the member project are that store's own. `harness.rs` carries the full rationale.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::harness::{
    global, plan_of, project_id, settling_patience, waited, Clock, ManualClock, RealClock, World,
    ONE_STEP, STORE_SOURCE,
};

/// The second source: where the plan source routes the engine repository's tasks.
pub(super) const MEMBERS: &str = "members";
/// The source a journey authors its plan in before the routed copy files it.
const DRAFT: &str = "draft";
/// The repository the plan source routes to [`MEMBERS`].
pub(super) const ROUTED: &str = "github.com/owner/engine";
/// The repository that stays in the plan source.
pub(super) const HOME: &str = "github.com/owner/service";

fn root_of(world: &World, source: &str) -> PathBuf {
    world.root.join(format!("{source}-store"))
}

/// A world whose plan source routes [`ROUTED`] to [`MEMBERS`], with a draft source beside both.
pub(super) fn a_routed_world(name: &str) -> World {
    let plans = STORE_SOURCE.to_uppercase();
    a_world_with_members_and_draft(name)
        .with_env(
            &format!("ONETASKGRAPH_SOURCES__{plans}__ROUTES__0__TO"),
            MEMBERS,
        )
        .with_env(
            &format!("ONETASKGRAPH_SOURCES__{plans}__ROUTES__0__REPOSITORIES"),
            ROUTED,
        )
}

/// A world with [`MEMBERS`] and [`DRAFT`] configured beside the plan source, and no routes.
fn a_world_with_members_and_draft(name: &str) -> World {
    let world = World::new(name);
    let mut configured = world;
    for source in [MEMBERS, DRAFT] {
        let root = root_of(&configured, source);
        let upper = source.to_uppercase();
        configured = configured
            .with_env(
                &format!("ONETASKGRAPH_SOURCES__{upper}__PLUGIN"),
                "local-md",
            )
            .with_env(
                &format!("ONETASKGRAPH_SOURCES__{upper}__CONFIG__ROOT"),
                &root.to_string_lossy(),
            );
    }
    configured
}

pub(super) fn on(repo: &str, id: &str, deps: &[&str]) -> Value {
    json!({
        "id": id,
        "repo": repo,
        "persona": "engineer",
        "title": format!("feat: ship {id}"),
        "task": format!("## What\nShip {id}.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- {id} is published."),
        "deps": deps,
    })
}

/// Author `plan` in the draft source and file it into the plan source with the store's routed
/// project copy, answering the home project's qualified id.
pub(super) fn filed(world: &World, name: &str, plan: &Value) -> String {
    let (home, _) = filed_anywhere(world, name, plan).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(
        global(&home).source.as_str(),
        STORE_SOURCE,
        "the home is not in the plan source: {home}"
    );
    home
}

/// [`filed`], wherever the store's routing homes the plan: its home's qualified id, and the
/// index of the route entry that placed it there, if one did — or why the copy was refused.
fn filed_anywhere(
    world: &World,
    name: &str,
    plan: &Value,
) -> Result<(String, Option<u32>), String> {
    world.plan_in(&root_of(world, DRAFT), name, plan);
    // A `local-md` source is a folder that exists, so both destinations are made before the
    // copy builds them.
    for root in [world.store(), root_of(world, MEMBERS)] {
        std::fs::create_dir_all(root).expect("a source root");
    }
    let draft = global(&format!("{DRAFT}:{}", project_id(name)));
    let report = world.store_call(|engine| async move {
        engine
            .copy(&onetaskgraph_core::CopyRequest {
                items: onetaskgraph_core::CopyItems::new(vec![draft]).expect("one item"),
                scope: onetaskgraph_core::CopyScope::Projects {
                    tasks: true,
                    documents: false,
                },
                destination: onetaskgraph_plugin_api::SourceName::new(STORE_SOURCE)
                    .expect("a source name"),
                status_policy: onetaskgraph_core::StatusPolicy::Source,
                target_task: None,
                into: None,
                match_by: None,
                recreate: false,
                create: false,
                dry_run: false,
                comments: false,
                no_link: false,
                expect: None,
                statuses: Vec::new(),
                conditions: onetaskgraph_core::CopyConditions::default(),
            })
            .await
            .map_err(|error| format!("the routed copy did not file the plan: {error}"))
    })?;
    let landed = report.items.first().expect("the copy reports the project");
    let home = landed
        .action
        .destination()
        .ok_or_else(|| format!("the copy filed the project nowhere: {report:?}"))?;
    Ok((
        home.to_string(),
        landed.placed.as_ref().and_then(|placed| placed.route),
    ))
}

/// The home's tasks and its members', each by the node id it carries, read with the store's
/// own members read.
fn plan_tasks(world: &World, home: &str) -> BTreeMap<String, Value> {
    read_plan_tasks(world, home).unwrap_or_else(|why| panic!("{why}"))
}

/// [`plan_tasks`], or why the store could not answer it.
pub(super) fn read_plan_tasks(
    world: &World,
    home: &str,
) -> Result<BTreeMap<String, Value>, String> {
    let id = global(home);
    world.store_call(|engine| async move {
        let answer = engine
            .tasks(&onetaskgraph_core::TaskRequest {
                sources: vec![id.source.clone()],
                filters: onetaskgraph_core::Filters::default(),
                priorities: Vec::new(),
                metadata: Vec::new(),
                origin: None,
                projected: Vec::new(),
                project: onetaskgraph_core::ProjectSelector::Qualified(id.clone()),
                commented_since: None,
                include_members: true,
                paging: onetaskgraph_core::Paging {
                    limit: std::num::NonZeroU32::new(500).expect("not zero"),
                    token: None,
                },
            })
            .await
            .map_err(|error| format!("the store reads the plan {id}: {error}"))?;
        if !answer.errors.is_empty() {
            return Err(format!("{:?}", answer.errors));
        }
        assert!(answer.next.is_none(), "one page holds this plan");
        Ok(answer
            .items
            .iter()
            .map(|task| {
                let task = serde_json::to_value(task).expect("a task renders");
                (
                    task["item"]["metadata"]["onepipeline.id"]
                        .as_str()
                        .expect("a plan task names its node")
                        .to_owned(),
                    task,
                )
            })
            .collect())
    })
}

/// Every task of `source`, whatever project holds it, by the node id it carries — the whole of
/// what that source holds of any plan.
fn source_nodes(world: &World, source: &str) -> BTreeMap<String, Value> {
    source_items(world, source)
        .into_iter()
        .filter_map(|task| {
            let node = task["item"]["metadata"]["onepipeline.id"]
                .as_str()?
                .to_owned();
            Some((node, task))
        })
        .collect()
}

/// Every task of `source`, whatever project holds it and whether or not it names a node.
fn source_items(world: &World, source: &str) -> Vec<Value> {
    let source = onetaskgraph_plugin_api::SourceName::new(source).expect("a source name");
    world.store_call(|engine| async move {
        let answer = engine
            .tasks(&onetaskgraph_core::TaskRequest {
                sources: vec![source.clone()],
                filters: onetaskgraph_core::Filters::default(),
                priorities: Vec::new(),
                metadata: Vec::new(),
                origin: None,
                projected: Vec::new(),
                project: onetaskgraph_core::ProjectSelector::Any,
                commented_since: None,
                include_members: false,
                paging: onetaskgraph_core::Paging {
                    limit: std::num::NonZeroU32::new(500).expect("not zero"),
                    token: None,
                },
            })
            .await
            .unwrap_or_else(|error| panic!("the store reads {source}: {error}"));
        assert!(answer.errors.is_empty(), "{:?}", answer.errors);
        answer
            .items
            .iter()
            .map(|task| serde_json::to_value(task).expect("a task renders"))
            .collect()
    })
}

fn words(world: &World, home: &str) -> BTreeMap<String, String> {
    words_of(plan_tasks(world, home))
}

/// What `local-md` says of a file whose front matter is not whole: an empty file, or one cut
/// off before its closing `---`.
const TORN_FILE: &str = "expected YAML front matter delimited by ---";

/// [`words`] as a wait beside a live driver reads them: `None` for a read that met a file
/// still being written, which is not yet an answer. The driver's routed copy rewrites the
/// home's project file whole, and `local-md` writes a whole file in place rather than through
/// a rename, so a read that lands inside that write meets a file with no front matter yet.
/// Any other failure is the store's answer, and fails the journey.
fn landed_words(world: &World, home: &str) -> Option<BTreeMap<String, String>> {
    match read_plan_tasks(world, home) {
        Ok(tasks) => Some(words_of(tasks)),
        Err(why) if why.contains(TORN_FILE) => None,
        Err(why) => panic!("{why}"),
    }
}

fn words_of(tasks: BTreeMap<String, Value>) -> BTreeMap<String, String> {
    tasks
        .into_iter()
        .map(|(node, task)| {
            let word = task["item"]["status"]["name"]
                .as_str()
                .expect("a status word")
                .to_owned();
            (node, word)
        })
        .collect()
}

fn sources(world: &World, home: &str) -> BTreeMap<String, String> {
    plan_tasks(world, home)
        .into_iter()
        .map(|(node, task)| {
            let id = task["id"].as_str().expect("a qualified id");
            let (source, _) = id.split_once(':').expect("a qualified id");
            (node, source.to_owned())
        })
        .collect()
}

/// Wait for the run `name` of `plan` to settle.
///
/// A node dispatches only once its dependencies settle, so a run whose edges make a chain is
/// that many dispatches long rather than one step: the wait allows each node on the plan's
/// longest chain one step.
fn until_settled(world: &World, name: &str, plan: &Value) {
    until_settled_on(world, &RealClock::started(), name, plan);
}

/// [`until_settled`], with its deadline read from `clock`.
fn until_settled_on(world: &World, clock: &dyn Clock, name: &str, plan: &Value) {
    world.until_within_on(
        clock,
        settling_patience(plan),
        "the run to settle",
        |world| world.run_file(name, "result.json").is_file(),
    );
}

fn position(journal: &[Value], kind: &str, node: &str) -> usize {
    journal
        .iter()
        .position(|event| event["kind"] == kind && event["labels"]["node"] == node)
        .unwrap_or_else(|| panic!("the journal holds no {kind} for {node}"))
}

fn result_of(world: &World, run: &str) -> BTreeMap<String, String> {
    let result = world.run_json(run, "result.json");
    assert_eq!(result["run_id"], run, "{result}");
    result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .map(|node| {
            (
                node["id"].as_str().expect("an id").to_owned(),
                node["status"].as_str().expect("a status").to_owned(),
            )
        })
        .collect()
}

/// One launch of a home project reads its member's tasks beside its own and runs them as one
/// graph: one run, every node of both sources in it, each dispatched only once what it depends
/// on in either source has settled. Before the first dispatch every item not yet dispatched
/// reads `queued` in its own source, and once the run settles each reads its settled word
/// there — and neither source holds an item for a task of the other.
#[test]
fn a_plan_spanning_two_sources_runs_as_one_graph_and_settles_each_task_where_it_lives() {
    let world = a_routed_world("multi-source-run");
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    for node in ["core", "adopt", "ship"] {
        world.script(&format!("{node}.work"), &format!("{node} wrote this\n"));
    }
    let name = "spanning";
    // `adopt` depends on a home task, and `ship` on the member task: an edge each way.
    let plan = plan_of(
        name,
        vec![
            on(HOME, "core", &[]),
            on(ROUTED, "adopt", &["core"]),
            on(HOME, "ship", &["adopt"]),
        ],
    );
    let home = filed(&world, name, &plan);
    assert_eq!(
        sources(&world, &home),
        BTreeMap::from([
            ("core".to_owned(), STORE_SOURCE.to_owned()),
            ("adopt".to_owned(), MEMBERS.to_owned()),
            ("ship".to_owned(), STORE_SOURCE.to_owned()),
        ]),
        "the store did not route the plan as the journey needs"
    );

    let core = world.rendezvous("core");
    world.run(&["start", &home, "--detach"]).exited(0);
    let dispatched = core.arrived();
    assert_eq!(world.events_of(name, "node-dispatched").len(), 1);
    let board = words(&world, &home);
    for node in ["adopt", "ship"] {
        assert_eq!(
            board.get(node).map(String::as_str),
            Some("queued"),
            "{node} was not claimed in its own source before the first dispatch: {board:?}"
        );
    }
    dispatched.release();
    until_settled(&world, name, &plan);

    assert_eq!(
        result_of(&world, name),
        BTreeMap::from([
            ("core".to_owned(), "done".to_owned()),
            ("adopt".to_owned(), "done".to_owned()),
            ("ship".to_owned(), "done".to_owned()),
        ])
    );
    let journal = world.journal(name);
    assert!(
        position(&journal, "node-settled", "core") < position(&journal, "node-dispatched", "adopt"),
        "the member task was dispatched before the home task it depends on settled"
    );
    assert!(
        position(&journal, "node-settled", "adopt") < position(&journal, "node-dispatched", "ship"),
        "the home task was dispatched before the member task it depends on settled"
    );

    world.until_store("every item to read done where it lives", |world| {
        landed_words(world, &home).is_some_and(|board| board.values().all(|word| word == "done"))
    });
    let tasks = plan_tasks(&world, &home);
    for (node, task) in &tasks {
        assert_eq!(
            task["item"]["metadata"]["onepipeline.settlement"]["status"], "done",
            "{node}'s item carries no settlement: {task}"
        );
    }
    let held = |source: &str| -> Vec<String> { source_nodes(&world, source).into_keys().collect() };
    assert_eq!(held(STORE_SOURCE), ["core", "ship"]);
    assert_eq!(held(MEMBERS), ["adopt"]);
}

/// A chain that crosses sources runs one dispatch at a time, so the run's settlement is waited
/// out across every dispatch on it: a settlement wait started while the first dispatch is held
/// in flight outlasts a single step's budget as the chain's dispatches spend most of a step
/// each, and sees the run settle once the last of them has.
///
/// Each dispatch is held in flight at the double while the wait's clock is moved on by most of
/// a step, so by the second dispatch the wait has spent more than one step; the wait is the
/// journey's own [`until_settled_on`], read against a [`ManualClock`], and the engine runs
/// for real throughout.
#[test]
fn a_settlement_wait_outlasts_one_step_while_each_dispatch_on_a_cross_source_chain_is_held() {
    // Most of a step: the chain's three dispatches spend more than one step together, and
    // less than one step each.
    const IN_FLIGHT: std::time::Duration =
        std::time::Duration::from_secs(ONE_STEP.as_secs() * 9 / 10);
    let world = a_routed_world("multi-source-chain");
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    let chain = ["core", "adopt", "ship"];
    for node in chain {
        world.script(&format!("{node}.work"), &format!("{node} wrote this\n"));
    }
    let name = "chain";
    let plan = plan_of(
        name,
        vec![
            on(HOME, "core", &[]),
            on(ROUTED, "adopt", &["core"]),
            on(HOME, "ship", &["adopt"]),
        ],
    );
    let home = filed(&world, name, &plan);
    let holds = chain.map(|node| world.rendezvous(node));
    let clock = ManualClock::default();

    world.run(&["start", &home, "--detach"]).exited(0);
    let mut first = Some(holds[0].arrived());
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| until_settled_on(&world, &clock, name, &plan));
        // Dropped before the scope joins the wait, on a failure here as on success: the wait
        // ends at its next look rather than holding the scope on a clock nothing moves.
        let _expiry = clock.expiring();
        // The wait sets its deadline at its first read, and has looked again by the second:
        // every move below is spent from that deadline, not before it was set.
        assert!(
            waited(|| clock.read_again() || waiter.is_finished()),
            "the settlement wait never started reading its clock"
        );
        assert!(
            !waiter.is_finished(),
            "the settlement wait ended before any time was spent"
        );
        let mut spent = std::time::Duration::ZERO;
        for (at, hold) in holds.iter().enumerate() {
            let held = first.take().unwrap_or_else(|| hold.arrived());
            let journal = world.journal(name);
            let dispatched: Vec<&str> = chain
                .iter()
                .copied()
                .filter(|node| {
                    journal.iter().any(|event| {
                        event["kind"] == "node-dispatched" && event["labels"]["node"] == *node
                    })
                })
                .collect();
            assert_eq!(
                dispatched,
                chain[..=at],
                "{} was held in flight, and the dispatches were not the chain up to it",
                chain[at]
            );
            if let Some(before) = at.checked_sub(1) {
                assert!(
                    position(&journal, "node-settled", chain[before])
                        < position(&journal, "node-dispatched", chain[at]),
                    "{} was dispatched before {} settled",
                    chain[at],
                    chain[before]
                );
            }
            assert!(
                !world.run_file(name, "result.json").exists(),
                "the run settled while {} was in flight",
                chain[at]
            );
            clock.advance(IN_FLIGHT);
            spent += IN_FLIGHT;
            assert!(
                waited(|| clock.read_again() || waiter.is_finished()),
                "the settlement wait never looked at the clock again"
            );
            assert!(
                !waiter.is_finished(),
                "the settlement wait ended {spent:?} into a run whose dispatch of {} was still \
                 in flight",
                chain[at]
            );
            held.release();
        }
        // The wait's own clock no longer moves, so the backstop on a run that never settles is
        // the wall clock's.
        world.until("the run to settle", |world| {
            world.run_file(name, "result.json").is_file()
        });
        waiter
            .join()
            .expect("the settlement wait saw the run settle once its last dispatch was let go");
    });
    assert_eq!(
        result_of(&world, name),
        chain
            .iter()
            .map(|node| ((*node).to_owned(), "done".to_owned()))
            .collect()
    );
}

/// A refused home read during routed initial creation is reported once and recovers on edit.
#[test]
fn a_routed_first_add_reports_a_refused_home_read_without_retrying_it() {
    let name = "routed-read-refused";
    let world = a_routed_world(name).through_scripted_source();
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    world.script("core.work", "core wrote this\n");
    world.script("extra.work", "extra wrote this\n");
    world.script("core.wait", "hold");
    let home = filed(&world, name, &plan_of(name, vec![on(HOME, "core", &[])]));
    world.run(&["start", &home, "--detach"]).exited(0);
    world.until_store("the initial projection", |world| {
        landed_words(world, &home)
            .is_some_and(|board| board.get("core").map(String::as_str) == Some("in progress"))
    });
    // Running status precedes session-opened. Wait for the dispatch metadata too, so
    // the core's later session projection cannot be mistaken for a retry of the add.
    world.until_store("the core dispatch to reach the board", |world| {
        read_plan_tasks(world, &home).is_ok_and(|tasks| {
            tasks["core"]["item"]["metadata"]["onepipeline.dispatch"]["branch"]
                == format!("{name}/core")
        })
    });
    world.until("the initial command to end", |world| {
        world
            .store_calls()
            .last()
            .is_some_and(|call| call[0] == "end_command")
    });
    let reads = world.store_asked("get_project");
    let writes = world.store_asked("write_project");
    world.store_refuses(
        "get_project",
        &json!({"kind": "refused", "message": "home read denied"}),
    );
    // One parked add has one stable graph state: no dispatch or dependency transition.
    let mut extra = on(ROUTED, "extra", &[]);
    extra["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 3, "commands": [
                {"op": "add", "node": extra}
            ]})
            .to_string(),
        )
        .exited(0);
    let paths = onepipeline::views::RunPaths::under(&world.runs, name);
    world.until("the added node's stable parked state", |_| {
        onepipeline::views::RunView::open(&paths)
            .unwrap()
            .state
            .statuses()
            .get("extra")
            .map(|status| status.as_str())
            == Some("parked")
    });
    world.until("the stable graph's failed projection", |world| {
        crate::linear_writeback::projection_records(world, name)
            .iter()
            .any(|record| record["outcome"] == "failed" && record["calls"]["project-show"] == 1)
    });
    world.until_run_file_holds(name, "driver.log", "the store refused it");
    let log = std::fs::read_to_string(world.run_file(name, "driver.log")).unwrap();
    assert!(
        log.contains("home read denied") && log.contains("class: refused, kind: refused"),
        "{log}"
    );
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_secs(8));
    assert_eq!(world.store_asked("get_project"), reads + 1);
    assert_eq!(world.store_asked("write_project"), writes);
    assert!(!landed_words(&world, &home).unwrap().contains_key("extra"));
    world.store_stops_refusing("get_project");
    world.run_with_stdin(&["reply", name], &json!({"version": 3, "commands": [
        {"op": "note", "id": "extra", "addressee": "worker", "text": "the home is readable again", "deliver": "next"}
    ]}).to_string()).exited(0);
    world.until_store("the routed creation to recover", |world| {
        landed_words(world, &home)
            .is_some_and(|board| board.get("extra").map(String::as_str) == Some("parked"))
    });
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 3, "commands": [
                {"op": "requeue", "id": "extra"}
            ]})
            .to_string(),
        )
        .exited(0);
    world.release("core.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    let result = world.run_json(name, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
}

/// A live `add` whose node names a repository the home's source routes elsewhere lands in that
/// source, in a member project the store's routed copy creates for it because the plan had none
/// there — and the added task's settlement is written there.
#[test]
fn a_live_add_routed_to_the_second_source_lands_in_a_member_project_created_for_it() {
    let world = a_routed_world("multi-source-add");
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    for node in ["core", "adopt", "ship"] {
        world.script(&format!("{node}.work"), &format!("{node} wrote this\n"));
    }
    world.script("core.wait", "hold");
    let name = "growing";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![on(HOME, "core", &[]), on(HOME, "ship", &["core"])],
        ),
    );
    let body = "A person's complete project body survives the initial routed copy.\n";
    let home_file = world
        .store()
        .join("projects")
        .join(format!("{}.md", global(&home).native));
    // llmlint: ignore-block[tests_mirror_real_usage] a local-md board is its Markdown folder; appending a body is a person's board edit through that real storage boundary.
    let document = std::fs::read_to_string(&home_file).expect("the home project reads");
    std::fs::write(&home_file, document + body).expect("the person's body is saved");
    // llmlint: ignore-end[tests_mirror_real_usage]
    let read_home = |world: &World| world.store_project(&home)["items"][0]["item"].clone();
    assert!(
        read_home(&world)["metadata"]
            .get("onetaskgraph.members")
            .is_none(),
        "the plan had a member before the add: {}",
        read_home(&world)
    );

    world.run(&["start", &home, "--detach"]).exited(0);
    world.until("the held node to be dispatched", |world| {
        world.events_of(name, "node-dispatched").len() == 1
    });
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": on(ROUTED, "adopt", &["core"])},
            ]})
            .to_string(),
        )
        .exited(0);
    world.until_store("the added task to land in the second source", |world| {
        landed_words(world, &home)
            .is_some_and(|board| board.get("adopt").map(String::as_str) == Some("queued"))
    });
    let shadow = world.run_file(name, "writeback/projects").join(format!(
        "{}.md",
        home.as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ));
    // llmlint: ignore-block[tests_mirror_real_usage] the shadow is the real local-md source the full copy reads; checking its published body proves fallback did not leave an identity-only project.
    let shadow = std::fs::read_to_string(shadow).expect("the full-scope shadow reads");
    let (_, shadow_body) = shadow
        .strip_prefix("---\n")
        .and_then(|text| text.split_once("---\n"))
        .expect("the shadow has complete front matter");
    assert_eq!(shadow_body.trim(), body.trim());
    // llmlint: ignore-end[tests_mirror_real_usage]
    // A stop reads the landed baseline back in a process of its own. The added item is in a
    // source the launch read no task from, so only the home's member list, which now names the
    // member the store created, makes it the run's: read whole, it is released where it lives.
    world
        .run(&["stop", name])
        .exited(0)
        .err_lacks("write-back cannot read");
    assert_eq!(
        words(&world, &home).get("adopt").map(String::as_str),
        Some("todo"),
        "the stop did not release the added item in the member's source"
    );
    world.run(&["adopt", name, "--detach"]).exited(0);
    world.release("core.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(
        result_of(&world, name),
        BTreeMap::from([
            ("core".to_owned(), "done".to_owned()),
            ("ship".to_owned(), "done".to_owned()),
            ("adopt".to_owned(), "done".to_owned()),
        ])
    );

    world.until_store(
        "the added task's settlement to land where it lives",
        |world| {
            landed_words(world, &home)
                .is_some_and(|board| board.get("adopt").map(String::as_str) == Some("done"))
        },
    );
    let member = read_home(&world)["metadata"]["onetaskgraph.members"].clone();
    let member = member
        .as_array()
        .and_then(|members| members.first())
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the home names no member: {}", read_home(&world)))
        .to_owned();
    assert!(member.starts_with(&format!("{MEMBERS}:")), "{member}");
    assert_eq!(
        world.store_project(&member)["items"][0]["item"]["metadata"]["onetaskgraph.member_of"],
        home.as_str()
    );
    let adopt = &source_nodes(&world, MEMBERS)["adopt"];
    assert_eq!(
        adopt["item"]["project"],
        member.split_once(':').expect("an id").1
    );
    assert_eq!(
        adopt["item"]["metadata"]["onepipeline.settlement"]["status"],
        "done"
    );
    assert!(
        !source_nodes(&world, STORE_SOURCE).contains_key("adopt"),
        "the home's source holds an item for the routed task"
    );
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey proves
// the order a stop in `src/driver.rs` and the write-back worker in `src/writeback.rs`
// take the landing in, so any change under `src/` can move it. `nx.base.json`'s
// `noteJourneySource`, the one separately edged Rust test input, itself begins
// `{workspaceRoot}/src/**/*`, so no narrower edge exists.
/// A stop made while the routed copy of a live `add` has landed its item and the landed
/// baseline does not say so yet — the window in which a stop's release, which reads only that
/// baseline, could not find the item — waits for the attempt to be recorded before it ends the
/// driver, and releases the item where it lives.
#[test]
fn a_stop_while_an_added_item_is_landing_waits_for_it_and_releases_the_item() {
    use std::io::{BufRead, Write};
    use std::process::Stdio;

    let world = a_routed_world("multi-source-add-landing");
    let gate = std::net::TcpListener::bind("127.0.0.1:0").expect("the landing peer listens");
    gate.set_nonblocking(true).expect("the gate can be checked");
    // llmlint: ignore-block[tests_mirror_real_usage] the window is the instant between the
    // store answering the copy and the baseline's save, which no hold of the doubles reaches;
    // the ordering gate holds the real worker there. The add, the stop and every assertion go
    // through the compiled binary and the real store.
    let world = world.with_env(
        "ONEPIPELINE_TEST_PROJECTION_LANDED_GATE",
        &gate.local_addr().expect("the gate address").to_string(),
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    world.script("core.work", "core wrote this\n");
    world.script("core.wait", "hold");
    let name = "landing";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![on(HOME, "core", &[]), on(HOME, "ship", &["core"])],
        ),
    );
    world.run(&["start", &home, "--detach"]).exited(0);
    world.until("the held node to be dispatched", |world| {
        world.events_of(name, "node-dispatched").len() == 1
    });
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": on(ROUTED, "adopt", &["core"])},
            ]})
            .to_string(),
        )
        .exited(0);
    let mut held = None;
    world.until(
        "the driver to hold the added item's landed copy",
        |_| match gate.accept() {
            Ok((stream, _)) => {
                held = Some(stream);
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("the landing peer cannot accept the driver: {error}"),
        },
    );
    assert_eq!(
        words(&world, &home).get("adopt").map(String::as_str),
        Some("queued"),
        "the held copy had not landed the added item"
    );
    let baseline = world.run_json(name, "writeback-landed.json");
    assert!(
        baseline["items"].get("adopt").is_none(),
        "the baseline already named the added item, so the window was not held: {baseline}"
    );

    let mut stopping = world
        .cmd(&["stop", name])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the stop starts");
    let (said, heard) = std::sync::mpsc::channel();
    let stderr = stopping.stderr.take().expect("the stop's stderr");
    let reader = std::thread::spawn(move || {
        let mut all = String::new();
        for line in std::io::BufReader::new(stderr).lines() {
            let line = line.expect("the stop's stderr reads");
            let _ = said.send(line.clone());
            all.push_str(&line);
            all.push('\n');
        }
        all
    });
    let mut waiting = false;
    world.until("the stop to wait for the landing, or to end", |_| {
        waiting |= heard
            .try_iter()
            .any(|line| line.contains("projection in flight to land"));
        waiting || stopping.try_wait().expect("the stop is there").is_some()
    });
    // llmlint: ignore-block[tests_mirror_real_usage] the held worker is let go only once the
    // real stop has said it is waiting for it, so the stop cannot have ended the driver inside
    // the window first.
    if let Some(mut stream) = held {
        let _ = stream.write_all(b"go");
    }
    // llmlint: ignore-end[tests_mirror_real_usage]
    let status = stopping.wait().expect("the stop ends");
    let stderr = reader.join().expect("the stop's stderr was read");
    assert!(status.success(), "the stop failed: {status:?}\n{stderr}");
    assert_eq!(
        words(&world, &home).get("adopt").map(String::as_str),
        Some("todo"),
        "the stop did not release the added item in the member's source: {stderr}"
    );
    assert!(
        waiting,
        "the stop ended the driver inside the landing: {stderr}"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A stop releases every item of the plan the run never started, in whichever source it lives,
/// and an adopting driver — a process of its own, reading the run's landed baseline back with
/// items in both sources — claims them there again.
#[test]
fn a_stop_releases_and_an_adoption_reclaims_the_unstarted_items_of_both_sources() {
    let world = a_routed_world("multi-source-stop");
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    world.script("core.wait", "hold");
    let name = "stopping";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![
                on(HOME, "core", &[]),
                on(ROUTED, "adopt", &["core"]),
                on(HOME, "ship", &["adopt"]),
            ],
        ),
    );
    world.run(&["start", &home, "--detach"]).exited(0);
    world.until_store("the run's claim to reach both sources", |world| {
        let Some(board) = landed_words(world, &home) else {
            return false;
        };
        board.get("adopt").map(String::as_str) == Some("queued")
            && board.get("ship").map(String::as_str) == Some("queued")
    });

    // The stop reads the baseline back whole: an item in the member's source is one of this
    // run's, not a file it cannot read.
    world
        .run(&["stop", name])
        .exited(0)
        .err_lacks("write-back cannot read");
    let board = words(&world, &home);
    for node in ["adopt", "ship"] {
        assert_eq!(
            board.get(node).map(String::as_str),
            Some("todo"),
            "{node}, which the stopped run never started, is still claimed: {board:?}"
        );
    }

    world.run(&["adopt", name, "--detach"]).exited(0);
    world.until_store(
        "the adopted driver's claim to reach both sources",
        |world| {
            let Some(board) = landed_words(world, &home) else {
                return false;
            };
            board.get("adopt").map(String::as_str) == Some("queued")
                && board.get("ship").map(String::as_str) == Some("queued")
        },
    );
    world.run(&["stop", name]).exited(0);
    let held = |source: &str| -> Vec<String> { source_nodes(&world, source).into_keys().collect() };
    assert_eq!(held(STORE_SOURCE), ["core", "ship"]);
    assert_eq!(held(MEMBERS), ["adopt"]);
}

fn records(world: &World, run: &str) -> Vec<Value> {
    std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record line is JSON"))
        .collect()
}

/// A route the plan's source declares is not a member of the plan until the store has created
/// one there. A landed baseline naming an item in a source the plan source routes to, but where
/// the home has no member, is refused when a driver reads it back, and each item is read by its
/// own id instead.
#[test]
fn a_baseline_item_in_a_routed_source_with_no_member_there_is_refused() {
    let world = a_routed_world("multi-source-unvouched");
    let _service = world.repository("local-direct", &[]);
    world.script("core.wait", "hold");
    let name = "unvouched";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![on(HOME, "core", &[]), on(HOME, "ship", &["core"])],
        ),
    );
    world.run(&["start", &home, "--detach"]).exited(0);
    world.until_store("the run's claim to reach the board", |world| {
        landed_words(world, &home)
            .is_some_and(|board| board.get("ship").map(String::as_str) == Some("queued"))
    });
    world.run(&["stop", name]).exited(0);
    assert!(
        world.store_project(&home)["items"][0]["item"]["metadata"]
            .get("onetaskgraph.members")
            .is_none(),
        "the plan has a member, so the routed source is not one it lacks"
    );

    let path = world.run_file(name, "writeback-landed.json");
    let stray = format!("{MEMBERS}:{}/001-ship", project_id(name));
    // llmlint: ignore-block[tests_mirror_real_usage] no invocation of this build writes a
    // baseline naming a source the run has no member in, which is the point: a file naming one
    // is what the read-back must refuse, and writing it is the only way to hand the driver one.
    let mut landed: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("the baseline")).expect("JSON");
    landed["items"]["ship"]["destination"] = json!(stray);
    std::fs::write(&path, landed.to_string()).expect("the baseline is rewritten");
    // llmlint: ignore-end[tests_mirror_real_usage]

    let mark = records(&world, name).len();
    world.run(&["adopt", name, "--detach"]).exited(0);
    world.until("the adopted driver's first projection", |world| {
        records(world, name).len() > mark
    });
    let log = std::fs::read_to_string(world.run_file(name, "driver.log")).expect("the log");
    assert!(
        log.contains(&format!("cannot read {}", path.display()))
            && log.contains(&format!(
                "`destination` '{stray}' is not an item of this run's destination"
            )),
        "the driver took an item in a source with no member as the run's:\n{log}"
    );
    world.run(&["stop", name]).exited(0);
    assert!(
        source_nodes(&world, MEMBERS).is_empty(),
        "the routed source holds an item of a plan with no member there"
    );
}

/// A run an older build started holds no landed baseline, so an adopting driver reads each
/// lineage once by the id its task was read out of — a member task's in the member's own source,
/// which its task record names — and claims each item where it lives, creating nothing.
#[test]
fn an_adoption_with_no_baseline_reads_a_member_task_by_its_id_in_its_own_source() {
    let world = a_routed_world("multi-source-cold");
    let _service = world.repository("local-direct", &[]);
    let _engine = world.extra_repository("engine");
    world.script("core.wait", "hold");
    let name = "cold";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![
                on(HOME, "core", &[]),
                on(ROUTED, "adopt", &["core"]),
                on(HOME, "ship", &["adopt"]),
            ],
        ),
    );
    world.run(&["start", &home, "--detach"]).exited(0);
    world.until_store("the run's claim to reach both sources", |world| {
        let Some(board) = landed_words(world, &home) else {
            return false;
        };
        board.get("adopt").map(String::as_str) == Some("queued")
            && board.get("ship").map(String::as_str) == Some("queued")
    });
    world.run(&["stop", name]).exited(0);
    assert_eq!(
        words(&world, &home).get("adopt").map(String::as_str),
        Some("todo")
    );
    let plan = world.run_json(name, "plan.json");
    let adopt = plan["tasks"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == "adopt")
        .expect("the member's node");
    assert_eq!(adopt["task_record"]["source"], MEMBERS, "{adopt}");

    // llmlint: ignore[tests_mirror_real_usage] a run directory an older build left holds no landed baseline, and no invocation of this build produces one without it: every launch seeds the file. Removing it is exactly that directory, as `writeback_projections` states it.
    std::fs::remove_file(world.run_file(name, "writeback-landed.json")).expect("a seeded baseline");
    let mark = records(&world, name).len();
    world.run(&["adopt", name, "--detach"]).exited(0);
    // The record is appended after the attempt ends its store command, so the board can show
    // the claim before the attempt's record exists: wait for both. The record is taken from the
    // read that satisfied the wait, because `records` reads a file it cannot open as empty and a
    // second read can lose a transient Windows sharing violation the first one did not.
    let mut seen = Vec::new();
    world.until_store(
        "the adopted driver's claim to reach both sources, and its record",
        |world| {
            let Some(board) = landed_words(world, &home) else {
                return false;
            };
            seen = records(world, name);
            board.get("adopt").map(String::as_str) == Some("queued")
                && board.get("ship").map(String::as_str) == Some("queued")
                && seen.len() > mark
        },
    );
    let first = seen
        .get(mark)
        .cloned()
        .expect("the adopted driver's first attempt");
    assert_eq!(first["outcome"], "projected", "{first}");
    assert_eq!(first["calls"]["task-show"], 3, "{first}");
    assert!(
        first["calls"].get("project-copy").is_none(),
        "a lineage the run knew an item for was created again: {first}"
    );
    world.run(&["stop", name]).exited(0);
    let held = |source: &str| -> Vec<String> { source_nodes(&world, source).into_keys().collect() };
    assert_eq!(held(STORE_SOURCE), ["core", "ship"]);
    assert_eq!(held(MEMBERS), ["adopt"]);
}

/// A home whose `onetaskgraph.members` breaks the store's rule for the list — not a list, an
/// entry that is no qualified id, a member in the home's own source, two in one source — is a
/// plan this build cannot read: the launch refuses it naming the home and why, and mints no
/// run, rather than running the plan as though it had fewer members.
#[test]
fn a_home_whose_member_list_breaks_the_stores_rule_is_not_launched() {
    let world = a_routed_world("multi-source-malformed");
    let name = "malformed";
    let home = filed(&world, name, &plan_of(name, vec![on(HOME, "core", &[])]));
    let document = world
        .store()
        .join("projects")
        .join(format!("{}.md", project_id(name)));
    let authored = std::fs::read_to_string(&document).expect("the home's document");
    for (members, why) in [
        ("members:board", "is not a list"),
        ("[bare]", "which is not a qualified id"),
        ("[\"plans:other\"]", "a second project in plans"),
        (
            "[\"members:a\", \"members:b\"]",
            "a second project in members",
        ),
    ] {
        // llmlint: ignore-block[tests_mirror_real_usage] a `local-md` home *is* its Markdown
        // document, and a member list a person or another tool wrote wrongly is exactly these
        // bytes; the store's routed writes never produce one, so writing it is the only way to
        // hand a launch one.
        let edited = authored.replacen(
            "metadata:\n",
            &format!("metadata:\n  onetaskgraph.members: {members}\n"),
            1,
        );
        assert_ne!(edited, authored, "the home's document holds no metadata");
        std::fs::write(&document, edited).expect("the home's document is rewritten");
        // llmlint: ignore-end[tests_mirror_real_usage]
        world
            .run(&["start", &home, "--detach"])
            .exited(2)
            .err_has(&home)
            .err_has(why);
        assert!(
            !world.run_file(name, "launch.json").exists(),
            "a run was minted over the member list {members}"
        );
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what this journey
// guards is the text the `local-md` this crate links refuses a torn document with — a
// `Cargo.lock` move, which only this crate's own project sees — so an edge narrower than this
// target would drop it out of `nx affected` for exactly the change it exists to catch.
/// [`TORN_FILE`] is what `local-md` itself says of a home document caught mid-write, read back
/// through the real store: an empty document and one cut off before its closing `---` are both
/// refused with it and waited out by [`landed_words`], while a document malformed any other way
/// is still the store's answer and fails the wait. `local-md` builds the text inside a private
/// function, so this journey is what holds the copy here to it.
#[test]
fn a_home_document_caught_mid_write_is_refused_with_the_text_a_wait_treats_as_torn() {
    let world = a_routed_world("multi-source-torn-read");
    let name = "torn";
    let home = filed(&world, name, &plan_of(name, vec![on(HOME, "core", &[])]));
    let document = world
        .store()
        .join("projects")
        .join(format!("{}.md", project_id(name)));
    let authored = std::fs::read_to_string(&document).expect("the home's document");
    let whole = words(&world, &home);
    let (front, _) = authored
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---"))
        .expect("the home's document opens with front matter");
    // llmlint: ignore-block[tests_mirror_real_usage] the states are the bytes `local-md`'s own
    // in-place rewrite of the home passes through, which no hold of the store reaches; the read
    // and the wait are the real ones.
    for (torn, state) in [
        (String::new(), "an empty document"),
        (
            format!("---\n{front}\n"),
            "front matter cut off before its close",
        ),
    ] {
        std::fs::write(&document, &torn).expect("the home's document is torn");
        let refused =
            read_plan_tasks(&world, &home).expect_err(&format!("the store read {state} as a plan"));
        assert!(
            refused.contains(TORN_FILE),
            "the store no longer refuses {state} with the text a wait treats as torn: {refused}"
        );
        assert_eq!(
            landed_words(&world, &home),
            None,
            "{state} was not waited out"
        );
    }
    std::fs::write(&document, format!("---\n{front}\n  - [unclosed\n---\n"))
        .expect("the home's document is malformed");
    // llmlint: ignore-end[tests_mirror_real_usage]
    let refused = read_plan_tasks(&world, &home).expect_err("the store read malformed YAML");
    assert!(
        !refused.contains(TORN_FILE),
        "malformed YAML reads as torn, so a wait would never fail on it: {refused}"
    );
    let failed =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| landed_words(&world, &home)));
    assert!(
        failed.is_err(),
        "a wait took malformed YAML as not yet settled"
    );

    std::fs::write(&document, &authored).expect("the home's document is restored");
    assert_eq!(
        landed_words(&world, &home),
        Some(whole),
        "the whole document did not read back as it did before it was torn"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A plan's design document that links each detail out to the section of the task owning it
/// — `[budgets](<task's file>#budgets)` — arrives on the board pointing at the board's own copy
/// of that task with the fragment kept, once the plan's tasks are filed and the document is
/// copied after them with the store's document copy, as an operator's tooling does. A path
/// naming no record of the plan is left as it was written, and counted as nothing.
#[test]
fn a_design_documents_fragment_link_to_a_filed_task_lands_on_that_tasks_copy() {
    let world = a_routed_world("multi-source-fragment-link");
    let name = "linked";
    let home = filed(
        &world,
        name,
        &plan_of(
            name,
            vec![on(HOME, "core", &[]), on(HOME, "ship", &["core"])],
        ),
    );
    let project = project_id(name);
    let draft = std::fs::canonicalize(root_of(&world, DRAFT)).expect("the draft source exists");
    let authored = draft.join("tasks").join(&project).join("000-core.md");
    assert!(
        authored.is_file(),
        "the draft holds no {}",
        authored.display()
    );
    let authored = authored.to_string_lossy().into_owned();
    let gone = draft.join("tasks").join(&project).join("009-gone.md");
    let gone = gone.to_string_lossy().into_owned();
    world.write_item(
        &draft.join("documents").join("design.md"),
        &[("title", json!("Design")), ("project", json!(project))],
        &format!(
            "## Budgets\nSee [core's budgets]({authored}#budgets).\n\
             Not filed: [gone]({gone}#budgets).\n"
        ),
    );

    let design = global(&format!("{DRAFT}:design"));
    let (report, landed) = world.store_call(|engine| async move {
        let report = engine
            .copy(&onetaskgraph_core::CopyRequest {
                items: onetaskgraph_core::CopyItems::new(vec![design]).expect("one item"),
                scope: onetaskgraph_core::CopyScope::Documents,
                destination: onetaskgraph_plugin_api::SourceName::new(STORE_SOURCE)
                    .expect("a source name"),
                status_policy: onetaskgraph_core::StatusPolicy::Source,
                target_task: None,
                into: None,
                match_by: None,
                recreate: false,
                create: false,
                dry_run: false,
                comments: false,
                no_link: false,
                expect: None,
                statuses: Vec::new(),
                conditions: onetaskgraph_core::CopyConditions::default(),
            })
            .await
            .unwrap_or_else(|error| panic!("the document copy runs: {error}"));
        let id = report
            .items
            .first()
            .and_then(|item| item.action.destination())
            .unwrap_or_else(|| panic!("the copy reports where the document landed: {report:?}"))
            .clone();
        let landed = engine
            .document(&id)
            .await
            .unwrap_or_else(|error| panic!("the store reads the copied document {id}: {error}"));
        (
            report,
            serde_json::to_value(&landed).expect("a document renders"),
        )
    });
    assert_eq!(
        (report.references_rewritten, report.references_unresolved),
        (1, 0),
        "{report:?}"
    );

    let board = plan_tasks(&world, &home);
    let core = board["core"]["item"]["location"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("the filed task names no location: {}", board["core"]));
    assert!(
        core.starts_with(
            &*std::fs::canonicalize(world.store())
                .expect("the store")
                .to_string_lossy()
        ),
        "the filed task is not on the board: {core}"
    );
    let content = landed["items"][0]["item"]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document holds no content: {landed}"));
    // A folder of Markdown writes a section link relative to the linking record's own file,
    // so the link is read back the way a Markdown viewer follows it: from the board's copy of
    // the document to the file it names.
    let document = landed["items"][0]["item"]["location"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document names no location: {landed}"));
    let link = content
        .split_once("See [core's budgets](")
        .and_then(|(_, rest)| rest.split_once("#budgets)"))
        .map(|(path, _)| path)
        .unwrap_or_else(|| panic!("the copied document holds no section link to core: {content}"));
    assert!(
        std::path::Path::new(link).is_relative(),
        "the board's link to core is not relative to the document: {link}"
    );
    let followed = std::path::Path::new(document)
        .parent()
        .expect("the copied document sits in a folder")
        .join(link);
    assert_eq!(
        std::fs::canonicalize(&followed)
            .unwrap_or_else(|error| panic!("{} names no file: {error}", followed.display())),
        std::path::PathBuf::from(core),
        "the board's link from {document} does not reach its copy of core"
    );
    assert_eq!(
        content,
        format!(
            "## Budgets\nSee [core's budgets]({link}#budgets).\n\
             Not filed: [gone]({gone}#budgets).\n"
        ),
        "the link did not land on the board's copy of the task with its fragment kept"
    );
}

/// The design document a plan's author approves is written privately beside its tasks, naming
/// them by relative paths: a table cell, a reference-style definition, an inline link. Copied
/// to a public board after the plan's tasks, each of those points at the board's own copy of the
/// task rather than being blanked, and a path to a task the board does not hold is removed
/// and counted unresolved, so the public document never names a private record.
#[test]
fn a_private_documents_references_point_at_the_tasks_a_public_board_already_holds() {
    let world = a_routed_world("multi-source-private-references")
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__VISIBILITY", "private")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "public")
        .with_env("ONETASKGRAPH_SOURCES__MEMBERS__VISIBILITY", "public");
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    let name = "referenced";
    let project = project_id(name);
    // The board already holds another plan under the draft's own id, so its copy of this one
    // sits under another folder and a private path left as written would not reach it.
    world.write_item(
        &world.store().join("projects").join(format!("{project}.md")),
        &[("title", json!("Another plan"))],
        "",
    );
    let home = world.on_onevcs(|| {
        filed(
            &world,
            name,
            &plan_of(name, vec![crate::harness::agent("core", &[])]),
        )
    });
    let draft = root_of(&world, DRAFT);
    let tasks = draft.join("tasks").join(&project);
    assert!(
        tasks.join("000-core.md").is_file(),
        "the draft holds no core"
    );
    // A record of the same private plan, drafted after the board took its copy of the tasks.
    world.write_item(
        &tasks.join("001-later.md"),
        &[("title", json!("Later")), ("project", json!(project))],
        "## What\nNot on the board yet.\n",
    );
    let private_core = format!("../tasks/{project}/000-core.md");
    let private_later = format!("../tasks/{project}/001-later.md");
    world.write_item(
        &draft.join("documents").join("design.md"),
        &[("title", json!("Design")), ("project", json!(project))],
        &format!(
            "## Tasks\n\n| Task | Location |\n| --- | --- |\n| core | {private_core} |\n\
             | later | {private_later} |\n\n\
             See [core's budgets]({private_core}#budgets) and [the budget][budget].\n\n\
             [budget]: {private_core}#budgets\n"
        ),
    );

    let design = global(&format!("{DRAFT}:design"));
    let (report, landed) = world.on_onevcs(|| {
        world.store_call(|engine| async move {
            let report = engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![design]).expect("one item"),
                    scope: onetaskgraph_core::CopyScope::Documents,
                    destination: onetaskgraph_plugin_api::SourceName::new(STORE_SOURCE)
                        .expect("a source name"),
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .unwrap_or_else(|error| panic!("the document copy runs: {error}"));
            let id = report
                .items
                .first()
                .and_then(|item| item.action.destination())
                .unwrap_or_else(|| panic!("the copy reports where the document landed: {report:?}"))
                .clone();
            let landed = engine.document(&id).await.unwrap_or_else(|error| {
                panic!("the store reads the copied document {id}: {error}")
            });
            (
                report,
                serde_json::to_value(&landed).expect("a document renders"),
            )
        })
    });
    assert_eq!(
        (report.references_rewritten, report.references_unresolved),
        (3, 1),
        "{report:?}"
    );

    let board = plan_tasks(&world, &home);
    let core = board["core"]["item"]["location"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("the filed task names no location: {}", board["core"]));
    let document = &landed["items"][0]["item"];
    let content = document["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document holds no content: {landed}"));
    let location = document["location"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document names no location: {landed}"));
    let link = content
        .split_once("See [core's budgets](")
        .and_then(|(_, rest)| rest.split_once("#budgets)"))
        .map(|(path, _)| path)
        .unwrap_or_else(|| panic!("the copied document holds no link to core: {content}"));
    let followed = std::path::Path::new(location)
        .parent()
        .expect("the copied document sits in a folder")
        .join(link);
    assert_eq!(
        std::fs::canonicalize(&followed)
            .unwrap_or_else(|error| panic!("{} names no file: {error}", followed.display())),
        std::fs::canonicalize(core).expect("the board's copy of core"),
        "the board's link from {location} does not reach its copy of core"
    );
    assert_ne!(
        link, private_core,
        "the board's copy sits where the draft's does, so this proves no rewrite"
    );
    assert_eq!(
        content,
        format!(
            "## Tasks\n\n| Task | Location |\n| --- | --- |\n| core | {link} |\n\
             | later |  |\n\n\
             See [core's budgets]({link}#budgets) and [the budget][budget].\n\n\
             [budget]: {link}#budgets\n"
        ),
        "the references did not land on the board's copy, or a private path survived"
    );
}

/// A design document names its budget with a reference-style link, whose definition holds a path
/// relative to the document. Copied after the plan's tasks to a local Markdown destination
/// declared private, that definition points at the destination's copy of the task and at its
/// budget heading, so the link lands on the section there; a path naming no record of the plan is
/// left as written. The plan the copy filed stays one the engine's own loader reads.
#[test]
fn a_reference_style_budget_link_lands_on_its_section_at_a_private_destination() {
    let world = a_world_with_members_and_draft("multi-source-private-budget-link")
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__VISIBILITY", "private")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "private");
    // Registered so the plan names a repository this host has.
    let _service = world.repository("local-direct", &[]);
    let name = "budgeted";
    let project = project_id(name);
    // The destination already holds another plan under the draft's own id, so its copy of this
    // one sits under another folder and a path left as written would not reach it.
    world.write_item(
        &world.store().join("projects").join(format!("{project}.md")),
        &[("title", json!("Another plan"))],
        "",
    );
    let mut core = on(HOME, "core", &[]);
    core["task"] = json!(
        "## What\nShip core.\n\n## Budget core-time\nOne minute.\n\n## Acceptance criteria\n\
         - core is published."
    );
    let home = filed(&world, name, &plan_of(name, vec![core]));
    world.run(&["plan", "check", &home]).exited(0);

    let authored = format!("../tasks/{project}/000-core.md");
    let gone = format!("../tasks/{project}/009-gone.md");
    let draft = root_of(&world, DRAFT);
    assert!(
        draft
            .join("tasks")
            .join(&project)
            .join("000-core.md")
            .is_file(),
        "the definition written below names no task the draft holds: {authored}"
    );
    world.write_item(
        &draft.join("documents").join("design.md"),
        &[("title", json!("Design")), ("project", json!(project))],
        &format!(
            "## Budgets\n\nHold the [core time][1]. Not filed: [gone][2].\n\n\
             [1]: {authored}#budget-core-time\n\
             [2]: {gone}#budget-core-time\n"
        ),
    );

    let design = global(&format!("{DRAFT}:design"));
    let landed = world.store_call(|engine| async move {
        let report = engine
            .copy(&onetaskgraph_core::CopyRequest {
                items: onetaskgraph_core::CopyItems::new(vec![design]).expect("one item"),
                scope: onetaskgraph_core::CopyScope::Documents,
                destination: onetaskgraph_plugin_api::SourceName::new(STORE_SOURCE)
                    .expect("a source name"),
                status_policy: onetaskgraph_core::StatusPolicy::Source,
                target_task: None,
                into: None,
                match_by: None,
                recreate: false,
                create: false,
                dry_run: false,
                comments: false,
                no_link: false,
                expect: None,
                statuses: Vec::new(),
                conditions: onetaskgraph_core::CopyConditions::default(),
            })
            .await
            .unwrap_or_else(|error| panic!("the document copy runs: {error}"));
        let id = report
            .items
            .first()
            .and_then(|item| item.action.destination())
            .unwrap_or_else(|| panic!("the copy reports where the document landed: {report:?}"))
            .clone();
        let landed = engine
            .document(&id)
            .await
            .unwrap_or_else(|error| panic!("the store reads the copied document {id}: {error}"));
        serde_json::to_value(&landed).expect("a document renders")
    });

    let document = &landed["items"][0]["item"];
    let content = document["content"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document holds no content: {landed}"));
    let location = document["location"]["path"]
        .as_str()
        .unwrap_or_else(|| panic!("the copied document names no location: {landed}"));
    let definition = content
        .split_once("[1]: ")
        .and_then(|(_, rest)| rest.split_once('\n'))
        .map(|(definition, _)| definition)
        .unwrap_or_else(|| panic!("the copied document defines no budget link: {content}"));
    let (link, fragment) = definition
        .split_once('#')
        .unwrap_or_else(|| panic!("the budget link names no heading: {definition}"));
    assert_ne!(
        link, authored,
        "the copy left the definition naming the draft's path, not the destination's task"
    );
    assert_eq!(fragment, "budget-core-time", "{content}");

    // The link is followed the way a Markdown viewer follows it: from the copied document to the
    // file it names, and to the heading that fragment is the anchor of.
    let followed = std::path::Path::new(location)
        .parent()
        .expect("the copied document sits in a folder")
        .join(link);
    let task = plan_tasks(&world, &home)["core"]["item"]["location"]["path"]
        .as_str()
        .map(PathBuf::from)
        .expect("the filed task names a location");
    assert_eq!(
        std::fs::canonicalize(&followed)
            .unwrap_or_else(|error| panic!("{} names no file: {error}", followed.display())),
        std::fs::canonicalize(&task).expect("the destination's copy of core"),
        "the budget link from {location} does not reach the destination's copy of core"
    );
    let copied = std::fs::read_to_string(&task).expect("the destination's copy of core reads");
    assert!(
        copied.lines().any(|line| line == "## Budget core-time"),
        "the destination's copy of core holds no budget heading: {copied}"
    );
    assert_eq!(
        content,
        format!(
            "## Budgets\n\nHold the [core time][1]. Not filed: [gone][2].\n\n\
             [1]: {link}#budget-core-time\n\
             [2]: {gone}#budget-core-time\n"
        ),
        "the copy changed more of the document than the budget link's destination"
    );
}

/// A plan drafted in a source declared private is copied onto the board, which is not: the copy
/// records no origin there, so the board names nothing private. Its design document, copied after
/// it with the store's document copy, still finds the board's copy of the plan — through the
/// private draft's own copy link — and is filed under it, recording no origin either.
#[test]
fn a_private_drafts_document_is_filed_under_the_boards_copy_of_its_plan() {
    let world = a_routed_world("multi-source-private-draft")
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__VISIBILITY", "private")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "public")
        .with_env("ONETASKGRAPH_SOURCES__MEMBERS__VISIBILITY", "public");
    // Declaring a visibility opts the store into the public boundary, whose writes are checked
    // by the `onevcs` an operator's store names, run under this world's state root.
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    let name = "drafted";
    let project = project_id(name);
    // The board already holds another plan under the draft's own id, so the copy files this one
    // under an id of its own, and only a lookup that finds the board's copy finds it.
    world.write_item(
        &world.store().join("projects").join(format!("{project}.md")),
        &[("title", json!("Another plan"))],
        "",
    );
    // A node naming no repository: nothing but the private draft could make it private, so
    // the store's boundary needs no repository policy to classify it.
    let home = world.on_onevcs(|| {
        filed(
            &world,
            name,
            &plan_of(name, vec![crate::harness::agent("core", &[])]),
        )
    });
    assert_ne!(
        home,
        format!("{STORE_SOURCE}:{project}"),
        "the copy landed on the board's other plan"
    );
    world.write_item(
        &root_of(&world, DRAFT).join("documents").join("design.md"),
        &[("title", json!("Design")), ("project", json!(project))],
        "## Design\nHow core ships.\n",
    );

    let design = global(&format!("{DRAFT}:design"));
    let board = global(&home);
    let (filed_under, landed) = world.on_onevcs(|| {
        world.store_call(|engine| async move {
            let report = engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![design]).expect("one item"),
                    scope: onetaskgraph_core::CopyScope::Documents,
                    destination: onetaskgraph_plugin_api::SourceName::new(STORE_SOURCE)
                        .expect("a source name"),
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .unwrap_or_else(|error| panic!("the document copy runs: {error}"));
            let id = report
                .items
                .first()
                .and_then(|item| item.action.destination())
                .unwrap_or_else(|| panic!("the copy reports where the document landed: {report:?}"))
                .clone();
            let landed = engine.document(&id).await.unwrap_or_else(|error| {
                panic!("the store reads the copied document {id}: {error}")
            });
            let plan = engine.project(&board).await.unwrap_or_else(|error| {
                panic!("the store reads the board's plan {board}: {error}")
            });
            (
                serde_json::to_value(&plan).expect("a project renders"),
                serde_json::to_value(&landed).expect("a document renders"),
            )
        })
    });

    let document = &landed["items"][0]["item"];
    assert_eq!(
        document["project"],
        json!(global(&home).native.as_str()),
        "the document is not filed under the board's copy of the plan: {landed}"
    );
    assert!(
        document["metadata"]
            .get(onetaskgraph_core::GlobalId::ORIGIN_KEY)
            .is_none(),
        "the board's document names its private origin: {landed}"
    );
    assert!(
        filed_under["items"][0]["item"]["metadata"]
            .get(onetaskgraph_core::GlobalId::ORIGIN_KEY)
            .is_none(),
        "the board's plan names its private origin: {filed_under}"
    );
    assert!(
        !landed.to_string().contains(&format!("{DRAFT}:")),
        "the board's document names the private draft: {landed}"
    );
}

/// The owner pattern the combined route matches: [`HOME`] and [`ROUTED`] are both its.
const OWNER: &str = "github.com/owner/*";

/// A world whose plan source is declared public and whose member source is declared private,
/// with `service` declared a public repository and `engine` a private one, and the store's
/// boundary checked by the `onevcs` an operator's store names. `combined` gives the plan source
/// one combined entry, `{repositories: [owner/*], classification: private, to: members}`.
fn a_combined_world(name: &str, combined: bool) -> World {
    let plans = STORE_SOURCE.to_uppercase();
    let mut world = a_world_with_members_and_draft(name)
        .with_env(
            &format!("ONETASKGRAPH_SOURCES__{plans}__VISIBILITY"),
            "public",
        )
        .with_env("ONETASKGRAPH_SOURCES__MEMBERS__VISIBILITY", "private");
    if combined {
        world = world
            .with_env(
                &format!("ONETASKGRAPH_SOURCES__{plans}__ROUTES__0__TO"),
                MEMBERS,
            )
            .with_env(
                &format!("ONETASKGRAPH_SOURCES__{plans}__ROUTES__0__REPOSITORIES"),
                OWNER,
            )
            .with_env(
                &format!("ONETASKGRAPH_SOURCES__{plans}__ROUTES__0__CLASSIFICATION"),
                "private",
            );
    }
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    world.repository("local-direct", &[]);
    world.extra_repository("engine");
    crate::publication_boundary::declare_visibility(
        &world,
        &[("service", "public"), ("engine", "private")],
    );
    world
}

/// A node of [`ROUTED`] classified private, parked so the run holds it without dispatching.
fn private_on_routed(id: &str) -> Value {
    let mut node = on(ROUTED, id, &[]);
    node["classification"] = json!("private");
    node["parked"] = json!(true);
    node
}

/// A plan holding a private task is private as a whole. With one combined entry routing the
/// owner's private items to a member source declared private, the store's routed copy homes a
/// plan drafted with a private node of that owner there — where, with no such entry, the same
/// plan is refused at the plan source, which is declared public. A run launched from that home
/// loads the configuration, and its live adds land beside that home: a private node naming the
/// owner's repository in the member source and not the plan source, and a public node of the
/// same owner too, the write-back's copy being into the home's own source. The store copies a
/// plan whole and a plan holding a private task is private as a whole, so no canonical item of
/// either add reaches the plan source. That source holds only the store's public views the home
/// records, and no private item. Whether a public view of the live public add reaches it is
/// measured rather than held.
#[test]
fn a_combined_private_route_homes_a_private_plan_and_its_live_adds_in_the_private_source() {
    let plan = |name: &str| {
        plan_of(
            name,
            vec![on(HOME, "core", &[]), private_on_routed("secret")],
        )
    };

    let uncombined = a_combined_world("multi-source-uncombined", false);
    let refused = uncombined
        .on_onevcs(|| filed_anywhere(&uncombined, "refused", &plan("refused")))
        .expect_err("a private plan was filed at a plan source not declared private");
    assert!(
        refused.contains("source plans is not declared private"),
        "{refused}"
    );
    drop(uncombined);

    let world = a_combined_world("multi-source-combined", true);
    world.script("core.work", "core wrote this\n");
    world.script("core.wait", "hold");
    let name = "combined";
    let (home, route) = world
        .on_onevcs(|| filed_anywhere(&world, name, &plan(name)))
        .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(global(&home).source.as_str(), MEMBERS, "{home}");
    assert_eq!(route, Some(0), "the combined entry did not place the plan");

    world.run(&["start", &home, "--detach"]).exited(0);
    world.until("the held node to be dispatched", |world| {
        world.events_of(name, "node-dispatched").len() == 1
    });
    let mut shown = on(HOME, "shown", &[]);
    shown["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": private_on_routed("hidden")},
                {"op": "add", "node": shown},
            ]})
            .to_string(),
        )
        .exited(0);
    world.until_store("both added tasks to land", |world| {
        world.on_onevcs(|| {
            let members = source_nodes(world, MEMBERS);
            members.contains_key("hidden") && members.contains_key("shown")
        })
    });

    let (members, plans) = world.on_onevcs(|| {
        (
            source_nodes(&world, MEMBERS),
            source_items(&world, STORE_SOURCE),
        )
    });
    let at_home = global(&home).native.to_string();
    for node in ["core", "secret", "hidden", "shown"] {
        assert_eq!(
            members[node]["item"]["project"], at_home,
            "{node} is not beside the home: {}",
            members[node]
        );
    }
    assert_eq!(
        members["hidden"]["item"]["classification"], "private",
        "{}",
        members["hidden"]
    );
    // The public views the home records, each by the canonical task it shows: only public
    // tasks have one, and the plan source holds exactly those and nothing else.
    let views: BTreeMap<String, String> = world.store_project(&home)["items"][0]["item"]
        ["metadata"]["onetaskgraph.public_projections"]["tasks"]
        .as_array()
        .expect("the private home records its public views")
        .iter()
        .map(|view| {
            (
                view["task"].as_str().expect("a task").to_owned(),
                view["projection"].as_str().expect("a view").to_owned(),
            )
        })
        .collect();
    let canonical = |node: &str| members[node]["id"].as_str().expect("an id").to_owned();
    assert!(views.contains_key(&canonical("core")), "{views:?}");
    eprintln!(
        "live public add has a recorded public view: {}",
        views.contains_key(&canonical("shown"))
    );
    // Both live adds are canonical beside the home, and the plan source holds neither.
    let in_plans = world.on_onevcs(|| source_nodes(&world, STORE_SOURCE));
    for node in ["hidden", "shown"] {
        assert!(
            canonical(node).starts_with(&format!("{MEMBERS}:")),
            "{node} is not canonical in the member source: {}",
            canonical(node)
        );
        assert!(
            !in_plans.contains_key(node)
                && plans
                    .iter()
                    .all(|task| task["id"] != canonical(node).as_str()),
            "the plan source holds the canonical item of {node}"
        );
    }
    for node in ["secret", "hidden"] {
        assert!(
            !views.contains_key(&canonical(node)),
            "{node} has a public view"
        );
    }
    let mut held: Vec<&str> = plans
        .iter()
        .map(|task| task["id"].as_str().expect("a qualified id"))
        .collect();
    held.sort_unstable();
    let mut shown_views: Vec<&str> = views.values().map(String::as_str).collect();
    shown_views.sort_unstable();
    assert_eq!(
        held, shown_views,
        "the plan source holds more than the public views"
    );
    for task in &plans {
        assert_ne!(task["item"]["classification"], "private", "{task}");
        for word in ["hidden", "secret"] {
            assert!(
                !task.to_string().contains(word),
                "the plan source names {word}: {task}"
            );
        }
    }
    assert!(
        !crate::review_reply::projections(&world, name).contains("not-private-destination"),
        "a write was refused for want of a private destination"
    );
    world.run(&["stop", name]).exited(0);
}
