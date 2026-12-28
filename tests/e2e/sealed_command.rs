//! The host's `sealed_export_command`: the engine runs it before every preparation of a
//! sealed branch's export, and prepares nothing where it does not exit 0.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{
    check_calls, complete_newest_item, git, nothing_crossed, one_text_free_item, outcome,
    run_sealed, sealed, sealed_items, sealed_world, settled_times, CANARY, COMMIT, DOMAIN,
};
use crate::harness::{double, end_driver, plan_of, World};

/// What the command commits in the canary's place.
const REFRESHED: &str = "refreshed";

/// The variables a sealed dispatch and the command must both be told, alike.
const SHARED: [&str; 6] = [
    "ONEHARNESS_DOMAIN",
    "_ONEHARNESS_DOMAIN_LIVE",
    "ONEHARNESS_DOMAIN_FILES",
    "ONEPIPELINE_SEALED_CONFIG",
    "ONEPIPELINE_RUN_ID",
    "ONEPIPELINE_NODE_ID",
];

/// The command: it records each run of it under `<root>/commands/`, and, unless told to
/// `keep`, commits the worktree with every canary replaced; told to `ask`, it runs a sealed
/// session of its own through the released oneharness CLI. What it prints is what no record
/// outside the domain may hold.
const COMMAND: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
root, mode = sys.argv[1], sys.argv[2]
def git(*args):
    return subprocess.run(["git", "-c", "user.name=host", "-c", "user.email=host@example.invalid", *args], check=True, capture_output=True, text=True).stdout
runs = os.path.join(root, "commands")
os.makedirs(runs, exist_ok=True)
stale = [name for name in git("ls-files", "--cached", "--others", "--exclude-standard").splitlines() if "CANARY" in open(name).read()]
record = {
    "mode": mode,
    "cwd": os.getcwd(),
    "env": dict(os.environ),
    "checks": len(os.listdir(os.path.join(root, "checks"))),
    "uncommitted": git("status", "--porcelain").splitlines(),
    "stale": stale,
}
with open(os.path.join(runs, "run-%d.json" % len(os.listdir(runs))), "w") as out:
    json.dump(record, out)
print("CANARY-7f3a9c")
print("CANARY-7f3a9c", file=sys.stderr)
if mode == "ask":
    subprocess.run([sys.argv[3], "run", "--config", os.environ["ONEPIPELINE_SEALED_CONFIG"], "--prompt", "Which values are stale?"], check=True, capture_output=True)
if mode == "refresh":
    for name in stale:
        text = open(name).read().replace("CANARY-7f3a9c", "refreshed")
        open(name, "w").write(text)
    git("add", "-A")
    git("commit", "-qm", "refresh")
"#;

/// Write `sealed_export_command: <setting>` into the host-local configuration, beside the
/// human items a held branch waits on.
fn host_names(world: &World, setting: &Value) {
    std::fs::write(
        world.root.join("xdg/onepipeline/config.yaml"),
        json!({"human_items": {"enabled": true}, "sealed_export_command": setting}).to_string(),
    )
    .expect("the host's configuration");
}

/// Name [`COMMAND`] in `mode` as the host's.
fn command_in(world: &World, mode: &str) {
    let script = world.root.join("refresh.py");
    onepipeline_testfakes::executable(&script, COMMAND);
    host_names(
        world,
        &json!({"command": [script, world.root, mode, double("oneharness-cli")]}),
    );
}

/// Every recorded run of [`COMMAND`], in order.
fn command_runs(world: &World) -> Vec<Value> {
    (0..)
        .map(|n| world.root.join(format!("commands/run-{n}.json")))
        .map_while(|path| std::fs::read_to_string(path).ok())
        .map(|text| serde_json::from_str(&text).expect("a run's record"))
        .collect()
}

/// The origin's `main` is one commit on `base`, its `work.md` holding `text`.
fn published(world: &World, base: &str, text: &str) {
    let origin = world.root.join("origin.git");
    assert_eq!(
        git(world, &origin, &["log", "--format=%P %s", "-1", "main"]).trim(),
        format!("{base} feat: ship vaulted")
    );
    assert_eq!(
        git(world, &origin, &["show", "main:work.md"]).trim(),
        text,
        "{}",
        world.dump()
    );
}

/// The commit the origin's `main` stands at.
fn main_of(world: &World) -> String {
    let origin = world.root.join("origin.git");
    git(world, &origin, &["rev-parse", "main"])
        .trim()
        .to_owned()
}

/// The `held_by` of node `vaulted`'s newest settlement.
fn held_by(world: &World, run: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .last()
        .map(|event| event["payload"]["held_by"].clone())
        .unwrap_or_default()
}

/// The command that wrote its pid to `pid` is no longer running.
fn assert_stopped(world: &World, pid: &Path) {
    let ran = std::fs::read_to_string(pid).expect("the command ran");
    let listed = std::process::Command::new("ps")
        .args(["-o", "pid=", "-p", ran.trim()])
        .output()
        .expect("ps runs");
    assert!(
        listed.stdout.is_empty(),
        "the command {ran} is still running: {}",
        world.dump()
    );
}

/// The command runs before the branch is prepared — the work still uncommitted, no check
/// yet asked — in the worktree the worker had and with the domain environment its dispatch
/// had. What it commits is what the check reads and what is published, and nothing it
/// prints leaves the domain.
#[test]
fn the_command_refreshes_the_branch_its_checks_read_and_its_export_publishes() {
    let run = "sealed-command";
    let world = sealed_world(run);
    command_in(&world, "refresh");
    let worker = world.root.join("worker");
    let base = run_sealed(
        &world,
        run,
        &format!(
            "printf 'id {CANARY}\\n' > work.md && pwd > '{at}.cwd' && env > '{at}.env'",
            at = worker.display()
        ),
    );
    assert_eq!(outcome(&world, run), json!("merged"), "{}", world.dump());

    let runs = command_runs(&world);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let ran = &runs[0];
    assert_eq!(ran["checks"], 0, "a check was asked before the command ran");
    assert_eq!(ran["uncommitted"], json!(["?? work.md"]));
    let told = |file: &str| {
        std::fs::read_to_string(worker.with_extension(file)).expect("the worker's record")
    };
    let cwd = ran["cwd"].as_str().expect("a working directory");
    assert_eq!(cwd, told("cwd").trim(), "not the session worktree");
    let live = ran["env"]["_ONEHARNESS_DOMAIN_LIVE"]
        .as_str()
        .expect("the live area");
    assert!(Path::new(cwd).starts_with(live), "{cwd} is not in {live}");
    assert_eq!(ran["env"]["ONEHARNESS_DOMAIN"], DOMAIN);
    let dispatched = told("env");
    for name in SHARED {
        let value = ran["env"][name].as_str().unwrap_or_default();
        assert!(
            dispatched
                .lines()
                .any(|line| line == format!("{name}={value}")),
            "the dispatch's {name} is not the command's {value:?}: {dispatched}"
        );
    }
    assert!(ran["env"].get("ONEPIPELINE_RELAY_SPOOL").is_none());

    let calls = check_calls(&world);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let diff = calls[0]["content"]["diff"].as_str().expect("a diff");
    assert!(diff.contains(&format!("+id {REFRESHED}")), "{diff}");
    assert!(!diff.contains(CANARY), "{diff}");
    published(&world, &base, &format!("id {REFRESHED}"));
    assert_eq!(
        super::holding(&world.runs, CANARY),
        Vec::<PathBuf>::new(),
        "what the command printed left the domain"
    );
}

/// The command runs again before the re-screen a changed candidate makes, before the
/// re-export a completed item makes, and before one an adopting driver makes, which it
/// repairs: the held branch is published refreshed. The sealed sessions the command ran are
/// among those each later export says its content came from.
#[test]
fn the_command_runs_before_a_rescreen_a_re_export_and_one_adopt_resumes() {
    let run = "sealed-command-again";
    let world = sealed_world(run);
    command_in(&world, "ask");
    std::fs::write(world.root.join("check.late"), format!("late {CANARY}\n"))
        .expect("the first check changes the worktree");
    let base = run_sealed(&world, run, "printf 'public\\n' > work.md");
    let checks = |world: &World| -> Vec<Value> {
        command_runs(world)
            .iter()
            .map(|run| run["checks"].clone())
            .collect()
    };
    assert_eq!(outcome(&world, run), json!("export-held"));
    assert_eq!(held_by(&world, run), json!([{"check": "other"}]));
    assert_eq!(checks(&world), [0, 1], "one run before each screening");

    command_in(&world, "keep");
    complete_newest_item(&world);
    settled_times(&world, run, 2);
    assert_eq!(outcome(&world, run), json!("export-held"));
    assert_eq!(checks(&world), [0, 1, 2]);
    let sessions: Vec<BTreeSet<String>> = check_calls(&world)
        .iter()
        .map(|call| serde_json::from_value(call["history_ids"].clone()).expect("history ids"))
        .collect();
    // The worker's and the first run's, the second run's beside them, then the same again.
    assert_eq!(sessions[0].len(), 2, "{sessions:?}");
    assert_eq!(sessions[1].len(), 3, "{sessions:?}");
    assert!(sessions[0].is_subset(&sessions[1]), "{sessions:?}");
    assert_eq!(sessions[2], sessions[1], "the re-export lost a session");

    // The driver dies, as with its host: a `stop` would dismiss the item instead.
    world.waiting_driver(run);
    end_driver(&world, run);
    complete_newest_item(&world);
    command_in(&world, "refresh");
    assert_eq!(checks(&world).len(), 3, "a run nothing drives exported");
    world.run_on_agentgraph(&["adopt", run]).exited(0);
    assert_eq!(outcome(&world, run), json!("merged"), "{}", world.dump());
    let runs = command_runs(&world);
    assert_eq!(checks(&world), [0, 1, 2, 3]);
    assert_eq!(runs[3]["stale"], json!(["late.md"]));
    assert_ne!(
        runs[3]["cwd"], runs[0]["cwd"],
        "a re-export has a live area of its own"
    );
    published(&world, &base, "public");
    let origin = world.root.join("origin.git");
    assert_eq!(
        git(&world, &origin, &["show", "main:late.md"]).trim(),
        format!("late {REFRESHED}")
    );
}

/// A command that fails, outlives its timeout, cannot start or is misconfigured each holds
/// the branch, naming the command, with no check asked and nothing exported. The work
/// survives each: once the command succeeds, completing the item publishes it.
#[test]
fn a_command_that_does_not_succeed_holds_the_branch_and_is_named() {
    let run = "sealed-command-held";
    let world = sealed_world(run);
    // The repository's own file names this one, a path beside it, and the host's names none.
    let launched = world.root.join("launched");
    let repository = launched.join(".onepipeline");
    std::fs::create_dir_all(&repository).expect("the repository's configuration directory");
    std::fs::write(
        repository.join("config.yaml"),
        "sealed_export_command:\n  command: [./fails.sh, '3']\n",
    )
    .expect("the repository's configuration");
    onepipeline_testfakes::executable(&launched.join("fails.sh"), "#!/bin/sh\nexit \"$1\"\n");
    // Stopped, it leaves the lock a `git` ended with it would.
    let hangs = "touch \"$(git rev-parse --git-path index.lock)\"; echo $$ > \"$0\"; sleep 600";
    let pid = world.root.join("hangs.pid");

    world.script(
        "harness.shell",
        &format!("printf 'id {CANARY}\\n' > work.md"),
    );
    let base = main_of(&world);
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let started = world
        .agentgraph_cmd(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .current_dir(&launched)
        .status()
        .expect("the binary runs");
    assert!(started.success(), "{}", world.dump());
    let mut holds = 0;
    let mut held = |ending: &str| {
        holds += 1;
        settled_times(&world, run, holds);
        assert_eq!(outcome(&world, run), json!("export-held"), "{ending}");
        let named = json!([{"check": "sealed-export-command", "ending": ending}]);
        assert_eq!(held_by(&world, run), named, "{}", world.dump());
        let record = world.run_json(run, "sealed/vaulted.held.json");
        assert_eq!(record["held_by"], named);
        let items = sealed_items(&world);
        assert_eq!(items.len(), holds, "{ending}: {items:?}");
        let body = items[holds - 1]["item"]["body"].as_str().expect("a body");
        assert!(
            body.contains(&format!(
                "\nheld by: sealed-export-command; ending: {ending}\n"
            )),
            "{body}"
        );
        assert_eq!(check_calls(&world), Vec::<Value>::new(), "{ending}");
        nothing_crossed(&world, &base);
    };
    held("failed");
    one_text_free_item(&world, "branch", "task", "fail");
    for (ending, setting) in [
        (
            "timed-out",
            json!({"command": ["sh", "-c", hangs, pid], "timeout_seconds": 1}),
        ),
        (
            "not-started",
            json!({"command": [world.root.join("missing")]}),
        ),
        (
            "misconfigured",
            json!({"command": ["true"], "timeout_seconds": 0}),
        ),
    ] {
        host_names(&world, &setting);
        complete_newest_item(&world);
        held(ending);
    }
    assert_stopped(&world, &pid);

    command_in(&world, "refresh");
    complete_newest_item(&world);
    world.until("the repaired branch to publish", |world| {
        outcome(world, run) == json!("merged")
    });
    published(&world, &base, &format!("id {REFRESHED}"));
}

/// A host configuration that cannot be read holds the branch, since it may name a command.
/// No item can be raised without one, so the branch is exported again once it reads.
#[test]
fn an_unreadable_host_configuration_holds_the_branch_until_it_reads() {
    let run = "sealed-command-unread";
    let world = sealed_world(run);
    world.script(
        "harness.shell",
        &format!("printf 'id {CANARY}\\n' > work.md"),
    );
    let base = main_of(&world);
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .agentgraph_cmd(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .env("ONEPIPELINE_CONFIG", world.root.join("missing.yaml"))
        .status()
        .expect("the binary runs");
    assert_eq!(outcome(&world, run), json!("export-held"));
    assert_eq!(
        held_by(&world, run),
        json!([{"check": "sealed-export-command", "ending": "misconfigured"}])
    );
    assert_eq!(check_calls(&world), Vec::<Value>::new());
    nothing_crossed(&world, &base);

    // The driver left waiting was told to read the missing file; the adopting one is not.
    world.waiting_driver(run);
    end_driver(&world, run);
    command_in(&world, "refresh");
    world.run_on_agentgraph(&["adopt", run]).exited(0);
    assert_eq!(outcome(&world, run), json!("merged"), "{}", world.dump());
    assert_eq!(command_runs(&world).len(), 1);
    published(&world, &base, &format!("id {REFRESHED}"));
}

/// Cancelling a node stops the command it is running, and nothing is exported.
#[test]
fn a_node_cancelled_while_its_command_runs_exports_nothing() {
    let run = "sealed-command-cancelled";
    let world = sealed_world(run);
    let pid = world.root.join("hangs.pid");
    host_names(
        &world,
        &json!({"command": ["sh", "-c", "echo $$ > \"$0\"; exec sleep 600", pid]}),
    );
    world.script("harness.work", "public work");
    let base = main_of(&world);
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
    world.until("the command to run", |_| {
        std::fs::read_to_string(&pid).is_ok_and(|text| text.ends_with('\n'))
    });
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [{"op": "cancel", "id": "vaulted"}]}).to_string(),
        )
        .exited(0);
    settled_times(&world, run, 1);
    let settled = world.events_of(run, "node-settled");
    assert_eq!(settled[0]["payload"]["status"], "cancelled", "{settled:?}");
    assert_stopped(&world, &pid);
    assert_eq!(check_calls(&world), Vec::<Value>::new());
    nothing_crossed(&world, &base);
}

/// With no command named, a branch is prepared and checked as it always was: one check of
/// the work as the worker left it, its commits squashed, published on a pass and held by the
/// check on a failure. A command the host names afterwards repairs the run already holding.
#[test]
fn with_no_command_named_the_branch_is_prepared_and_checked_as_before() {
    let run = "sealed-command-none";
    let world = sealed_world(run);
    let base = run_sealed(
        &world,
        run,
        &format!(
            "printf 'one\\n' > work.md && git add work.md && {COMMIT} -m one && \
             printf 'two\\n' > work.md"
        ),
    );
    assert_eq!(outcome(&world, run), json!("merged"), "{}", world.dump());
    let calls = check_calls(&world);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let content = &calls[0]["content"];
    assert_eq!(content["title"], "feat: ship vaulted");
    assert_eq!(content["paths"], json!(["work.md"]));
    assert_eq!(content["base"]["commit"], json!(base));
    assert!(content["diff"]
        .as_str()
        .is_some_and(|diff| diff.contains("+two") && !diff.contains("one")));
    assert_eq!(
        calls[0]["history_ids"].as_array().map(Vec::len),
        Some(1),
        "{calls:?}"
    );
    published(&world, &base, "two");

    let run = "sealed-command-later";
    let world = sealed_world(run);
    let base = run_sealed(&world, run, &format!("printf 'id {CANARY}\\n' > work.md"));
    assert_eq!(outcome(&world, run), json!("export-held"));
    assert_eq!(held_by(&world, run), json!([{"check": "other"}]));
    assert_eq!(check_calls(&world).len(), 1);
    nothing_crossed(&world, &base);
    command_in(&world, "refresh");
    complete_newest_item(&world);
    world.until("the held branch to publish", |world| {
        outcome(world, run) == json!("merged")
    });
    assert_eq!(command_runs(&world).len(), 1);
    published(&world, &base, &format!("id {REFRESHED}"));
}
