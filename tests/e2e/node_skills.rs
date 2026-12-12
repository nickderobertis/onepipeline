//! The repository skills a plan node names: refused where the plan is read when
//! the node's repository lacks one, carried to every worker the node dispatches,
//! and held to the worktree again before a worker starts.
//!
//! The load journeys drive the compiled binary against a real `onetaskgraph`
//! store and a real `onevcs` registry, and the lookup that decides each refusal
//! is `oneharness_core::skills`'s own. The journeys in [`dispatched`] go one
//! layer further: the linked `oneagentgraph` and `onejudge` and the **released**
//! `oneharness` CLI run each node's worker and its judge, and only the paid
//! harness is doubled, by `fake-claude` — so what a worker and its judge were
//! really handed is read off the requests that double recorded.

// llmlint: ignore-file[e2e_not_mocked] the paid model turn is the one thing every
// journey here stands in for, and nothing offline can run it. The journeys about what
// a worker is handed double it at the innermost seam alone — `fake-claude`, below the
// real `oneagentgraph`, `onejudge` and `oneharness`. The round-trip and live-edit
// journeys are about the store and the edit validator, which no dispatch decides, and
// the stack-base one is about the argv a second dispatch is launched with, so they
// launch through `World::run`, whose `oneagentgraph` stand-in is this suite's
// standing one, answers out of that crate's own parser, and records that argv.

use serde_json::{json, Value};

use crate::harness::{agent, human, lifecycle, plan_of, World, REFUSED};

const HAS_REFUSALS: i32 = 1;

/// The two skills a delivery journey names, in the order it names them.
const SKILLS: [&str; 2] = ["run-e2e", "write-migration"];

/// The file that makes a directory a skill, under one of the two roots a
/// repository keeps skills in.
fn skill_file(root: &std::path::Path, skills_dir: &str, name: &str) -> std::path::PathBuf {
    skills_dir
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
        .join(name)
        .join("SKILL.md")
}

/// Plant skill `name` under `skills_dir` of `root`, stating what it is for.
fn plant(root: &std::path::Path, skills_dir: &str, name: &str) -> std::path::PathBuf {
    let file = skill_file(root, skills_dir, name);
    std::fs::create_dir_all(file.parent().expect("a skill has a directory"))
        .expect("the skill's directory is made");
    std::fs::write(
        &file,
        format!("---\nname: {name}\ndescription: How this repository does {name}.\n---\n\nFollow the {name} steps.\n"),
    )
    .expect("the skill is written");
    file
}

fn uproot(file: &std::path::Path) {
    std::fs::remove_dir_all(file.parent().expect("a skill has a directory"))
        .expect("the skill is removed");
}

/// A lifecycle node in `service` naming `skills`.
fn skilled(id: &str, deps: &[&str], skills: &[&str]) -> Value {
    let mut node = lifecycle(id, deps);
    node["skills"] = json!(skills);
    node
}

fn answer(run: &crate::harness::Run) -> Value {
    serde_json::from_str(run.stdout.trim()).unwrap_or_else(|error| {
        panic!(
            "`onepipeline {}` did not print one JSON object ({error}):\n{}",
            run.args, run.stdout
        )
    })
}

/// The one refusal the engine's own loader made of a checked plan.
fn the_refusal(checked: &crate::harness::Run) -> Value {
    checked.exited(HAS_REFUSALS);
    let answered = answer(checked);
    assert_eq!(answered["accepted"], json!(false), "{answered}");
    let refusals: Vec<Value> = answered["refusals"]
        .as_array()
        .unwrap_or_else(|| panic!("the answer has no refusals list: {answered}"))
        .iter()
        .filter(|refusal| refusal["source"] == json!("engine"))
        .cloned()
        .collect();
    assert_eq!(refusals.len(), 1, "{answered}");
    refusals[0].clone()
}

/// A skill the node's repository does not carry refuses the plan where it is
/// read — naming the node, the skill, the repository and every path searched —
/// and the same plan loads once the skill is under either root a repository
/// keeps skills in.
#[test]
fn a_skill_the_repository_lacks_refuses_the_plan_until_it_is_under_either_skills_root() {
    let world = World::new("skills-load");
    let service = world.repository("local-direct", &[]);
    let project = world.plan(
        "skilled",
        &plan_of("skilled", vec![skilled("build", &[], &["run-e2e"])]),
    );
    let searched = [".agents/skills", ".claude/skills"]
        .map(|root| skill_file(&service.checkout, root, "run-e2e"));

    let refusal = the_refusal(&world.run(&["plan", "check", &project, "--json"]));
    assert_eq!(refusal["node"], json!("build"), "{refusal}");
    assert_eq!(refusal["field"], json!("skills"), "{refusal}");
    let reason = refusal["reason"].as_str().expect("a reason");
    assert!(
        reason.contains("node 'build'")
            && reason.contains("skill `run-e2e` was not found")
            && reason.contains("repository service"),
        "the refusal does not name the node, the skill and the repository: {reason}"
    );
    for path in &searched {
        assert!(
            reason.contains(&path.display().to_string()),
            "the refusal does not name {} among the paths searched: {reason}",
            path.display()
        );
    }

    // `start` reads the plan through the same loader, and dispatches nothing.
    world
        .run(&["start", &project, "--detach"])
        .exited(REFUSED)
        .err_has("node 'build'")
        .err_has("skill `run-e2e` was not found");
    assert!(
        world.invocations().is_empty(),
        "a plan refused at load dispatched something anyway: {:?}",
        world.invocations()
    );

    for root in [".agents/skills", ".claude/skills"] {
        let planted = plant(&service.checkout, root, "run-e2e");
        let accepted = world.run(&["plan", "check", &project, "--json"]);
        accepted.exited(0);
        assert_eq!(
            answer(&accepted)["accepted"],
            json!(true),
            "a skill under {root} was not found: {}",
            accepted.stdout
        );
        uproot(&planted);
    }
}

/// What the plan document alone decides: `skills` on a node that dispatches no
/// worker, a name the Agent Skills rule refuses, a name stated twice, and the
/// field on a plan declaring a schema that never had it.
#[test]
fn skills_are_refused_on_a_node_with_no_worker_and_for_a_name_that_is_invalid_or_repeated() {
    let world = World::new("skills-shape");
    let mut person = human("approve", &[]);
    person["skills"] = json!(["run-e2e"]);
    let command = json!({
        "id": "lint", "kind": "command", "command": ["true"], "skills": ["run-e2e"],
    });
    let named = |skills: Value| {
        let mut node = agent("build", &[]);
        node["skills"] = skills;
        node
    };
    let cases = [
        ("human", person, "a `kind: human` node dispatches no worker"),
        (
            "command",
            command,
            "a `kind: command` node dispatches no worker",
        ),
        (
            "invalid",
            named(json!(["Run_E2E"])),
            "skill name `Run_E2E` is invalid",
        ),
        (
            "repeated",
            named(json!(["run-e2e", "run-e2e"])),
            "`skills` names `run-e2e` more than once",
        ),
    ];
    for (name, node, said) in cases {
        let id = node["id"].clone();
        let project = world.plan(name, &plan_of(name, vec![node]));
        let refusal = the_refusal(&world.run(&["plan", "check", &project, "--json"]));
        assert_eq!(refusal["node"], id, "{name}: {refusal}");
        assert_eq!(refusal["field"], json!("skills"), "{name}: {refusal}");
        assert!(
            refusal["reason"].as_str().expect("a reason").contains(said),
            "{name}: the refusal does not say {said:?}: {refusal}"
        );
    }

    let mut older = plan_of("older", vec![named(json!(["run-e2e"]))]);
    older["schema_version"] = json!(2);
    let project = world.plan("older", &older);
    world
        .run(&["plan", "check", &project])
        .exited(HAS_REFUSALS)
        .out_has("`skills` is a schema 3 field");
}

/// The two nodes the load check leaves to a later moment, each said on stderr
/// rather than passed in silence: one stacked on a dependency of its own
/// repository, whose skills are checked at dispatch, and one whose repository
/// this host cannot resolve, whose skills were not checked at all.
#[test]
fn a_node_the_load_check_cannot_settle_is_reported_rather_than_passed_quietly() {
    let world = World::new("skills-deferred");
    world.repository("local-direct", &[]);
    let project = world.plan(
        "deferred",
        &plan_of(
            "deferred",
            vec![
                lifecycle("first", &[]),
                skilled("second", &["first"], &["run-e2e"]),
            ],
        ),
    );
    world
        .run(&["plan", "check", &project])
        .exited(0)
        .err_has("node 'second'")
        .err_has("checked when it is dispatched")
        .err_has("depends on node 'first' of the same repository");

    let alone = world.plan(
        "unresolved",
        &plan_of("unresolved", vec![skilled("build", &[], &["run-e2e"])]),
    );
    let absent = world.root.join("no-onevcs-here");
    world
        .with_env("ONEPIPELINE_ONEVCS_BIN", &absent.to_string_lossy())
        .run(&["plan", "check", &alone])
        .exited(0)
        .err_has("node 'build'")
        .err_has("skills (run-e2e) not checked");
}

/// A node naming skills is held to the graph its worker runs under, as one naming
/// `sets` is: a graph whose worker cannot take `required_skills` refuses the plan
/// where it is read, rather than failing the launch of a dispatch already paid for.
#[test]
fn a_node_graph_whose_worker_cannot_require_skills_refuses_the_plan() {
    let world = World::new("skills-graph");
    // The suite's plain node-scope graph: a single-sided worker, which has no
    // `required_skills`.
    world.write_graphs();
    plant(&world.project, ".agents/skills", "run-e2e");
    let mut node = agent("build", &[]);
    node["skills"] = json!(["run-e2e"]);
    let project = world.plan("ungraphed", &plan_of("ungraphed", vec![node]));

    let checked = world.run_on_agentgraph(&["plan", "check", &project, "--json"]);
    let refusal = the_refusal(&checked);
    assert_eq!(refusal["node"], json!("build"), "{refusal}");
    assert_eq!(refusal["field"], json!("skills"), "{refusal}");
    assert!(
        refusal["reason"]
            .as_str()
            .expect("a reason")
            .contains("members.worker.required_skills"),
        "the refusal does not name the override the graph cannot take: {refusal}"
    );
    world
        .run_on_agentgraph(&["start", &project, "--detach"])
        .exited(REFUSED)
        .err_has("node 'build'")
        .err_has("members.worker.required_skills");
}

/// `onepipeline.skills` is what the node's task holds before a run and after its
/// write-back, in the order the plan wrote it, on a local Markdown source.
#[test]
fn a_nodes_skills_round_trip_through_load_and_write_back_on_a_local_markdown_source() {
    let world = World::new("skills-roundtrip");
    for name in SKILLS {
        plant(&world.project, ".agents/skills", name);
    }
    let run = "roundtrip";
    let mut node = agent("build", &[]);
    node["skills"] = json!(SKILLS);
    let project = world.plan(run, &plan_of(run, vec![node]));
    let stored = |world: &World| {
        let tasks = world.store_tasks(&project);
        assert_eq!(tasks.len(), 1, "{tasks:?}");
        tasks[0]["item"]["metadata"].clone()
    };
    assert_eq!(stored(&world)["onepipeline.skills"], json!(SKILLS));

    world.run(&["start", &project, "--attach"]).settled();
    world.until_store("the settlement to reach the board", |world| {
        world.store_tasks(&project)[0]["item"]["status"]["category"] == "done"
    });
    assert_eq!(
        stored(&world)["onepipeline.skills"],
        json!(SKILLS),
        "the write-back changed the skills the plan wrote"
    );
}

/// [`a_run_holding`] two more parked nodes: `waiting` behind `held`, naming a
/// skill nothing holds — which a load defers, both being direct — and `moved`,
/// naming `deploy`, which the launch directory holds and the registered
/// repository does not.
fn a_run_to_edit(world: &World, run: &str) {
    world.repository("local-direct", &[]);
    plant(&world.project, ".agents/skills", "deploy");
    let mut waiting = agent("waiting", &["held"]);
    waiting["skills"] = json!(["migrate"]);
    let mut moved = lifecycle("moved", &[]);
    moved
        .as_object_mut()
        .expect("a node is an object")
        .remove("repo");
    moved["skills"] = json!(["deploy"]);
    a_run_holding(world, run, vec![waiting, moved], None);
}

/// A run with `held` in flight, `flaky` failed, and `parked` and every node of
/// `also` parked, under node graph `graph` where a journey names one.
fn a_run_holding(world: &World, run: &str, also: Vec<Value>, graph: Option<&std::path::Path>) {
    world.script("held.wait", "hold");
    world.script("flaky.fail", "1");
    let parked = |mut node: Value| {
        node["parked"] = json!(true);
        node
    };
    let mut nodes = vec![
        agent("held", &[]),
        agent("flaky", &[]),
        parked(agent("parked", &[])),
    ];
    nodes.extend(also.into_iter().map(parked));
    let project = world.plan(run, &plan_of(run, nodes));
    let args = ["start", project.as_str(), "--detach"];
    world.run_on(under(world, &args, graph), "start").exited(0);
    world.until("the node to retry to fail", |world| {
        world.events_of(run, "node-settled").iter().any(|event| {
            event["labels"]["node"] == "flaky" && event["payload"]["status"] == "failed"
        })
    });
}

/// The binary on `args`, under node graph `graph` where a journey names one.
fn under(
    world: &World,
    args: &[&str],
    graph: Option<&std::path::Path>,
) -> onepipeline_testfakes::profile::process::Command {
    let mut command = world.cmd(args);
    if let Some(graph) = graph {
        command.env("ONEPIPELINE_NODE_GRAPH", graph);
    }
    command
}

/// Send one edit to `run`, under node graph `graph` where a journey names one.
fn edit(
    world: &World,
    run: &str,
    command: &Value,
    graph: Option<&std::path::Path>,
) -> crate::harness::Run {
    world.run_with_stdin_on(
        under(world, &["reply", run], graph),
        &json!({"version": 2, "commands": [command]}).to_string(),
    )
}

/// The three edits that state a node's skills, each naming `run-e2e`: an `add`, a
/// `retry`'s replacement, and a `requeue`'s amendment, beside the node each names.
fn edits_naming_a_skill() -> [(&'static str, Value); 3] {
    let naming = |id: &str| {
        let mut node = agent(id, &[]);
        node["skills"] = json!(["run-e2e"]);
        node
    };
    [
        ("extra", json!({"op": "add", "node": naming("extra")})),
        (
            "retried",
            json!({"op": "retry", "id": "flaky", "node": naming("retried")}),
        ),
        (
            "parked",
            json!({"op": "requeue", "id": "parked", "amend": {"skills": ["run-e2e"]}}),
        ),
    ]
}

/// Every live edit that states a node's skills — an `add`, a `retry`'s
/// replacement, and a `requeue`'s amendment — is refused the way a load refuses
/// it where the launch directory lacks the skill, and taken once it is there.
#[test]
fn a_live_edit_naming_a_missing_skill_is_refused_the_way_a_load_is() {
    let world = World::new("skills-edit");
    let run = "edited";
    a_run_holding(&world, run, Vec::new(), None);
    let edits = edits_naming_a_skill();
    let searched = skill_file(&world.project, ".agents/skills", "run-e2e")
        .display()
        .to_string();
    for (node, command) in &edits {
        edit(&world, run, command, None)
            .exited(REFUSED)
            .err_has(&format!("node '{node}'"))
            .err_has("skill `run-e2e` was not found")
            .err_has(&searched);
    }
    assert!(
        world.events_of(run, "edit-committed").is_empty(),
        "an edit naming a missing skill was committed"
    );

    plant(&world.project, ".claude/skills", "run-e2e");
    for (at, (_, command)) in edits.iter().enumerate() {
        edit(&world, run, command, None).exited(0);
        world.until("the repaired edit to commit", |world| {
            world.events_of(run, "edit-committed").len() > at
        });
    }
}

/// An edit that leaves a node's skills alone and changes **where** they are looked
/// for is checked like one that states them: a `reparent` taking away the
/// dependency a load deferred to, and a `requeue` moving the node to a repository
/// that lacks its skill.
#[test]
fn an_amendment_that_moves_where_a_nodes_skills_are_looked_for_is_checked_again() {
    let world = World::new("skills-amend");
    let run = "amended";
    a_run_to_edit(&world, run);
    let service = world.root.join("service");

    let undeferred = json!({"op": "reparent", "id": "waiting", "deps": []});
    let relocated = json!({"op": "requeue", "id": "moved", "amend": {"repo": "service"}});
    edit(&world, run, &undeferred, None)
        .exited(REFUSED)
        .err_has("node 'waiting'")
        .err_has("in the launch directory")
        .err_has("skill `migrate` was not found");
    edit(&world, run, &relocated, None)
        .exited(REFUSED)
        .err_has("node 'moved'")
        .err_has("in repository service")
        .err_has("skill `deploy` was not found")
        .err_has(
            &skill_file(&service, ".agents/skills", "deploy")
                .display()
                .to_string(),
        );
    assert!(
        world.events_of(run, "edit-committed").is_empty(),
        "an amendment that left a skill unfound was committed"
    );

    plant(&world.project, ".agents/skills", "migrate");
    plant(&service, ".claude/skills", "deploy");
    for (at, command) in [undeferred, relocated].iter().enumerate() {
        edit(&world, run, command, None).exited(0);
        world.until("the repaired amendment to commit", |world| {
            world.events_of(run, "edit-committed").len() > at
        });
    }
}

/// A live edit that brings skills to a node is held to the graph its worker runs
/// under, as a load is: where that graph's worker cannot take `required_skills`,
/// the edit is refused rather than committed for a dispatch that could not launch.
#[test]
fn a_live_edit_naming_skills_is_held_to_the_graph_its_worker_runs_under() {
    let world = World::new("skills-edit-graph");
    // The suite's plain node-scope graph: a single-sided worker.
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    plant(&world.project, ".agents/skills", "run-e2e");
    let run = "ungraphed-edit";
    a_run_holding(&world, run, Vec::new(), Some(&graph));
    for (node, command) in &edits_naming_a_skill() {
        edit(&world, run, command, Some(&graph))
            .exited(REFUSED)
            .err_has(&format!("node '{node}'"))
            .err_has("members.worker.required_skills");
    }
    assert!(
        world.events_of(run, "edit-committed").is_empty(),
        "an edit the node graph cannot apply was committed"
    );
}

/// A node whose stack base conflicts is dispatched twice — once into the stack
/// base's session to conclude the merge, once for its own work — and the worker of
/// **each** is required to use the node's skills: the merge dispatch is built
/// apart from the step's own, out of the same controls.
#[test]
fn the_dispatch_that_concludes_a_nodes_stack_base_merge_carries_its_skills() {
    use crate::stacked_drafts::{service, settle, settled, team_world};
    let world = team_world("skills-merge");
    let repo = service(&world);
    plant(&repo.checkout, ".agents/skills", "run-e2e");
    for args in [
        &["add", "."][..],
        &["commit", "-m", "chore: add the repository's skill"],
        &["push", "origin", "HEAD:main"],
    ] {
        crate::harness::git(&world, &repo.checkout, args);
    }
    world.script("a.work", "a wrote this\n");
    world.script("c.work", "c wrote this\n");
    world.script("a.work-file", "shared");
    world.script("c.work-file", "shared");
    world.script("e.work", "e's change\n");
    world.script("e.resolves-merge", "a and c, reconciled\n");
    world.script("e.merges-only", "");
    let run = "merged";
    settle(
        &world,
        run,
        vec![
            lifecycle("a", &[]),
            lifecycle("c", &[]),
            skilled("e", &["a", "c"], &["run-e2e"]),
        ],
        &[],
    );
    let e = settled(&world, run, "e");
    assert_eq!(e["status"], "done", "{e}\n{}", world.dump());

    let required = r#"members.worker.required_skills=["run-e2e"]"#;
    let worked: Vec<Vec<String>> = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .map(|call| {
            call["args"]
                .as_array()
                .expect("the graph runner records its argv")
                .iter()
                .filter_map(|arg| arg.as_str().map(str::to_owned))
                .collect::<Vec<String>>()
        })
        .filter(|args| {
            ["onepipeline.node=e", "onepipeline.persona=engineer"]
                .iter()
                .all(|label| args.iter().any(|arg| arg == label))
        })
        .collect();
    assert_eq!(
        worked.len(),
        2,
        "the node's worker was not dispatched for the merge and then its work: {worked:#?}"
    );
    for args in &worked {
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--set" && pair[1] == required),
            "a dispatch of the node's worker does not require its skill: {args:#?}"
        );
    }
}

/// Every `skills-linked` record of `node` in `run`, in the order journalled, read the way a
/// reader of the journal reads one: through the public payload type.
fn links_of(world: &World, run: &str, node: &str) -> Vec<onepipeline::skills::SkillsLinked> {
    world
        .events_of(run, "skills-linked")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .map(|event| {
            serde_json::from_value(event["payload"].clone()).unwrap_or_else(|error| {
                panic!("a skills-linked payload does not read: {error}\n{event}")
            })
        })
        .collect()
}

/// The attempt each `node-dispatched` of `node` in `run` records, in order.
fn dispatched_attempts(world: &World, run: &str, node: &str) -> Vec<u64> {
    world
        .events_of(run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .map(|event| event["payload"]["attempt"].as_u64().expect("an attempt"))
        .collect()
}

/// The repository-relative path [`plant`] writes skill `name` at under `skills_dir`.
fn relative(skills_dir: &str, name: &str) -> String {
    format!("{skills_dir}/{name}/SKILL.md")
}

/// Commit everything in `checkout` and push it to its origin's `main`, answering the commit.
fn publish(world: &World, checkout: &std::path::Path, subject: &str) -> String {
    for args in [
        &["add", "."][..],
        &["commit", "-m", subject],
        &["push", "origin", "HEAD:main"],
    ] {
        crate::harness::git(world, checkout, args);
    }
    crate::harness::git(world, checkout, &["rev-parse", "HEAD"])
        .trim()
        .to_owned()
}

/// The link a dispatch records for a `SKILL.md` at `path` that the GitHub origin
/// `github.com/owner/<name>` carries at `commit`.
fn on_github(name: &str, commit: &str, path: &str) -> onevcs::FileLink {
    onevcs::FileLink::Linked {
        url: format!("https://github.com/owner/{name}/blob/{commit}/{path}"),
        commit: commit.to_owned(),
        path: path.to_owned(),
    }
}

/// Have node `id`'s first dispatch produce nothing and be asked again, which its second
/// answers: the engine's own boundary retry, so the node is dispatched exactly twice.
fn dispatched_twice(world: &World, id: &str) {
    world.script(&format!("{id}.silent"), "");
    world.script(&format!("{id}.recover-after"), "2");
}

/// A lifecycle node requiring two skills, in a repository whose identity is a GitHub
/// origin, records one `skills-linked` per dispatch: each carries the attempt its
/// `node-dispatched` records, and both skills in the order the node names them, each
/// linked at the commit its worktree was cut at, under its repository-relative path.
///
/// Dispatched twice the way a lifecycle node is asked again: the host reports a required
/// check on its first publication red, then green, and the node goes back to work.
#[test]
fn each_dispatch_requiring_skills_records_a_permalink_to_every_skill_file_its_worker_got() {
    let world = World::new("skills-linked");
    // `change-auto` watches the host's checks to their conclusion, which is where a red
    // one sends the node back to work.
    let service = world.repository("change-auto", &[]);
    plant(&service.checkout, ".agents/skills", SKILLS[0]);
    plant(&service.checkout, ".claude/skills", SKILLS[1]);
    // The worker's worktree is a checkout, and Git for Windows checks text out with CRLF
    // (`core.autocrlf`), which are not the bytes any commit holds: a permalink is only for
    // the committed bytes, so this repository keeps its skills' bytes as committed.
    std::fs::write(service.checkout.join(".gitattributes"), "SKILL.md -text\n")
        .expect("the attributes are written");
    let cut = publish(
        &world,
        &service.checkout,
        "chore: add the repository's skills",
    );
    world.script("build.work", "what the worker shipped\n");
    world.script("gh.checks", "llmlint completed failure required");

    let run = "linked";
    let project = world.plan(run, &plan_of(run, vec![skilled("build", &[], &SKILLS)]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the host to report its check red", |world| {
        world
            .events_of(run, "change-check")
            .iter()
            .any(|event| event["payload"]["conclusion"] == "failure")
    });
    world.unscript("gh.checks");
    world.script("gh.merged", "");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

    assert_eq!(
        dispatched_attempts(&world, run, "build"),
        [1, 2],
        "the node was not dispatched and then asked again: {}",
        world.dump()
    );
    let records = links_of(&world, run, "build");
    assert_eq!(
        records
            .iter()
            .map(|record| record.attempt.get())
            .collect::<Vec<_>>(),
        [1, 2],
        "each dispatch did not record its own attempt: {records:#?}"
    );
    // The first dispatch's worktree is cut from the base the skills were pushed to; the
    // second continues the branch the first preserved, at the commit onevcs says it
    // preserved there.
    let preserved = world
        .events_of(run, "commit-preserved")
        .first()
        .and_then(|event| event["payload"]["sha"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("the first dispatch preserved no commit: {}", world.dump()));
    for (record, at) in records.iter().zip([&cut, &preserved]) {
        let got: Vec<(&str, &onevcs::FileLink)> = record
            .skills
            .iter()
            .map(|skill| (skill.name.as_str(), &skill.link))
            .collect();
        let wanted = [
            on_github("service", at, &relative(".agents/skills", SKILLS[0])),
            on_github("service", at, &relative(".claude/skills", SKILLS[1])),
        ];
        assert_eq!(
            got,
            [(SKILLS[0], &wanted[0]), (SKILLS[1], &wanted[1])],
            "attempt {} did not link both skills, in order, at the commit its worktree was \
             cut at",
            record.attempt
        );
    }
    assert_eq!(
        world.run_json(run, "result.json")["nodes"][0]["status"],
        "done",
        "{}",
        world.dump()
    );
}

/// A node whose repository has no GitHub host records each skill `unlinked`, for
/// `no-web-host`, with the path onevcs reached — and its worker is dispatched and
/// settles as if nothing about links had been asked. A node beside it requiring no
/// skill records nothing.
#[test]
fn a_skill_in_a_repository_with_no_web_host_is_recorded_unlinked_and_its_worker_still_runs() {
    let world = World::new("skills-unhosted");
    // The launch checkout, a repository of its own with no origin at all: its
    // identity is a local path.
    crate::harness::git(&world, &world.project, &["init", "--quiet"]);
    plant(&world.project, ".agents/skills", SKILLS[0]);
    plant(&world.project, ".claude/skills", SKILLS[1]);
    crate::harness::git(&world, &world.project, &["add", "."]);
    crate::harness::git(
        &world,
        &world.project,
        &["commit", "-m", "chore: add skills"],
    );

    let run = "unhosted";
    let mut node = agent("build", &[]);
    node["skills"] = json!(SKILLS);
    let project = world.plan(run, &plan_of(run, vec![node, agent("plain", &[])]));
    world.run(&["start", &project, "--attach"]).settled();

    assert_eq!(dispatched_attempts(&world, run, "plain"), [1]);
    assert!(
        links_of(&world, run, "plain").is_empty(),
        "a dispatch requiring no skill recorded links: {}",
        world.dump()
    );

    let records = links_of(&world, run, "build");
    assert_eq!(records.len(), 1, "{records:#?}\n{}", world.dump());
    assert_eq!(records[0].attempt.get(), 1);
    let unlinked = |root: &str, name: &str| onevcs::FileLink::Unlinked {
        reason: onevcs::UnlinkedReason::NoWebHost,
        path: Some(relative(root, name)),
    };
    assert_eq!(
        records[0]
            .skills
            .iter()
            .map(|skill| (skill.name.as_str(), skill.link.clone()))
            .collect::<Vec<_>>(),
        [
            (SKILLS[0], unlinked(".agents/skills", SKILLS[0])),
            (SKILLS[1], unlinked(".claude/skills", SKILLS[1])),
        ]
    );
    let worked = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter(|call| {
            call["args"]
                .as_array()
                .is_some_and(|args| args.iter().any(|arg| arg == "onepipeline.node=build"))
        })
        .count();
    assert_eq!(
        worked,
        1,
        "the worker of a node whose skills have no web page was not dispatched once: {}",
        world.dump()
    );
    let result = world.run_json(run, "result.json");
    for node in result["nodes"]
        .as_array()
        .expect("the result lists its nodes")
    {
        assert_eq!(node["status"], "done", "{node}\n{}", world.dump());
    }
}

/// Dispatch node `id` of a new run twice, holding its first dispatch until `between`
/// has changed the launch checkout, and answer both of its `skills-linked` records —
/// the first as it read before `between` ran and the whole of them after the run.
fn changed_between_dispatches(
    world: &World,
    id: &str,
    between: impl FnOnce(),
) -> (
    onepipeline::skills::SkillsLinked,
    Vec<onepipeline::skills::SkillsLinked>,
) {
    dispatched_twice(world, id);
    world.script(&format!("{id}.wait"), "hold");
    let mut node = agent(id, &[]);
    node["skills"] = json!(SKILLS);
    let project = world.plan(id, &plan_of(id, vec![node]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the first dispatch to record its skills", |world| {
        !links_of(world, id, id).is_empty()
    });
    let first = links_of(world, id, id).remove(0);
    between();
    world.release(&format!("{id}.go"));
    world.until("the run to settle", |world| {
        world.run_file(id, "result.json").is_file()
    });
    assert_eq!(
        dispatched_attempts(world, id, id),
        [1, 2],
        "{}",
        world.dump()
    );
    (first, links_of(world, id, id))
}

/// A `SKILL.md` changed between two dispatches of a node is answered for as the second
/// dispatch received it: a new permalink once the change is on GitHub, and `unlinked`,
/// `not-on-host`, while it is not. The first dispatch's record is left as it was.
#[test]
fn a_skill_file_changed_between_dispatches_is_linked_as_the_later_dispatch_received_it() {
    let world = World::new("skills-relinked");
    // The launch checkout is a clone of a GitHub repository, stood in for as every
    // journey stands one in: a bare origin on this disk under a GitHub identity.
    let origin = world.root.join("skills.git");
    std::fs::create_dir_all(&origin).expect("the origin's directory");
    crate::harness::git(&world, &origin, &["init", "--bare", "--quiet"]);
    crate::harness::git(&world, &world.project, &["init", "--quiet"]);
    crate::harness::git(
        &world,
        &world.project,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    let file = plant(&world.project, ".agents/skills", SKILLS[0]);
    let other = plant(&world.project, ".claude/skills", SKILLS[1]);
    let before = publish(&world, &world.project, "chore: add skills");
    world.register(&world.project, Some("https://github.com/owner/skills.git"));
    let paths = [
        relative(".agents/skills", SKILLS[0]),
        relative(".claude/skills", SKILLS[1]),
    ];

    // Changed, committed and pushed: what the second dispatch received is on GitHub at
    // the new commit, so its link is that commit's page.
    let mut after = String::new();
    let (first, records) = changed_between_dispatches(&world, "pushed", || {
        std::fs::write(
            &file,
            "---\nname: run-e2e\ndescription: Changed.\n---\n\nRun it twice.\n",
        )
        .expect("the skill is changed");
        after = publish(&world, &world.project, "docs: change the run-e2e skill");
    });
    assert_ne!(after, before, "the change made no new commit");
    let on = |commit: &str, at: usize| on_github("skills", commit, &paths[at]);
    assert_eq!(first.attempt.get(), 1);
    assert_eq!(first.skills[0].link, on(&before, 0), "{first:#?}");
    assert_eq!(records.len(), 2, "{records:#?}");
    assert_eq!(records[0], first, "the first dispatch's record changed");
    assert_eq!(records[1].attempt.get(), 2);
    assert_ne!(
        records[1].skills[0].link, first.skills[0].link,
        "the second dispatch repeated the first's link for a file that changed between them"
    );
    assert_eq!(records[1].skills[0].link, on(&after, 0), "{records:#?}");
    assert_eq!(records[1].skills[1].link, on(&after, 1), "{records:#?}");

    // Changed and not committed: no commit GitHub carries holds what the second
    // dispatch received, so there is no page to link — and the untouched skill still
    // links.
    let (first, records) = changed_between_dispatches(&world, "unpushed", || {
        std::fs::write(
            &other,
            "---\nname: write-migration\ndescription: Local.\n---\n\nEdit it here.\n",
        )
        .expect("the skill is changed");
    });
    assert_eq!(first.skills[1].link, on(&after, 1), "{first:#?}");
    assert_eq!(records.len(), 2, "{records:#?}");
    assert_eq!(records[0], first, "the first dispatch's record changed");
    assert_eq!(records[1].attempt.get(), 2);
    assert_eq!(
        records[1].skills[1].link,
        onevcs::FileLink::Unlinked {
            reason: onevcs::UnlinkedReason::NotOnHost,
            path: Some(paths[1].clone()),
        },
        "{records:#?}"
    );
    assert_eq!(records[1].skills[0].link, on(&after, 0), "{records:#?}");
}

/// The journeys a worker really runs in: the real stack, with only the paid
/// harness doubled.
mod dispatched {
    use super::*;

    /// Write the node-scope graph a skilled node is dispatched under — a two-party
    /// worker at the schema whose member may carry `required_skills`, both of whose
    /// sides run the world's harness config — and the persona its nodes name.
    fn write_skilled_node_graph(world: &World) {
        world.write_graphs();
        std::fs::write(
            world.graphs().join("engineer.yaml"),
            "name: engineer\nsystem_prompt: Ship it.\nuser:\n  persona: Review it.\n",
        )
        .expect("the persona is written");
        std::fs::write(
            world.graphs().join("onejudge.base.yaml"),
            "system_prompt: Do the work.\nuser:\n  persona: Review it.\n  \
             done_when: the original task is complete\n  max_turns: 3\n",
        )
        .expect("the onejudge base config is written");
        std::fs::write(
            world.graphs().join("node-scope.yaml"),
            format!(
                "version: {}\nname: node-scope\nmembers:\n  worker:\n    kind: onejudge\n    \
                 base_config: ./onejudge.base.yaml\n    agent:\n      \
                 oneharness_config: ./oneharness.toml\n    judge:\n      \
                 oneharness_config: ./oneharness.toml\n    mode: bypass\n",
                oneagentgraph::config::FIRST_REQUIRED_SKILLS_VERSION,
            ),
        )
        .expect("the node-scope graph is written");
    }

    /// Launch `project` attached through the linked `oneagentgraph`, with the
    /// released `oneharness` CLI where the harness double usually stands.
    fn dispatch(world: &World, project: &str) -> crate::harness::Run {
        let args = ["start", project, "--attach"];
        let mut command = world.agentgraph_cmd(&args);
        command.env(
            "ONEAGENTGRAPH_ONEHARNESS_BIN",
            crate::harness::double("oneharness-cli"),
        );
        world.run_on(command, &args.join(" "))
    }

    /// The `required_skills` of the effective onejudge config each worker of
    /// `node` was launched with, keyed by its step — what
    /// `members.worker.required_skills` was resolved to by the sibling itself.
    fn required_of(world: &World, run: &str, node: &str) -> Vec<(Value, Value)> {
        world
            .journal(run)
            .into_iter()
            .filter(|event| {
                event["kind"] == "member-started" && event["labels"]["onepipeline.node"] == node
            })
            .map(|event| {
                let config = event["payload"]["config"]
                    .as_str()
                    .expect("the sibling publishes the config it launched the member with");
                let text = std::fs::read_to_string(config).expect("that configuration is on disk");
                let effective: Value =
                    onepipeline_testfakes::yaml::from_str(&text).expect("it parses");
                (
                    event["labels"]["onepipeline.step"].clone(),
                    effective["required_skills"].clone(),
                )
            })
            .collect()
    }

    /// Whether a prompt the doubled harness was handed is a judge side's: the
    /// supervisor's decision or the evaluator's verdict, by onejudge's own opening.
    fn is_a_judges(prompt: &str) -> bool {
        prompt.contains(onepipeline_testfakes::SUPERVISOR_OPENING)
            || prompt.contains(onepipeline_testfakes::EVALUATOR_OPENING)
    }

    /// One recorded string of an invocation the doubled harness recorded.
    fn recorded(call: &Value, at: usize) -> String {
        call["args"][at]
            .as_str()
            .unwrap_or_else(|| panic!("the doubled harness recorded no string {at}: {call}"))
            .to_owned()
    }

    /// The system text of every worker request the doubled harness recorded whose
    /// prompt carries `task` — each worker turn of the dispatch that task was
    /// composed for.
    fn handed(world: &World, task: &str) -> Vec<String> {
        world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "claude-system")
            .filter(|call| {
                let prompt = recorded(call, 0);
                prompt.contains(task) && !is_a_judges(&prompt)
            })
            .map(|call| recorded(&call, 1))
            .collect()
    }

    /// Every request carries both skills, in the order the node names them, each
    /// with the instructions its `SKILL.md` holds.
    fn carries_both(requests: &[String], whose: &str) {
        assert!(
            !requests.is_empty(),
            "the doubled harness recorded no request for {whose}"
        );
        for request in requests {
            let at = SKILLS.map(|name| {
                request
                    .find(&format!("<required-skill name=\"{name}\""))
                    .unwrap_or_else(|| {
                        panic!("{whose}: a worker request does not carry `{name}`: {request}")
                    })
            });
            assert!(
                at[0] < at[1],
                "{whose}: the skills were delivered out of the node's order: {request}"
            );
            for name in SKILLS {
                assert!(
                    request.contains(&format!("Follow the {name} steps.")),
                    "{whose}: `{name}` was named without its instructions: {request}"
                );
            }
        }
    }

    /// Every judge-side prompt about `task` lists both skills under onejudge's own
    /// heading, so the judge rules knowing the worker was required to use them.
    fn the_judge_was_told_of_both(world: &World, task: &str) {
        let asked: Vec<String> = world.turns().into_iter().map(|turn| turn.prompt).collect();
        let prompts: Vec<&String> = asked
            .iter()
            .filter(|prompt| prompt.contains(task) && is_a_judges(prompt))
            .collect();
        assert!(
            !prompts.is_empty(),
            "the judge side was never asked about {task:?}: {asked:#?}\n{}",
            world.dump()
        );
        for prompt in &prompts {
            let section = prompt
                .split_once(onejudge::REQUIRED_SKILLS_PROMPT_MARKER)
                .unwrap_or_else(|| panic!("a judge prompt lists no required skills: {prompt}"))
                .1;
            for name in SKILLS {
                assert!(
                    section.contains(name),
                    "a judge prompt does not name `{name}` among the required skills: {prompt}"
                );
            }
        }
    }

    fn done(world: &World, run: &str) {
        assert_eq!(
            world.run_json(run, "result.json")["nodes"][0]["status"],
            "done",
            "{}",
            world.dump()
        );
    }

    /// A direct node's two skills, planted in the launch checkout, are the
    /// `required_skills` its worker is launched with, are in every request the
    /// doubled harness recorded for that worker, and are named to its judge.
    #[test]
    fn a_direct_nodes_skills_reach_its_worker_through_the_real_stack() {
        let world = World::new("skills-direct");
        write_skilled_node_graph(&world);
        // One under each root, and a `.git` beside them: the launch directory is
        // a checkout, which is where the lookup stops climbing.
        std::fs::create_dir_all(world.project.join(".git")).expect("the checkout's git directory");
        plant(&world.project, ".agents/skills", SKILLS[0]);
        plant(&world.project, ".claude/skills", SKILLS[1]);

        let run = "direct";
        let mut node = agent("build", &[]);
        node["persona"] = json!("./engineer.yaml");
        node["skills"] = json!(SKILLS);
        let project = world.plan(run, &plan_of(run, vec![node]));
        dispatch(&world, &project).settled();

        assert_eq!(
            required_of(&world, run, "build"),
            vec![(Value::Null, json!(SKILLS))],
            "the worker was not launched with the node's skills: {}",
            world.dump()
        );
        carries_both(&handed(&world, "Do build."), "the direct node's worker");
        the_judge_was_told_of_both(&world, "Do build.");
        done(&world, run);
    }

    /// A lifecycle node's two skills, planted in its repository, reach the worker
    /// of **each** of its agent steps: step controls are built apart from a direct
    /// node's, and a step states no skills of its own.
    #[test]
    fn a_lifecycle_nodes_skills_reach_the_worker_of_every_agent_step() {
        let world = World::new("skills-steps");
        write_skilled_node_graph(&world);
        let service = world.repository("local-direct", &[]);
        plant(&service.checkout, ".agents/skills", SKILLS[0]);
        plant(&service.checkout, ".claude/skills", SKILLS[1]);
        for args in [
            &["add", "."][..],
            &["commit", "-m", "chore: add the repository's skills"],
            &["push", "origin", "HEAD:main"],
        ] {
            crate::harness::git(&world, &service.checkout, args);
        }
        // Something for each step to leave on the branch, so the node publishes.
        world.script("harness.work", "what the step made");
        world.script("harness.work-per-task", "");

        let run = "stepped";
        let step = |id: &str, deps: &[&str]| {
            json!({
                "id": id, "persona": "./engineer.yaml", "deps": deps,
                "task": format!("## What\n{id} the change\n\n## Acceptance criteria\n- It is done."),
            })
        };
        let node = json!({
            "id": "service", "repo": "service", "title": "feat: ship the service",
            "skills": SKILLS,
            "steps": [step("implement", &[]), step("verify", &["implement"])],
        });
        let project = world.plan(run, &plan_of(run, vec![node]));
        dispatch(&world, &project).settled();

        assert_eq!(
            required_of(&world, run, "service"),
            vec![
                (json!("implement"), json!(SKILLS)),
                (json!("verify"), json!(SKILLS)),
            ],
            "not every step's worker was launched with the node's skills: {}",
            world.dump()
        );
        for step in ["implement", "verify"] {
            let task = format!("{step} the change");
            carries_both(&handed(&world, &task), &format!("step '{step}'"));
            the_judge_was_told_of_both(&world, &task);
        }
        done(&world, run);
    }

    /// A node stacked on a dependency of its own repository is checked in the
    /// worktree its worker would start in: a skill still missing there settles the
    /// node `invalid-node`, naming the skill and the paths searched, with no worker
    /// turn, no second attempt, and no session left open.
    #[test]
    fn a_stacked_nodes_missing_skill_settles_it_invalid_before_any_worker_turn() {
        let world = World::new("skills-dispatch");
        write_skilled_node_graph(&world);
        world.repository("local-direct", &[]);
        world.script("harness.work", "what the first node shipped");
        let run = "stacked";
        let mut first = lifecycle("first", &[]);
        first["persona"] = json!("./engineer.yaml");
        let mut second = skilled("second", &["first"], &["run-e2e"]);
        second["persona"] = json!("./engineer.yaml");
        let project = world.plan(run, &plan_of(run, vec![first, second]));
        dispatch(&world, &project).settled();

        let nodes = world.run_json(run, "result.json")["nodes"].clone();
        let of = |id: &str| {
            nodes
                .as_array()
                .expect("the result lists its nodes")
                .iter()
                .find(|node| node["id"] == id)
                .unwrap_or_else(|| panic!("no node '{id}' in {nodes}"))
                .clone()
        };
        assert_eq!(of("first")["status"], "done", "{nodes}\n{}", world.dump());
        let second = of("second");
        assert_eq!(second["status"], "failed", "{second}");
        assert_eq!(second["outcome"], "invalid-node", "{second}");

        let settled = world
            .events_of(run, "node-settled")
            .into_iter()
            .find(|event| event["labels"]["node"] == "second")
            .expect("the stacked node settled");
        let detail = settled["payload"]["detail"]
            .as_str()
            .expect("the settlement says why");
        let searched = [".agents/skills", ".claude/skills"].map(|root| {
            skill_file(std::path::Path::new(""), root, "run-e2e")
                .display()
                .to_string()
        });
        assert!(
            detail.contains("skill `run-e2e` was not found")
                && searched.iter().all(|path| detail.contains(path)),
            "the settlement does not name the skill and the paths searched: {detail}"
        );

        let turns_about = |what: &str| {
            world
                .turns()
                .into_iter()
                .filter(|turn| turn.prompt.contains(what))
                .count()
        };
        assert!(
            turns_about("Ship first.") > 0,
            "the dependency's worker never took a turn, so this proves nothing: {}",
            world.dump()
        );
        assert_eq!(
            turns_about("Ship second."),
            0,
            "a turn was taken for a node whose required skill is missing"
        );
        let redispatched: Vec<Value> = world
            .events_of(run, "node-redispatched")
            .into_iter()
            .filter(|event| event["labels"]["node"] == "second")
            .collect();
        assert!(
            redispatched.is_empty(),
            "a node refused for a missing skill was asked again: {redispatched:?}"
        );
        // The refusal names the worktree it searched, which the session opened for
        // that dispatch held: closing the session is what releases it, and nothing
        // else hands a session back once its node settles without a worker.
        let worktree = detail
            .split_whitespace()
            .find_map(|word| word.strip_suffix(searched[0].as_str()))
            .map(std::path::PathBuf::from)
            .expect("the refusal names the worktree it searched");
        assert!(
            worktree.ends_with("worktree") && !worktree.exists(),
            "the session opened for the refused dispatch still holds {}",
            worktree.display()
        );
    }
}
