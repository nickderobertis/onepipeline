//! This build beside the release a host was running when it was made: a driver lives for days,
//! so each is driven by the other's `reply`, and both read and write one human-item store.
//!
//! The release is the one npm serves, installed as a host installs it, and every command of its
//! here is its own binary's — its driver included.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use onepipeline_testfakes::profile::process::Command;
use serde_json::{json, Value};

use crate::harness::{agent, binary, plan_of, Run, World};

/// The release this host ran as a reply first carried what its command read.
const PRECEDING: &str = "0.142.0";

/// The check every edit here names, and the one GitHub requires once it stops requiring it.
const REQUIRED: &str = "test-linux";
const INSTEAD: &str = "build";

/// That release's `onepipeline`, installed from npm once for this build tree and refused
/// unless it reports [`PRECEDING`].
fn preceding() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let package = format!("onepipeline-cli@{PRECEDING}");
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tools")
            .join(format!("onepipeline-npm-{PRECEDING}"));
        let program = dir.join("node_modules/.bin/onepipeline");
        let reports = || {
            let reported = Command::new(&program).arg("--version").output();
            reported.is_ok_and(|said| {
                String::from_utf8_lossy(&said.stdout).trim() == format!("onepipeline {PRECEDING}")
            })
        };
        // Installed apart and moved whole, so a journey beside this one never runs half of it.
        if !reports() {
            let staged = dir.with_extension(format!("staged-{}", std::process::id()));
            std::fs::create_dir_all(&staged).expect("a directory for the release");
            let installed = Command::new("npm")
                .args([
                    "install",
                    "--no-audit",
                    "--no-fund",
                    "--no-save",
                    "--prefix",
                ])
                .arg(&staged)
                .arg(&package)
                .output()
                .unwrap_or_else(|why| {
                    panic!("this journey runs {package} from npm, which could not start: {why}")
                });
            assert!(
                installed.status.success(),
                "npm could not install {package}: {}",
                String::from_utf8_lossy(&installed.stderr)
            );
            // Another journey's may have landed first, which is the same release and may be in
            // use: a move onto it is refused, and this one is not needed.
            let _ = std::fs::rename(&staged, &dir);
            let _ = std::fs::remove_dir_all(&staged);
        }
        assert!(
            reports(),
            "{} is not the {PRECEDING} release; remove {} to install it again",
            program.display(),
            dir.display()
        );
        program
    })
}

fn run_by(world: &World, program: &Path, args: &[&str]) -> Run {
    world.run_on(world.cmd_on(program, args), &args.join(" "))
}

fn reply_by(world: &World, program: &Path, run: &str, command: &Value) -> Run {
    let envelope = json!({"version": 4, "author": "planner", "commands": [command]});
    let command = world.cmd_on(program, &["reply", run]);
    world.run_with_stdin_on(command, &envelope.to_string())
}

/// A parked step in the repository `service`, held to the check `REQUIRED` of its merge path.
fn added(id: &str) -> Value {
    json!({"op": "add", "node": {
        "id": id, "repo": "service", "persona": "engineer", "title": format!("feat: {id}"),
        "parked": true, "task": format!("## What\nDo {id}.\n\n{}", criterion()),
    }})
}

fn criterion() -> String {
    format!(
        "## Acceptance criteria\n\n### Merge-path-verified\n\n- It is done.\n  Check: \
         `tests/step.rs`, run on the merge path by `{REQUIRED}`.\n"
    )
}

fn requires(world: &World, check: &str) {
    world.script("gh.checks", &format!("{check} completed success required"));
}

/// How many times GitHub was asked what a merge into `service` requires, by either release.
fn asked(world: &World) -> usize {
    world
        .invocations()
        .iter()
        .filter(|call| call["tool"] == "gh")
        .filter(|call| {
            let args = call["args"].to_string();
            args.contains("...Required") || args.contains("repos/owner/service/rules/branches/")
        })
        .count()
}

/// A run `driver` drives, whose one dispatched step holds its turn, and a parked step beside it
/// in the repository the edits here name.
fn driven(name: &str, driver: &Path) -> (World, String, u32) {
    let world = World::new(name);
    world.repository("change-auto", &[]);
    requires(&world, REQUIRED);
    world.script("held.wait", "hold");
    let run = "compat";
    let mut parked = agent("parked", &[]);
    parked["repo"] = json!("service");
    parked["title"] = json!("feat: parked");
    parked["parked"] = json!(true);
    let project = world.plan(run, &plan_of(run, vec![agent("held", &[]), parked]));
    let started = run_by(&world, driver, &["start", &project, "--detach"]);
    started.exited(0);
    let launched: Value = serde_json::from_str(started.stdout.trim()).expect("the launch");
    let pid = launched["pid"].as_u64().expect("its driver");
    world.until("the held step to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    (world, run.to_owned(), u32::try_from(pid).expect("a pid"))
}

/// Hold the driver `pid` still, or let it go on.
fn signal(pid: u32, signal: libc::c_int) {
    // SAFETY: the process is the driver this journey launched, which its world still holds.
    let sent = unsafe { libc::kill(i32::try_from(pid).expect("a pid"), signal) };
    assert_eq!(sent, 0, "the driver {pid} could not be signalled");
}

/// A `replier`'s note, amendment and new step are applied by a live driver of `driver`. Where
/// GitHub stops requiring the check between the command's ask and the driver's, a driver that
/// asks for itself refuses the new step.
fn replies_are_judged_by_the_driver(name: &str, replier: &Path, driver: &Path) {
    let (world, run, pid) = driven(name, driver);
    let note = json!({"op": "note", "id": "parked", "addressee": "worker", "text": "Mind it.",
                      "deliver": "next"});
    let amend = json!({"op": "amend", "id": "parked", "text": criterion()
        .replace("## Acceptance criteria\n\n", "")});
    for command in [&note, &amend, &added("taken")] {
        reply_by(&world, replier, &run, command)
            .exited(0)
            .out_has("\"applied\"");
    }
    let committed = world.events_of(&run, "edit-committed").len();
    assert!(committed >= 2, "{}", world.dump());

    signal(pid, libc::SIGSTOP);
    let before = (
        asked(&world),
        world.run_file(&run, "channel/commands.jsonl"),
    );
    let queued = std::fs::read_to_string(&before.1)
        .expect("the queue")
        .lines()
        .count();
    let refused = std::thread::scope(|scope| {
        let reply = scope.spawn(|| reply_by(&world, replier, &run, &added("refused")));
        world.until("the command to ask, and queue its envelope", |_| {
            let queue = std::fs::read_to_string(&before.1).expect("the queue");
            queue.lines().count() > queued
        });
        assert!(asked(&world) > before.0, "the command asked nothing");
        requires(&world, INSTEAD);
        signal(pid, libc::SIGCONT);
        reply.join().expect("the reply ends")
    });
    assert_ne!(refused.code, 0, "{}", refused.stdout);
    let why = format!("names `{REQUIRED}`, which the merge path of `service` does not run");
    assert!(
        format!("{}{}", refused.stdout, refused.stderr).contains(&why),
        "{}\n{}",
        refused.stdout,
        refused.stderr
    );
    run_by(&world, driver, &["stop", &run, "--force"]).exited(0);
}

/// A driver of the release before reads this build's record, whose new field it does not know,
/// and asks GitHub for itself.
#[test]
fn a_live_driver_of_the_preceding_release_applies_this_builds_replies_and_asks_for_itself() {
    replies_are_judged_by_the_driver("compat-old-driver", &binary(), preceding());
}

/// This build's driver reads that release's record, which carries nothing of what its command
/// read, and asks GitHub for itself.
#[test]
fn this_builds_live_driver_applies_the_preceding_releases_replies_and_asks_for_itself() {
    replies_are_judged_by_the_driver("compat-new-driver", preceding(), &binary());
}

fn item(key: &str, kind: &str, expiry: &Value) -> Value {
    let mut item = json!({
        "schema_version": 1, "dedup_key": key, "kind": kind, "title": format!("Decide {key}"),
        "body": "What a person is needed for.", "priority": "medium",
        "owner": {"session": "compat", "run": null, "plan": null},
        "block": {"scope": "nothing"}, "approval": null,
    });
    if !expiry.as_array().expect("conditions").is_empty() {
        item["expiry"] = expiry.clone();
    }
    item
}

/// `writer` raises, answers and checks items; `reader` lists them, answers one and dismisses
/// another; and `writer` reads what that left.
fn one_store(name: &str, writer: &Path, reader: &Path) {
    let world = World::new(name);
    let config = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&config).expect("the settings' directory");
    std::fs::write(
        config.join("config.yaml"),
        "human_items:\n  enabled: true\n",
    )
    .expect("the settings");
    let raise = |key: &str, kind: &str, expiry: Value| {
        let path = world.root.join(format!("{key}.json"));
        std::fs::write(&path, item(key, kind, &expiry).to_string()).expect("an item");
        let args = [
            "human-items",
            "raise",
            "--input",
            path.to_str().expect("a path"),
        ];
        let raised = run_by(&world, writer, &args);
        raised.exited(0);
        let receipt: Value = serde_json::from_str(raised.stdout.trim()).expect("a receipt");
        receipt["item"]["item"]["id"]
            .as_str()
            .expect("an id")
            .to_owned()
    };
    let check = json!([{"when": "check", "command": ["sh", "-c", "echo '{\"expired\": false}'"],
                        "cwd": world.root, "interval_seconds": 86_400}]);
    let answered = raise("answered", "question", json!([]));
    let open = raise("open", "question", json!([]));
    let task = raise("task", "task", json!([]));
    let checked = raise("checked", "question", check);
    run_by(
        &world,
        writer,
        &["human-items", "answer", &answered, "--text", "Yes."],
    )
    .exited(0);
    let shown = |program: &Path, id: &str| -> Value {
        let shown = run_by(&world, program, &["human-items", "show", id, "--json"]);
        shown.exited(0);
        serde_json::from_str(shown.stdout.trim()).expect("an item")
    };
    world.until("the check to have answered", |_| {
        shown(writer, &checked)["checks"][0]["outcome"] == "not-yet"
    });

    let listed = run_by(&world, reader, &["human-items", "list", "--json", "--all"]);
    listed.exited(0);
    let listed: Value = serde_json::from_str(listed.stdout.trim()).expect("a listing");
    let mut ids: Vec<&str> = listed
        .as_array()
        .expect("items")
        .iter()
        .map(|view| view["item"]["id"].as_str().expect("an id"))
        .collect();
    ids.sort_unstable();
    let mut wanted = vec![open.as_str(), &task, &checked];
    wanted.sort_unstable();
    assert_eq!(ids, wanted);
    // The check it ran is the one the other reads, and not one due again.
    assert_eq!(
        shown(reader, &checked)["checks"],
        shown(writer, &checked)["checks"]
    );
    assert_eq!(
        shown(reader, &answered)["item"]["resolution"]["text"],
        "Yes."
    );
    run_by(
        &world,
        reader,
        &["human-items", "answer", &open, "--text", "No."],
    )
    .exited(0);
    run_by(
        &world,
        reader,
        &["human-items", "dismiss", &task, "--reason", "Done."],
    )
    .exited(0);

    for (id, state) in [
        (&answered, "answered"),
        (&open, "answered"),
        (&task, "dismissed"),
        (&checked, "open"),
    ] {
        for program in [writer, reader] {
            assert_eq!(shown(program, id)["item"], shown(writer, id)["item"]);
            assert_eq!(shown(program, id)["item"]["state"], state);
        }
    }
}

/// Each release lists, answers and dismisses what the other raised, answered and checked.
#[test]
fn the_preceding_release_and_this_build_keep_one_item_store() {
    one_store("compat-items-ours", &binary(), preceding());
    one_store("compat-items-theirs", preceding(), &binary());
}
