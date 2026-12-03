//! The plan-edit hook, driven end to end through the real reply path.
//!
//! A launch names one command, and every node a reply's `add`, `retry`, `requeue`
//! (stating `task`, `steps` or `kind`) or `amend` introduces or changes is offered to it
//! with the task that node's next dispatch is given. What runs here is a **real** command —
//! a shell script this suite writes, which keeps every document it is handed and answers
//! with the exit status a journey arms — so what the hook saw is read off the process that
//! ran, and what a dispatch was given is read off the `--task` the agent-graph double was
//! really launched with.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary. The hook is the host's own command, and this suite supplies a real one.
// `harness.rs` carries the same suppression and the full rationale.

// llmlint: ignore-file[tests_mirror_real_usage] the one assertion about what a dispatch was
// handed reads the `--task` of the `oneagentgraph run` this crate really issued — the
// product boundary a dispatch is, as `amend.rs` says at length — because no view renders a
// dispatch's whole prose. Everything else is asserted through the CLI and the run's journal.

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::harness::{
    agent, human, lifecycle, plan_of, posix_script, repo_file, shell_path, World, REFUSED,
};

/// What the contract's `generic_primitives` block states about one of its keys.
///
/// Read rather than restated, so a journey proving what the contract promises fails the
/// moment the two disagree — the contract is the source, and the journey its drift gate.
fn stated(key: &str) -> Value {
    let contract =
        std::fs::read_to_string(repo_file("docs/contract.md")).expect("the contract ships");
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

/// The keys of a JSON object, sorted.
fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .unwrap_or_else(|| panic!("{value} is not an object"))
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// The words the contract lists under `key`, sorted.
fn words(key: &str) -> Vec<String> {
    let mut words: Vec<String> = stated(key)
        .as_array()
        .unwrap_or_else(|| panic!("the contract states no list {key}"))
        .iter()
        .map(|word| word.as_str().expect("a word").to_owned())
        .collect();
    words.sort();
    words
}

/// The exit status the contract gives the hook's `verdict`.
fn exit(verdict: &str) -> String {
    stated("plan_edit_hook_exits")[verdict].to_string()
}

/// A ruling a manager issues, which binds the node's judge.
const RULING: &str = "Keep the public signature unchanged; callers outside this repository use it.";

/// A planner note a node carries to its next dispatch.
const CARRIED: &str = "The fixture moved to tests/fixtures/generic last night.";

/// The operational notes the node's own task states, which the composed task keeps.
const NOTES: &str = "## Additional info\nRun the narrow test module, never the whole suite.";

fn envelope(commands: Value) -> String {
    json!({"version": 2, "commands": commands}).to_string()
}

/// An agent node whose task carries operational notes below its criteria.
fn noted(id: &str, deps: &[&str]) -> Value {
    let mut node = agent(id, deps);
    node["task"] = json!(format!(
        "## What\nDo {id}.\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} \
         is done.\n\n{NOTES}"
    ));
    node
}

/// The hook: it keeps each document under `hook.<n>.json`, writes its pid, sleeps where
/// `hook.sleep` says, and exits with `hook.exit`'s status (`0` where there is none) — or `1`,
/// saying `hook.refuse-<id>`'s words, for a node such a file names.
fn hook(world: &World) -> PathBuf {
    let base = shell_path(&world.root.join("hook"));
    posix_script(
        &world.root,
        "plan-edit-hook",
        &format!(
            "n=$(( $(cat '{base}.count' 2>/dev/null || echo 0) + 1 ))\n\
             echo $n > '{base}.count'\n\
             cat > '{base}.'$n'.json'\n\
             echo $$ > '{base}.pid'\n\
             echo \"$*\" > '{base}.args'\n\
             if [ -f '{base}.sleep' ]; then sleep \"$(cat '{base}.sleep')\" & echo $! > '{base}.child'; wait; fi\n\
             for refusal in '{base}'.refuse-*; do\n\
               [ -f \"$refusal\" ] || continue\n\
               id=${{refusal##*.refuse-}}\n\
               if grep -q \"\\\"node\\\":{{\\\"id\\\":\\\"$id\\\"\" '{base}.'$n'.json'; then cat \"$refusal\" >&2; exit 1; fi\n\
             done\n\
             if [ -f '{base}.say' ]; then cat '{base}.say' >&2; fi\n\
             exit $(cat '{base}.exit' 2>/dev/null || echo 0)"
        ),
    )
}

/// Every document the hook has been handed, in order.
fn offers(world: &World) -> Vec<Value> {
    let count = std::fs::read_to_string(world.root.join("hook.count"))
        .map(|count| count.trim().parse::<usize>().expect("the hook counts"))
        .unwrap_or(0);
    (1..=count)
        .map(|n| {
            let path = world.root.join(format!("hook.{n}.json"));
            serde_json::from_slice(&std::fs::read(&path).expect("the hook kept its stdin"))
                .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
        })
        .collect()
}

/// Each offer as `(op, node id)`.
fn offered(world: &World) -> Vec<(String, String)> {
    offers(world)
        .iter()
        .map(|offer| {
            (
                offer["op"].as_str().expect("an op").to_owned(),
                offer["node"]["id"].as_str().expect("a node").to_owned(),
            )
        })
        .collect()
}

/// A launch config naming the hook at `timeout` seconds.
fn config(world: &World, timeout: u64) -> String {
    let path = world.root.join("launch.json");
    std::fs::write(
        &path,
        json!({
            "schema_version": 14,
            "plan_edit_hook": {
                "command": [hook(world).display().to_string(), "--bar", "strict"],
                "timeout_seconds": timeout,
            },
        })
        .to_string(),
    )
    .expect("the launch config is written");
    path.display().to_string()
}

/// Start a run whose `slow` node is held open beside nodes that wait on it.
fn held(world: &World, name: &str, nodes: Vec<Value>, extra: &[&str]) -> String {
    world.script("slow.wait", "hold");
    let mut all = vec![agent("slow", &[])];
    all.extend(nodes);
    let path = world.plan(name, &plan_of(name, all));
    let mut args = vec!["start", path.as_str(), "--detach"];
    args.extend(extra);
    world.run(&args).exited(0);
    world.until("the held node to be running", |world| {
        world
            .run(&["status", name])
            .stdout
            .contains("slow: running")
    });
    name.to_owned()
}

/// The `--task` each dispatch of `node` was launched with, in order.
fn tasks_dispatched(world: &World, node: &str) -> Vec<String> {
    let mine = format!("## What\nDo {node}.");
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| crate::harness::task_handed(&call))
        .filter(|task| task.starts_with(&mine))
        .collect()
}

fn committed(world: &World, run: &str) -> usize {
    world.events_of(run, "edit-committed").len()
}

fn rejected(world: &World, run: &str) -> Vec<Value> {
    world.events_of(run, "edit-rejected")
}

/// The journey the hook exists for: an `amend` is offered with the node's composed task —
/// the ruling under its criteria, its operational notes kept — and that body is, byte for
/// byte, the task the node's next dispatch is then given.
#[test]
fn an_amend_is_offered_with_the_task_the_nodes_next_dispatch_is_given() {
    let world = World::new("plan-edit-hook-amend");
    let launch = config(&world, 60);
    // A planner note the node carries to its next dispatch is part of what it is given.
    let mut later = noted("later", &["slow"]);
    later["context"] = json!(CARRIED);
    let run = held(
        &world,
        "hookamend",
        vec![later],
        &["--launch-config", &launch],
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let offer = offers(&world);
    assert_eq!(offer.len(), 1, "{offer:?}");
    let offer = &offer[0];
    assert_eq!(
        std::fs::read_to_string(world.root.join("hook.args"))
            .expect("the hook kept its arguments")
            .trim(),
        "--bar strict",
        "the hook was not spawned with the arguments its launch config names"
    );
    let shape = stated("plan_edit_hook_document");
    assert_eq!(keys(offer), keys(&shape), "{offer}");
    assert_eq!(keys(&offer["node"]), keys(&shape["node"]), "{offer}");
    assert_eq!(keys(&offer["task"]), keys(&shape["task"]), "{offer}");
    assert_eq!(offer["schema_version"], shape["schema_version"]);
    assert_eq!(offer["run"], run);
    assert!(
        offer["plan"]
            .as_str()
            .expect("the plan")
            .ends_with(":hookamend-board"),
        "{offer}"
    );
    assert_eq!(offer["op"], "amend");
    assert_eq!(offer["node"]["id"], "later");
    assert_eq!(offer["node"]["kind"], "agent");
    assert_eq!(offer["node"]["persona"], "engineer");
    assert_eq!(offer["node"]["deps"], json!(["slow"]));
    let body = offer["task"]["body"].as_str().expect("a body").to_owned();
    let criteria = body.find("## Acceptance criteria").expect("its criteria");
    let ruling = body.find(RULING).expect("the ruling reached the hook");
    let notes = body
        .find(NOTES)
        .expect("its operational notes reached the hook");
    assert!(
        criteria < ruling && ruling < notes,
        "the ruling is not under the criteria and above the notes:\n{body}"
    );
    assert!(
        body.contains(onepipeline::plan::AMENDMENT_HEADING),
        "{body}"
    );
    let carried = body
        .find(CARRIED)
        .expect("its planner note reached the hook");
    assert!(
        notes < carried,
        "the planner note is not after the notes:\n{body}"
    );
    assert!(
        body.contains(onepipeline::plan::PLANNER_CONTEXT_HEADING),
        "{body}"
    );

    world.release("slow.go");
    world.until("the amended node to be dispatched", |_| {
        !tasks_dispatched(&world, "later").is_empty()
    });
    assert_eq!(
        tasks_dispatched(&world, "later")[0],
        body,
        "the hook was shown a task other than the one the dispatch was given"
    );
}

/// Exit 1 refuses the whole reply with the hook's words, exit 2 refuses it as not judged,
/// a reply changing two nodes whose second the hook refuses applies neither — and exit 0
/// applies it. Every refusal is journalled `edit-rejected`, and no node's task moves.
#[test]
fn a_refusal_or_no_verdict_refuses_the_whole_reply_and_changes_no_node() {
    let world = World::new("plan-edit-hook-refuses");
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hookrefuses",
        vec![noted("later", &["slow"]), noted("other", &["slow"])],
        &["--launch-config", &launch],
    );
    let amend = |id: &str| json!({"op": "amend", "id": id, "text": RULING});
    let unchanged = |world: &World| {
        world.run(&["status", &run]).exited(0).out_lacks(RULING);
        assert_eq!(committed(world, &run), 0, "an edit was committed");
    };

    let said = "the amendment names a procedure rather than a property";
    std::fs::write(world.root.join("hook.say"), said).expect("the words are armed");
    std::fs::write(world.root.join("hook.exit"), exit("refuse")).expect("the refusal is armed");
    world
        .run_with_stdin(&["reply", &run], &envelope(json!([amend("later")])))
        .exited(REFUSED)
        .err_has(said)
        .err_has("refused node 'later'");
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1, "{records:?}");
    let reason = records[0]["payload"]["reason"].as_str().expect("a reason");
    assert!(
        reason.contains("plan-edit hook") && reason.contains("'later'"),
        "{reason}"
    );
    assert_eq!(records[0]["payload"]["command"]["op"], "amend");
    unchanged(&world);

    std::fs::write(world.root.join("hook.exit"), "2").expect("no verdict is armed");
    world
        .run_with_stdin(&["reply", &run], &envelope(json!([amend("later")])))
        .exited(REFUSED)
        .err_has("could not judge node 'later'")
        .err_has("exited 2");
    assert_eq!(rejected(&world, &run).len(), 2);
    unchanged(&world);

    // Two nodes, the first passed and the second refused: neither applies, and the journal
    // gains the one rejection.
    std::fs::remove_file(world.root.join("hook.say")).expect("the words are lifted");
    std::fs::write(world.root.join("hook.exit"), exit("pass")).expect("a pass is armed");
    std::fs::write(world.root.join("hook.refuse-other"), "other may not move").expect("armed");
    let before = offered(&world).len();
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([amend("later"), amend("other")])),
        )
        .exited(REFUSED)
        .err_has("other may not move")
        .err_has("refused node 'other'");
    assert_eq!(
        offered(&world)[before..],
        [
            ("amend".to_owned(), "later".to_owned()),
            ("amend".to_owned(), "other".to_owned())
        ]
    );
    assert_eq!(rejected(&world, &run).len(), 3);
    unchanged(&world);

    std::fs::remove_file(world.root.join("hook.refuse-other")).expect("the refusal is lifted");
    world
        .run_with_stdin(&["reply", &run], &envelope(json!([amend("later")])))
        .exited(0)
        .out_has("\"applied\"");
    world.run(&["status", &run]).exited(0).out_has(RULING);
    world.run(&["stop", &run]);
}

/// The replies a host's edits take, with a hook and without one: `add`, `retry`, and a
/// `requeue` stating `task`, `steps` or `kind` are each offered once per node they
/// introduce or change; a `note`, and a `requeue` stating none of the three, are never
/// offered; and with no hook named every one of them applies as before.
#[test]
fn each_op_that_changes_what_a_node_is_judged_against_is_offered_once_and_no_other() {
    for hooked in [true, false] {
        let name = if hooked { "hookops" } else { "nohookops" };
        let world = World::new(&format!("plan-edit-hook-{name}"));
        world.script("broken.fail", "");
        let launch = config(&world, 60);
        let extra: Vec<&str> = if hooked {
            vec!["--launch-config", &launch]
        } else {
            Vec::new()
        };
        let run = held(&world, name, vec![agent("broken", &[])], &extra);
        world.until("the broken node to fail", |world| {
            world
                .run(&["results", &run])
                .stdout
                .lines()
                .any(|line| line.trim_start().starts_with("broken") && line.contains("failed"))
        });
        let reply = |commands: Value| {
            world
                .run_with_stdin(&["reply", &run], &envelope(commands))
                .exited(0);
        };
        let parked = |id: &str| {
            let mut node = agent(id, &["slow"]);
            node["parked"] = json!(true);
            node
        };
        reply(json!([{"op": "add", "node": agent("fresh", &["slow"])}]));
        reply(json!([{"op": "retry", "id": "broken", "node": agent("mended", &[])}]));
        reply(json!([
            {"op": "add", "node": parked("tasked")},
            {"op": "add", "node": {"id": "kinded", "kind": "human", "parked": true, "deps": ["slow"],
                                   "task": "## What\nDo kinded.\n\n## Acceptance criteria\n- kinded is done."}},
            {"op": "add", "node": parked("bare")},
        ]));
        reply(json!([{"op": "requeue", "id": "tasked", "amend": {
            "task": "## What\nDo tasked again.\n\n## Acceptance criteria\n- tasked is done."
        }}]));
        reply(
            json!([{"op": "requeue", "id": "kinded", "amend": {"kind": "agent", "persona": "engineer"}}]),
        );
        reply(json!([{"op": "requeue", "id": "bare", "amend": {"max_turns": 7}}]));
        // Two commands naming one node offer it once.
        reply(json!([
            {"op": "amend", "id": "fresh", "text": RULING},
            {"op": "amend", "id": "fresh", "text": RULING},
        ]));
        reply(json!([{"op": "note", "id": "fresh", "addressee": "worker",
                      "text": "the fixture is under tests/", "deliver": "next"}]));
        if hooked {
            assert_eq!(
                offered(&world),
                [
                    ("add", "fresh"),
                    ("retry", "mended"),
                    ("add", "tasked"),
                    ("add", "kinded"),
                    ("add", "bare"),
                    ("requeue", "tasked"),
                    ("requeue", "kinded"),
                    ("amend", "fresh"),
                ]
                .map(|(op, id)| (op.to_owned(), id.to_owned())),
            );
            let mut ops: Vec<String> = offered(&world).into_iter().map(|(op, _)| op).collect();
            ops.sort();
            ops.dedup();
            assert_eq!(ops, words("plan_edit_hook_ops"));
        } else {
            assert!(offered(&world).is_empty(), "a run naming no hook ran it");
        }
        assert!(
            rejected(&world, &run).is_empty(),
            "{:?}",
            rejected(&world, &run)
        );
        world.run(&["stop", &run]);
    }
}

/// A run adopted after its driver stopped still offers an `amend` to the hook its launch
/// named — by `--plan-edit-hook`, replayed off the launch record — and its refusal still
/// refuses the reply.
#[test]
fn an_adopted_run_still_offers_its_edits_to_the_hook_its_launch_named() {
    let world = World::new("plan-edit-hook-adopted");
    let path = world.plan(
        "hookadopted",
        &plan_of(
            "hookadopted",
            vec![human("approve", &[]), noted("later", &["approve"])],
        ),
    );
    let hook = hook(&world);
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--plan-edit-hook",
            &hook.display().to_string(),
        ])
        .exited(0);
    let run = "hookadopted";
    world.until("the driver to pause on the approval", |world| {
        world.run(&["status", run]).stdout.contains("PAUSED")
    });
    // The driver waiting on the decision is ended, as a host going down would end it, so
    // the run is paused with nothing driving it: the run an adoption takes up.
    crate::harness::end_driver(&world, run);
    let recorded = &world.run_json(run, "launch.json")[stated("launch_record_key")
        .as_str()
        .expect("the record's key")];
    assert_eq!(recorded["command"], json!([hook.display().to_string()]));
    assert_eq!(
        recorded["timeout_seconds"],
        stated("plan_edit_hook_default_timeout_seconds")
    );
    world.run(&["adopt", run]).exited(0);
    world.until("the adopting driver to pause again", |world| {
        world.run(&["status", run]).stdout.contains("PAUSED")
    });

    std::fs::write(world.root.join("hook.exit"), exit("refuse")).expect("the refusal is armed");
    std::fs::write(world.root.join("hook.say"), "not on an adopted run").expect("armed");
    world
        .run_with_stdin(
            &["reply", run],
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(REFUSED)
        .err_has("not on an adopted run");
    assert_eq!(offered(&world), [("amend".to_owned(), "later".to_owned())]);
    assert_eq!(rejected(&world, run).len(), 1);
    world.run(&["status", run]).exited(0).out_lacks(RULING);
}

/// A hook outliving its `timeout_seconds` refuses the whole reply as not judged, journalled,
/// with no node's task changed and the hook's process gone.
#[test]
fn a_hook_outliving_its_timeout_refuses_the_reply_as_not_judged() {
    let world = World::new("plan-edit-hook-timeout");
    let launch = config(&world, 2);
    let run = held(
        &world,
        "hooktimeout",
        vec![noted("later", &["slow"])],
        &["--launch-config", &launch],
    );
    std::fs::write(world.root.join("hook.sleep"), "60").expect("the hold is armed");
    let started = std::time::Instant::now();
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(REFUSED)
        .err_has("could not judge node 'later'")
        .err_has("2-second timeout");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(50),
        "the reply waited out the hook rather than its timeout"
    );
    assert_eq!(rejected(&world, &run).len(), 1);
    assert_eq!(committed(&world, &run), 0);
    world.run(&["status", &run]).exited(0).out_lacks(RULING);
    // The hook and the child it waits on: its whole tree was stopped.
    #[cfg(unix)]
    for process in ["hook.pid", "hook.child"] {
        let pid = std::fs::read_to_string(world.root.join(process))
            .expect("the hook wrote its pids")
            .trim()
            .to_owned();
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .expect("this host answers about a process it owns")
            .success();
        assert!(!alive, "the hook's {process} {pid} outlived its timeout");
    }
    world.run(&["stop", &run]);
}

/// A run paused on a person, so a reply is applied by the replying process itself.
fn paused(world: &World, name: &str, extra: &[&str], from: &std::path::Path) -> String {
    let path = world.plan(
        name,
        &plan_of(
            name,
            vec![human("approve", &[]), noted("later", &["approve"])],
        ),
    );
    let mut args = vec!["start", path.as_str(), "--detach"];
    args.extend(extra);
    world.run_from(from, &args).exited(0);
    world.until("the run to pause on the approval", |world| {
        world.run(&["status", name]).stdout.contains("PAUSED")
    });
    name.to_owned()
}

fn amend_later(world: &World, run: &str) -> crate::harness::Run {
    world.run_with_stdin(
        &["reply", run],
        &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
    )
}

/// The launch config's hook naming no program, a zero timeout, or the key below schema 14 is
/// refused by the key's name before any run exists; one naming no timeout takes the default.
#[test]
fn a_hook_naming_no_program_or_no_time_is_refused_at_launch_and_none_takes_the_default() {
    let world = World::new("plan-edit-hook-config");
    let hook = hook(&world).display().to_string();
    let path = world.plan(
        "hookconfig",
        &plan_of("hookconfig", vec![human("approve", &[])]),
    );
    let config = world.root.join("launch.json");
    for refused in [
        json!({"schema_version": 14, "plan_edit_hook": {"command": []}}),
        json!({"schema_version": 14, "plan_edit_hook": {"command": [" "]}}),
        json!({"schema_version": 14, "plan_edit_hook": {"command": [hook], "timeout_seconds": 0}}),
        json!({"schema_version": 13, "plan_edit_hook": {"command": [hook]}}),
        json!({"schema_version": 13, "plan_edit_hook": null}),
    ] {
        std::fs::write(&config, refused.to_string()).expect("written");
        world
            .run(&[
                "start",
                &path,
                "--detach",
                "--launch-config",
                &config.display().to_string(),
            ])
            .exited(REFUSED)
            .err_has("plan_edit_hook");
        assert!(!world.run_file("hookconfig", "launch.json").is_file());
    }
    std::fs::write(
        &config,
        json!({"schema_version": 14, "plan_edit_hook": {"command": [hook]}}).to_string(),
    )
    .expect("written");
    world
        .run(&[
            "start",
            &path,
            "--detach",
            "--launch-config",
            &config.display().to_string(),
        ])
        .exited(0);
    assert_eq!(
        world.run_json("hookconfig", "launch.json")["plan_edit_hook"]["timeout_seconds"],
        stated("plan_edit_hook_default_timeout_seconds")
    );
    world.run(&["stop", "hookconfig"]);
}

/// `--plan-edit-hook` replaces the launch config's hook entirely — its command and its
/// timeout — and the config's hook is never run.
#[test]
fn the_flag_replaces_the_configs_hook_and_its_timeout() {
    let world = World::new("plan-edit-hook-flag");
    let flagged = hook(&world);
    let ran = shell_path(&world.root.join("config-hook.ran"));
    let configured = posix_script(
        &world.root,
        "config-hook",
        &format!("touch '{ran}'\nexit 0"),
    );
    let config = world.root.join("launch.json");
    std::fs::write(
        &config,
        json!({"schema_version": 14, "plan_edit_hook": {
            "command": [configured.display().to_string()], "timeout_seconds": 1}})
        .to_string(),
    )
    .expect("written");
    let run = paused(
        &world,
        "hookflag",
        &[
            "--launch-config",
            &config.display().to_string(),
            "--plan-edit-hook",
            &flagged.display().to_string(),
        ],
        &world.root,
    );
    let recorded = &world.run_json(&run, "launch.json")["plan_edit_hook"];
    assert_eq!(recorded["command"], json!([flagged.display().to_string()]));
    assert_eq!(
        recorded["timeout_seconds"],
        stated("plan_edit_hook_default_timeout_seconds")
    );
    amend_later(&world, &run).exited(0);
    assert_eq!(offered(&world), [("amend".to_owned(), "later".to_owned())]);
    assert!(
        !world.root.join("config-hook.ran").exists(),
        "the config's hook ran"
    );
}

/// A hook that cannot be started, or that a signal ends, gives no verdict: the reply is
/// refused as not judged and journalled. It runs from the directory the run was launched
/// from, whatever directory the reply is sent from.
#[test]
fn a_hook_that_cannot_start_or_is_signalled_is_not_judged_and_runs_from_the_launch_dir() {
    let world = World::new("plan-edit-hook-ends");
    let missing = world.root.join("no-such-hook");
    let run = paused(
        &world,
        "hookmissing",
        &["--plan-edit-hook", &missing.display().to_string()],
        &world.root,
    );
    amend_later(&world, &run)
        .exited(REFUSED)
        .err_has("could not judge node 'later'")
        .err_has("could not be started");
    assert_eq!(rejected(&world, &run).len(), 1);

    #[cfg(unix)]
    {
        let launch_dir = world.root.join("launched-here");
        std::fs::create_dir_all(&launch_dir).expect("a launch directory");
        let cwd = shell_path(&world.root.join("signalled.cwd"));
        let signalled = posix_script(
            &world.root,
            "signalled-hook",
            &format!("cat > /dev/null\npwd > '{cwd}'\nkill -9 $$"),
        );
        let run = paused(
            &world,
            "hooksignalled",
            &["--plan-edit-hook", &signalled.display().to_string()],
            &launch_dir,
        );
        amend_later(&world, &run)
            .exited(REFUSED)
            .err_has("could not judge node 'later'")
            .err_has("ended by a signal");
        assert_eq!(rejected(&world, &run).len(), 1);
        let ran_in = std::fs::read_to_string(world.root.join("signalled.cwd")).expect("its cwd");
        assert_eq!(
            std::fs::canonicalize(ran_in.trim()).expect("a directory"),
            std::fs::canonicalize(&launch_dir).expect("a directory"),
            "the hook did not run from the launch directory"
        );
    }
}

/// A `requeue` stating `steps` — and no `task` — is offered like one stating a task, its body
/// the task the node's next dispatch is given: its first agent step's, a person's step and a
/// later step being no part of it, and byte for byte the task that step is then dispatched
/// with. With `task` and `kind`, which the journey above requeues with, every key the contract
/// names.
#[test]
fn a_requeue_stating_steps_offers_the_next_steps_task() {
    let world = World::new("plan-edit-hook-steps");
    world.repository("local-direct", &[]);
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hooksteps",
        Vec::new(),
        &["--launch-config", &launch],
    );
    let step = |id: &str| {
        json!({"id": id, "persona": "engineer",
               "task": format!("## What\nDo {id}.\n\n## Acceptance criteria\n- {id} is done.")})
    };
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "add", "node": {
                "id": "stepped", "repo": "service", "title": "feat: stepped", "parked": true,
                "deps": ["slow"], "steps": [step("build")]}}])),
        )
        .exited(0);
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "requeue", "id": "stepped", "amend": {
            "steps": [
                step("build"),
                {"id": "sign-off", "kind": "human", "deps": ["build"],
                 "task": "A person signs the build off."},
                step("check"),
            ]}}])),
        )
        .exited(0);
    assert_eq!(
        offered(&world),
        [("add", "stepped"), ("requeue", "stepped")].map(|(op, id)| (op.to_owned(), id.to_owned()))
    );
    let body = offers(&world)[1]["task"]["body"]
        .as_str()
        .expect("a body")
        .to_owned();
    assert!(body.starts_with("## What\nDo build."), "{body}");
    // A person's step is dispatched to nobody, and a later step is a later dispatch.
    assert!(
        !body.contains("A person signs") && !body.contains("Do check."),
        "{body}"
    );
    // A ruling on the node binds its next dispatch, under that step's criteria.
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "stepped", "text": RULING}])),
        )
        .exited(0);
    let amended = offers(&world)[2]["task"]["body"]
        .as_str()
        .expect("a body")
        .to_owned();
    assert_eq!(amended.matches(RULING).count(), 1, "{amended}");
    world.release("slow.go");
    world.until("the first step to be dispatched", |_| {
        !tasks_dispatched(&world, "build").is_empty()
    });
    assert_eq!(
        tasks_dispatched(&world, "build")[0],
        amended,
        "the hook was shown a task other than the one the step was dispatched with"
    );
    let mut exercised = vec!["kind".to_owned(), "steps".to_owned(), "task".to_owned()];
    exercised.sort();
    assert_eq!(words("requeue_keys"), exercised);
    world.run(&["stop", &run]);
}

/// A hook that exits while a process it started still holds its stdout and stderr is answered
/// on its own exit — its refusal carrying what it said on each — without waiting on what it
/// left behind.
#[test]
fn a_hook_whose_streams_outlive_it_is_answered_on_its_own_exit() {
    let world = World::new("plan-edit-hook-held-stderr");
    let leaver = posix_script(
        &world.root,
        "leaving-hook",
        "cat > /dev/null\nsleep 20 &\necho 'held verdict'\n\
         echo 'refused, and left a sleeper' >&2\nexit 1",
    );
    let run = paused(
        &world,
        "hookheld",
        &["--plan-edit-hook", &leaver.display().to_string()],
        &world.root,
    );
    let asked = std::time::Instant::now();
    amend_later(&world, &run)
        .exited(REFUSED)
        .err_has("refused, and left a sleeper");
    assert!(
        asked.elapsed() < std::time::Duration::from_secs(15),
        "the reply waited on the process the hook left behind"
    );
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1);
    assert_eq!(
        summary(&records[0]),
        templated("hook_summary", "amend", "later", "held verdict")
    );
    assert_eq!(full_reason(&records[0]), "refused, and left a sleeper\n");
}

/// A hook that says more on stderr than this build reads is still answered on its exit, its
/// refusal carrying a bounded reason rather than everything it wrote, and its `full_reason`
/// the first of it the contract's stderr bound reads, marked truncated.
#[test]
fn a_hook_that_says_too_much_is_refused_with_a_bounded_reason() {
    let world = World::new("plan-edit-hook-overrun");
    let talker = posix_script(
        &world.root,
        "talking-hook",
        "cat > /dev/null\necho 'OPENING-WORDS' >&2\n\
         i=0; while [ $i -lt 4000 ]; do \
         echo 'the bar names a procedure rather than a property of the tree' >&2; \
         i=$((i+1)); done\nexit 1",
    );
    let run = paused(
        &world,
        "hookoverrun",
        &["--plan-edit-hook", &talker.display().to_string()],
        &world.root,
    );
    let refused = amend_later(&world, &run);
    refused.exited(REFUSED).err_has("OPENING-WORDS");
    assert!(
        refused.stderr.len() < 64 * 1024,
        "the refusal carried {} bytes of what the hook wrote",
        refused.stderr.len()
    );
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1);
    let reason = records[0]["payload"]["reason"].as_str().expect("a reason");
    assert!(
        reason.contains("OPENING-WORDS") && reason.len() < 64 * 1024,
        "the journalled reason is unbounded: {} bytes",
        reason.len()
    );
    let bound = read_bound("stderr");
    let written = format!(
        "OPENING-WORDS\n{}",
        "the bar names a procedure rather than a property of the tree\n".repeat(4000)
    );
    assert!(written.len() > bound, "the hook says no more than is read");
    let full = full_reason(&records[0]);
    assert_eq!(
        full.len(),
        bound,
        "the full reason is not the bound's worth"
    );
    assert_eq!(
        full,
        written[..bound],
        "the full reason is not the first of stderr"
    );
    assert_eq!(records[0]["payload"]["full_reason_truncated"], json!(true));
}

/// An edit the engine's own checks refuse never reaches the hook; and a hook the launch
/// config names by a path relative to the launch directory is that file, wherever the reply
/// is sent from.
#[test]
fn a_refused_edit_never_reaches_the_hook_and_a_relative_hook_is_the_launchs() {
    let world = World::new("plan-edit-hook-relative");
    let launch_dir = world.root.join("launched-here");
    std::fs::create_dir_all(launch_dir.join("hooks")).expect("the launch's hooks");
    let offered = shell_path(&world.root.join("relative.offered"));
    let judge = posix_script(
        &launch_dir.join("hooks"),
        "judge",
        &format!("cat > /dev/null\necho offered >> '{offered}'\nexit 0"),
    );
    let relative = format!(
        "./hooks/{}",
        judge.file_name().expect("a file").to_string_lossy()
    );
    let config = launch_dir.join("launch.json");
    std::fs::write(
        &config,
        json!({"schema_version": 14, "plan_edit_hook": {"command": [relative]}}).to_string(),
    )
    .expect("written");
    let run = paused(
        &world,
        "hookrelative",
        &["--launch-config", "launch.json"],
        &launch_dir,
    );
    let count = || {
        std::fs::read_to_string(world.root.join("relative.offered"))
            .map(|said| said.lines().count())
            .unwrap_or(0)
    };
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "nowhere", "text": RULING}])),
        )
        .exited(REFUSED);
    assert_eq!(count(), 0, "an edit the engine refused reached the hook");
    amend_later(&world, &run).exited(0);
    assert_eq!(count(), 1, "the launch's relative hook was not the one run");
}

/// A hook slower than the reply's own wait leaves the reply answering *queued*: the hook runs
/// where the edit is applied, in the live driver, and its refusal arrives afterwards as the
/// journalled `edit-rejected` naming the hook and the node, with no node's task changed.
#[test]
fn a_hook_slower_than_the_replys_wait_is_answered_queued_and_its_refusal_journalled() {
    let world = World::new("plan-edit-hook-slow");
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hookslow",
        vec![noted("later", &["slow"])],
        &["--launch-config", &launch],
    );
    std::fs::write(world.root.join("hook.sleep"), "6").expect("the hold is armed");
    std::fs::write(world.root.join("hook.exit"), exit("refuse")).expect("the refusal is armed");
    std::fs::write(
        world.root.join("hook.say"),
        "judged too late to stop the reply",
    )
    .expect("armed");
    let mut reply = world.cmd(&["reply", &run]);
    reply.env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "1");
    let answered = world.run_with_stdin_on(
        reply,
        &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
    );
    answered.exited(0).out_has("\"state\":\"queued\"");
    world.until("the hook's refusal to be journalled", |world| {
        !rejected(world, &run).is_empty()
    });
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1, "{records:?}");
    let reason = records[0]["payload"]["reason"].as_str().expect("a reason");
    assert!(
        reason.contains("plan-edit hook")
            && reason.contains("'later'")
            && reason.contains("judged too late to stop the reply"),
        "{reason}"
    );
    assert_eq!(committed(&world, &run), 0);
    world.run(&["status", &run]).exited(0).out_lacks(RULING);
    world.run(&["stop", &run]);
}

/// An envelope a host's bus writes onto the run's queue itself — never through `reply` — is
/// judged by the hook where the driver applies it: refused, nothing of it applies, and the
/// refusal is journalled `edit-rejected` naming the hook and the node.
#[test]
fn an_envelope_the_bus_queues_directly_is_judged_by_the_hook_too() {
    let world = World::new("plan-edit-hook-bus");
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hookbus",
        vec![noted("later", &["slow"])],
        &["--launch-config", &launch],
    );
    std::fs::write(world.root.join("hook.exit"), exit("refuse")).expect("the refusal is armed");
    std::fs::write(world.root.join("hook.say"), "not through the bus either").expect("armed");
    crate::malformed_envelopes::sent_through_the_bus(
        &world,
        &run,
        &json!({"version": 2, "commands": [{"op": "amend", "id": "later", "text": RULING}]}),
    );
    world.until("the hook's refusal to be journalled", |world| {
        !rejected(world, &run).is_empty()
    });
    assert_eq!(offered(&world), [("amend".to_owned(), "later".to_owned())]);
    let reason = rejected(&world, &run)[0]["payload"]["reason"]
        .as_str()
        .expect("a reason")
        .to_owned();
    assert!(
        reason.contains("plan-edit hook")
            && reason.contains("'later'")
            && reason.contains("not through the bus either"),
        "{reason}"
    );
    assert_eq!(committed(&world, &run), 0);
    world.run(&["status", &run]).exited(0).out_lacks(RULING);
    world.run(&["stop", &run]);
}

/// Two different changes to one node in one envelope — added, then requeued with another task
/// — are offered once, under the first command that named it, with the task the envelope
/// leaves it: byte for byte the task it is then dispatched with.
#[test]
fn distinct_changes_to_one_node_in_one_envelope_offer_its_final_task_once() {
    let world = World::new("plan-edit-hook-final");
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hookfinal",
        Vec::new(),
        &["--launch-config", &launch],
    );
    let mut fresh = noted("fresh", &["slow"]);
    fresh["parked"] = json!(true);
    let restated = format!(
        "## What\nDo fresh.\n\n## Why\nRestated in the same envelope.\n\n## Acceptance criteria\n- \
         fresh is done its second way.\n\n{NOTES}"
    );
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "add", "node": fresh},
                {"op": "requeue", "id": "fresh", "amend": {"task": restated}},
            ])),
        )
        .exited(0);
    assert_eq!(offered(&world), [("add".to_owned(), "fresh".to_owned())]);
    let body = offers(&world)[0]["task"]["body"]
        .as_str()
        .expect("a body")
        .to_owned();
    assert!(body.contains("its second way"), "{body}");
    assert!(!body.contains("fresh is done.\n"), "{body}");

    world.release("slow.go");
    world.until("the node to be dispatched", |_| {
        !tasks_dispatched(&world, "fresh").is_empty()
    });
    assert_eq!(
        tasks_dispatched(&world, "fresh")[0],
        body,
        "the hook was shown a task other than the one the node was dispatched with"
    );
}

/// What the contract's `refusal_records` block states about one of its keys — read rather
/// than restated, so these journeys are that amendment's drift gate.
fn recorded(key: &str) -> Value {
    let contract =
        std::fs::read_to_string(repo_file("docs/contract.md")).expect("the contract ships");
    let block = contract
        .split("```json")
        .skip(1)
        .filter_map(|rest| rest.split("```").next())
        .find(|block| block.contains("\"refusal_records\""))
        .expect("the contract carries the refusal_records block");
    serde_json::from_str::<Value>(block).expect("a contract block is JSON")["refusal_records"][key]
        .clone()
}

/// The most characters the contract lets a summary carry.
fn summary_max() -> usize {
    usize::try_from(recorded("summary_max_chars").as_u64().expect("a bound")).expect("it fits")
}

/// A hook that answers from files this suite arms: `said.out` to stdout, `said.err` to
/// stderr, and the status `said.exit` names.
fn speaking_hook(world: &World) -> PathBuf {
    let base = shell_path(&world.root.join("said"));
    posix_script(
        &world.root,
        "speaking-hook",
        &format!(
            "cat > /dev/null\n\
             if [ -f '{base}.out' ]; then cat '{base}.out'; fi\n\
             if [ -f '{base}.err' ]; then cat '{base}.err' >&2; fi\n\
             exit $(cat '{base}.exit')"
        ),
    )
}

/// Arm what [`speaking_hook`] says next: `out` and `err` are written where they are given and
/// removed where they are not.
fn arm(world: &World, out: Option<&[u8]>, err: Option<&[u8]>, exit: &str) {
    for (file, said) in [("said.out", out), ("said.err", err)] {
        let path = world.root.join(file);
        match said {
            Some(said) => std::fs::write(&path, said).expect("the words are armed"),
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    std::fs::write(world.root.join("said.exit"), exit).expect("the exit is armed");
}

/// Arm [`speaking_hook`] to write `summary` and `full` on the streams the contract gives each.
fn arm_by_role(world: &World, summary: &str, full: &str, exit: &str) {
    let streams = recorded("plan_edit_hook_streams");
    let on = |stream: &str| {
        [("summary", summary), ("full_reason", full)]
            .into_iter()
            .find(|(role, _)| streams[*role] == stream)
            .map(|(_, said)| said.as_bytes())
    };
    arm(world, on("stdout"), on("stderr"), exit);
}

/// The contract's summary template `key` with its `<op>`, `<id>` and `<line>` filled in.
fn templated(key: &str, op: &str, id: &str, line: &str) -> String {
    recorded(key)
        .as_str()
        .unwrap_or_else(|| panic!("the contract states no template {key}"))
        .replace("<op>", op)
        .replace("<id>", id)
        .replace("<line>", line)
}

/// The most bytes the contract says a hook's `stream` is read to.
fn read_bound(stream: &str) -> usize {
    usize::try_from(
        recorded("read_bounds_bytes")[stream]
            .as_u64()
            .expect("a bound"),
    )
    .expect("it fits")
}

/// The text the artifact `record`'s `full_reason` names holds, after checking it is one of
/// the record's own artifacts.
fn full_reason(record: &Value) -> String {
    let id = record["payload"]["full_reason"]
        .as_str()
        .unwrap_or_else(|| panic!("no full_reason: {record}"));
    assert!(
        record["artifacts"]
            .as_array()
            .expect("the record's artifacts")
            .iter()
            .any(|artifact| artifact["id"] == id),
        "full_reason names no artifact of its own record: {record}"
    );
    let body = std::fs::read(id).unwrap_or_else(|error| panic!("{id} reads: {error}"));
    serde_json::from_slice::<String>(&body).expect("the full reason is a JSON string")
}

/// A summary as the contract bounds it: present, on one line, and within its characters.
fn summary(record: &Value) -> String {
    let summary = record["payload"]["summary"]
        .as_str()
        .unwrap_or_else(|| panic!("no summary: {record}"))
        .to_owned();
    assert!(!summary.is_empty(), "{record}");
    assert!(
        !summary.contains('\n') && !summary.contains('\r'),
        "{summary:?}"
    );
    assert!(summary.chars().count() <= summary_max(), "{summary:?}");
    summary
}

/// The journey a reader of refusals relies on: a hook that refuses with a verdict on stdout
/// and its findings on stderr leaves an `edit-rejected` carrying the verdict as its summary,
/// the findings as its reason and — every line kept — as its `full_reason` artifact, naming
/// the node it concerned and returned by a node-scoped read of that node; and the one surface
/// raised for it names that record, while no other surface names any.
#[test]
fn a_hook_refusal_is_recorded_as_one_attributed_event_its_surface_names() {
    let world = World::new("plan-edit-hook-summary");
    let hook = speaking_hook(&world);
    let run = held(
        &world,
        "hooksummary",
        vec![noted("later", &["slow"])],
        &["--plan-edit-hook", &hook.display().to_string()],
    );
    world
        .run(&[
            "surface",
            &run,
            "--kind",
            "finding",
            "--message",
            "an unrelated note",
        ])
        .exited(0);
    let verdict = "the amendment restates a procedure; ask for the property instead";
    let findings = "finding 1: the criterion names a command\n\
                    finding 2: the command is the repository's own gate\n\
                    finding 3: a property of the tree says the same\n";
    arm_by_role(
        &world,
        &format!("\n  {verdict}\nnot the summary\n"),
        findings,
        &exit("refuse"),
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(REFUSED)
        .err_has("finding 1");
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(
        summary(record),
        templated("hook_summary", "amend", "later", verdict)
    );
    let reason = record["payload"]["reason"].as_str().expect("a reason");
    for finding in findings.lines() {
        assert!(
            reason.contains(finding),
            "{finding:?} is not in the reason: {reason}"
        );
    }
    assert!(
        !reason.contains(verdict),
        "stdout reached the reason: {reason}"
    );
    assert_eq!(
        full_reason(record),
        findings,
        "the full reason is not the hook's stderr"
    );
    assert_eq!(record["payload"]["full_reason_truncated"], json!(false));
    assert_eq!(record["payload"]["node"], "later");
    assert_eq!(record["labels"]["node"], "later");

    // A node-scoped read of the journal returns it.
    let scoped = world.run(&[
        "monitor",
        &run,
        "--filter",
        r#"{"include": [{"node": "later", "kind": "edit-rejected"}]}"#,
    ]);
    scoped.exited(0);
    assert_eq!(
        scoped
            .stdout
            .lines()
            .filter(|line| line.contains("graph:later") && line.contains("edit-rejected"))
            .count(),
        1,
        "a read scoped to `later` does not return its refusal:\n{}",
        scoped.stdout
    );

    let surfaces = world.events_of(&run, "planner-surface-queued");
    let linked: Vec<&Value> = surfaces
        .iter()
        .filter(|surface| surface["payload"].get("rejection").is_some())
        .collect();
    assert_eq!(linked.len(), 1, "{surfaces:?}");
    assert_eq!(linked[0]["payload"]["kind"], "edit-rejected");
    assert_eq!(
        linked[0]["payload"]["rejection"],
        json!({"stream": record["stream"], "seq": record["seq"]})
    );
    assert!(
        surfaces.len() > 1,
        "the run raised no other surface to tell the link apart from: {surfaces:?}"
    );
    world.run(&["stop", &run]);
}

/// Where a refusing hook writes nothing on stdout its summary is its first stderr line, and
/// where it writes nothing at all the words the refusal already says; a line longer than the
/// bound is cut to it with `…`; and a hook that could not judge is summarised as such. Each is
/// recorded by the replying process, nothing driving the run.
#[test]
fn a_hooks_summary_falls_back_to_stderr_is_bounded_and_says_when_it_could_not_judge() {
    let world = World::new("plan-edit-hook-summaries");
    let hook = speaking_hook(&world);
    let run = paused(
        &world,
        "hooksummaries",
        &["--plan-edit-hook", &hook.display().to_string()],
        &world.root,
    );
    let last = |world: &World| {
        rejected(world, &run)
            .pop()
            .expect("a refusal is journalled")
    };
    let of_later = |line: &str| templated("hook_summary", "amend", "later", line);

    arm(
        &world,
        None,
        Some(b"\n\nfirst finding\nsecond finding\n"),
        &exit("refuse"),
    );
    amend_later(&world, &run).exited(REFUSED);
    let record = last(&world);
    assert_eq!(summary(&record), of_later("first finding"));
    assert_eq!(record["payload"]["node"], "later");

    arm(&world, None, None, &exit("refuse"));
    amend_later(&world, &run).exited(REFUSED);
    let record = last(&world);
    assert_eq!(
        summary(&record),
        of_later(recorded("said_nothing").as_str().expect("the words"))
    );
    assert_eq!(full_reason(&record), "");

    // A verdict inside the stdout bound is read; one past it never is, and the summary is
    // then stderr's.
    let bound = read_bound("stdout");
    let near = format!("{}near verdict\n", "\n".repeat(bound - 20));
    arm(
        &world,
        Some(near.as_bytes()),
        Some(b"early finding"),
        &exit("refuse"),
    );
    amend_later(&world, &run).exited(REFUSED);
    assert_eq!(summary(&last(&world)), of_later("near verdict"));
    let late = format!("{}late verdict\n", "\n".repeat(bound + 20));
    arm(
        &world,
        Some(late.as_bytes()),
        Some(b"early finding"),
        &exit("refuse"),
    );
    amend_later(&world, &run).exited(REFUSED);
    assert_eq!(summary(&last(&world)), of_later("early finding"));

    // Bytes that are not UTF-8 are read as the replacement character, never refused.
    arm(
        &world,
        Some(b"\xff\xfe bytes before the verdict"),
        Some(b"why"),
        &exit("refuse"),
    );
    amend_later(&world, &run).exited(REFUSED);
    assert_eq!(
        summary(&last(&world)),
        of_later("\u{FFFD}\u{FFFD} bytes before the verdict")
    );

    let long = "é".repeat(400);
    arm(&world, Some(long.as_bytes()), Some(b"why"), &exit("refuse"));
    amend_later(&world, &run).exited(REFUSED);
    let cut = summary(&last(&world));
    let ellipsis = recorded("summary_ellipsis");
    let ellipsis = ellipsis.as_str().expect("the ellipsis");
    assert_eq!(cut.chars().count(), summary_max(), "{cut}");
    assert!(cut.starts_with(&of_later("éé")), "{cut}");
    assert!(cut.ends_with(ellipsis), "{cut}");

    arm(&world, Some(b"not a verdict"), Some(b"it broke"), "2");
    amend_later(&world, &run).exited(REFUSED);
    let record = last(&world);
    assert_eq!(
        summary(&record),
        templated("unjudged_summary", "amend", "later", "")
    );
    let full = full_reason(&record);
    assert!(
        full.contains("could not judge node 'later'") && full.contains("exited 2"),
        "{full}"
    );
    assert_eq!(record["payload"]["full_reason_truncated"], json!(false));
}

/// A refusal the engine decides itself — a `finding` naming a node the run does not have,
/// from a `monitor` author — is summarised by its error's own text without `refused: `, keeps
/// that text as its `full_reason`, and names the absent node.
#[test]
fn an_engine_decided_refusal_is_summarised_by_its_own_text_and_names_the_absent_node() {
    let world = World::new("plan-edit-hook-engine-refusal");
    let bus = world.root.join("onemessagebus.yaml");
    std::fs::write(
        &bus,
        "version: 1\ntransport: {kind: local}\nauthors:\n  monitor: {capabilities: [finding]}\n",
    )
    .expect("the monitor author is configured");
    let run = held(
        &world,
        "enginerefusal",
        Vec::new(),
        &["--bus-config", &bus.to_string_lossy()],
    );

    // Sent as a host's bus sends it, straight onto the run's queue, so the driver's
    // reconciler is what refuses it: `reply` would refuse it before queueing anything.
    crate::malformed_envelopes::sent_by_the_monitor(
        &world,
        &run,
        "finding",
        &json!({"version": 2, "author": "monitor", "commands": [
            {"op": "finding", "id": "nowhere", "message": "the branch has no commits yet"}
        ]}),
    );
    world.until("the reconciler's refusal to be journalled", |world| {
        !rejected(world, &run).is_empty()
    });
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    let reason = record["payload"]["reason"].as_str().expect("a reason");
    let text = reason
        .strip_prefix("refused: ")
        .expect("the reason is a refusal");
    assert!(text.contains("nowhere"), "{reason}");
    assert_eq!(summary(record), text);
    assert_eq!(full_reason(record), reason);
    assert_eq!(record["payload"]["full_reason_truncated"], json!(false));
    assert_eq!(record["payload"]["node"], "nowhere");
    assert_eq!(record["labels"]["node"], "nowhere");
    world.run(&["stop", &run]);
}

/// The project's description, which a context carries as its body.
const PROJECT_BODY: &str = "The plan behind the route and its docs.";

/// An amendment the store holds on a task before any run.
const STORED_AMENDMENT: &str = "Hold the route to the published schema.";

/// The keys `metadata` keeps once every key `plan writeback-keys` names and the store's
/// attestations are left out: what a context's `metadata` must be.
fn authored(metadata: &Value, owned: &[String]) -> Value {
    Value::Object(
        metadata
            .as_object()
            .expect("metadata is a map")
            .iter()
            .filter(|(key, _)| !owned.contains(key) && key.as_str() != "onetaskgraph.attestations")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

/// Every document a hook is handed carries the stored record under judgment and the plan as
/// loaded — a live `amend`'s, read from the store at the moment of the edit, and a `review`'s
/// alike. Over a plan with two dependency edges into `later`, one task done, one withdrawn, an
/// amendment stored on one task, and run-written keys and an attestation on the project and on
/// a task, each context holds the open and done tasks with their stored bodies, statuses,
/// dependencies, amendments and authored metadata, omits the withdrawn task and every edge
/// touching it, and holds the project's title, description and authored metadata.
#[test]
fn a_hook_reads_the_record_and_the_plan_as_loaded_for_a_review_and_a_live_amend() {
    use onetaskgraph_core::attestation::{AttestationKind, AttestationLabel};
    use onetaskgraph_plugin_api::{MetadataKey, MetadataRecord};

    let world = World::new("plan-edit-hook-context");
    let launch = config(&world, 60);
    world.script("slow.wait", "hold");
    let name = "hookcontext";
    let mut slow = agent("slow", &[]);
    slow["amendment"] = json!(STORED_AMENDMENT);
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                slow,
                agent("first", &[]),
                agent("later", &["slow", "first"]),
                agent("spike", &[]),
            ]
            .into_iter()
            .map(|mut node| {
                // Titled, so a run's write-back leaves every title as the review read it.
                node["title"] = json!(format!("feat: {}", node["id"].as_str().expect("an id")));
                node
            })
            .collect(),
        ),
    );
    // The project's description, as a person writes it on the board.
    let file = world
        .store()
        .join("projects")
        .join(format!("{}.md", crate::harness::project_id(name)));
    let text = std::fs::read_to_string(&file).expect("the project is on the board");
    let (front, _) = text.rsplit_once("---\n").expect("front matter");
    std::fs::write(&file, format!("{front}---\n\n{PROJECT_BODY}\n")).expect("written");
    crate::withdrawn::withdraw(&world, &project, "spike");

    let owned: Vec<String> = {
        let keys = world.run(&["plan", "writeback-keys", "--json"]).json();
        ["task", "project"]
            .iter()
            .flat_map(|scope| keys[scope].as_array().expect("keys").clone())
            .map(|key| key.as_str().expect("a key").to_owned())
            .collect()
    };
    let task_of = |node: &str| -> Value {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .unwrap_or_else(|| panic!("the board holds no item for {node}"))
    };
    let id = |node: &str| task_of(node)["id"].as_str().expect("an id").to_owned();
    // An authored key on the project and on `later`, a run-written key on both, and an
    // attestation on both, written through the store before anything reads them.
    let later = crate::harness::global(&id("later"));
    let home = crate::harness::global(&project);
    let attest = |record: MetadataRecord, item: onetaskgraph_core::GlobalId| {
        let request = onetaskgraph_core::AttestRequest {
            id: item,
            kind: AttestationKind::new("plan-review").expect("a kind"),
            by: AttestationLabel::new("--by", "a-host").expect("a label"),
            bar: AttestationLabel::new("--bar", "sha256:earlier").expect("a label"),
            excludes: Vec::new(),
            note: None,
            if_version: None,
        };
        (record, request)
    };
    let key = |key: &str| MetadataKey::new(key).expect("a key");
    {
        let (later, home) = (later.clone(), home.clone());
        world
            .store_call(|engine| async move {
                engine
                    .set_task_metadata(&later, &key("authored.note"), &json!("keep the route"))
                    .await?;
                engine
                    .set_task_metadata(
                        &later,
                        &key("onepipeline.landing_evidence"),
                        &json!({"written": "by a run"}),
                    )
                    .await?;
                engine
                    .set_project_metadata(&home, &key("authored.owner"), &json!("docs-team"))
                    .await?;
                engine
                    .set_project_metadata(
                        &home,
                        &key("onepipeline.publishing"),
                        &json!({"written": "by a run"}),
                    )
                    .await?;
                let (record, request) = attest(MetadataRecord::Task, later.clone());
                engine.attest(record, &request).await?;
                let (record, request) = attest(MetadataRecord::Project, home.clone());
                engine.attest(record, &request).await
            })
            .unwrap_or_else(|why| panic!("the store refused a write: {why}"));
    }
    // The run-written key and the attestation are on both records before any document is
    // composed, as the assertions below leave them out of.
    let held_project = world.store_project(&project)["items"][0].clone();
    let project_metadata = held_project["item"]["metadata"].clone();
    for stored in ["onepipeline.publishing", "onetaskgraph.attestations"] {
        assert!(project_metadata.get(stored).is_some(), "{project_metadata}");
    }
    for stored in ["onepipeline.landing_evidence", "onetaskgraph.attestations"] {
        assert!(
            task_of("later")["item"]["metadata"].get(stored).is_some(),
            "{}",
            task_of("later")
        );
    }

    // The review, before any run: every open task and the project, each beside the plan.
    world
        .run(&[
            "plan",
            "review",
            &project,
            "--kind",
            "plan-review",
            "--bar",
            "sha256:now",
            "--by",
            "review-plan",
            "--plan-edit-hook",
            &hook(&world).display().to_string(),
        ])
        .exited(0);
    let reviewed = offers(&world);
    let review = reviewed
        .iter()
        .find(|document| document["record"]["id"] == id("later"))
        .expect("later was reviewed")
        .clone();
    assert_eq!(review["op"], "review");
    assert_eq!(review["run"], Value::Null);
    assert_eq!(review["record"], json!({"kind": "task", "id": id("later")}));
    assert_eq!(review["node"]["id"], "later");
    assert_eq!(
        review["task"]["body"],
        task_of("later")["item"]["content"],
        "a review is not of the stored content"
    );
    let project_review = reviewed.last().expect("the project was reviewed");
    assert_eq!(
        project_review["record"],
        json!({"kind": "project", "id": project})
    );
    assert_eq!(project_review["node"], Value::Null);
    assert_eq!(
        project_review["task"]["body"].as_str().map(str::trim),
        Some(PROJECT_BODY)
    );

    // The live amend, with `first` done and `slow` held open.
    world
        .run(&["start", &project, "--detach", "--launch-config", &launch])
        .exited(0);
    world.until("the held node to be running", |world| {
        world
            .run(&["status", name])
            .stdout
            .contains("slow: running")
    });
    crate::harness::reads_on_board(&world, name, &project, "first", "done");
    let before = offers(&world).len();
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let amend = offers(&world)[before..].to_vec();
    assert_eq!(amend.len(), 1, "{amend:?}");
    let amend = amend[0].clone();
    assert_eq!(amend["op"], "amend");
    assert_eq!(amend["record"], json!({"kind": "task", "id": id("later")}));

    let edges = |document: &Value| -> Vec<(String, String)> {
        let mut edges: Vec<(String, String)> = document["context"]["edges"]
            .as_array()
            .expect("edges")
            .iter()
            .map(|edge| {
                (
                    edge["from"].as_str().expect("from").to_owned(),
                    edge["to"].as_str().expect("to").to_owned(),
                )
            })
            .collect();
        edges.sort();
        edges
    };
    let mut expected_edges = vec![(id("slow"), id("later")), (id("first"), id("later"))];
    expected_edges.sort();
    for (document, first_status) in [(&review, "open"), (&amend, "done")] {
        let context = &document["context"];
        assert_eq!(edges(document), expected_edges, "{context}");
        // The project: its id, title, description and authored metadata alone.
        let held = &context["project"];
        assert_eq!(held["id"], project);
        assert_eq!(held["title"], name);
        assert_eq!(held["body"].as_str().map(str::trim), Some(PROJECT_BODY));
        assert_eq!(held["metadata"]["authored.owner"], "docs-team");
        assert_eq!(
            held["metadata"]["onepipeline.goal"],
            json!({"text": format!("Deliver {name}")})
        );
        assert_eq!(held["metadata"]["onepipeline.concurrency"], json!(4));
        for owned_key in owned
            .iter()
            .map(String::as_str)
            .chain(["onetaskgraph.attestations"])
        {
            assert!(
                held["metadata"].get(owned_key).is_none(),
                "{owned_key}: {held}"
            );
        }
        // The tasks: every kept one but the withdrawn, each as the store holds it.
        let tasks = context["tasks"].as_array().expect("tasks");
        let mut named: Vec<&str> = tasks
            .iter()
            .map(|task| task["node"].as_str().expect("a node"))
            .collect();
        named.sort_unstable();
        assert_eq!(named, ["first", "later", "slow"], "{context}");
        for task in tasks {
            let node = task["node"].as_str().expect("a node");
            let stored = task_of(node);
            assert_eq!(task["id"], stored["id"]);
            assert_eq!(task["title"], stored["item"]["title"]);
            assert_eq!(task["body"], stored["item"]["content"], "{node}");
            assert_eq!(
                task["metadata"],
                authored(&stored["item"]["metadata"], &owned),
                "{node}: not the authored metadata"
            );
            let status = if node == "first" {
                first_status
            } else {
                "open"
            };
            assert_eq!(task["status"], status, "{node}");
            let mut deps: Vec<String> = task["depends_on"]
                .as_array()
                .expect("depends_on")
                .iter()
                .map(|dep| dep.as_str().expect("a dep").to_owned())
                .collect();
            deps.sort();
            let mut want = match node {
                "later" => vec![id("slow"), id("first")],
                _ => Vec::new(),
            };
            want.sort();
            assert_eq!(deps, want, "{node}");
            let amendment = if node == "slow" {
                json!(STORED_AMENDMENT)
            } else {
                Value::Null
            };
            assert_eq!(task["amendment"], amendment, "{node}");
        }
        let later = tasks
            .iter()
            .find(|task| task["node"] == "later")
            .expect("later");
        assert_eq!(later["metadata"]["authored.note"], "keep the route");
        assert_eq!(later["metadata"]["onepipeline.id"], "later");
        assert!(later["metadata"]
            .get("onepipeline.landing_evidence")
            .is_none());
        assert!(later["metadata"].get("onetaskgraph.attestations").is_none());
        let spike = id("spike");
        assert!(
            !context.to_string().contains(&spike),
            "the withdrawn task reached the context: {context}"
        );
    }

    // A node a live edit adds has no stored task yet: its record is `null`, beside the plan.
    let before = offers(&world).len();
    let mut fresh = agent("fresh", &["slow"]);
    fresh["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!([{"op": "add", "node": fresh}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let added = offers(&world)[before..].to_vec();
    assert_eq!(added.len(), 1, "{added:?}");
    assert_eq!(added[0]["op"], "add");
    assert_eq!(added[0]["record"], Value::Null, "{}", added[0]);
    assert_eq!(edges(&added[0]), expected_edges);
    world.run(&["stop", name]);
}

/// Every task of a document's `context` names the repository its node changes — exactly the
/// `node.repo` that task's own document carries — so a hook learns every repository the plan
/// touches from the one document it reads. Over a plan whose tasks name a hosted repository, a
/// local checkout (which the store carries under `onepipeline.repo`) and none, each `review`
/// document's and a live `amend`'s context gives each task that value, and `null` for the task
/// naming none.
#[test]
fn a_hooks_context_names_each_tasks_repository_as_its_own_document_does() {
    let world = World::new("plan-edit-hook-context-repo");
    let checkout = world.repository("local-direct", &[]).checkout;
    let local = checkout.display().to_string();
    let launch = config(&world, 60);
    world.script("slow.wait", "hold");
    let name = "hookrepos";
    let mut hosted = lifecycle("hosted", &["slow"]);
    hosted["repo"] = json!("github.com/owner/service");
    let mut checked_out = lifecycle("checkout", &["slow"]);
    checked_out["repo"] = json!(local);
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("slow", &[]),
                hosted,
                checked_out,
                agent("direct", &["slow"]),
            ],
        ),
    );
    let want = |node: &str| -> Value {
        match node {
            "hosted" => json!("github.com/owner/service"),
            "checkout" => json!(local),
            _ => Value::Null,
        }
    };

    world
        .run(&[
            "plan",
            "review",
            &project,
            "--kind",
            "plan-review",
            "--bar",
            "sha256:now",
            "--by",
            "review-plan",
            "--plan-edit-hook",
            &hook(&world).display().to_string(),
        ])
        .exited(0);
    let reviews: Vec<Value> = offers(&world)
        .into_iter()
        .filter(|document| document["record"]["kind"] == "task")
        .collect();
    // The `node.repo` each task's own review document carries, by node.
    let own = |node: &str| -> Value {
        reviews
            .iter()
            .find(|document| document["node"]["id"] == node)
            .unwrap_or_else(|| panic!("{node} was not reviewed: {reviews:?}"))["node"]["repo"]
            .clone()
    };
    for node in ["slow", "hosted", "checkout", "direct"] {
        assert_eq!(own(node), want(node), "{node}'s own document");
    }

    world
        .run(&["start", &project, "--detach", "--launch-config", &launch])
        .exited(0);
    world.until("the held node to be running", |world| {
        world
            .run(&["status", name])
            .stdout
            .contains("slow: running")
    });
    let before = offers(&world).len();
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!([{"op": "amend", "id": "hosted", "text": RULING}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let amend = offers(&world)[before..].to_vec();
    assert_eq!(amend.len(), 1, "{amend:?}");
    assert_eq!(amend[0]["op"], "amend");
    assert_eq!(amend[0]["node"]["repo"], want("hosted"));

    for document in reviews.iter().chain(&amend) {
        let tasks = document["context"]["tasks"].as_array().expect("tasks");
        let mut named: Vec<&str> = tasks
            .iter()
            .map(|task| task["node"].as_str().expect("a node"))
            .collect();
        named.sort_unstable();
        assert_eq!(
            named,
            ["checkout", "direct", "hosted", "slow"],
            "{document}"
        );
        for task in tasks {
            let node = task["node"].as_str().expect("a node");
            assert!(task.get("repo").is_some(), "{node} carries no repo: {task}");
            assert_eq!(task["repo"], own(node), "{node}: not its own node.repo");
            assert_eq!(task["repo"], want(node), "{node}");
        }
    }
    world.run(&["stop", name]);
}

/// A live edit whose plan the store will not load at the moment of the edit is not judged: the
/// hook is never run, the reply is refused as one the hook could not judge, its `edit-rejected`
/// says the plan could not be read, and no node changes — and once the store loads it again,
/// the same edit is offered and applies.
#[test]
fn a_live_edit_whose_plan_the_store_cannot_load_is_not_judged() {
    let world = World::new("plan-edit-hook-unloadable");
    let launch = config(&world, 60);
    let run = held(
        &world,
        "hookunloadable",
        vec![noted("later", &["slow"])],
        &["--launch-config", &launch],
    );
    // A task on the board carrying no node id: the loader refuses the whole plan.
    let stray = format!(
        "tasks/{}/099-stray.md",
        crate::harness::project_id("hookunloadable")
    );
    world.write_store_item(
        &stray,
        "---\ntitle: a task nobody gave a node id\nproject: hookunloadable-board\n---\n\nStray.\n",
    );
    let amend = envelope(json!([{"op": "amend", "id": "later", "text": RULING}]));
    world
        .run_with_stdin(&["reply", &run], &amend)
        .exited(REFUSED)
        .err_has("could not judge node 'later'")
        .err_has("could not be read from the store");
    assert!(
        offered(&world).is_empty(),
        "the hook was run without its plan"
    );
    let records = rejected(&world, &run);
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(
        records[0]["payload"]["reason"]
            .as_str()
            .expect("a reason")
            .contains("could not be read from the store"),
        "{records:?}"
    );
    world.run(&["status", &run]).exited(0).out_lacks(RULING);
    assert_eq!(committed(&world, &run), 0, "an edit was committed");

    std::fs::remove_file(world.store().join(&stray)).expect("the stray task is removed");
    world
        .run_with_stdin(&["reply", &run], &amend)
        .exited(0)
        .out_has("\"applied\"");
    assert_eq!(offered(&world), [("amend".to_owned(), "later".to_owned())]);
    world.run(&["stop", &run]);
}

/// One reply is judged beside one read of the plan: a reply amending two nodes hands both
/// offers the same context, even when the hook changes the store while judging the first.
#[test]
fn every_node_of_one_reply_is_judged_beside_one_read_of_the_plan() {
    let world = World::new("plan-edit-hook-snapshot");
    let base = shell_path(&world.root.join("snap"));
    let other = world
        .store()
        .join("tasks")
        .join(crate::harness::project_id("hooksnapshot"))
        .join("002-other.md");
    // It keeps each document, and while judging the first it changes `other`'s stored body.
    let hook = posix_script(
        &world.root,
        "snapshot-hook",
        &format!(
            "n=$(( $(cat '{base}.count' 2>/dev/null || echo 0) + 1 ))\n\
             echo $n > '{base}.count'\n\
             cat > '{base}.'$n'.json'\n\
             if [ $n = 1 ]; then printf 'Changed mid-reply.\\n' >> '{}'; fi\n\
             exit 0",
            shell_path(&other)
        ),
    );
    let launch = world.root.join("snapshot-launch.json");
    std::fs::write(
        &launch,
        json!({"schema_version": 14,
               "plan_edit_hook": {"command": [hook.display().to_string()], "timeout_seconds": 60}})
        .to_string(),
    )
    .expect("the launch config is written");
    let run = held(
        &world,
        "hooksnapshot",
        vec![noted("later", &["slow"]), noted("other", &["slow"])],
        &["--launch-config", &launch.display().to_string()],
    );
    assert!(other.is_file(), "{} is not other's task", other.display());
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([
                {"op": "amend", "id": "later", "text": RULING},
                {"op": "amend", "id": "other", "text": RULING},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let read = |n: usize| -> Value {
        serde_json::from_slice(
            &std::fs::read(world.root.join(format!("snap.{n}.json"))).expect("a document"),
        )
        .expect("JSON")
    };
    let (first, second) = (read(1), read(2));
    assert_eq!(first["node"]["id"], "later");
    assert_eq!(second["node"]["id"], "other");
    assert!(
        std::fs::read_to_string(&other)
            .expect("other's task")
            .contains("Changed mid-reply."),
        "the hook did not change the store"
    );
    assert_eq!(
        first["context"], second["context"],
        "the second node was judged beside another read of the plan"
    );
    assert!(!second["context"].to_string().contains("Changed mid-reply."));
    world.run(&["stop", &run]);
}

/// The plan a live edit is judged beside is read from the store the run's launch directory
/// configures, not the replying process's: a run launched from a directory whose
/// `onetaskgraph.yaml` is all the store configuration there is, its driver ended, and replied to
/// from a directory configuring none, still has its edit judged beside its plan.
#[test]
fn a_live_edit_is_judged_beside_the_plan_the_launch_directorys_store_holds() {
    let world = World::new("plan-edit-hook-launch-store");
    let launch = config(&world, 60);
    let source = crate::harness::STORE_SOURCE;
    let from = world.root.join("launch-dir");
    std::fs::create_dir_all(&from).expect("the launch directory");
    std::fs::write(
        from.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  {source}:\n    plugin: local-md\n    config:\n      root: '{}'\n",
            world.store().display()
        ),
    )
    .expect("the store configuration");
    let elsewhere = world.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("another directory");
    // The world's own store settings, left out: only the launch directory configures it.
    let bare = |args: &[&str], dir: &std::path::Path| {
        let mut command = world.cmd(args);
        command
            .env_remove(format!(
                "ONETASKGRAPH_SOURCES__{}__PLUGIN",
                source.to_uppercase()
            ))
            .env_remove(crate::harness::store_root_env())
            .current_dir(dir);
        command
    };
    let name = "hooklaunchstore";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![human("approve", &[]), noted("later", &["approve"])],
        ),
    );
    world
        .run_on(
            bare(
                &["start", &project, "--detach", "--launch-config", &launch],
                &from,
            ),
            "start --detach",
        )
        .exited(0);
    world.until("the run to pause on the approval", |world| {
        world.run(&["status", name]).stdout.contains("PAUSED")
    });
    // Its driver ended, so the replying process — started elsewhere — applies the edit.
    crate::harness::end_driver(&world, name);
    world
        .run_with_stdin_on(
            bare(&["reply", name], &elsewhere),
            &envelope(json!([{"op": "amend", "id": "later", "text": RULING}])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let offer = offers(&world);
    assert_eq!(offer.len(), 1, "{offer:?}");
    assert_eq!(offer[0]["context"]["project"]["id"], project);
    let held: Vec<&str> = offer[0]["context"]["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .map(|task| task["node"].as_str().expect("a node"))
        .collect();
    assert_eq!(held, ["approve", "later"]);
    world.run(&["stop", name]);
}

/// A `retry` supersedes the node it names, so the hook judging it is told which node that is
/// and is not shown that node's task as another task of the plan beside its replacement — the
/// duplicate a host's judge would otherwise refuse it as. One reply adding a node, requeueing
/// another with a new task, amending a third and retrying a failed fourth is judged beside one
/// read of the plan: the `add`, `requeue` and `amend` documents are the contract's shape with
/// no `replaces`, and their context lists the failed node's task and the edge into its
/// dependent; the `retry`'s names the failed node and its stored task under `replaces`, and its
/// context is theirs less that task and every dependency on it.
#[test]
fn a_retry_names_the_node_it_replaces_and_its_context_leaves_that_node_out() {
    let world = World::new("plan-edit-hook-retry");
    let launch = config(&world, 60);
    world.script("slow.wait", "hold");
    world.script("broken.fail", "");
    let name = "hookretry";
    let mut tasked = agent("tasked", &["slow"]);
    tasked["parked"] = json!(true);
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("slow", &[]),
                agent("broken", &[]),
                agent("after", &["broken"]),
                noted("waiting", &["slow"]),
                tasked,
            ],
        ),
    );
    world
        .run(&["start", &project, "--detach", "--launch-config", &launch])
        .exited(0);
    world.until("the broken node to fail", |world| {
        world
            .run(&["results", name])
            .stdout
            .lines()
            .any(|line| line.trim_start().starts_with("broken") && line.contains("failed"))
    });
    let mut fresh = agent("fresh", &["slow"]);
    fresh["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", name],
            &envelope(json!([
                {"op": "add", "node": fresh},
                {"op": "requeue", "id": "tasked", "amend": {
                    "task": "## What\nDo tasked again.\n\n## Acceptance criteria\n- tasked is done."
                }},
                {"op": "amend", "id": "waiting", "text": RULING},
                {"op": "retry", "id": "broken", "node": agent("mended", &[])},
            ])),
        )
        .exited(0)
        .out_has("\"applied\"");
    let offer = offers(&world);
    let ops: Vec<(String, String)> = offered(&world);
    assert_eq!(
        ops,
        [
            ("add", "fresh"),
            ("requeue", "tasked"),
            ("amend", "waiting"),
            ("retry", "mended"),
        ]
        .map(|(op, id)| (op.to_owned(), id.to_owned())),
    );
    let broken = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "broken")
        .expect("the board holds the failed node's task")["id"]
        .as_str()
        .expect("an id")
        .to_owned();

    // Every op but a retry: the shape the contract states, no `replaces`, and the plan in full.
    let shape = stated("plan_edit_hook_document");
    let full = &offer[0]["context"];
    for document in &offer[..3] {
        assert_eq!(keys(document), keys(&shape), "{document}");
        assert!(document.get("replaces").is_none(), "{document}");
        assert_eq!(
            &document["context"], full,
            "one reply, one read of the plan"
        );
    }
    let listed = |context: &Value| -> Vec<String> {
        context["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .map(|task| task["node"].as_str().expect("a node").to_owned())
            .collect()
    };
    assert!(listed(full).contains(&"broken".to_owned()), "{full}");
    assert!(
        full["edges"]
            .as_array()
            .expect("edges")
            .iter()
            .any(|edge| edge["from"] == json!(broken)),
        "the failed node's dependent is not its edge: {full}"
    );

    // The retry: the contract's retry shape, naming the node it replaces and its stored task.
    let retry = &offer[3];
    let retry_shape = stated("plan_edit_hook_retry_document");
    assert_eq!(keys(retry), keys(&retry_shape), "{retry}");
    assert_eq!(keys(&retry["replaces"]), keys(&retry_shape["replaces"]));
    assert_eq!(retry["op"], "retry");
    assert_eq!(retry["node"]["id"], "mended");
    assert_eq!(retry["record"], Value::Null, "{retry}");
    assert_eq!(
        retry["replaces"],
        json!({"id": "broken", "record": {"kind": "task", "id": broken}})
    );
    // Its context: the same read, less the replaced task and every dependency on it.
    let mut expected = full.clone();
    let tasks = expected["tasks"].as_array_mut().expect("tasks");
    tasks.retain(|task| task["node"] != "broken");
    for task in tasks.iter_mut() {
        task["depends_on"]
            .as_array_mut()
            .expect("depends_on")
            .retain(|dep| *dep != json!(broken));
    }
    expected["edges"]
        .as_array_mut()
        .expect("edges")
        .retain(|edge| edge["from"] != json!(broken) && edge["to"] != json!(broken));
    assert_eq!(retry["context"], expected);
    assert!(
        !retry["context"].to_string().contains(&broken),
        "the replaced task reached the retry's context: {}",
        retry["context"]
    );
    let mut others = listed(full);
    others.retain(|node| node != "broken");
    assert_eq!(listed(&retry["context"]), others);
    assert!(
        rejected(&world, name).is_empty(),
        "{:?}",
        rejected(&world, name)
    );
    world.run(&["stop", name]);
}
