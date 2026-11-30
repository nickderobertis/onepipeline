//! Acceptance criteria that name their verifier, through the compiled binary over a real
//! `local-md` store: the structural rules at plan load and on every live edit, the
//! instructions a dispatch is handed, `plan task`, and the merge-path rule against the
//! harness's `gh` double. See `docs/contract-divergences.md` entry 169.

// llmlint: ignore-file[e2e_not_mocked] this suite's stand-ins are `harness.rs`'s, whose
// suppression states them and why: `gh` and `oneagentgraph` are substituted at their
// subprocess boundary, and nothing inside the crate under test is. The store is the real
// `onetaskgraph` reading a folder of Markdown, the merge path is the real linked `onevcs`
// auditing real checkouts and hooks, and every refusal is the compiled binary's own.

// llmlint: ignore-file[tests_mirror_real_usage] what a dispatch was handed is read off the
// `--task` of the `oneagentgraph run` this crate really issued, which is the product boundary
// the instructions cross — the one value the worker and its judge are both handed — and
// which no view renders whole; `amend.rs` reads it the same way, for the same reason. What a
// host was asked is read off the `gh` double's own record of each call it took.

use serde_json::{json, Value};

use crate::harness::{agent, human, plan_of, World, REFUSED};
use onepipeline::plan::{
    read_criteria, CheckName, CriterionOrigin, Verifier, JUDGE_VERIFIED_INSTRUCTION,
    MERGE_PATH_VERIFIED_INSTRUCTION, MERGE_PATH_VERIFIED_LABEL, RULE_GROUPS_IN_NOTE,
};

/// The contract's criteria-groups block, which the refusals these journeys expect and the read
/// verb's keys are taken from, so the shapes it states are the ones the binary answers in.
fn contract_block() -> Value {
    let contract = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"),
    )
    .expect("the contract ships");
    let block = contract
        .split("```json\n")
        .skip(1)
        .filter_map(|rest| rest.split("\n```").next())
        .find(|body| body.contains("\"criteria_groups\": {"))
        .expect("the contract carries the criteria-groups block");
    serde_json::from_str::<Value>(block).expect("the block is JSON")["criteria_groups"].clone()
}

/// A refusal in the block's `key` shape, for node `id`, step `step` and `rule`.
fn refused(key: &str, id: &str, step: &str, rule: &str) -> String {
    contract_block()[key]
        .as_str()
        .expect("the block states the refusal")
        .replace("<id>", id)
        .replace("<step>", step)
        .replace("<rule>", rule)
}

/// `plan check`'s exit when the loader refused the plan.
const HAS_REFUSALS: i32 = 1;

/// `plan check`'s exit when a check it ran could not be answered.
const NOT_ANSWERED: i32 = 2;

/// The required check the hosted world's base declares.
const REQUIRED: &str = "test-linux";

/// A task whose criteria name their verifiers, the merge-path-verified one run by `merge_path`.
fn grouped(what: &str, merge_path: &str) -> String {
    format!(
        "## What\nDo {what}.\n\n## Acceptance criteria\n\n### Judge-verified\n\n- The preview \
         renders.\n\n### Merge-path-verified\n\n- A refused plan names its node.\n  Check: \
         `tests/e2e/does_not_exist_yet.rs`, run on the merge path by `{merge_path}`.\n\n\
         ## Additional info\nRun the gate.\n"
    )
}

/// A merge-path-verified item with no `Check:` line.
const NO_CHECK: &str =
    "## What\nBuild it.\n\n## Acceptance criteria\n\n### Merge-path-verified\n\n\
                        - A refused plan names its node.\n";

/// A section stating the judge-verified group twice.
const REPEATED: &str = "## What\nBuild it.\n\n## Acceptance criteria\n\n### Judge-verified\n\n- \
                        It builds.\n\n### Judge-verified\n\n- It ships.\n";

/// Items read as judge-verified wherever they stand outside a merge-path-verified group, so
/// none of them owes a `Check:` line.
const JUDGED_ELSEWHERE: &str = "## What\nBuild it.\n\n## Acceptance criteria\n\n- Under no \
                                sub-heading.\n\n### Merge resolution\n\n- Under the engine's own \
                                heading.\n\n### Amendment\n\n- Ahead of any label.\n\n\
                                **Judge-verified**\n\n- Under the judge's label.\n";

fn stating(id: &str, task: &str, deps: &[&str]) -> Value {
    json!({"id": id, "persona": "engineer", "task": task, "deps": deps})
}

/// A lifecycle node of the world's `service` repository carrying `task`.
fn shipping(id: &str, task: &str, deps: &[&str]) -> Value {
    json!({
        "id": id, "repo": "service", "persona": "engineer", "title": format!("feat: ship {id}"),
        "task": task, "deps": deps
    })
}

/// A lifecycle node whose agent step carries `task`, beside a human step.
fn stepped(id: &str, task: &str, deps: &[&str]) -> Value {
    json!({
        "id": id, "repo": "service", "title": "feat: ship it", "deps": deps,
        "steps": [
            {"id": "implement", "persona": "engineer", "task": task},
            {"id": "approve", "kind": "human", "task": "Approve the branch.",
             "deps": ["implement"]}
        ]
    })
}

fn envelope(command: Value) -> String {
    json!({"version": 2, "commands": [command]}).to_string()
}

/// Every task a dispatch of this world was handed that opens `## What\nDo <what>.`.
fn handed(world: &World, what: &str) -> Vec<String> {
    let mine = format!("## What\nDo {what}.");
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| {
            let args = call["args"].as_array()?.clone();
            let at = args.iter().position(|arg| arg == "--task")?;
            args.get(at + 1)?.as_str().map(str::to_owned)
        })
        .filter(|task| task.starts_with(&mine))
        .collect()
}

/// How many times `repository`'s required checks were asked, since the world began: one read
/// of the base's rulesets per ask, beside which onevcs reads its classic protection.
fn protection_reads(world: &World, repository: &str) -> usize {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh")
        .filter(|call| {
            call["args"].as_array().is_some_and(|args| {
                args.iter().filter_map(Value::as_str).any(|arg| {
                    arg.starts_with(&format!("repos/owner/{repository}/rules/branches/"))
                })
            })
        })
        .count()
}

#[test]
fn plan_load_refuses_a_merge_path_criterion_naming_no_check_or_a_repeated_group() {
    let world = World::new("groups-load");
    world.repository("local-direct", &[]);
    for (index, (task, rule)) in [
        (NO_CHECK, "merge-path-verified criterion names no check"),
        (REPEATED, "criteria group repeated"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("broken{index}");
        let project = world.plan(&name, &plan_of(&name, vec![stating("build", task, &[])]));
        world
            .run(&["start", &project, "--detach"])
            .exited(REFUSED)
            .err_has(&refused("refusal", "build", "", rule));
        assert!(
            !world.runs.join(&name).exists(),
            "a refused launch minted the run '{name}'"
        );
        world
            .run(&["plan", "check", &project])
            .exited(HAS_REFUSALS)
            .out_has("`task`")
            .out_has(&refused("refusal", "build", "", rule));
        let name = format!("steps{index}");
        let project = world.plan(&name, &plan_of(&name, vec![stepped("ship", task, &[])]));
        world
            .run(&["start", &project, "--detach"])
            .exited(REFUSED)
            .err_has(&refused("step_refusal", "ship", "implement", rule));
        world
            .run(&["plan", "check", &project])
            .exited(HAS_REFUSALS)
            .out_has(&refused("step_refusal", "ship", "implement", rule));
    }
    // C6b's own rules come first and are spelled as they always were.
    let project = world.plan(
        "c6b",
        &plan_of(
            "c6b",
            vec![stating(
                "build",
                "## What\nBuild it.\n\n### Merge-path-verified\n- x",
                &[],
            )],
        ),
    );
    world
        .run(&["plan", "check", &project])
        .exited(HAS_REFUSALS)
        .out_has("`task`: node 'build': no criteria section");
    // An item under no sub-heading, under `### Merge resolution`, and under `### Amendment`
    // outside its merge-path-verified label is judge-verified, and loads with no `Check:`.
    let project = world.plan(
        "judged",
        &plan_of("judged", vec![stating("build", JUDGED_ELSEWHERE, &[])]),
    );
    world.run(&["plan", "check", &project]).exited(0);
    let read = read_criteria(JUDGED_ELSEWHERE).expect("the section reads");
    assert_eq!(read.len(), 4, "{read:?}");
    assert!(
        read.iter()
            .all(|criterion| criterion.verifier == Verifier::Judge),
        "{read:?}"
    );
}

/// Rewrite the plan a run was launched with so node `id`'s task is `task` — the record a run
/// launched before the group rules holds — and drop the fold checkpoint, which the rewritten
/// journal would no longer corroborate.
// llmlint: ignore-block[tests_mirror_real_usage] the state this starts from — a run whose graph
// holds a task breaking the group rules — is reachable through no interface of this build by
// design, because those rules refuse every route in; it exists only as the record a build from
// before them wrote, which differs from the one this build writes for the same plan in exactly
// the task text this rewrites. `criteria_rule.rs`'s `launched_before_c6b` is the same helper on
// the same grounds, and `adopt` itself is the compiled binary's own.
fn launched_before_the_groups(world: &World, run: &str, id: &str, task: &str) {
    let path = world.run_file(run, "events.jsonl");
    let rewritten: Vec<String> = std::fs::read_to_string(&path)
        .expect("the run's journal reads")
        .lines()
        .map(|line| {
            let mut event: Value = serde_json::from_str(line).expect("a journal line is JSON");
            if event["kind"] == "run-started" {
                for node in event["payload"]["plan"]["tasks"]
                    .as_array_mut()
                    .expect("the launch plan's tasks")
                {
                    if node["id"] == id {
                        node["task"] = json!(task);
                    }
                }
            }
            event.to_string()
        })
        .collect();
    std::fs::write(&path, rewritten.join("\n") + "\n").expect("the journal is rewritten");
    let _ = std::fs::remove_file(world.run_file(run, "checkpoint.json"));
}

#[test]
fn adopt_refuses_a_run_whose_undone_node_breaks_the_group_rules() {
    let world = World::new("groups-adopt");
    let name = "older";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![human("approve", &[]), agent("build", &["approve"])],
        ),
    );
    world.run(&["start", &project, "--attach"]);
    world.paused_and_ended(name);
    launched_before_the_groups(&world, name, "build", NO_CHECK);
    world
        .run(&["adopt", name])
        .exited(REFUSED)
        .err_has("node 'build': merge-path-verified criterion names no check");
    // llmlint: ignore-end[tests_mirror_real_usage]
}

#[test]
fn an_add_retry_or_requeue_stating_a_task_that_breaks_the_group_rules_changes_nothing() {
    let world = World::new("groups-edits");
    let name = "edited";
    world.script("flaky.fail", "1");
    world.repository("local-direct", &[]);
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                human("approve", &[]),
                agent("build", &["approve"]),
                agent("flaky", &[]),
                stepped(
                    "ship",
                    &grouped("ship", "pre-push").replace("Do ship", "Ship"),
                    &["approve"],
                ),
            ],
        ),
    );
    world.run(&["start", &project, "--attach"]);
    world.until("the failing node to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "flaky")
    });
    world.paused_and_ended(name);
    let edit = |command: Value| world.run_with_stdin(&["reply", name], &envelope(command));
    for id in ["build", "ship"] {
        edit(json!({"op": "cancel", "id": id})).exited(0);
    }
    let journal = world.journal(name).len();

    edit(json!({"op": "add", "node": stating("late", NO_CHECK, &[])}))
        .exited(REFUSED)
        .err_has("node 'late': merge-path-verified criterion names no check");
    edit(json!({"op": "add", "node": stepped("ship-late", REPEATED, &[])}))
        .exited(REFUSED)
        .err_has("node 'ship-late': step 'implement': criteria group repeated");
    edit(json!({"op": "retry", "id": "flaky", "node": stating("flaky-2", REPEATED, &[])}))
        .exited(REFUSED)
        .err_has("node 'flaky-2': criteria group repeated");
    edit(json!({"op": "requeue", "id": "build", "amend": {"task": NO_CHECK}}))
        .exited(REFUSED)
        .err_has("node 'build': merge-path-verified criterion names no check");
    let restated = stepped("ship", NO_CHECK, &["approve"])["steps"].clone();
    edit(json!({"op": "requeue", "id": "ship", "amend": {"steps": restated}}))
        .exited(REFUSED)
        .err_has("node 'ship': step 'implement': merge-path-verified criterion names no check");
    assert_eq!(
        world.journal(name).len(),
        journal,
        "a refused edit wrote to the run's journal: {:?}",
        world.kinds(name)
    );
}

#[test]
fn a_dispatch_is_handed_the_instructions_under_each_group_and_plan_task_prints_it_at_rest() {
    let world = World::new("groups-dispatch");
    world.repository("local-direct", &["true"]);
    let name = "handed";
    world.script("slow.turn-open", "");
    world.script("slow.wait", "hold");
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("slow", &[]),
                stating("grouped", &grouped("grouped", "pre-push"), &[]),
                agent("plain", &[]),
                stepped("ship", &grouped("ship", "pre-push"), &["slow"]),
                shipping(
                    "amended",
                    "## What\nDo amended.\n\n## Acceptance criteria\n- It ships.\n",
                    &["slow"],
                ),
                shipping(
                    "reversed",
                    &grouped("reversed", "pre-push").replace(
                        "\n## Additional info",
                        "\n### Notes\n\n- The notice is kept.\n\n## Additional info",
                    ),
                    &["slow"],
                ),
            ],
        ),
    );
    // What `plan task` prints at rest, before anything ran.
    let at_rest = |node: &str, step: Option<&str>| {
        let mut args = vec!["plan", "task", &project, "--node", node, "--json"];
        if let Some(step) = step {
            args.extend(["--step", step]);
        }
        let printed = world.run(&args);
        printed.exited(0);
        let printed: Value = serde_json::from_str(&printed.stdout).expect("one JSON object");
        assert_eq!(printed["node"], node);
        printed["task"].as_str().expect("the task").to_owned()
    };
    let grouped_at_rest = at_rest("grouped", None);
    let plain_at_rest = at_rest("plain", None);
    let ship_at_rest = at_rest("ship", Some("implement"));
    assert_eq!(at_rest("ship", None), ship_at_rest);
    let keys: Vec<String> = serde_json::from_str::<Value>(
        &world
            .run(&["plan", "task", &project, "--node", "plain", "--json"])
            .stdout,
    )
    .expect("one JSON object")
    .as_object()
    .expect("an object")
    .keys()
    .cloned()
    .collect();
    let mut stated: Vec<String> = contract_block()["read_verb_json_keys"]
        .as_array()
        .expect("the keys")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    stated.sort();
    assert_eq!(keys, stated);
    // Without `--json`, the task itself.
    world
        .run(&["plan", "task", &project, "--node", "plain"])
        .exited(0)
        .out_has(&plain_at_rest);
    world
        .run(&[
            "plan", "task", &project, "--node", "ship", "--step", "approve",
        ])
        .exited(REFUSED)
        .err_has("step 'approve' is not an agent's");
    world
        .run(&[
            "plan",
            "task",
            &project,
            "--node",
            "plain",
            "--step",
            "implement",
        ])
        .exited(REFUSED)
        .err_has("node 'plain' is a direct node, which dispatches its own task and no step");
    world
        .run(&[
            "plan", "task", &project, "--node", "ship", "--step", "nowhere",
        ])
        .exited(REFUSED)
        .err_has("node 'ship' has no step 'nowhere'");
    world
        .run(&["plan", "task", &project, "--node", "nowhere"])
        .exited(REFUSED)
        .err_has("holds no node 'nowhere'");

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the direct nodes to be dispatched", |world| {
        !handed(world, "grouped").is_empty() && !handed(world, "plain").is_empty()
    });
    // Amended while it waits: a merge-path-verified group in the amendment's own shape.
    let amendment = "- The changelog names it.\n\n### Merge-path-verified\n\n- Every rule is \
                     linted.\n  Check: `clippy::doc_markdown`, run on the merge path by \
                     `pre-push`.\n";
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!({"op": "amend", "id": "amended", "text": amendment})),
        )
        .exited(0)
        .out_has("\"applied\"");
    // The reverse: a task holding the merge-path group, amended with a plain clause.
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!({
                "op": "amend", "id": "reversed",
                "text": "The changelog names it.\n\n### Also\n\n- The release note names it."
            })),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.release("slow.go");
    world.until("the lifecycle nodes to be dispatched", |world| {
        !handed(world, "ship").is_empty()
            && !handed(world, "amended").is_empty()
            && !handed(world, "reversed").is_empty()
    });

    // A direct node with groups: each instruction under its heading, the stored body kept.
    let grouped_task = &handed(&world, "grouped")[0];
    assert_eq!(grouped_task, &grouped_at_rest);
    assert!(grouped_task.contains(&format!(
        "### Judge-verified\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- The preview renders."
    )));
    assert!(grouped_task.contains(&format!(
        "### Merge-path-verified\n\n{MERGE_PATH_VERIFIED_INSTRUCTION}\n\n- A refused plan names \
         its node.\n  Check: `tests/e2e/does_not_exist_yet.rs`, run on the merge path by \
         `pre-push`."
    )));
    assert_eq!(
        read_criteria(grouped_task),
        read_criteria(&grouped("grouped", "pre-push")),
        "the instructions are no criterion"
    );
    // A node stating no group is handed exactly what it was before: its own task.
    let plain_task = &handed(&world, "plain")[0];
    assert_eq!(plain_task, &plain_at_rest);
    assert_eq!(
        plain_task.trim_end(),
        agent("plain", &[])["task"]
            .as_str()
            .expect("a task")
            .trim_end()
    );
    assert!(!plain_task.contains(JUDGE_VERIFIED_INSTRUCTION));
    // A lifecycle step: the same, and what `plan task` printed at rest.
    let ship_task = &handed(&world, "ship")[0];
    assert_eq!(ship_task, &ship_at_rest);
    assert!(ship_task.contains(MERGE_PATH_VERIFIED_INSTRUCTION));
    // The amendment: rendered under its label, its `Check:` line its own, the instruction
    // beneath each, and read back as merge-path-verified.
    let amended_task = &handed(&world, "amended")[0];
    assert!(
        amended_task.contains(&format!(
            "{JUDGE_VERIFIED_INSTRUCTION}\n\n- The changelog names it.\n\n\
             {MERGE_PATH_VERIFIED_LABEL}\n\n{MERGE_PATH_VERIFIED_INSTRUCTION}\n\n- Every rule is \
             linted.\n  Check: `clippy::doc_markdown`, run on the merge path by `pre-push`.\n"
        )),
        "{amended_task}"
    );
    // The plain task's own criterion, beside that amendment, is instructed as well.
    assert!(
        amended_task.contains(&format!(
            "## Acceptance criteria\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- It ships.\n"
        )),
        "{amended_task}"
    );
    assert_eq!(amended_task.matches(JUDGE_VERIFIED_INSTRUCTION).count(), 2);
    assert_eq!(
        amended_task
            .matches(MERGE_PATH_VERIFIED_INSTRUCTION)
            .count(),
        1
    );
    // The reverse: the task's groups are instructed under their headings, its judge items
    // under another sub-heading ahead of their first, and the plain amendment's clauses —
    // before any label, and under a label that is no group's — likewise.
    let reversed_task = &handed(&world, "reversed")[0];
    for placed in [
        format!("### Judge-verified\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- The preview renders."),
        format!("### Merge-path-verified\n\n{MERGE_PATH_VERIFIED_INSTRUCTION}\n\n- A refused"),
        format!("### Notes\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- The notice is kept.\n"),
        format!("{JUDGE_VERIFIED_INSTRUCTION}\n\n- The changelog names it.\n"),
        format!("**Also**\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- The release note names it.\n"),
    ] {
        assert!(
            reversed_task.contains(&placed),
            "{placed}\n---\n{reversed_task}"
        );
    }
    assert_eq!(reversed_task.matches(JUDGE_VERIFIED_INSTRUCTION).count(), 4);
    assert!(
        reversed_task.find("### Amendment") < reversed_task.rfind(JUDGE_VERIFIED_INSTRUCTION),
        "{reversed_task}"
    );
    let read = read_criteria(amended_task).expect("the amended task reads");
    let from_amendment: Vec<_> = read
        .iter()
        .filter(|criterion| criterion.origin == CriterionOrigin::Amendment)
        .collect();
    assert_eq!(from_amendment.len(), 2, "{read:?}");
    assert_eq!(from_amendment[0].verifier, Verifier::Judge);
    assert_eq!(
        from_amendment[1].verifier,
        Verifier::MergePath {
            check: CheckName::new("clippy::doc_markdown").expect("a check name"),
            merge_path: CheckName::new("pre-push").expect("a merge-path name"),
        }
    );
}

#[test]
fn plan_check_holds_each_merge_path_to_the_checks_its_repository_runs() {
    let world = World::new("groups-merge-path");
    world.repository("change-auto", &[]);
    world.extra_repository("unasked");
    world.script(
        "gh.checks",
        &format!("{REQUIRED} completed success required"),
    );
    let check = |name: &str, nodes: Vec<Value>| {
        let project = world.plan(name, &plan_of(name, nodes));
        world.run(&["plan", "check", &project])
    };

    // A required check of the base, on an identity that publishes through a change request:
    // accepted, though the criterion's own `check` names a file that does not exist yet.
    let before = protection_reads(&world, "service");
    check(
        "required",
        vec![
            shipping("one", &grouped("one", REQUIRED), &[]),
            shipping("two", &grouped("two", REQUIRED), &[]),
            json!({"id": "other", "repo": "unasked", "persona": "engineer",
                   "title": "feat: other", "task": agent("other", &[])["task"]}),
        ],
    )
    .exited(0);
    assert!(
        !world
            .root
            .join("service/tests/e2e/does_not_exist_yet.rs")
            .exists(),
        "the check a criterion names is not one the repository holds"
    );
    // Asked once for the repository both criteria name, and never about one no
    // merge-path-verified criterion names.
    assert_eq!(protection_reads(&world, "service") - before, 1);
    assert_eq!(protection_reads(&world, "unasked"), 0);

    // A name the base does not require, and `pre-push` where no hook is installed: refused
    // naming the node, the criterion, the name and what the merge path runs.
    for named in ["lint", "pre-push"] {
        check(
            &format!("unrun-{named}"),
            vec![shipping("ship", &grouped("ship", named), &[])],
        )
        .exited(HAS_REFUSALS)
        .out_has(
            "node 'ship': `task`: merge-path-verified criterion 'A refused plan names its node.'",
        )
        .out_has(&format!(
            "names `{named}`, which the merge path of `service` does not run"
        ))
        .out_has(&format!("it runs `{REQUIRED}`"));
    }
    // A step's criterion is refused naming the step.
    check(
        "unrun-step",
        vec![stepped("ship", &grouped("ship", "lint"), &[])],
    )
    .exited(HAS_REFUSALS)
    .out_has("node 'ship': `steps`: step 'implement': merge-path-verified criterion");
    // A node naming no repository has no merge path.
    check(
        "no-repository",
        vec![stating("build", &grouped("build", REQUIRED), &[])],
    )
    .exited(HAS_REFUSALS)
    .out_has("node 'build': `task`: merge-path-verified criterion")
    .out_has("the node names no repository, so it has no merge path to run it");
    // A nested list line continues the criterion it is under, so the `Check:` line after it is
    // still that criterion's; and an amendment's label other than the two group labels ends
    // its merge-path-verified group, so the clause after it owes no `Check:` line.
    let nested = "## What\nDo nested.\n\n## Acceptance criteria\n\n### Merge-path-verified\n\n- \
                  A refused plan names\n  - its node\n  - and its step.\n  Check: `t`, run on \
                  the merge path by `lint`.\n";
    check("nested", vec![shipping("ship", nested, &[])])
        .exited(HAS_REFUSALS)
        .out_has("criterion 'A refused plan names - its node - and its step.' names `lint`");
    let mut labelled = shipping("ship", &grouped("ship", REQUIRED), &[]);
    labelled["amendment"] = json!(format!(
        "### Merge-path-verified\n\n- Every rule is linted.\n  Check: `clippy::doc_markdown`, \
         run on the merge path by `{REQUIRED}`.\n\n### Also\n\n- The changelog names it.\n"
    ));
    check("labelled", vec![labelled]).exited(0);
    // A stored amendment is held to the same rules as the task it amends.
    let mut amended = shipping("ship", &grouped("ship", REQUIRED), &[]);
    amended["amendment"] = json!(
        "### Merge-path-verified\n\n- Every rule is linted.\n  Check: `clippy::doc_markdown`, \
         run on the merge path by `lint`.\n"
    );
    check("amended-unrun", vec![amended.clone()])
        .exited(HAS_REFUSALS)
        .out_has("node 'ship': `amendment`: merge-path-verified criterion 'Every rule is linted.'")
        .out_has("names `lint`, which the merge path of `service` does not run");
    amended["amendment"] = json!("### Merge-path-verified\n\n- Every rule is linted.\n");
    check("amended-no-check", vec![amended])
        .exited(HAS_REFUSALS)
        .out_has("`amendment`: node 'ship': merge-path-verified criterion names no check");
    // A repository onevcs has not registered has no merge path it can read: not answered.
    check(
        "unregistered",
        vec![
            json!({"id": "ship", "repo": "nowhere", "persona": "engineer",
                    "title": "feat: ship", "task": grouped("ship", REQUIRED)}),
        ],
    )
    .exited(NOT_ANSWERED)
    .err_has("node 'ship': not answered: merge-path-verified criterion")
    .err_has("the merge path of `nowhere` could not be read");
    // A host that cannot be read: not answered, neither accepted nor refused.
    world.script("gh.protection.unreadable", "");
    check(
        "unreadable",
        vec![shipping("ship", &grouped("ship", REQUIRED), &[])],
    )
    .exited(NOT_ANSWERED)
    .err_has("node 'ship': not answered: merge-path-verified criterion")
    .err_has("Resource not accessible by integration");
    // A registered check still runs beside an unanswered merge path, and the answer stays
    // not answered.
    // Written in this platform's spelling: Windows starts no `#!` script, so there the
    // check is a batch file handing the same body to git for Windows' `bash`.
    let ran = world.root.join("registered-check.ran");
    let registered = crate::harness::posix_script(
        &world.root,
        "registered-check",
        &format!(
            "cat > /dev/null\ntouch '{}'\necho '{{\"refusals\": []}}'",
            crate::harness::shell_path(&ran)
        ),
    );
    let project = world.plan(
        "unreadable-checked",
        &plan_of(
            "unreadable-checked",
            vec![shipping("ship", &grouped("ship", REQUIRED), &[])],
        ),
    );
    world
        .run(&[
            "plan",
            "check",
            &project,
            "--check",
            registered.to_str().expect("a path"),
        ])
        .exited(NOT_ANSWERED)
        .err_has("node 'ship': not answered: merge-path-verified criterion");
    assert!(ran.exists(), "the registered check was not run");
}

#[test]
fn a_merge_path_no_host_answers_for_runs_no_required_check() {
    let world = World::new("groups-unhosted");
    world.repository("change-auto", &[]);
    world.script(
        "gh.checks",
        &format!("{REQUIRED} completed success required"),
    );
    // A second checkout whose origin no host this build answers for names.
    let origin = world.root.join("elsewhere.git");
    let checkout = world.root.join("elsewhere");
    for dir in [&origin, &checkout] {
        std::fs::create_dir_all(dir).expect("a scratch directory");
    }
    crate::harness::git(&world, &origin, &["init", "-q", "--bare", "-b", "main"]);
    crate::harness::git(&world, &checkout, &["init", "-q", "-b", "main"]);
    std::fs::write(checkout.join("README.md"), "elsewhere\n").expect("a file");
    crate::harness::git(&world, &checkout, &["add", "-A"]);
    crate::harness::git(&world, &checkout, &["commit", "-qm", "chore: seed"]);
    crate::harness::git(
        &world,
        &checkout,
        &["remote", "add", "origin", origin.to_str().expect("a path")],
    );
    crate::harness::git(&world, &checkout, &["push", "-q", "origin", "main"]);
    world.register(
        &checkout,
        Some("https://git.example.org/owner/elsewhere.git"),
    );
    let before = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh")
        .count();
    let project = world.plan(
        "unhosted",
        &plan_of(
            "unhosted",
            vec![
                json!({"id": "ship", "repo": "elsewhere", "persona": "engineer",
                        "title": "feat: ship", "task": grouped("ship", REQUIRED)}),
            ],
        ),
    );
    world
        .run(&["plan", "check", &project])
        .exited(HAS_REFUSALS)
        .out_has(&format!(
            "names `{REQUIRED}`, which the merge path of `elsewhere` does not run; it runs nothing"
        ));
    assert_eq!(
        world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "gh")
            .count(),
        before,
        "a host was asked about an identity none answers for"
    );
}

#[test]
fn a_hosted_merge_path_with_a_hook_runs_both_and_a_partial_answer_holds_only_what_it_names() {
    let world = World::new("groups-union");
    world.repository("change-auto", &["true"]);
    world.script(
        "gh.checks",
        &format!("{REQUIRED} completed success required"),
    );
    let check = |name: &str, merge_path: &str| {
        let project = world.plan(
            name,
            &plan_of(
                name,
                vec![shipping("ship", &grouped("ship", merge_path), &[])],
            ),
        );
        world.run(&["plan", "check", &project])
    };
    check("required", REQUIRED).exited(0);
    check("hooked", "pre-push").exited(0);
    check("unrun", "lint")
        .exited(HAS_REFUSALS)
        .out_has(&format!("it runs `pre-push`, `{REQUIRED}`"));
    // One protection source unread: the name it did answer with is still accepted, and one
    // it did not is not answered rather than refused.
    world.script("gh.protection.classic-unreadable", "");
    check("partial-required", REQUIRED).exited(0);
    check("partial-unrun", "lint").exited(NOT_ANSWERED).err_has(
        "names `lint`, which the merge path of `service` was not seen to run, and its \
                  answer is incomplete",
    );
}

#[test]
fn a_local_merge_path_runs_its_pre_push_hook_and_no_required_check() {
    let world = World::new("groups-pre-push");
    world.repository("local-direct", &["true"]);
    world.script(
        "gh.checks",
        &format!("{REQUIRED} completed success required"),
    );
    let check = |name: &str, merge_path: &str| {
        let project = world.plan(
            name,
            &plan_of(
                name,
                vec![shipping("ship", &grouped("ship", merge_path), &[])],
            ),
        );
        world.run(&["plan", "check", &project])
    };
    check("hooked", "pre-push").exited(0);
    // A required check name on an identity that publishes locally: nothing opens a change
    // request for it to run on.
    check("required-locally", REQUIRED)
        .exited(HAS_REFUSALS)
        .out_has(&format!(
            "names `{REQUIRED}`, which the merge path of `service` does not run; it runs \
             `pre-push`"
        ));
}

#[test]
fn live_edits_hold_merge_path_criteria_to_the_merge_path_and_a_note_states_no_group() {
    let world = World::new("groups-live");
    world.repository("change-auto", &[]);
    world.script(
        "gh.checks",
        &format!("{REQUIRED} completed success required"),
    );
    world.script("flaky.fail", "1");
    let name = "live";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                human("approve", &[]),
                agent("flaky", &[]),
                shipping(
                    "ship",
                    "## What\nShip it.\n\n## Acceptance criteria\n- It ships.\n",
                    &["approve"],
                ),
            ],
        ),
    );
    world.run(&["start", &project, "--attach"]);
    world.until("the failing node to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "flaky")
    });
    world.paused_and_ended(name);
    let edit = |command: Value| world.run_with_stdin(&["reply", name], &envelope(command));
    edit(json!({"op": "cancel", "id": "ship"})).exited(0);
    let journal = world.journal(name).len();
    let unrun = "names `lint`, which the merge path of `service` does not run; it runs \
                 `test-linux`";

    edit(json!({"op": "add", "node": shipping("late", &grouped("late", "lint"), &[])}))
        .exited(REFUSED)
        .err_has(&format!(
            "node 'late': merge-path-verified criterion 'A refused plan names its node.' {unrun}"
        ));
    edit(json!({"op": "retry", "id": "flaky", "node": stating("flaky-2", &grouped("flaky-2", REQUIRED), &[])}))
        .exited(REFUSED)
        .err_has("node 'flaky-2': merge-path-verified criterion")
        .err_has("the node names no repository");
    edit(json!({"op": "requeue", "id": "ship", "amend": {"task": grouped("ship", "lint")}}))
        .exited(REFUSED)
        .err_has(unrun);
    let amendment = |merge_path: &str| {
        format!(
            "### Merge-path-verified\n\n- Every rule is linted.\n  Check: `clippy::doc_markdown`, \
             run on the merge path by `{merge_path}`.\n"
        )
    };
    edit(json!({"op": "amend", "id": "ship", "text": amendment("lint")}))
        .exited(REFUSED)
        .err_has(&format!(
            "amend: node 'ship': merge-path-verified criterion 'Every rule is linted.' {unrun}"
        ));
    edit(json!({"op": "amend", "id": "ship", "text": "### Merge-path-verified\n\n- Every rule is linted.\n"}))
        .exited(REFUSED)
        .err_has(&refused(
            "amend_refusal",
            "ship",
            "",
            "merge-path-verified criterion names no check",
        ));
    // A note's criterion is judge-verified, always.
    edit(json!({
        "op": "note", "id": "ship", "addressee": "both", "text": "Hold the lint.",
        "criterion": "### Merge-path-verified\n- Every rule is linted.", "deliver": "next"
    }))
    .exited(REFUSED)
    .err_has(&format!("note: node 'ship': {RULE_GROUPS_IN_NOTE}"));
    // A host that cannot answer refuses the edit with its reason, so it can be sent again.
    world.script("gh.protection.unreadable", "");
    edit(json!({"op": "amend", "id": "ship", "text": amendment(REQUIRED)}))
        .exited(REFUSED)
        .err_has("names `test-linux`, which the merge path of `service` was not seen to run")
        .err_has("Resource not accessible by integration")
        .err_has("send the edit again once the host answers");
    assert_eq!(
        world.journal(name).len(),
        journal,
        "a refused edit wrote to the run's journal: {:?}",
        world.kinds(name)
    );
    assert!(
        !world.run_file(name, "notes").exists()
            || std::fs::read_dir(world.run_file(name, "notes"))
                .expect("the notes directory lists")
                .next()
                .is_none(),
        "a refused note was carried"
    );

    // Answered, and naming what the merge path runs: accepted.
    world.unscript("gh.protection.unreadable");
    edit(json!({"op": "amend", "id": "ship", "text": amendment(REQUIRED)}))
        .exited(0)
        .out_has("\"applied\"");
    edit(json!({"op": "requeue", "id": "ship", "amend": {"task": grouped("ship", REQUIRED)}}))
        .exited(0)
        .out_has("\"applied\"");
}
