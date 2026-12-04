//! `onepipeline hook migrate`, driven end to end against the compiled binary: a run
//! whose launch-recorded hooks were retired moves each onto a replacement, and every
//! later reply, adoption, dispatch and run end runs the replacement.
//!
//! Every hook here is the same real program, `hook-recorder`, copied under a name
//! per role — so which command a run invoked is read off the process that ran, from
//! the line each invocation appends, and never off anything this crate wrote down
//! about it. A retired hook is one whose file has been deleted: a run that still
//! reached for it would fail, and a run that fell back to it silently would leave
//! its name in the record.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary. The hooks are not substitutions either: each is the host's own command,
// and this suite supplies a real one. `harness.rs` carries the same suppression and the
// full rationale.

use std::path::Path;
use std::process::Stdio;

use serde_json::{json, Value};

use crate::harness::{agent, double, human, plan_of, World, REFUSED};

/// One copy of the recording hook, under `name`, as the command a launch names.
fn hook_named(world: &World, name: &str) -> String {
    let path = world
        .root
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    onepipeline_testfakes::executable(
        &path,
        std::fs::read(double("hook-recorder")).expect("the recording hook is built"),
    );
    path.to_string_lossy().into_owned()
}

/// Retire a hook as a host does: its executable is gone.
fn retire(path: &str) {
    std::fs::remove_file(path).expect("the retired hook is removed");
}

/// The name of every hook invocation so far, in order.
fn invoked(world: &World) -> Vec<String> {
    let path = world.fakes.join("hook-recorder.jsonl");
    let recorded = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("the hook record {} cannot be read: {error}", path.display()),
    };
    recorded
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let record: Value = serde_json::from_str(line).expect("the hook records JSON");
            record["as"].as_str().expect("it names itself").to_owned()
        })
        .collect()
}

/// The invocations recorded after the first `from`.
fn invoked_since(world: &World, from: usize) -> Vec<String> {
    invoked(world).into_iter().skip(from).collect()
}

/// `hook migrate`, answering the record it printed — and leaving `launch.json`
/// byte-for-byte as it found it.
fn migrate(world: &World, run: &str, hook: &str, to: &str, reason: &str) -> Value {
    let before = read(&world.run_file(run, "launch.json"));
    let migrated = world.run(&[
        "hook", "migrate", run, "--hook", hook, "--to", to, "--reason", reason,
    ]);
    migrated.exited(0);
    unchanged(world, run, &before, &format!("migrating {hook} to {to}"));
    let record = migrated.json();
    assert_eq!(record["hook"], json!(hook), "{record}");
    assert_eq!(record["to"], json!(to), "{record}");
    assert_eq!(record["reason"], json!(reason), "{record}");
    record
}

/// Every `hook-migrated` record of the run, each validated against the payload
/// document the registry publishes for the kind.
fn migrations(world: &World, run: &str) -> Vec<Value> {
    let registry = onepipeline::payload::registry();
    let id = onepipeline::payload::schema_of(onepipeline::event::PipelineKind::HookMigrated);
    world
        .events_of(run, "hook-migrated")
        .into_iter()
        .map(|event| {
            registry
                .check(&id, &event["payload"])
                .unwrap_or_else(|refusal| panic!("the journalled {event} is refused: {refusal}"));
            event["payload"].clone()
        })
        .collect()
}

/// Every line of the run's journal, each read as the JSON object it must be.
fn journal_lines(world: &World, run: &str) -> Vec<Value> {
    std::fs::read_to_string(world.run_file(run, "events.jsonl"))
        .expect("the journal reads")
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap_or_else(|error| panic!("a journal line is corrupt ({error}): {line}"))
        })
        .collect()
}

fn envelope_file(world: &World, name: &str, commands: Value) -> String {
    let path = world.root.join(format!("{name}.json"));
    std::fs::write(
        &path,
        json!({"version": 4, "commands": commands}).to_string(),
    )
    .expect("the envelope is written");
    path.to_string_lossy().into_owned()
}

/// Exactly the fields of `launch.json` an adoption rewrites as it claims the run,
/// by existing design: the driver holding it (`pid` and `started`, which
/// `LaunchRecord::driven_by_this_process` writes), the observer graph watching it
/// (`graph_run`, `observer_runs` and `observer_ending`, which
/// `LaunchRecord::watched_by` writes), and the count of adoptions. These are the
/// only fields the adoption comparison excludes; every other field, every
/// launch-recorded hook among them, is compared.
const ADOPTION_REWRITES: [&str; 6] = [
    "pid",
    "started",
    "graph_run",
    "observer_runs",
    "observer_ending",
    "adoptions",
];

/// Every hook field a launch record can name, spelled as the record spells it.
const HOOK_FIELDS: [&str; 6] = [
    "node_validator",
    "envelope_reviewer",
    "success_hook",
    "failure_hook",
    "dispatch_env_hook",
    "plan_edit_hook",
];

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("the file reads")
}

/// `launch.json` is byte-for-byte what it was `before` the step named `after`.
fn unchanged(world: &World, run: &str, before: &[u8], after: &str) {
    assert!(
        read(&world.run_file(run, "launch.json")) == before,
        "{after} rewrote launch.json:\nbefore {}\nafter  {}",
        String::from_utf8_lossy(before),
        String::from_utf8_lossy(&read(&world.run_file(run, "launch.json")))
    );
}

/// Across an adoption, `launch.json` differs from `before` in none but the
/// [`ADOPTION_REWRITES`] fields: every other field is byte-for-byte what it was,
/// and each hook in `hooks` is one the launch recorded and still records.
fn kept_across_adoption(world: &World, run: &str, before: &[u8], hooks: &[&str]) {
    let fields = |bytes: &[u8]| -> serde_json::Map<String, Value> {
        match serde_json::from_slice(bytes).expect("the launch record is JSON") {
            Value::Object(fields) => fields,
            other => panic!("the launch record is not an object: {other}"),
        }
    };
    let was = fields(before);
    let now = fields(&read(&world.run_file(run, "launch.json")));
    let keys: std::collections::BTreeSet<&String> = was.keys().chain(now.keys()).collect();
    for key in keys {
        if ADOPTION_REWRITES.contains(&key.as_str()) {
            continue;
        }
        let spelled = |value: Option<&Value>| value.map(Value::to_string);
        assert_eq!(
            spelled(now.get(key)),
            spelled(was.get(key)),
            "an adoption rewrote launch.json's `{key}`, which it does not own"
        );
    }
    for hook in hooks {
        assert!(HOOK_FIELDS.contains(hook), "{hook} is not a launch hook");
        assert!(was.contains_key(*hook), "the launch recorded no {hook}");
        assert_eq!(
            now.get(*hook),
            was.get(*hook),
            "an adoption moved the launch-recorded {hook}"
        );
    }
}

/// The run-end and reply hooks: a run nothing drives, launched with an envelope
/// reviewer, a success hook and a failure hook, all three retired. Each is migrated
/// — the reviewer and the success hook twice — and the replies, adoptions and both
/// endings that follow run the latest replacement and nothing retired; the launch
/// record is never rewritten; `status` names what is in force.
#[test]
fn a_retired_reviewer_and_run_end_hooks_are_replaced_for_every_later_reply_adoption_and_ending() {
    let world = World::new("hook-migrate-ending");
    let old_reviewer = hook_named(&world, "old-reviewer");
    let old_success = hook_named(&world, "old-success");
    let old_failure = hook_named(&world, "old-failure");
    let run = "migratedending";
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![human("approve", &[]), agent("after", &["approve"])],
        ),
    );
    world
        .run_from(
            &world.project,
            &[
                "start",
                &path,
                "--attach",
                "--envelope-reviewer",
                &old_reviewer,
                "--success-hook",
                &old_success,
                "--failure-hook",
                &old_failure,
                "--hook-timeout",
                "120",
            ],
        )
        .exited(0)
        .out_has("\"settlement\":\"awaiting-planner\"");
    // Paused on a decision with nothing driving it: the run a later adoption takes up.
    world.paused_and_ended(run);
    for retired in [&old_reviewer, &old_success, &old_failure] {
        retire(retired);
    }
    let launched = read(&world.run_file(run, "launch.json"));

    let reviewer_1 = hook_named(&world, "reviewer-1");
    let reviewer_2 = hook_named(&world, "reviewer-2");
    let success_1 = hook_named(&world, "success-1");
    let success_2 = hook_named(&world, "success-2");
    let failure_1 = hook_named(&world, "failure-1");
    let printed = [
        migrate(
            &world,
            run,
            "envelope_reviewer",
            &reviewer_1,
            "review-envelope.sh was retired",
        ),
        migrate(
            &world,
            run,
            "envelope_reviewer",
            &reviewer_2,
            "its replacement moved again",
        ),
        migrate(
            &world,
            run,
            "success_hook",
            &success_1,
            "follow-up.sh was retired",
        ),
        migrate(
            &world,
            run,
            "success_hook",
            &success_2,
            "its replacement moved again",
        ),
        migrate(
            &world,
            run,
            "failure_hook",
            &failure_1,
            "report-failure.sh was retired",
        ),
    ];

    // One record per migration, in order, each naming what was in force before it —
    // the launch's own command first, then the earlier migration's — and its
    // provenance; written by this process, so no driver's envelope carried any.
    let journalled = migrations(&world, run);
    assert_eq!(journalled.len(), 5, "{journalled:?}");
    let froms = [
        &old_reviewer,
        &reviewer_1,
        &old_success,
        &success_1,
        &old_failure,
    ];
    for ((record, from), printed) in journalled.iter().zip(froms).zip(&printed) {
        assert_eq!(record["from"], json!(from), "{record}");
        assert_eq!(record["author"], json!("planner"), "{record}");
        assert_eq!(record["provenance"], json!("manager"), "{record}");
        assert!(
            record["at"].as_str().is_some_and(|at| !at.is_empty()),
            "{record}"
        );
        assert!(record.get("envelope").is_none(), "{record}");
        assert_eq!(
            record, printed,
            "the verb printed another record than it appended"
        );
    }
    unchanged(&world, run, &launched, "five migrations");

    // `status` names the second command of each hook migrated twice.
    world
        .run(&["status", run])
        .exited(0)
        .out_has(&format!("hook envelope_reviewer: {reviewer_2}"))
        .out_has(&format!("hook success_hook: {success_2}"))
        .out_has(&format!("hook failure_hook: {failure_1}"))
        .out_lacks(&format!("{reviewer_1} "))
        .out_lacks(&format!("{success_1} "));

    // A reply the run reviews: the second reviewer, and nothing retired.
    world.script("doomed.fail", "1");
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 4, "commands": [{"op": "add", "node": agent("doomed", &[])}]})
                .to_string(),
        )
        .exited(0);
    assert_eq!(invoked(&world), ["reviewer-2"]);
    unchanged(&world, run, &launched, "a reply");

    // An adoption by a fresh driver, which replays the journal — the reply was reviewed
    // as it was taken, so nothing reviews it again — and ends the run failed: the
    // migrated failure hook fires.
    world.run(&["attest", run, "approve"]).exited(0);
    let before = invoked(&world).len();
    world.run(&["adopt", run]).settled();
    assert_eq!(invoked_since(&world, before), ["failure-1"]);
    let hooks = ["envelope_reviewer", "success_hook", "failure_hook"];
    kept_across_adoption(&world, run, &launched, &hooks);
    let adopted = read(&world.run_file(run, "launch.json"));

    // A retry reviewed again, and an adoption that carries the run to complete: the
    // second success hook fires.
    let before = invoked(&world).len();
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 4, "commands": [
                {"op": "retry", "id": "doomed", "node": agent("doomed-2", &[])}
            ]})
            .to_string(),
        )
        .exited(0);
    assert_eq!(invoked_since(&world, before), ["reviewer-2"]);
    unchanged(&world, run, &adopted, "a retry's reply");
    world
        .run(&["adopt", run])
        .exited(0)
        .out_has("\"settlement\":\"complete\"");
    let ended = invoked_since(&world, before);
    assert_eq!(
        ended.last().map(String::as_str),
        Some("success-2"),
        "{ended:?}"
    );
    assert!(
        ended
            .iter()
            .all(|name| name == "reviewer-2" || name == "success-2"),
        "{ended:?}"
    );
    let all = invoked(&world);
    for never in [
        "old-reviewer",
        "old-success",
        "old-failure",
        "reviewer-1",
        "success-1",
    ] {
        assert!(
            !all.contains(&never.to_owned()),
            "{never} was invoked after it stopped being in force: {all:?}"
        );
    }

    // The second adoption, carrying the run to its end, recorded its own driver on
    // the record and left every other field as the run was launched with.
    kept_across_adoption(&world, run, &launched, &hooks);
    let record = world.run_json(run, "launch.json");
    assert_eq!(record["envelope_reviewer"], json!(old_reviewer));
    assert_eq!(record["success_hook"], json!(old_success));
    assert_eq!(record["failure_hook"], json!(old_failure));
    world
        .run(&["status", run])
        .exited(0)
        .out_has(&format!("hook success_hook: {success_2}"));
}

/// The dispatch and live-edit hooks of a run being driven: a node validator, a
/// dispatch-env hook and a plan-edit hook, all retired, migrated through the driver's
/// own command queue. A migration racing an ordinary edit leaves both records once and
/// whole; and after a fresh driver replays the journal, the next edit and the next
/// dispatches run the latest replacement of each, and never a retired command.
#[test]
fn a_driven_runs_dispatch_and_edit_hooks_are_replaced_through_its_driver_and_survive_a_fresh_one() {
    // A launch naming a dispatch-env hook reads every config its node-scope graph
    // names, and the shipped graph names configs it does not ship: this world's own
    // graph is launched, with a real worker config beside it.
    let world = World::new("hook-migrate-driven");
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml");
    let world = world.with_env("ONEPIPELINE_NODE_GRAPH", &graph.to_string_lossy());
    let old_validator = hook_named(&world, "old-validator");
    let old_env = hook_named(&world, "old-env");
    let old_plan_edit = hook_named(&world, "old-plan-edit");
    let path = world.plan(
        "migrateddriven",
        &plan_of(
            "migrateddriven",
            vec![human("gate", &[]), agent("work", &["gate"])],
        ),
    );
    // Launched from the project, as a host launches, so its dispatches find the
    // graphs the project carries.
    let started = world.run_from(
        &world.project,
        &[
            "start",
            &path,
            "--detach",
            "--node-validator",
            &old_validator,
            "--dispatch-env-hook",
            &old_env,
            "--plan-edit-hook",
            &old_plan_edit,
        ],
    );
    started.exited(0);
    let run = started.json()["run_id"]
        .as_str()
        .expect("a detached launch names its run")
        .to_owned();
    let run = run.as_str();
    // The paused run's driver waits on its decision, holding the run.
    world.waiting_driver(run);
    for retired in [&old_validator, &old_env, &old_plan_edit] {
        retire(retired);
    }
    let launched = read(&world.run_file(run, "launch.json"));

    let validator = hook_named(&world, "validator-1");
    let env_1 = hook_named(&world, "env-1");
    let env_2 = hook_named(&world, "env-2");
    let plan_edit = hook_named(&world, "plan-edit-1");
    // Each through the driver: the record it printed names the envelope that carried it.
    for (hook, to) in [
        ("node_validator", &validator),
        ("dispatch_env_hook", &env_1),
        ("plan_edit_hook", &plan_edit),
    ] {
        let record = migrate(&world, run, hook, to, "the host retired it");
        assert!(record["envelope"].as_u64().is_some(), "{record}");
    }

    // A migration and an ordinary edit, at once, to the same driven run.
    let edit = envelope_file(
        &world,
        "add-extra",
        json!([{"op": "add", "node": agent("extra", &["gate"])}]),
    );
    let spawn = |args: &[&str]| {
        world
            .cmd(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary starts")
    };
    let replying = spawn(&["reply", run, &edit]);
    let migrating = spawn(&[
        "hook",
        "migrate",
        run,
        "--hook",
        "dispatch_env_hook",
        "--to",
        &env_2,
        "--reason",
        "its replacement moved again",
    ]);
    for (what, child) in [("reply", replying), ("hook migrate", migrating)] {
        let output = child.wait_with_output().expect("it ran");
        assert!(
            output.status.success(),
            "{what} failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let lines = journal_lines(&world, run);
    let raced: Vec<&Value> = lines
        .iter()
        .filter(|event| event["kind"] == "hook-migrated" && event["payload"]["to"] == json!(env_2))
        .collect();
    assert_eq!(raced.len(), 1, "the raced migration: {raced:?}");
    assert_eq!(raced[0]["payload"]["from"], json!(env_1));
    let added: Vec<&Value> = lines
        .iter()
        .filter(|event| {
            event["kind"] == "edit-committed"
                && event["payload"]["command"]["node"]["id"] == "extra"
        })
        .collect();
    assert_eq!(added.len(), 1, "the raced edit: {added:?}");
    unchanged(&world, run, &launched, "a migration racing a reply");
    let journalled = migrations(&world, run);
    assert_eq!(journalled.len(), 4, "{journalled:?}");
    for record in &journalled {
        assert!(record["envelope"].as_u64().is_some(), "{record}");
        assert_eq!(record["provenance"], json!("manager"), "{record}");
    }
    // The edit carried task prose, so the replacement validator and plan-edit hook
    // judged it, and nothing retired was reached for.
    let judged = invoked(&world);
    assert!(judged.contains(&"validator-1".to_owned()), "{judged:?}");
    assert!(judged.contains(&"plan-edit-1".to_owned()), "{judged:?}");

    // A fresh driver: the waiting one ends, as a crash would, and an adoption replays
    // the journal. The next live edit and every dispatch after it run the latest
    // replacement of each hook.
    world.paused_and_ended(run);
    let before = invoked(&world).len();
    world.run(&["adopt", run, "--detach"]).exited(0);
    world.waiting_driver(run);
    kept_across_adoption(
        &world,
        run,
        &launched,
        &["node_validator", "dispatch_env_hook", "plan_edit_hook"],
    );
    let adopted = read(&world.run_file(run, "launch.json"));
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 4, "commands": [{"op": "add", "node": agent("late", &["gate"])}]})
                .to_string(),
        )
        .exited(0);
    let edited = invoked_since(&world, before);
    assert!(edited.contains(&"validator-1".to_owned()), "{edited:?}");
    assert!(edited.contains(&"plan-edit-1".to_owned()), "{edited:?}");
    unchanged(&world, run, &adopted, "a reply to the adopted run");
    world.run(&["attest", run, "gate"]).exited(0);
    assert_eq!(world.until_continued(run), "complete", "{}", world.dump());
    unchanged(&world, run, &adopted, "the run's end");
    let after = invoked_since(&world, before);
    assert_eq!(
        after.iter().filter(|name| *name == "env-2").count(),
        3,
        "one dispatch-env per dispatch of work, extra and late: {after:?}"
    );

    let all = invoked(&world);
    for never in ["old-validator", "old-env", "old-plan-edit", "env-1"] {
        assert!(
            !all.contains(&never.to_owned()),
            "{never} was invoked after it stopped being in force: {all:?}"
        );
    }
}

/// A migration the run cannot take is refused with the problem named, and the run's
/// journal is unchanged: an unknown run, a hook the launch did not record, a
/// replacement that is not an executable, and a blank reason.
#[test]
fn a_migration_naming_what_the_run_cannot_take_is_refused_and_appends_nothing() {
    let world = World::new("hook-migrate-refused");
    let success = hook_named(&world, "launched-success");
    let replacement = hook_named(&world, "replacement");
    let path = world.plan(
        "migraterefused",
        &plan_of("migraterefused", vec![human("approve", &[])]),
    );
    let run = world.start_paused(&[&path, "--success-hook", &success]);
    let run = run.as_str();
    world.paused_and_ended(run);
    let journal = world.run_file(run, "events.jsonl");
    let before = read(&journal);

    let refused = |args: &[&str], named: &str| {
        let mut argv = vec!["hook", "migrate"];
        argv.extend_from_slice(args);
        let answer = world.run(&argv);
        assert_ne!(answer.code, 0, "{argv:?} was not refused");
        answer.err_has(named);
        assert_eq!(read(&journal), before, "{argv:?} wrote to the journal");
    };
    refused(
        &[
            "nosuchrun",
            "--hook",
            "success_hook",
            "--to",
            &replacement,
            "--reason",
            "r",
        ],
        "nosuchrun",
    );
    refused(
        &[
            run,
            "--hook",
            "failure_hook",
            "--to",
            &replacement,
            "--reason",
            "r",
        ],
        "was not launched with a failure_hook",
    );
    let missing = world
        .root
        .join("no-such-hook")
        .to_string_lossy()
        .into_owned();
    refused(
        &[
            run,
            "--hook",
            "success_hook",
            "--to",
            &missing,
            "--reason",
            "r",
        ],
        "is not an executable",
    );
    #[cfg(unix)]
    {
        let plain = world.root.join("plain-file");
        std::fs::write(&plain, "not a program").expect("a file");
        let plain = plain.to_string_lossy().into_owned();
        refused(
            &[
                run,
                "--hook",
                "success_hook",
                "--to",
                &plain,
                "--reason",
                "r",
            ],
            "is not executable",
        );
    }
    refused(
        &[
            run,
            "--hook",
            "success_hook",
            "--to",
            &replacement,
            "--reason",
            "  ",
        ],
        "--reason is blank",
    );
    let answer = world.run(&[
        "hook",
        "migrate",
        run,
        "--hook",
        "success_hook",
        "--to",
        &replacement,
        "--reason",
        "r",
    ]);
    answer.exited(0);
    assert_eq!(migrations(&world, run).len(), 1);
    // A refusal exits as every refused invocation does.
    world
        .run(&[
            "hook",
            "migrate",
            run,
            "--hook",
            "failure_hook",
            "--to",
            &replacement,
            "--reason",
            "r",
        ])
        .exited(REFUSED);
}
