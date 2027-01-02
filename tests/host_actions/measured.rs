//! What each command asks GitHub, and how long a person waits for it at this host's size.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::generate::DRAFTED;
use crate::host::HostShape;
use crate::profile::{once, read_lossy, tail};
use crate::world::{
    add, asked, ended, feed, plain, while_usable, Facts, Request, World, REPOSITORIES, REQUIRED,
    STEPS,
};

/// How late GitHub answers one read, and one question about eight repositories.
const READ_MS: u64 = 570;
const QUESTION_MS: u64 = 710;

fn write(name: &str, record: &Value) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/budget-records");
    std::fs::create_dir_all(&dir).expect("the records' directory");
    let text = serde_json::to_string_pretty(record).expect("a record");
    std::fs::write(dir.join(name), text).expect("the record");
}

fn note(id: &str) -> Value {
    json!([{"op": "note", "id": id, "addressee": "worker", "text": "Mind the edge.",
            "deliver": "next"}])
}

/// An amendment holding `id` to a check of its merge path.
fn amend(id: &str) -> Value {
    json!([{"op": "amend", "id": id, "text": format!(
        "### Merge-path-verified\n\n- It is done.\n  Check: `tests/step.rs`, run on the merge \
         path by `{REQUIRED}`.\n"
    )}])
}

/// Every request a check, a launch and each reply spend, the command's and its run's driver's
/// together, until the run holds what it asked for: with every visibility kept, and with none.
#[test]
fn counts_the_questions_of_a_check_a_launch_and_a_reply() {
    let mut world = World::small("requests");
    world.plan("acting", true, |_, _| {});
    world.plan("launched", true, |_, _| {});
    let run = world.drive("acting");

    let mut commands = Vec::new();
    for visibility in ["held", "unheld"] {
        let mut spend = |world: &mut World, command: &str, act: &dyn Fn(&mut World, usize)| {
            let requests: Vec<Value> = while_usable(|round| {
                match visibility {
                    "held" => assert!(kept(world), "the last command left every visibility kept"),
                    _ => world.forget_visibility(&run, "acting"),
                }
                let from = world.requests().len();
                act(world, round);
                world.requests()[from..]
                    .iter()
                    .map(|request| json!(format!("{} ({})", request.path, request.asks)))
                    .collect()
            });
            commands.push(json!({
                "command": command, "visibility": visibility, "requests": requests,
            }));
        };
        spend(&mut world, "plan check", &|world, _| {
            world.run(&["plan", "check", "plans:acting"]).ok();
        });
        spend(&mut world, "start --detach", &|world, _| {
            // Over once its driver has dispatched the one step there is to start.
            let launched = world.drive("launched");
            world.forget(&launched);
        });
        // Each is answered by the driver, so its effect is in the run as the command ends.
        spend(&mut world, "reply, a note", &|world, _| {
            world.reply(&run, &note("held")).ok();
        });
        spend(&mut world, "reply, an amendment", &|world, _| {
            world.reply(&run, &amend("step-2")).ok();
        });
        spend(&mut world, "reply, a new node", &|world, round| {
            let node = add(&format!("added-{visibility}-{round}"), 3, REQUIRED);
            world.reply(&run, &json!([node])).ok();
        });
    }
    write(
        "host-action-requests.json",
        &json!({
            "schema_version": 1,
            "workload": {"steps": STEPS, "repositories": REPOSITORIES},
            "commands": commands,
        }),
    );
}

/// Whether what GitHub said of every repository the plan names is still kept.
fn kept(world: &World) -> bool {
    let path = world.root().join("vcs/home/registry.json");
    let registry: Value =
        serde_json::from_slice(&std::fs::read(path).expect("the registry")).expect("JSON");
    (0..REPOSITORIES).all(|repository| {
        let held = &registry["identities"][crate::world::identity(repository)];
        held["visibility"] == "public"
            && held["observed_at"].as_str() > Some("2026-12-02T00:00:00.000Z")
    })
}

/// How many times each command runs, every one of them in the figure.
const TIMES: usize = 10;

/// One invocation of one command, as a person waited for it.
struct Timing<'a> {
    world: &'a World,
    scratch: PathBuf,
    samples: Vec<Value>,
}

impl Timing<'_> {
    /// Run `arguments` once, which must end well, and keep what it cost as `command`.
    fn run(
        &mut self,
        command: &str,
        arguments: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&Value>,
    ) -> Value {
        let input = self.scratch.join("stdin");
        std::fs::write(&input, stdin.map(Value::to_string).unwrap_or_default()).expect("an input");
        let before = self.world.requests().len();
        let mut spelled = self.world.command(arguments);
        spelled.envs(env.iter().copied());
        let cost = once(spelled, Some(&input), &self.scratch).expect("the command is timed");
        let (stdout, stderr) = (
            read_lossy(&self.scratch.join("timed.stdout")),
            read_lossy(&self.scratch.join("timed.stderr")),
        );
        assert_eq!(
            cost.exit_status,
            0,
            "{command}: {} {}",
            tail(&stdout),
            tail(&stderr)
        );
        // A board write a process left running makes beside it is nobody's wait here.
        let asked: Vec<Request> = self.world.requests()[before..]
            .iter()
            .filter(|request| !request.path.starts_with("/board/"))
            .filter(|request| request.arrived < cost.within.1 && request.ended > cost.within.0)
            .cloned()
            .collect();
        let waited = |name: &str| {
            let spans = cost.spans.get("spans").and_then(Value::as_array);
            spans
                .into_iter()
                .flatten()
                .filter(|span| {
                    span["name"]
                        .as_str()
                        .is_some_and(|said| said.starts_with(name))
                })
                .filter_map(|span| span["wall_ms"].as_f64())
                .sum::<f64>()
                / 1e3
        };
        let (github, locks, driver) = (
            together(&asked, cost.within),
            waited("wait:lock:"),
            waited("wait:driver"),
        );
        self.samples.push(json!({
            "command": command, "wall_seconds": cost.wall_seconds, "requests": asked.len(),
            "github_seconds": github, "lock_seconds": locks, "driver_seconds": driver,
            "local_seconds": (cost.wall_seconds - github - locks - driver).max(0.0),
            "cpu_seconds": cost.cpu_seconds, "peak_rss_bytes": cost.peak_rss_bytes,
            "read_bytes": cost.read_bytes, "load": load(), "spans": spent(&cost.spans),
        }));
        serde_json::from_str(stdout.trim()).unwrap_or_default()
    }
}

/// Each span's own milliseconds, for a person asking where a slow invocation went.
fn spent(spans: &serde_json::Map<String, Value>) -> Value {
    let spans = spans.get("spans").and_then(Value::as_array);
    let own = spans.into_iter().flatten().filter_map(|span| {
        let own = span["self_wall_ms"].as_f64().filter(|own| *own >= 1.0)?;
        Some((span["name"].as_str()?.to_owned(), json!(own.round())))
    });
    Value::Object(own.collect())
}

/// The part of `within` in which at least one of `asked` was waited for.
fn together(asked: &[Request], within: (f64, f64)) -> f64 {
    let mut spans: Vec<(f64, f64)> = asked
        .iter()
        .map(|request| (request.arrived.max(within.0), request.ended.min(within.1)))
        .collect();
    spans.sort_by(|a, b| a.partial_cmp(b).expect("moments"));
    let (mut total, mut until) = (0.0, f64::MIN);
    for (from, to) in spans {
        total += (to - from.max(until)).max(0.0);
        until = until.max(to);
    }
    total
}

fn load() -> f64 {
    let text = read_lossy(Path::new("/proc/loadavg"));
    let first = text.split_whitespace().next().expect("a load");
    first.parse().expect("a number")
}

/// Ten of each command a person waits for, at this host's size, none left out and none tried
/// again: the items' while a check, a recovery pass and a slow approval are due or under way,
/// and the replies to a driver of a long run that has asked GitHub nothing for over a minute.
#[test]
fn timed_host_actions() {
    let programs = std::env::var_os("HOST_ACTIONS_PROGRAMS")
        .expect("HOST_ACTIONS_PROGRAMS names the release build's directory");
    let shape = HostShape {
        runs: 1_000,
        journal_bytes: 500_000_000,
        repositories: 20,
        sessions: 6_000,
        undecided_branches: 45,
        queued_notes: 77,
        human_items: 105,
        settled_history_bytes: 0,
        own_sessions: 0,
        seed: crate::host::seed(),
        every_state: false,
        unrelated: 1,
        idle_bytes: 160_000_000,
    };
    let mut world = World::of("timed", &shape, Path::new(&programs));
    world.github(
        &Facts::plain()
            .with("read_ms", json!(READ_MS))
            .with("question_ms", json!(QUESTION_MS)),
    );
    world.plan("acting", false, |_, _| {});
    world.plan("launched", true, |_, _| {});
    let scratch = world.root().join("timing");
    std::fs::create_dir_all(&scratch).expect("a scratch directory");

    let mut samples = people(&world, &scratch);
    samples.extend(plans(&mut world, &scratch));
    let (replies, standing) = replies(&mut world, &scratch);
    samples.extend(replies);

    write(
        "host-actions.json",
        &json!({
            "schema_version": 1,
            "host": read_lossy(Path::new("/proc/sys/kernel/hostname")).trim(),
            "workload": {
                "runs": shape.runs, "journal_bytes": world.host.journal_bytes,
                "sessions": shape.sessions, "repositories": shape.repositories,
                "undecided_branches": shape.undecided_branches, "open_items": shape.human_items,
                "steps": STEPS, "plan_repositories": REPOSITORIES, "read_ms": READ_MS,
                "question_ms": QUESTION_MS, "times": TIMES, "driver": standing,
            },
            "samples": samples,
        }),
    );
}

/// An item whose check takes a second and has never run, so the next read owes it a run.
fn unchecked(world: &World, round: usize) {
    let mut slow = asked(&format!("checked-{round}"), "question");
    slow["expiry"] = json!([{
        "when": "check", "command": ["sh", "-c", "sleep 1; echo '{\"expired\": false}'"],
        "cwd": world.root(), "interval_seconds": 86_400, "timeout_seconds": 60,
    }]);
    world.raise(&slow);
}

/// `raise`, `answer` and `report`, each started while another session's approval is with the
/// board, over an item whose check is due and takes a second, and tasks the board is owed.
fn people(world: &World, scratch: &Path) -> Vec<Value> {
    std::fs::write(world.root().join("authority.takes"), "4.5").expect("a slow authority");
    let questions: Vec<String> = (0..TIMES)
        .map(|round| world.raise(&asked(&format!("question-{round}"), "question")))
        .collect();
    let designs: Vec<String> = (0..TIMES)
        .map(|round| world.design(&format!("design-{round}")))
        .collect();
    // The first read of a host folds every run it has never read, as no later one does.
    world.run(&["human-items", "report"]).ok();

    let due = [("ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS", "0.001")];
    let mut timing = Timing {
        world,
        scratch: scratch.into(),
        samples: Vec::new(),
    };
    let from = world.finishing();
    for (round, (question, design)) in questions.iter().zip(&designs).enumerate() {
        unchecked(world, round);
        let asking = world.root().join("authority.asked");
        let approving = std::thread::scope(|scope| {
            // It ends no sooner than what it is beside, however long that takes.
            let held = world.hold_approvals();
            let approval =
                scope.spawn(|| feed(world.command(&["human-items", "complete", design]), None));
            world.until("the board to be asked for the approval", || asking.exists());
            let task = asked(&format!("raised-{round}"), "task");
            timing.run(
                "raise",
                &["human-items", "raise", "--input", "-"],
                &due,
                Some(&task),
            );
            let answer = ["human-items", "answer", question, "--choice", "yes"];
            timing.run("answer", &answer, &due, None);
            timing.run("report", &["human-items", "report"], &due, None);
            assert!(
                !approval.is_finished(),
                "the approval ended before what it was beside"
            );
            drop(held);
            approval.join().expect("the approval ends")
        });
        assert!(
            approving.status.success(),
            "{}",
            read_lossy(&scratch.join("timed.stderr"))
        );
    }
    // What is still being written to the board is not the next commands' to run beside.
    for pid in world.left(from) {
        if !ended(pid) {
            // SAFETY: the process is one a command of this journey left running, by its own log.
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
    }
    world.finished(from);
    timing.samples
}

fn plans(world: &mut World, scratch: &Path) -> Vec<Value> {
    world.run(&["plan", "check", "plans:acting"]).ok();
    let mut samples = Vec::new();
    for _ in 0..TIMES {
        let mut timing = Timing {
            world,
            scratch: scratch.into(),
            samples: Vec::new(),
        };
        timing.run("plan check", &["plan", "check", "plans:acting"], &[], None);
        let start = ["start", "plans:launched", "--detach"];
        let launched = timing.run("start --detach", &start, &[], None);
        samples.append(&mut timing.samples);
        let run = launched["run_id"].as_str().expect("a run").to_owned();
        world.driving(&run);
        world.until("the launched driver to work", || {
            world.journal(&run).contains("\"kind\":\"node-dispatched\"")
        });
        world.forget(&run);
    }
    samples
}

/// The replies to a live run, and what that run was as they were sent.
fn replies(world: &mut World, scratch: &Path) -> (Vec<Value>, Value) {
    let run = world.host.idle.clone();
    world.run(&["adopt", &run, "--detach"]).ok();
    world.driving(&run);
    // Four that work, each in a repository of its own, and hold their turns.
    let working: Vec<String> = (0..4).map(|at| format!("working-{at}")).collect();
    let nodes: Vec<Value> = working
        .iter()
        .enumerate()
        .map(|(at, id)| {
            json!({"op": "add", "node": {
                "id": id, "title": format!("feat: {id}"), "persona": "engineer",
                "repo": crate::world::identity(at), "task": plain(id),
            }})
        })
        .collect();
    world.reply(&run, &json!(nodes)).ok();
    world.until("the four to work", || {
        let journal = world.journal(&run);
        working.iter().all(|id| {
            journal.lines().any(|line| {
                line.contains("\"kind\":\"turn-started\"") && line.contains(&format!("\"{id}\""))
            })
        })
    });
    let sweep = world.host.sweeping(&run);
    world.until("its first sweep to end", || !world.host.sweeping(&run));
    // It has then asked GitHub nothing for over a minute, which what it still had to ask as the
    // sweep ended puts off once, and a driver that asks every minute for ever.
    world.until("a minute in which the driver asks nothing", || {
        let quiet = world.requests().len();
        std::thread::sleep(Duration::from_secs(61));
        let asked = world.requests().split_off(quiet);
        asked.iter().all(|request| request.path != "/graphql")
    });

    let standing = json!({
        "journal_bytes": world.journal(&run).len(), "working_nodes": working.len(),
        "unlanded_sessions": 5, "drafted": DRAFTED, "swept": sweep,
    });
    let mut timing = Timing {
        world,
        scratch: scratch.into(),
        samples: Vec::new(),
    };
    for round in 0..TIMES {
        let node = &working[round % working.len()];
        let envelope =
            |commands: Value| json!({"version": 4, "author": "planner", "commands": commands});
        for (command, commands) in [
            ("reply, a note", note(node)),
            ("reply, an amendment", amend(node)),
            (
                "reply, a new node",
                json!([add(&format!("new-{round}"), round % REPOSITORIES, REQUIRED)]),
            ),
        ] {
            timing.run(command, &["reply", &run], &[], Some(&envelope(commands)));
        }
    }
    (timing.samples, standing)
}
