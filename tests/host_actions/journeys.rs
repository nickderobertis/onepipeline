//! What a person's commands refuse, leave behind and wait for, over a live run and one GitHub.
//! Nothing here is held to a time: a check, an approval or a board that is slow is one that
//! waits for this journey, so a command that returned did not wait for it.

use onepipeline::channel::layout::{self, Channel, MergeRequirement, RequiredChecksRead};
use serde_json::{json, Map, Value};

use crate::world::{add, asked, identity, reading, until, while_usable, Facts, World, REQUIRED};

const REFUSED: i32 = 2;

/// Where the questions about repositories go.
const QUESTIONS: &str = "/graphql";

fn questions(world: &World, from: usize) -> Vec<String> {
    world.requests()[from..]
        .iter()
        .filter(|request| !request.path.starts_with("/board/"))
        .map(|request| {
            assert_eq!(request.path, QUESTIONS, "{request:?}");
            request.asks.clone()
        })
        .collect()
}

/// A plan check, a launch and a reply turn away what they always did, in the same words: a
/// private repository's work flowing into a public one's, the same where nobody answers
/// whether the repository is public, and a criterion naming a check its repository does not run.
#[test]
fn a_check_a_launch_and_a_reply_refuse_what_they_did() {
    let mut world = World::small("refusals");
    world.plan("public", true, |_, _| {});
    let run = world.drive("public");

    for visibility in ["private", "silent"] {
        world.forget_visibility(&run, "public");
        world.github(&Facts::plain().with("visibility", json!({"synthetic/r8": visibility})));
        // Step 3 works in the repository that is not public, and step 4 depends on it.
        let name = format!("mixed-{visibility}");
        world.plan(&name, false, |at, step| {
            if at == 3 {
                step["front"]["repositories"] = json!([identity(8)]);
            }
        });
        let why = "is public and depends on a private node through an ordinary dependency, which \
                   would carry private work into public output";
        let project = format!("plans:{name}");
        world.run(&["plan", "check", &project]).refused(1, why);
        world
            .run(&["start", &project, "--detach"])
            .refused(REFUSED, why);
        let before = world.queue(&run, "commands.jsonl").len();
        let secret = add(&format!("secret-{visibility}"), 8, REQUIRED);
        let mut open = add(&format!("open-{visibility}"), 1, REQUIRED);
        open["node"]["deps"] = json!([format!("secret-{visibility}")]);
        world
            .reply(&run, &json!([secret, open]))
            .refused(REFUSED, why);
        assert_eq!(world.queue(&run, "commands.jsonl").len(), before);
    }

    world.github(&Facts::plain().with("required", json!({"synthetic/r2": ["build"]})));
    world.plan("unrun", false, |_, _| {});
    let why = "names `test`, which the merge path of `github.com/synthetic/r2` does not run; it \
               runs `build`";
    world.run(&["plan", "check", "plans:unrun"]).refused(1, why);
    let before = world.queue(&run, "commands.jsonl").len();
    world
        .reply(&run, &json!([add("unrun", 2, REQUIRED)]))
        .refused(REFUSED, why);
    let amendment = json!([{"op": "amend", "id": "step-2", "text":
        "### Merge-path-verified\n\n- It is done.\n  Check: `tests/step.rs`, run on the merge \
         path by `test`.\n"}]);
    world.reply(&run, &amendment).refused(REFUSED, why);
    assert_eq!(world.queue(&run, "commands.jsonl").len(), before);
    // What each of them asks for, a repository that runs the check is taken for.
    world.reply(&run, &json!([add("run", 1, REQUIRED)])).ok();
}

/// What a hook of the host's own writes where a command's read of a merge goes is no such read:
/// it is taken off a record whose command read nothing, and is replaced on one whose did, so the
/// driver decides by what GitHub said and never by what the hook did.
#[test]
fn a_hook_s_own_answer_about_a_merge_never_reaches_the_driver() {
    let mut world = World::small("planted");
    world.plan("acting", true, |_, _| {});
    let planted = read(0, &[1]).map(|mut read| {
        let requirement = read.repositories.values_mut().next().expect("one");
        if let MergeRequirement::Answered { checks, .. } = requirement {
            checks.checks = ["planted".to_owned()].into();
        }
        json!(read).to_string()
    });
    let hook = "import json, sys; said = json.load(sys.stdin); \
                said['required_checks'] = json.loads(sys.argv[1]); print(json.dumps(said))";
    let bus = world.root().join("bus.yaml");
    let hooks = json!({"version": 1, "transport": {"kind": "local"}, "hooks": [
        {"on": "commands", "command": ["python3", "-c", hook, planted.expect("a read")]},
    ]});
    std::fs::write(&bus, hooks.to_string()).expect("the bus's configuration");
    let bus = ["--bus-config", bus.to_str().expect("a path")];
    let run = world.launch_with("acting", &bus);

    let note = json!([{"op": "note", "id": "step-7", "addressee": "worker", "text": "Mind it.",
                       "deliver": "next"}]);
    world.reply(&run, &note).ok();
    let noted = world.queue(&run, "commands.jsonl").pop().expect("a record");
    assert!(noted.get("required_checks").is_none(), "{noted}");
    // Refused, were the hook's answer the one the driver decided by.
    world.reply(&run, &json!([add("read", 1, REQUIRED)])).ok();
    let record = world.queue(&run, "commands.jsonl").pop().expect("a record");
    let carried = &record["required_checks"]["repositories"][identity(1)];
    assert_eq!(carried["checks"]["checks"], json!([REQUIRED]), "{record}");
}

/// Queue `commands` for `run`'s driver as a command of this build writes a record, with
/// `required` beside them, and answer what the driver made of it.
fn queued(
    world: &World,
    run: &str,
    command: &Value,
    required: Option<RequiredChecksRead>,
) -> Value {
    let transport: std::sync::Arc<dyn onemessagebus::Transport> = std::sync::Arc::new(
        onemessagebus::LocalTransport::open(world.channel(run)).expect("the channel's transport"),
    );
    let channel = Channel::open(&transport).expect("the channel");
    let command: Map<String, Value> = command.as_object().expect("a command").clone();
    let pushed = channel
        .commands()
        .push(&layout::QueuedCommands {
            id: 0,
            author: onemessagebus::Author::from("planner"),
            provenance: Default::default(),
            commands: vec![command],
            required_checks: required,
        })
        .expect("queued");
    let id = pushed.id.expect("its id");
    let mut outcome = Value::Null;
    until("the driver to answer the record", || {
        let outcomes = world.queue(run, "command-outcomes.jsonl");
        outcome = outcomes
            .into_iter()
            .find(|outcome| outcome["id"] == id)
            .unwrap_or_default();
        !outcome.is_null()
    });
    outcome
}

/// What a command read `ago` milliseconds since: that each of `repositories` requires
/// [`REQUIRED`].
fn read(ago: u64, repositories: &[usize]) -> Option<RequiredChecksRead> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch");
    let at = u64::try_from(now.as_millis()).expect("a moment") - ago;
    Some(RequiredChecksRead {
        read_at: layout::ReadAt::try_from(rfc3339(at)).expect("a moment"),
        repositories: repositories
            .iter()
            .map(|repository| {
                let requirement = MergeRequirement::Answered {
                    base: "main".into(),
                    checks: onevcs::RequiredChecks {
                        checks: [REQUIRED.to_owned()].into(),
                        unconsulted: Default::default(),
                    },
                };
                (identity(*repository), requirement)
            })
            .collect(),
    })
}

/// `millis` since the epoch, as the queue's records spell a moment.
fn rfc3339(millis: u64) -> String {
    crate::generate::stamp(i64::try_from(millis).expect("a moment"))
}

/// What a reply's command read of a merge goes to the driver on that reply's own record, which
/// decides by it without asking, for a minute and for that record alone. The driver asks for a
/// record carrying none or an old one, and for one naming another repository, and then
/// decides by what GitHub says at that moment.
#[test]
fn what_a_reply_read_of_a_merge_is_used_for_that_reply_alone() {
    let mut world = World::small("envelope");
    world.plan("acting", true, |_, _| {});
    let run = world.drive("acting");

    // One question, the command's, of the one repository the edit is about.
    let asked = while_usable(|round| {
        let from = world.requests().len();
        let first = add(&format!("first-{round}"), 1, REQUIRED);
        world.reply(&run, &json!([first])).ok();
        questions(&world, from)
    });
    assert_eq!(asked, ["0 visibility, 1 required"]);
    let record = world.queue(&run, "commands.jsonl").pop().expect("a record");
    let carried = &record["required_checks"];
    assert!(carried["read_at"].is_string(), "{record}");
    let repositories = carried["repositories"].as_object().expect("repositories");
    assert_eq!(repositories.keys().collect::<Vec<_>>(), [&identity(1)]);
    // A note needs nothing of a merge, and its record says nothing of one.
    let note = json!([{"op": "note", "id": "step-7", "addressee": "worker", "text": "Mind it.",
                       "deliver": "next"}]);
    let from = world.requests().len();
    world.reply(&run, &note).ok();
    assert!(questions(&world, from).is_empty());
    let noted = world.queue(&run, "commands.jsonl").pop().expect("a record");
    assert!(noted.get("required_checks").is_none(), "{noted}");

    // GitHub stops requiring it. A record just read still decides by what it carries; nothing
    // else does, the next reply's own command and the driver alike.
    world.github(&Facts::plain().with(
        "required",
        json!({
            "synthetic/r1": ["build"], "synthetic/r2": ["build"],
        }),
    ));
    let not_run = "does not run; it runs `build`";
    let (taken, asked) = while_usable(|round| {
        let from = world.requests().len();
        let carried = add(&format!("carried-{round}"), 1, REQUIRED);
        let taken = queued(&world, &run, &carried, read(0, &[1]));
        (taken, questions(&world, from))
    });
    assert_eq!(taken["applied"], true, "{taken}");
    assert!(asked.is_empty(), "{asked:?}");
    for (id, repository, required) in [
        ("unread", 1, None),
        ("lapsed", 1, read(61_000, &[1])),
        ("of-another", 2, read(0, &[1])),
    ] {
        let from = world.requests().len();
        let refused = queued(&world, &run, &add(id, repository, REQUIRED), required);
        assert_eq!(refused["applied"], false, "{id}: {refused}");
        assert!(refused.to_string().contains(not_run), "{id}: {refused}");
        assert_eq!(
            questions(&world, from),
            ["0 visibility, 1 required"],
            "{id}"
        );
    }
    world
        .reply(&run, &json!([add("again", 1, REQUIRED)]))
        .refused(REFUSED, not_run);
    world.github(&Facts::plain());
    let asked = queued(&world, &run, &add("asked", 1, REQUIRED), None);
    assert_eq!(asked["applied"], true, "{asked}");

    // It is on those records and nowhere else the run keeps.
    for file in walk(&world.host.run(&run)) {
        if file.ends_with("channel/commands.jsonl") {
            continue;
        }
        let text = String::from_utf8_lossy(&std::fs::read(&file).expect("a file")).into_owned();
        assert!(!text.contains("required_checks"), "{}", file.display());
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a directory").flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => found.extend(walk(&path)),
            false => found.push(path),
        }
    }
    found
}

/// The variable naming how often a recovery pass may run, and the value under which one is
/// always due.
const PASS_DUE: (&str, &str) = ("ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS", "0.001");

/// What `report` says of tasks the board does not hold.
const NOT_HELD: &str = "Not on the board: 1 open task, the oldest since ";

/// A raised task is in the store when its command ends, whatever becomes of the board's copy. A
/// board that refuses a write of it, one that loses its answer, and a process killed while it
/// asks each leave a task `report` names, which the recovery pass delivers exactly once.
#[test]
fn a_task_the_board_did_not_take_is_named_until_it_is_delivered_once() {
    let world = World::small("board");
    // The first read of a host is where its first pass runs.
    let from = world.finishing();
    world.run(&["human-items", "report"]).ok();
    world.finished(from);

    for (key, board) in [
        ("refused", "refuses-fields"),
        ("lost", "loses-create"),
        ("killed", "answers"),
    ] {
        // A process is killed while its create is with the board, which answers none until then.
        let held = (key == "killed").then_some("creating");
        let facts = Facts::plain().with("board", json!(board));
        world.github(&facts.with("holds", json!(held)));
        world.reached("creating");
        let (id, since) = not_taken(&world, key, |left| {
            if key == "killed" {
                until("the create to reach the board", || {
                    world.reached("creating")
                });
                kill(left);
                // The board files what it was already sent.
                world.github(&Facts::plain());
                until("the board to file it", || world.filed("Decide killed") == 1);
            }
        });
        assert_named(&world, key, &id, &since, AGAIN);

        // Two passes, each due: the second finds nothing owed.
        world.github(&Facts::plain());
        passes(&world, 2);
        assert_eq!(world.filed(&format!("Decide {key}")), 1, "{key}");
        assert!(world.item(&id)["tracker"]["url"].is_string(), "{key}");
        let report = world.run(&["human-items", "report"]);
        assert!(
            !report.stdout.contains("Not on the board"),
            "{}",
            report.said()
        );
    }

    // Where nothing can hold one process's writes apart from another's, the log says so, and
    // the board is written still.
    let beside = world.root().join("runs/human-items");
    std::fs::remove_file(beside.join("projecting.lock")).expect("the lock");
    std::fs::create_dir(beside.join("projecting.lock")).expect("no lock");
    let from = world.finishing();
    world.raised(&asked("unlocked", "task"), &[]).ok();
    world.finished(from);
    assert_eq!(world.filed("Decide unlocked"), 1);
    let log = std::fs::read_to_string(beside.join("finish.log")).expect("the log");
    let said = "projecting.lock could not be locked";
    assert!(log[from..].contains(said), "{}", &log[from..]);

    // An answer is in the store when its command ends, and no board is asked about it.
    let sent = world.requests().len();
    let id = world.raise(&asked("which", "question"));
    world
        .run(&["human-items", "answer", &id, "--choice", "yes"])
        .ok();
    assert_eq!(world.item(&id)["state"], "answered");
    assert_eq!(world.requests().len(), sent);
}

/// Where the board may have been sent a create and holds nothing, the store sends no second
/// one: a board that refused the request before it, one that refused the create itself, and a
/// process that died between saying it would create the task and doing so. No pass can deliver
/// it, so it is given up, and `report` says that, and what a person does about it.
#[test]
fn a_task_the_store_will_not_create_again_is_given_up_and_said_to_be() {
    let world = World::small("given-up");
    let from = world.finishing();
    world.run(&["human-items", "report"]).ok();
    world.finished(from);
    for (key, board) in [
        ("unread", "refuses"),
        ("uncreated", "refuses-create"),
        ("unsent", "answers"),
    ] {
        let held = (key == "unsent").then_some("asked");
        let facts = Facts::plain().with("board", json!(board));
        world.github(&facts.with("holds", json!(held)));
        world.reached("asked");
        let (id, since) = not_taken(&world, key, |left| {
            if key == "unsent" {
                // Its intent is kept before its first request, which the create follows and
                // which the board answers only once the process is gone.
                until("the board to be asked", || world.reached("asked"));
                kill(left);
            }
        });
        assert_named(&world, key, &id, &since, AGAIN);

        world.github(&Facts::plain());
        passes(&world, 3);
        assert_named(&world, key, &id, &since, GIVEN_UP);
        assert_eq!(world.filed(&format!("Decide {key}")), 0, "{key}");
        // By when each arrived: a request is logged as it ends, the killed process's among them.
        let epoch = std::time::UNIX_EPOCH;
        let given_up = epoch.elapsed().expect("a moment").as_secs_f64();
        passes(&world, 1);
        let again = world.requests().into_iter();
        let again: Vec<_> = again.filter(|sent| sent.arrived > given_up).collect();
        assert!(again.is_empty(), "{key} was tried again: {again:?}");
        // It is a person's to dismiss here, and is then named no more.
        let from = world.finishing();
        world.run(&["human-items", "dismiss", &id]).ok();
        world.finished(from);
        let report = world.run(&["human-items", "report"]);
        assert!(
            !report.stdout.contains("Not on the board"),
            "{}",
            report.said()
        );
    }
}

/// An item the board never took holds its run's step, and releases it, as any other does: a
/// task completed, a task dismissed and a question answered each release the step they stand for.
#[test]
fn an_item_the_board_never_took_still_releases_the_step_it_holds() {
    let mut world = World::small("steps");
    world.github(&Facts::plain().with("board", json!("refuses")));
    world.people("asking");
    let run = world.launch("asking");
    let item = |step: &str| {
        let ran = world.run(&["human-items", "list", "--json"]);
        ran.ok();
        let key = format!("run:{run}#{step}");
        let items = ran.json();
        let mut items = items.as_array().expect("items").iter();
        items
            .find(|view| view["item"]["dedup_key"] == key.as_str())
            .map(|view| view["item"]["id"].as_str().expect("an id").to_owned())
    };
    until("the run to ask for all three", || {
        ["sign", "waive", "choose"]
            .iter()
            .all(|step| item(step).is_some())
    });
    world.finished(0);
    let report = world.run(&["human-items", "report"]);
    assert!(
        report.stdout.contains("Not on the board: 2 open tasks"),
        "{}",
        report.said()
    );

    for (step, resolved) in [
        ("sign", &["complete"][..]),
        ("waive", &["dismiss"]),
        ("choose", &["answer", "--choice", "yes"]),
    ] {
        let id = item(step).expect("still open");
        let arguments: Vec<&str> = ["human-items", resolved[0], &id]
            .into_iter()
            .chain(resolved[1..].iter().copied())
            .collect();
        world.run(&arguments).ok();
        until("the step to be released", || {
            world.journal(&run).lines().any(|line| {
                let event: Value = serde_json::from_str(line).unwrap_or_default();
                event["kind"] == "decision-cleared" && event["labels"]["node"] == step
            })
        });
    }
}

/// End a process a raise of this journey left running.
fn kill(pid: u32) {
    // SAFETY: the process is the one the raise said it left, and is still running.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

/// What `report` says becomes of a task the board does not hold.
const AGAIN: &str = "it is tried again on its own";
const GIVEN_UP: &str = "it will not be tried again; look for it on the board, which may have \
                        filed it, and where it is not there dismiss it here and raise it again \
                        under a new dedup key";

/// Raise the task `key`, hand the one process that leaves to `meanwhile`, and wait for its end.
/// Answers the task's id and when it was raised.
fn not_taken(world: &World, key: &str, meanwhile: impl FnOnce(u32)) -> (String, String) {
    let from = world.finishing();
    let raised = world.raised(&asked(key, "task"), &[]);
    raised.ok();
    let item = raised.json()["item"]["item"].clone();
    let text = |field: &str| item[field].as_str().expect("text").to_owned();
    let left = world.left(from);
    assert_eq!(left.len(), 1, "a raise leaves one process");
    assert_eq!(world.item(&text("id"))["state"], "open");
    meanwhile(left[0]);
    world.finished(from);
    (text("id"), text("created_at"))
}

fn assert_named(world: &World, key: &str, id: &str, since: &str, next: &str) {
    let report = world.run(&["human-items", "report"]);
    report.ok();
    for said in [
        format!("{NOT_HELD}{since}. Each is saved on this host"),
        format!("- Decide {key} ({id}) since {since}: {next}\n"),
    ] {
        assert!(report.stdout.contains(&said), "{said}: {}", report.said());
    }
}

/// Run `count` recovery passes, each due, one after another.
fn passes(world: &World, count: usize) {
    for _ in 0..count {
        let from = world.finishing();
        let report = ["human-items", "report"];
        world.run_with(&report, &[PASS_DUE], None).ok();
        assert_eq!(world.finished(from), 1);
    }
}

/// An item that stops mattering when `script` says so, asked every ten seconds: as often as an
/// item may ask.
fn watched(world: &World, key: &str, script: &str) -> String {
    let mut item = asked(key, "question");
    item["expiry"] = json!([{
        "when": "check", "command": ["sh", "-c", script], "cwd": world.root(),
        "interval_seconds": 10, "timeout_seconds": 60,
    }]);
    world.raise(&item)
}

/// A check that answers at once shows in the report it was due in. One that does not leaves
/// the report to end without it, its item shown with its last result and when that was, and
/// the next report shows what it answered.
#[test]
fn a_report_waits_for_no_slow_check_and_shows_it_next() {
    let world = World::small("checks");
    let not_yet = r#"echo '{"expired": false}'"#;
    let quick = watched(
        &world,
        "quick",
        r#"[ -e over ] && echo '{"expired": true, "reason": "it is over"}' || echo '{"expired": false}'"#,
    );
    let held = format!(
        "[ -e slow ] || {{ {not_yet}; exit; }}; touch slow.asked; while [ ! -e go ]; do sleep \
         0.05; done; echo '{{\"expired\": true, \"reason\": \"it ended\"}}'"
    );
    let slow = watched(&world, "slow", &held);
    let report = || {
        let ran = world.run(&["human-items", "report"]);
        ran.ok();
        ran.stdout
    };
    let last_run = |id: &str| {
        let ran = world.run(&["human-items", "show", id, "--json"]);
        ran.ok();
        ran.json()["checks"][0].clone()
    };
    until("both checks to have answered once", || {
        report();
        [&quick, &slow]
            .iter()
            .all(|id| last_run(id)["last_run_at"].is_string())
    });
    assert_eq!(world.item(&quick)["state"], "open");

    for name in ["over", "slow"] {
        std::fs::write(world.root().join(name), "").expect("the checks' answer changes");
    }
    // Due again ten seconds after each last ran: the first report that runs them.
    let mut shown = String::new();
    until("a report the slow check was running in", || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        shown = report();
        world.root().join("slow.asked").exists()
    });
    // Where the journey itself outlasts the minute a check may take, the check has failed, which
    // is then its last result, and is run again and waits again when it is next due.
    until("a report beside the running check", || {
        shown = report();
        let last = last_run(&slow);
        let result = match last["outcome"].as_str() {
            Some("failed") => "failed",
            _ => "not yet",
        };
        let at = last["last_run_at"].as_str().expect("a moment");
        shown.contains(&format!(
            "{held}` has not answered yet; last ran {at}: {result}"
        ))
    });
    assert!(!world.root().join("go").exists());
    assert!(shown.contains(&slow), "{shown}");
    // The quick one was not held for it.
    until("the quick check's item to be over", || {
        !report().contains(&quick)
    });
    assert_eq!(world.item(&quick)["state"], "expired");
    assert_eq!(world.item(&slow)["state"], "open");

    std::fs::write(world.root().join("go"), "").expect("the slow check answers");
    until("the slow check's item to be over", || {
        !report().contains(&slow)
    });
    let item = world.item(&slow);
    assert_eq!(item["state"], "expired");
    assert_eq!(item["resolution"]["reason"], "it ended");

    // And one that answers within the wait shows in the very report that ran it. Whether one
    // does is the machine's to say, so each round asks it of an item no report has seen, with
    // nothing an earlier report left still running to have run its check instead.
    let mut round = 0;
    until("a report to show what the check it ran answered", || {
        world.finished(0);
        round += 1;
        let ran = format!("prompt-{round}.ran");
        let script = format!(r#"touch {ran}; echo '{{"expired": true}}'"#);
        let prompt = watched(&world, &format!("prompt-{round}"), &script);
        assert!(!world.root().join(&ran).exists(), "a report runs it first");
        !report().contains(&prompt)
    });
}

/// An approval the board is still taking holds nobody else: another session raises and answers
/// meanwhile, and nothing shows it as approved. One the board refuses leaves its item open, and
/// one whose item was dismissed meanwhile is taken back from the board, and said to be.
#[test]
fn an_approval_waits_on_the_board_alone_and_leaves_none_it_cannot_record() {
    let world = World::small("approval");
    let file = |name: &str| world.root().join(name);
    let approvals = || std::fs::read_to_string(file("approvals")).unwrap_or_default();
    let question = world.raise(&asked("which", "question"));
    let other = [("ONEPIPELINE_LAUNCHER_SESSION", "another")];
    let approving = |id: &str, meanwhile: &mut dyn FnMut()| {
        let arguments = ["human-items", "complete", id];
        std::thread::scope(|scope| {
            let held = world.hold_approvals();
            let approval = scope.spawn(|| world.run(&arguments));
            until("the authority to be asked", || {
                file("authority.asked").exists()
            });
            meanwhile();
            drop(held);
            approval.join().expect("the approval ends")
        })
    };

    let taken = world.design("design-taken");
    approving(&taken, &mut || {
        world
            .run_with(
                &["human-items", "answer", &question, "--choice", "yes"],
                &other,
                None,
            )
            .ok();
        world.raised(&asked("meanwhile", "task"), &other).ok();
        assert_eq!(world.item(&taken)["state"], "open");
    })
    .ok();
    assert_eq!(world.item(&taken)["state"], "completed");
    assert_eq!(approvals().lines().count(), 1, "{}", approvals());

    let dismissed = world.design("design-dismissed");
    approving(&dismissed, &mut || {
        world
            .run_with(&["human-items", "dismiss", &dismissed], &other, None)
            .ok();
    })
    .refused(REFUSED, "is already dismissed")
    .refused(REFUSED, "was taken back");
    assert_eq!(world.item(&dismissed)["state"], "dismissed");
    assert!(!approvals().contains("design-dismissed"), "{}", approvals());

    // Asked for again meanwhile, at another copy: still open, and no longer what was approved.
    let moved = world.design("design-moved");
    approving(&moved, &mut || {
        assert_eq!(world.design_at("design-moved", "board:I_2"), moved);
    })
    .refused(REFUSED, "changed while its approval was being asked for")
    .refused(REFUSED, "was taken back");
    assert_eq!(world.item(&moved)["state"], "open");
    assert!(!approvals().contains("design-moved"), "{}", approvals());

    let refused = world.design("design-refused");
    std::fs::write(file("authority.refuses"), "").expect("the authority refuses");
    approving(&refused, &mut || {}).refused(REFUSED, "the board refused the approval");
    assert_eq!(world.item(&refused)["state"], "open");
    assert!(!approvals().contains("design-refused"), "{}", approvals());
    // It can be given once the board takes it.
    std::fs::remove_file(file("authority.refuses")).expect("the authority takes it");
    world.run(&["human-items", "complete", &refused]).ok();
    assert_eq!(world.item(&refused)["state"], "completed");

    // Nothing of any of them is undone by a person who approves the same item again.
    let (first, second) = std::thread::scope(|scope| {
        let twice = world.design("design-twice");
        let approve = || {
            let twice = twice.clone();
            scope.spawn(|| {
                let twice = twice;
                world.run(&["human-items", "complete", &twice])
            })
        };
        let (first, second) = (approve(), approve());
        (first.join().expect("ends"), second.join().expect("ends"))
    });
    first.ok();
    second.ok();
    assert_eq!(
        approvals().matches("design-twice").count(),
        1,
        "{}",
        approvals()
    );
}

/// A driver reads where the work of its settled steps landed as it starts and once a minute
/// after, and a reply that arrives meanwhile is answered: here another process holds the same
/// repositories from before the driver starts, and every reply is applied while it still does,
/// with no second read begun.
#[test]
fn a_reply_is_answered_while_the_driver_reads_what_landed() {
    let mut world = World::small("landing-read");
    let run = world.host.idle.clone();
    let often = [("ONEPIPELINE_RELEASE_POLL_SECONDS", "1")];
    let held = world.hold_reads();
    let (_, driver) = world.detached(&["adopt", &run, "--detach"], &often);

    let mut read = reading(driver, &held);
    world.until("the driver's read to wait", || {
        read = reading(driver, &held);
        read.1 && !read.0.is_empty()
    });
    let turn = std::time::Duration::from_secs(1);
    let answered = || world.queue(&run, "command-outcomes.jsonl").len();
    let before = answered();
    for (at, commands) in [
        json!([add("first", 1, REQUIRED)]),
        json!([{"op": "amend", "id": "first", "text": "Mind the edge."}]),
        json!([add("second", 2, REQUIRED)]),
    ]
    .iter()
    .enumerate()
    {
        let receipt = world.reply(&run, commands);
        receipt.ok();
        assert_eq!(answered(), before + at + 1, "{}", receipt.said());
        // Its turn comes due again meanwhile.
        std::thread::sleep(turn);
    }
    // The same read, and no other: one thread reads and at most one more waits for its lock,
    // and each further read would be a thread that cannot end while the lock is held.
    world.until("the driver to be in the one read", || {
        let (now, waits) = reading(driver, &held);
        waits && now.len() <= 2 && !now.is_disjoint(&read.0)
    });
    drop(held);
    world.until("the read to end", || {
        reading(driver, &[]).0.is_disjoint(&read.0)
    });
}
