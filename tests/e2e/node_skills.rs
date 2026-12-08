//! The repository skills a plan node names: refused where the plan is read when
//! the node's repository lacks one, carried to every worker the node dispatches,
//! and held to the worktree again before a worker starts.
//!
//! The load journeys drive the compiled binary against a real `onetaskgraph`
//! store and a real `onevcs` registry, and the lookup that decides each refusal
//! is `oneharness_core::skills`'s own. The two delivery journeys go one layer
//! further: the linked `oneagentgraph` and `onejudge` and the **released**
//! `oneharness` CLI run the node's worker, and only the paid harness is doubled,
//! by `fake-claude` — so what a worker was really handed is read off the request
//! that double recorded.

use serde_json::{json, Value};

use crate::harness::{agent, human, lifecycle, plan_of, Repository, World, REFUSED};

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

/// Remove a planted skill, directory and all.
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

/// A node stacked on a dependency of its own repository is checked in the
/// worktree its worker would start in: a skill still missing there settles the
/// node `invalid-node`, naming the skill and the paths searched, with no worker
/// launched for it and no second attempt.
#[test]
fn a_stacked_nodes_missing_skill_settles_it_invalid_before_any_worker_turn() {
    let world = World::new("skills-dispatch");
    world.repository("local-direct", &[]);
    world.script("first.work", "what the first node shipped\n");
    let run = "stacked";
    let project = world.plan(
        run,
        &plan_of(
            run,
            vec![
                lifecycle("first", &[]),
                skilled("second", &["first"], &["run-e2e"]),
            ],
        ),
    );
    world.run(&["start", &project, "--attach"]).settled();
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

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
    assert!(
        detail.contains("skill `run-e2e` was not found")
            && detail.contains(
                &skill_file(std::path::Path::new(""), ".agents/skills", "run-e2e")
                    .display()
                    .to_string()
            )
            && detail.contains(
                &skill_file(std::path::Path::new(""), ".claude/skills", "run-e2e")
                    .display()
                    .to_string()
            ),
        "the settlement does not name the skill and the paths searched: {detail}"
    );

    let launched_for = |node: &str| {
        let label = format!("onepipeline.node={node}");
        world
            .invocations()
            .into_iter()
            .filter(|call| {
                call["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| *arg == *label))
            })
            .count()
    };
    assert!(
        launched_for("first") > 0,
        "the dependency's worker was never launched, so this proves nothing: {:?}",
        world.invocations()
    );
    assert_eq!(
        launched_for("second"),
        0,
        "a worker was launched for a node whose required skill is missing"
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

/// A live `add` naming a skill the launch directory lacks is refused the way a
/// load refuses it, and the same edit is taken once the skill is there.
#[test]
fn a_live_add_naming_a_missing_skill_is_refused_the_way_a_load_is() {
    let world = World::new("skills-edit");
    world.script("held.wait", "hold");
    let run = "edited";
    let project = world.plan(run, &plan_of(run, vec![agent("held", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the held node to be in flight", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });

    let mut added = agent("extra", &[]);
    added["skills"] = json!(["run-e2e"]);
    let envelope = json!({"version": 2, "commands": [{"op": "add", "node": added}]}).to_string();
    world
        .run_with_stdin(&["reply", run], &envelope)
        .exited(REFUSED)
        .err_has("node 'extra'")
        .err_has("skill `run-e2e` was not found")
        .err_has(
            &skill_file(&world.project, ".agents/skills", "run-e2e")
                .display()
                .to_string(),
        );
    assert!(
        world.events_of(run, "edit-committed").is_empty(),
        "an edit naming a missing skill was committed"
    );

    plant(&world.project, ".claude/skills", "run-e2e");
    world.run_with_stdin(&["reply", run], &envelope).exited(0);
    world.until("the add to commit", |world| {
        !world.events_of(run, "edit-committed").is_empty()
    });
}

/// The delivery journeys: the real stack with only the paid harness doubled.
#[cfg(unix)]
mod delivered {
    use super::*;

    /// Write the node-scope graph a skilled node is dispatched under: a two-party
    /// worker at the schema whose member may carry `required_skills`, whose agent
    /// side is the world's harness config and whose judge side is onejudge's
    /// command protocol. The judge files every request it is sent and answers each
    /// that the work is complete, so a conversation ends after the worker's turn.
    fn write_skilled_node_graph(world: &World) -> std::path::PathBuf {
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
        let asked = world.root.join("judge-requests.jsonl");
        let judge = world.root.join("judge.sh");
        std::fs::write(
            &judge,
            format!(
                "IFS= read -r request\nprintf '%s\\n' \"$request\" >> '{}'\n\
                 case \"$request\" in\n  \
                 *'\"op\":\"supervisor\"'*) printf '%s\\n' '{{\"completion\":true,\"reason\":\"done\"}}' ;;\n  \
                 *'\"op\":\"judge\"'*) printf '%s\\n' '{{\"value\":true,\"reason\":\"done\"}}' ;;\n  \
                 *'\"op\":\"assess\"'*) printf '%s\\n' '{{\"text\":\"complete\"}}' ;;\n  \
                 *) exit 1 ;;\nesac\n",
                asked.display()
            ),
        )
        .expect("the judge command is written");
        std::fs::write(
            world.graphs().join("node-scope.yaml"),
            format!(
                "version: {}\nname: node-scope\nmembers:\n  worker:\n    kind: onejudge\n    \
                 base_config: ./onejudge.base.yaml\n    agent:\n      \
                 oneharness_config: ./oneharness.toml\n    judge:\n      \
                 command: [sh, '{}']\n    mode: bypass\n",
                oneagentgraph::config::FIRST_REQUIRED_SKILLS_VERSION,
                judge.display()
            ),
        )
        .expect("the node-scope graph is written");
        asked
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

    /// The system text of every request the doubled harness recorded whose prompt
    /// carries `task` — each worker turn of the dispatch that task was composed for.
    fn handed(world: &World, task: &str) -> Vec<String> {
        world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "claude-system")
            .filter(|call| call["args"][0].as_str().is_some_and(|p| p.contains(task)))
            .map(|call| {
                call["args"][1]
                    .as_str()
                    .expect("a recorded system text")
                    .to_owned()
            })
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

    /// What the judge side was told about the skills, on every request it was sent.
    fn judge_was_pointed_at_both(asked: &std::path::Path) {
        let requests: Vec<Value> = std::fs::read_to_string(asked)
            .expect("the judge was asked")
            .lines()
            .map(|line| serde_json::from_str(line).expect("a judge request is JSON"))
            .collect();
        assert!(!requests.is_empty(), "the judge was never asked");
        for request in &requests {
            let named: Vec<&str> = [
                &request["required_skills"],
                &request["evidence"]["required_skills"],
            ]
            .into_iter()
            .filter_map(|skills| skills["skills"].as_array())
            .flatten()
            .filter_map(|skill| skill["name"].as_str())
            .collect();
            assert_eq!(
                named, SKILLS,
                "a judge request does not name both: {request}"
            );
        }
    }

    /// A direct node's two skills, planted in the launch checkout, are the
    /// `required_skills` its worker is launched with and are in every request
    /// the doubled harness recorded for that worker.
    #[test]
    fn a_direct_nodes_skills_reach_its_worker_through_the_real_stack() {
        let world = World::new("skills-direct");
        let asked = write_skilled_node_graph(&world);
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

        let launched = required_of(&world, run, "build");
        assert_eq!(
            launched,
            vec![(Value::Null, json!(SKILLS))],
            "the worker was not launched with the node's skills: {}",
            world.dump()
        );
        carries_both(&handed(&world, "Do build."), "the direct node's worker");
        judge_was_pointed_at_both(&asked);
        assert_eq!(
            world.run_json(run, "result.json")["nodes"][0]["status"],
            "done",
            "{}",
            world.dump()
        );
    }

    /// A lifecycle node's two skills, planted in its repository, reach the worker
    /// of **each** of its agent steps: step controls are built apart from a direct
    /// node's, and a step states no skills of its own.
    #[test]
    fn a_lifecycle_nodes_skills_reach_the_worker_of_every_agent_step() {
        let world = World::new("skills-steps");
        let asked = write_skilled_node_graph(&world);
        let service: Repository = world.repository("local-direct", &[]);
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

        let launched = required_of(&world, run, "service");
        assert_eq!(
            launched,
            vec![
                (json!("implement"), json!(SKILLS)),
                (json!("verify"), json!(SKILLS)),
            ],
            "not every step's worker was launched with the node's skills: {}",
            world.dump()
        );
        for step in ["implement", "verify"] {
            carries_both(
                &handed(&world, &format!("{step} the change")),
                &format!("step '{step}'"),
            );
        }
        judge_was_pointed_at_both(&asked);
        assert_eq!(
            world.run_json(run, "result.json")["nodes"][0]["status"],
            "done",
            "{}",
            world.dump()
        );
    }
}
