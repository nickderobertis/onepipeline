//! The `reply` export journeys: what a process carrying `ONEHARNESS_DOMAIN` sends
//! back into the run — a reply envelope or a human-item write — is appended only
//! once the whole value the engine will persist has passed its domain's `reply`
//! checks, directly or through the relay; and a sealed dispatch's relay files a
//! `follow-up-draft` under the dispatch record's run, node and domain.
//!
//! Each journey reuses the sealed world above: its own oneharness configuration
//! under the world's temporary directory, and the fixture check that records the
//! content it receives and fails one carrying a `CANARY-` value or a `HIDDEN-`
//! value its `history_ids` sessions hold.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use onepipeline_testfakes::profile::process::{Child, Command, Stdio};

use super::{check_calls, checks_kind, holding, sealed, sealed_world, CANARY, DOMAIN, HIDDEN};
use crate::harness::{lifecycle, plan_of, World};
use serde_json::{json, Value};

/// The synthetic value a cleared manager's send carries where no store may hold it.
const REPLY_CANARY: &str = "CANARY-5e4d1b";

/// What every caller-supplied string of a send that passes opens with, so the
/// strings an appended record holds can be read back out of the stores.
const SENT: &str = "sent-";

/// One send a cleared manager makes, through `onepipeline` and nothing else.
#[derive(Debug, Clone)]
enum Send {
    /// `onepipeline reply <run>` of this envelope, naming the pending question's
    /// correlation when it carries a verdict.
    Reply(Value),
    /// `onepipeline human-items <args…>`, with these variables laid over the world's.
    Item(Vec<String>, Vec<(&'static str, String)>),
}

/// A world declaring a `reply` check beside a run nothing drives and still open:
/// its sealed node `vaulted` holds a canary branch, so it waits with `later`,
/// `spare-d` and `spare-u` pending behind it, the two spares parked. Every send
/// below is screened with no live area, so its `history_ids` are empty.
fn steered(name: &str) -> World {
    let world = sealed_world(name);
    checks_kind(&world, "reply");
    world.script("harness.work", &format!("secret {CANARY}"));
    let drafting = world.pr_author_graph();
    let nodes = vec![
        sealed("vaulted"),
        lifecycle("later", &["vaulted"]),
        lifecycle("spare-d", &["vaulted"]),
        lifecycle("spare-u", &["vaulted"]),
    ];
    let path = world.plan(name, &plan_of(name, nodes));
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();
    for spare in ["spare-d", "spare-u"] {
        world
            .run_with_stdin(
                &["reply", name],
                &json!({"version": 2, "commands": [{"op": "cancel", "id": spare}]}).to_string(),
            )
            .exited(0);
    }
    // The run's own write-back lands after the parking: wait for the stores to stand
    // still, so what a send moves is all the send's.
    let mut last = stores(&world);
    world.until("the run's stores to stand still", |world| {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let now = stores(world);
        let still = now == last;
        last = now;
        still
    });
    world
}

/// `args` run as a process in [`DOMAIN`] would run it: the domain and the sealed
/// member's configuration it is opened from, and no relay.
fn in_domain(world: &World, args: &[&str]) -> Command {
    let mut command = world.cmd(args);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env(
            "ONEPIPELINE_SEALED_CONFIG",
            world.graphs().join("oneharness-worker.toml"),
        )
        .env_remove("ONEPIPELINE_RELAY_SPOOL")
        // A cleared manager is dispatched by nothing.
        .env_remove("ONEPIPELINE_RUN_ID")
        .env_remove("ONEPIPELINE_NODE_ID");
    command
}

/// A question asked on `run` and left waiting, and its correlation: a verdict is
/// answered to it.
fn asking(world: &World, run: &str) -> (Child, String) {
    let before = world.queued_surfaces(run).len();
    let mut command = world.cmd(&["ask", "--timeout", "300", "what next?"]);
    command
        .env("ONEPIPELINE_RUN_ID", run)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("the ask starts");
    let mut correlation = String::new();
    world.until("the question to be queued", |world| {
        let surfaces = world.queued_surfaces(run);
        if let Some(asked) = surfaces
            .iter()
            .skip(before)
            .find(|surface| surface["kind"] == "planner-question")
        {
            correlation = asked["correlation"].as_str().unwrap_or_default().to_owned();
        }
        !correlation.is_empty()
    });
    (child, correlation)
}

/// A human item raised without a domain: a `question` or a `task`, holding nothing.
pub(super) fn raised(world: &World, dedup: &str, kind: &str) -> String {
    let input = json!({
        "schema_version": 1, "dedup_key": dedup, "kind": kind,
        "title": format!("Decide {dedup}"), "body": "What it needs from a person.",
        "priority": "medium", "owner": {"session": "s-cleared", "run": null, "plan": null},
        "block": {"scope": "nothing"}, "approval": null
    });
    let path = world.root.join(format!("raise-{dedup}.json"));
    std::fs::write(&path, input.to_string()).expect("the raise input");
    let run = world.run(&[
        "human-items",
        "raise",
        "--input",
        &path.display().to_string(),
    ]);
    run.exited(0);
    run.json()["item"]["item"]["id"]
        .as_str()
        .expect("the raised item's id")
        .to_owned()
}

/// End a question this test asked and nobody answered.
fn stop(mut asked: Child) {
    let _ = asked.kill();
    let _ = asked.wait();
}

/// Every file under the runs root — every run's journal, channel queues, notes,
/// stored tasks and amendments, and the human-items journal — by path.
fn stores(world: &World) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut stack = vec![world.run_file("", ".")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    found
}

/// The paths `after` holds differently from `before`.
fn moved(before: &BTreeMap<PathBuf, Vec<u8>>, after: &BTreeMap<PathBuf, Vec<u8>>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = after
        .iter()
        .filter(|(path, bytes)| before.get(*path) != Some(*bytes))
        .map(|(path, _)| path.clone())
        .collect();
    paths.extend(
        before
            .keys()
            .filter(|path| !after.contains_key(*path))
            .cloned(),
    );
    paths
}

/// Every caller-supplied token — a run of `[a-z0-9-]` opening with [`SENT`] — in `text`.
fn tokens(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(SENT) {
        let token: String = rest[at..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        rest = &rest[at + token.len()..];
        found.push(token);
    }
    found
}

/// Every caller-supplied token a send brought into the stores: held by the bytes
/// it appended or rewrote, and by nothing the stores held before it.
fn appended_tokens(
    before: &BTreeMap<PathBuf, Vec<u8>>,
    after: &BTreeMap<PathBuf, Vec<u8>>,
) -> Vec<String> {
    let held: Vec<String> = before
        .values()
        .flat_map(|bytes| tokens(&String::from_utf8_lossy(bytes)))
        .collect();
    moved(before, after)
        .iter()
        .filter_map(|path| after.get(path))
        .flat_map(|bytes| tokens(&String::from_utf8_lossy(bytes)))
        .filter(|token| !held.contains(token))
        .collect()
}

/// The command `send` is made with, in a domain or not.
fn command_of(
    world: &World,
    run: &str,
    send: &Send,
    correlation: &str,
    domain: bool,
) -> (Command, String) {
    match send {
        Send::Reply(envelope) => {
            let mut args = vec!["reply", run];
            if envelope.get("completion").is_some() {
                args.extend(["--correlation", correlation]);
            }
            let command = if domain {
                in_domain(world, &args)
            } else {
                world.cmd(&args)
            };
            (command, envelope.to_string())
        }
        Send::Item(args, env) => {
            let mut all = vec!["human-items"];
            all.extend(args.iter().map(String::as_str));
            let mut command = if domain {
                in_domain(world, &all)
            } else {
                world.cmd(&all)
            };
            for (key, value) in env {
                command.env(key, value);
            }
            (command, String::new())
        }
    }
}

/// The canary-free sends of one round, tagged `tag` so each round's strings are
/// its own: a verdict, a `note`, an `amend`, a `requeue` of `spare` with an amended
/// task, an `add`, a `set-node-sets`, and a human item's raise, answer with a
/// choice, `answer-batch` entry, `dismiss` reason, `note`, `complete` and `reopen`.
fn clean_sends(world: &World, tag: &str, spare: &str) -> Vec<Send> {
    let s = |field: &str| format!("{SENT}{tag}-{field}");
    let answered = raised(world, &format!("ask-{tag}"), "question");
    let batched = raised(world, &format!("batch-{tag}"), "question");
    let dismissed = raised(world, &format!("dismiss-{tag}"), "question");
    let completed = raised(world, &format!("complete-{tag}"), "task");
    let batch = world.root.join(format!("batch-{tag}.json"));
    std::fs::write(
        &batch,
        json!({"answers": [{"id": batched, "text": s("batch-text")}]}).to_string(),
    )
    .expect("the batch");
    let raise = world.root.join(format!("domain-raise-{tag}.json"));
    std::fs::write(
        &raise,
        json!({
            "schema_version": 1, "dedup_key": s("raise-key"), "kind": "question",
            "title": s("raise-title"), "body": s("raise-body"), "priority": "low",
            "owner": {"session": s("raise-session"), "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null
        })
        .to_string(),
    )
    .expect("the raise");
    let mut added = lifecycle(&s("added"), &["vaulted"]);
    added["title"] = json!(format!("feat: {}", s("added-title")));
    added["task"] = json!(format!(
        "## What\n{}\n\n## Why\n{}\n\n## Acceptance criteria\n- {}",
        s("added-what"),
        s("added-why"),
        s("added-criterion")
    ));
    let item = |args: Vec<String>| Send::Item(args, Vec::new());
    vec![
        Send::Reply(
            json!({"version": 2, "completion": false, "message": s("verdict-message"), "reason": s("verdict-reason")}),
        ),
        Send::Reply(
            json!({"version": 2, "commands": [{"op": "note", "id": "later", "addressee": "worker", "text": s("note-text")}]}),
        ),
        Send::Reply(
            json!({"version": 2, "commands": [{"op": "amend", "id": "later", "text": s("amend-criteria")}]}),
        ),
        Send::Reply(
            json!({"version": 2, "commands": [{"op": "requeue", "id": spare, "amend": {"task": format!("## What\n{}\n\n## Why\nUsers.\n\n## Acceptance criteria\n- {}", s("requeue-what"), s("requeue-criterion"))}}]}),
        ),
        Send::Reply(json!({"version": 2, "commands": [{"op": "add", "node": added}]})),
        Send::Reply(
            json!({"version": 2, "commands": [{"op": "set-node-sets", "id": "later", "sets": ["members.worker.oneharness_config=./oneharness-worker.toml"]}]}),
        ),
        item(vec!["raise".into(), format!("--input={}", raise.display())]),
        item(vec![
            "answer".into(),
            answered,
            "--text".into(),
            s("answer-text"),
        ]),
        item(vec![
            "answer-batch".into(),
            "--input".into(),
            batch.display().to_string(),
        ]),
        item(vec![
            "dismiss".into(),
            dismissed.clone(),
            "--reason".into(),
            s("dismiss-reason"),
        ]),
        item(vec![
            "note".into(),
            dismissed,
            "--text".into(),
            s("note-item-text"),
        ]),
        item(vec!["complete".into(), completed.clone()]),
        item(vec!["reopen".into(), completed]),
    ]
}

/// The sends of [`clean_sends`]' kinds each carrying [`REPLY_CANARY`] in one place
/// only — the envelope's `author` or `reason`, a `note`'s text, an `amend`'s
/// criteria, a `retry`'s amended task, an `add`'s node task, a `set-node-sets`
/// value, a human item's `choice`, `actor`, `on_behalf_of`, `note` text, `dismiss`
/// reason or one `answer-batch` entry — or under a key neither type declares, each
/// beside clean message text.
fn canary_sends(world: &World, tag: &str) -> Vec<(&'static str, Send)> {
    let clean = "the clean ruling";
    let open = |what: &str| raised(world, &format!("{tag}-{what}"), "question");
    let dismissed = open("noted");
    world
        .run(&[
            "human-items",
            "dismiss",
            &dismissed,
            "--reason",
            "done with it",
        ])
        .exited(0);
    let batch = world.root.join(format!("canary-batch-{tag}.json"));
    std::fs::write(
        &batch,
        json!({"answers": [
            {"id": open("batch-clean"), "text": "clean"},
            {"id": open("batch-canary"), "text": format!("it is {REPLY_CANARY}")}
        ]})
        .to_string(),
    )
    .expect("the batch");
    let unknown_batch = world.root.join(format!("unknown-batch-{tag}.json"));
    std::fs::write(
        &unknown_batch,
        json!({"answers": [{"id": open("batch-unknown"), "text": "clean", "aside": REPLY_CANARY}]})
            .to_string(),
    )
    .expect("the batch");
    let mut retried = lifecycle("spare-d-again", &["vaulted"]);
    retried["task"] = json!(format!(
        "## What\nShip it.\n\n## Why\nUsers.\n\n## Acceptance criteria\n- {REPLY_CANARY}"
    ));
    let mut added = lifecycle("added-canary", &["vaulted"]);
    added["task"] = retried["task"].clone();
    let commands = |command: Value| json!({"version": 2, "message": clean, "commands": [command]});
    let item = |args: Vec<String>| Send::Item(args, Vec::new());
    vec![
        (
            "author",
            Send::Reply(
                json!({"version": 2, "author": REPLY_CANARY, "completion": false, "message": clean}),
            ),
        ),
        (
            "reason",
            Send::Reply(
                json!({"version": 2, "completion": false, "message": clean, "reason": REPLY_CANARY}),
            ),
        ),
        (
            "note",
            Send::Reply(commands(
                json!({"op": "note", "id": "later", "addressee": "worker", "text": REPLY_CANARY}),
            )),
        ),
        (
            "amend",
            Send::Reply(commands(
                json!({"op": "amend", "id": "later", "text": REPLY_CANARY}),
            )),
        ),
        (
            "retry",
            Send::Reply(commands(
                json!({"op": "retry", "id": "spare-d", "node": retried}),
            )),
        ),
        (
            "add",
            Send::Reply(commands(json!({"op": "add", "node": added}))),
        ),
        (
            "set-node-sets",
            Send::Reply(commands(
                json!({"op": "set-node-sets", "id": "later", "sets": [format!("members.worker.oneharness_config=./{REPLY_CANARY}.toml")]}),
            )),
        ),
        (
            "unknown-key",
            Send::Reply(
                json!({"version": 2, "completion": false, "message": clean, "aside": REPLY_CANARY}),
            ),
        ),
        (
            "unknown-nested-key",
            Send::Reply(commands(
                json!({"op": "amend", "id": "later", "text": "clean", "aside": REPLY_CANARY}),
            )),
        ),
        (
            "choice",
            item(vec![
                "answer".into(),
                open("choice"),
                "--choice".into(),
                REPLY_CANARY.into(),
            ]),
        ),
        (
            "actor",
            Send::Item(
                vec![
                    "answer".into(),
                    open("actor"),
                    "--text".into(),
                    clean.into(),
                ],
                vec![("ONEPIPELINE_LAUNCHER_SESSION", REPLY_CANARY.to_owned())],
            ),
        ),
        (
            "on-behalf-of",
            Send::Item(
                vec![
                    "answer".into(),
                    open("behalf"),
                    "--text".into(),
                    clean.into(),
                ],
                vec![("USER", REPLY_CANARY.to_owned())],
            ),
        ),
        (
            "item-note",
            item(vec![
                "note".into(),
                dismissed,
                "--text".into(),
                REPLY_CANARY.into(),
            ]),
        ),
        (
            "dismiss",
            item(vec![
                "dismiss".into(),
                open("dismissed"),
                "--reason".into(),
                REPLY_CANARY.into(),
            ]),
        ),
        (
            "answer-batch",
            item(vec![
                "answer-batch".into(),
                "--input".into(),
                batch.display().to_string(),
            ]),
        ),
        (
            "unknown-batch-key",
            item(vec![
                "answer-batch".into(),
                "--input".into(),
                unknown_batch.display().to_string(),
            ]),
        ),
    ]
}

/// What one send printed and exited with.
struct Sent {
    code: i32,
    stdout: String,
    stderr: String,
}

/// How a send is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Directly, in [`DOMAIN`].
    Direct,
    /// Directly, in no domain.
    Unsealed,
    /// From a child of `onepipeline relay --spool`, in [`DOMAIN`], whose sandbox
    /// writes nothing but the spool.
    Relayed,
}

/// The spool a relayed send is made through.
fn spool(world: &World) -> PathBuf {
    world.root.join("cleared-spool")
}

/// `command` under `onepipeline relay --spool`, its child sandboxed by `bwrap`
/// so it can write nothing outside the spool, with `command`'s variables laid
/// over the relay's own: the relay is where a cleared manager's sends run.
fn relay(world: &World, script: &str, env: &[(&'static str, String)]) -> crate::harness::Run {
    let spool = spool(world).display().to_string();
    std::fs::create_dir_all(spool.clone() + "/results").expect("the spool's results");
    let mut command = in_domain(
        world,
        &[
            "relay",
            "--spool",
            &spool,
            "--",
            "bwrap",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
            &spool,
            &spool,
            "--",
            "sh",
            "-c",
            script,
        ],
    );
    for (key, value) in env {
        command.env(key, value);
    }
    world.run_on(command, "a cleared manager's sandboxed send")
}

/// Make `send` on `run` by `route`.
fn make(world: &World, run: &str, send: &Send, correlation: &str, route: Route) -> Sent {
    let (command, stdin) = command_of(world, run, send, correlation, route != Route::Unsealed);
    if route != Route::Relayed {
        let made = world.run_with_stdin_on(command, &stdin);
        return Sent {
            code: made.code,
            stdout: made.stdout,
            stderr: made.stderr,
        };
    }
    // The same argv, run in the sandbox: its first word is this binary.
    let mut argv: Vec<String> = vec![command.get_program().to_string_lossy().into_owned()];
    argv.extend(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    let env: Vec<(&'static str, String)> = match send {
        Send::Item(_, env) => env.clone(),
        Send::Reply(_) => Vec::new(),
    };
    let input = world.root.join("relayed-input");
    std::fs::write(&input, &stdin).expect("the relayed input");
    let results = spool(world).join("results");
    let runs = world.run_file("", ".");
    let quoted: Vec<String> = argv.iter().map(|arg| format!("'{arg}'")).collect();
    let script = format!(
        "touch '{runs}/sandbox-probe' 2>/dev/null && echo writable > '{r}/probe' || echo unwritable > '{r}/probe'\n\
         {argv} < '{input}' > '{r}/stdout' 2> '{r}/stderr'; echo $? > '{r}/exit'\n",
        runs = runs.display(),
        r = results.display(),
        argv = quoted.join(" "),
        input = input.display(),
    );
    relay(world, &script, &env).exited(0);
    let read = |name: &str| std::fs::read_to_string(results.join(name)).unwrap_or_default();
    assert_eq!(
        read("probe").trim(),
        "unwritable",
        "the sandboxed child could write the run directory"
    );
    Sent {
        code: read("exit")
            .trim()
            .parse()
            .expect("the relayed send's exit"),
        stdout: read("stdout"),
        stderr: read("stderr"),
    }
}

/// Every string leaf of `value`.
fn leaves(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| leaves(item, into)),
        Value::Object(map) => map.values().for_each(|item| leaves(item, into)),
        _ => {}
    }
}

/// Each canary placement, sent by `route`, is refused with exit 2 and leaves every
/// store byte-identical, but for the one `send-held` a held reply adds to its run's journal.
fn canaries_refused(world: &World, run: &str, correlation: &str, route: Route) {
    for (what, send) in canary_sends(world, &format!("{route:?}").to_lowercase()) {
        let before = stores(world);
        let journal = world.run_file(run, "events.jsonl");
        let before_journal = std::fs::read_to_string(&journal).expect("the run's journal");
        let sent = make(world, run, &send, correlation, route);
        assert_eq!(
            sent.code, 2,
            "{route:?} {what} was not refused: {}{}",
            sent.stdout, sent.stderr
        );
        // A reply its export held is the run's own to record, and nothing else is: a write to
        // a human item names no run, and a key neither type declares is refused unexported.
        let exported = sent
            .stderr
            .contains("reply export fail: nothing was appended");
        let mut records = Vec::new();
        if exported && matches!(send, Send::Reply(_)) {
            let journal = std::fs::read_to_string(&journal).expect("the run's journal");
            records.extend(
                journal[before_journal.len()..]
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).expect("an event")),
            );
            let [hold] = &records[..] else {
                panic!("{route:?} {what} is not one record: {records:?}");
            };
            assert_eq!(hold["kind"], "send-held", "{hold}");
            // The fixture check goes by a name of its own.
            assert_eq!(
                hold["payload"],
                json!({"export": "reply", "held_by": [{"check": "other"}]}),
                "{hold}"
            );
            assert_eq!(hold["labels"], json!({"run_id": run}), "{hold}");
        }
        let mut moved = moved(&before, &stores(world));
        if !records.is_empty() {
            // The journal's append stamp, and what the engine folds of it, follow it.
            let run_dir = world.run_file(run, "");
            moved.retain(|path| {
                ![
                    "events.jsonl",
                    "events.append.json",
                    "summary.json",
                    "aim.json",
                    "checkpoint.json",
                ]
                .iter()
                .any(|name| *path == run_dir.join(name))
            });
        }
        assert_eq!(
            moved,
            Vec::<PathBuf>::new(),
            "{route:?} {what} moved a store"
        );
    }
    assert_eq!(
        holding(&world.run_file("", "."), REPLY_CANARY),
        Vec::<PathBuf>::new()
    );
}

/// Each canary-free send, made by `route`, is appended; one passed through the
/// domain's `reply` check, whose recorded content holds every caller-supplied
/// string of it, and nothing it appended holds a caller-supplied token that
/// content did not; one in no domain is appended unchecked.
fn clean_sends_appended(world: &World, run: &str, tag: &str, spare: &str, route: Route) {
    let (asked, correlation) = asking(world, run);
    for send in clean_sends(world, tag, spare) {
        let before = stores(world);
        let checked = check_calls(world).len();
        let sent = make(world, run, &send, &correlation, route);
        assert_eq!(
            sent.code, 0,
            "{route:?} {send:?}: {}{}",
            sent.stdout, sent.stderr
        );
        assert!(
            sent.stdout.trim_start().starts_with('{'),
            "no receipt: {}",
            sent.stdout
        );
        let after = stores(world);
        assert!(
            !moved(&before, &after).is_empty(),
            "{route:?} {send:?} appended nothing"
        );
        let calls = check_calls(world);
        if route == Route::Unsealed {
            assert_eq!(
                calls.len(),
                checked,
                "an unsealed send was checked: {send:?}"
            );
            continue;
        }
        assert_eq!(calls.len(), checked + 1, "{send:?} was not checked once");
        let call = &calls[checked];
        assert_eq!(call["kind"], "reply", "{call}");
        let mut exported = Vec::new();
        leaves(&call["content"], &mut exported);
        let exported_tokens: Vec<String> = exported.iter().flat_map(|text| tokens(text)).collect();
        let sent_strings = match &send {
            Send::Reply(envelope) => {
                let mut strings = Vec::new();
                leaves(envelope, &mut strings);
                assert!(call["content"].get("envelope").is_some(), "{call}");
                strings
            }
            Send::Item(args, _) => {
                let files: String = args
                    .iter()
                    .filter_map(|arg| {
                        std::fs::read_to_string(arg.trim_start_matches("--input=")).ok()
                    })
                    .collect();
                let mut strings = tokens(&args.join(" "));
                strings.extend(tokens(&files));
                strings.extend(args.iter().filter(|arg| arg.starts_with("hi-")).cloned());
                strings
            }
        };
        for string in sent_strings {
            assert!(
                exported.iter().any(|leaf| leaf.contains(&string)),
                "the export of {send:?} lacks {string:?}: {}",
                call["content"]
            );
        }
        for token in appended_tokens(&before, &after) {
            assert!(
                exported_tokens.contains(&token),
                "{send:?} appended {token:?}, which its export never carried"
            );
        }
    }
    let answered = asked.wait_with_output().expect("the ask returns");
    assert!(
        String::from_utf8_lossy(&answered.stdout).contains(&format!("{SENT}{tag}-verdict-message")),
        "{answered:?}"
    );
}

/// A cleared manager's direct sends: each canary placement is refused with exit 2
/// and every store left canary-free, holding nothing of it but that it was held; each canary-free reply and
/// human-item write passes its `reply` check, is appended as the value checked and
/// nothing beyond it; and the same sends in no domain are appended unchecked.
#[test]
fn a_cleared_managers_sends_leave_only_as_their_reply_export_passed_them() {
    let world = steered("reply-direct");
    let run = "reply-direct";
    let (asked, correlation) = asking(&world, run);
    canaries_refused(&world, run, &correlation, Route::Direct);
    stop(asked);
    clean_sends_appended(&world, run, "d", "spare-d", Route::Direct);
    clean_sends_appended(&world, run, "u", "spare-u", Route::Unsealed);
}

/// A cleared manager whose sandbox writes nothing but its relay spool: each send
/// made through `onepipeline relay` is held to the same checks as a direct one, the
/// child exiting as a direct send would; a request spooled after the relay exits is
/// never appended.
// Its child is sandboxed by `bwrap`, which is Linux's.
#[cfg(target_os = "linux")]
#[test]
fn a_sandboxed_cleared_managers_sends_take_the_same_path_through_the_relay() {
    let world = steered("reply-relayed");
    let run = "reply-relayed";
    let (asked, correlation) = asking(&world, run);
    canaries_refused(&world, run, &correlation, Route::Relayed);
    stop(asked);
    clean_sends_appended(&world, run, "r", "spare-d", Route::Relayed);
    // Spooled once the relay has exited: never answered, never appended.
    let late = json!({"verb": "reply", "args": [run], "stdin": json!({"version": 2, "commands": [{"op": "note", "id": "later", "addressee": "worker", "text": format!("{SENT}late")}]}).to_string()});
    let spooled = spool(&world).join("in").join("late.json");
    std::fs::write(&spooled, late.to_string()).expect("the late request");
    let before = stores(&world);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(
        !spool(&world).join("out").join("late.json").exists(),
        "a late request was answered"
    );
    assert_eq!(moved(&before, &stores(&world)), Vec::<PathBuf>::new());
    assert_eq!(
        holding(&world.run_file("", "."), &format!("{SENT}late")),
        Vec::<PathBuf>::new()
    );
}

/// What a sealed worker's shell command wrote to `world.root/sent-<name>`.
fn sent(world: &World, name: &str) -> String {
    std::fs::read_to_string(world.root.join(format!("sent-{name}"))).unwrap_or_default()
}

/// The shell fragment running `command`, its output and exit to `sent-<name>`.
fn sending(world: &World, name: &str, command: &str) -> String {
    let out = world
        .root
        .join(format!("sent-{name}"))
        .display()
        .to_string();
    format!("{command} > '{out}' 2>&1; echo \"exit $?\" >> '{out}'; ")
}

/// A send relayed for a cleared session is checked against that session's own
/// sealed history: a sealed worker whose turn said a `HIDDEN-` value replies and
/// answers through its dispatch's relay, and the fixture check — failing an
/// outbound value found only in the export's `history_ids` sessions, read with
/// `oneharness history show --domain` — fails the reply and the answer carrying
/// that value and passes the same sends carrying one the history never held.
#[test]
fn a_relayed_reply_is_checked_against_the_senders_own_sealed_history() {
    let world = sealed_world("reply-history");
    checks_kind(&world, "reply");
    world.script("harness.says", &format!("the value is {HIDDEN}"));
    world.script("harness.work", "public work");
    let (hidden, clean) = (
        raised(&world, "hidden", "question"),
        raised(&world, "clean", "question"),
    );
    let one = crate::harness::binary().display().to_string();
    let amend = |text: &str| {
        format!(
            "echo '{}' | {one} reply \"$ONEPIPELINE_RUN_ID\"",
            json!({"version": 2, "commands": [{"op": "amend", "id": "vaulted", "text": text}]})
        )
    };
    world.script(
        "harness.shell",
        &[
            sending(
                &world,
                "answer-hidden",
                &format!("{one} human-items answer {hidden} --text 'use {HIDDEN}'"),
            ),
            sending(
                &world,
                "answer-clean",
                &format!("{one} human-items answer {clean} --text 'use HIDDEN-000000'"),
            ),
            sending(&world, "reply-hidden", &amend(&format!("keep {HIDDEN}"))),
            sending(&world, "reply-clean", &amend("keep HIDDEN-000000")),
            sending(
                &world,
                "reply-elsewhere",
                &amend("keep HIDDEN-000000").replace("\"$ONEPIPELINE_RUN_ID\"", "another-run"),
            ),
            "true".to_owned(),
        ]
        .concat(),
    );
    let drafting = world.pr_author_graph();
    let run = "reply-history";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();
    for name in ["answer-hidden", "reply-hidden"] {
        let said = sent(&world, name);
        assert!(
            said.contains("reply export fail: nothing was appended") && said.ends_with("exit 2\n"),
            "{name}: {said}"
        );
    }
    // Each is journalled to the run its sender was dispatched by, the answer naming none itself.
    let held: Vec<(Value, Value)> = world
        .events_of(run, "send-held")
        .into_iter()
        .map(|event| (event["labels"].clone(), event["payload"].clone()))
        .collect();
    let hold = (
        json!({"run_id": run, "node": "vaulted"}),
        json!({"export": "reply", "held_by": [{"check": "other"}]}),
    );
    assert_eq!(held, [hold.clone(), hold]);
    let elsewhere = sent(&world, "reply-elsewhere");
    assert!(
        elsewhere.contains("own dispatch's run") && elsewhere.ends_with("exit 2\n"),
        "a dispatched process replied to another run: {elsewhere}"
    );
    for name in ["answer-clean", "reply-clean"] {
        let said = sent(&world, name);
        assert!(!said.ends_with("exit 2\n"), "{name}: {said}");
    }
    let replies: Vec<Value> = check_calls(&world)
        .into_iter()
        .filter(|call| call["kind"] == "reply")
        .collect();
    assert_eq!(replies.len(), 4, "{replies:?}");
    for call in &replies {
        assert!(
            call["history_ids"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty()),
            "a relayed send named no sealed history: {call}"
        );
    }
    let stored = world.run_file("", ".");
    assert_eq!(
        holding(&stored, HIDDEN),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
    assert!(
        !holding(&stored, "use HIDDEN-000000").is_empty(),
        "the clean answer was not appended"
    );
    assert!(
        !holding(&stored, "keep HIDDEN-000000").is_empty(),
        "the clean amendment was not appended"
    );
}

/// The synthetic value a sealed worker's follow-up draft carries, which the engine
/// appends nowhere.
const DRAFT_CANARY: &str = "CANARY-d4af7e";

/// The fixture filing command: it records its argv, working directory, the
/// variables the relay sets and its standard input under `filed.jsonl`, prints to
/// both streams, and exits with the status `filing.status` holds — or, for `flood`,
/// fills its standard error past a pipe's capacity before reading any input and
/// exits 0, or, for `signal`, is killed.
const FILING: &str = r#"#!/usr/bin/env python3
import json, os, sys
root = sys.argv[0].rsplit("/", 1)[0]
status = open(os.path.join(root, "filing.status")).read().strip()
if status == "flood":
    sys.stderr.write("e" * 262144)
    sys.stderr.flush()
    status = "0"
names = ["ONEHARNESS_DOMAIN", "_ONEHARNESS_DOMAIN_LIVE", "ONEPIPELINE_RUN_ID", "ONEPIPELINE_NODE_ID", "ONEPIPELINE_RELAYED", "ONEPIPELINE_RELAY_SPOOL"]
report_env = os.path.join(root, "filing.report-env")
if os.path.exists(report_env):
    names.extend(open(report_env).read().splitlines())
record = {"argv": sys.argv[1:], "cwd": os.getcwd(), "env": {name: os.environ.get(name) for name in names}, "stdin": sys.stdin.read()}
with open(os.path.join(root, "filed.jsonl"), "a") as filed:
    filed.write(json.dumps(record) + "\n")
print("filed-stdout")
sys.stderr.write("filed-stderr\n")
if status == "signal":
    os.kill(os.getpid(), 9)
sys.exit(int(status))
"#;

/// The sealed process's half: spool a `follow-up-draft` of its argv and input by
/// rename, wait for the relay's answer, and print and exit with it.
pub(super) const DRAFTING: &str = r#"import json, os, sys, time
spool = os.environ["ONEPIPELINE_RELAY_SPOOL"]
name = "draft-%d" % os.getpid()
request = {"verb": "follow-up-draft", "args": sys.argv[1:], "stdin": sys.stdin.read()}
partial = os.path.join(spool, "in", name + ".partial")
with open(partial, "w") as out:
    out.write(json.dumps(request))
os.rename(partial, os.path.join(spool, "in", name + ".json"))
answer = os.path.join(spool, "out", name + ".json")
while not os.path.exists(answer):
    time.sleep(0.1)
response = json.load(open(answer))
sys.stdout.write(response["stdout"])
sys.stderr.write(response["stderr"])
sys.exit(response["exit"])
"#;

/// Every record the fixture filing command wrote, in order.
fn filed(world: &World) -> Vec<Value> {
    std::fs::read_to_string(world.root.join("filed.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Run `run`'s one sealed node, whose worker spools a `follow-up-draft` from an
/// environment forging its run, node, domain and live area, with the relay's own
/// environment carrying `filing` as its command when given one.
fn draft_from_a_sealed_worker(world: &World, run: &str, filing: Option<&Path>) {
    let drafting = world.root.join("drafting.py");
    std::fs::write(&drafting, DRAFTING).expect("the drafting client");
    let body = world.root.join("draft-body.md");
    std::fs::write(&body, format!("## What\nFile {DRAFT_CANARY}.\n")).expect("the draft body");
    let out = |name: &str| {
        world
            .root
            .join(format!("{run}-{name}"))
            .display()
            .to_string()
    };
    world.script(
        "harness.shell",
        &format!(
            "ONEPIPELINE_RUN_ID=forged-run ONEPIPELINE_NODE_ID=forged-node ONEHARNESS_DOMAIN=forged-domain \
             _ONEHARNESS_DOMAIN_LIVE=/forged/live python3 '{drafting}' --title 'draft {DRAFT_CANARY}' \
             < '{body}' > '{stdout}' 2> '{stderr}'; echo $? > '{exit}'; true",
            drafting = drafting.display(),
            body = body.display(),
            stdout = out("stdout"),
            stderr = out("stderr"),
            exit = out("exit"),
        ),
    );
    let _ = std::fs::remove_file(world.fakes.join("harness.shell.ran"));
    let graph = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let mut start =
        world.agentgraph_cmd(&["start", &path, "--attach", "--pr-author-graph", &graph]);
    match filing {
        Some(filing) => start.env("ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT", filing),
        None => start.env_remove("ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT"),
    };
    world.run_on(start, "start the sealed drafter").settled();
}

/// A sealed worker's follow-up draft is filed outside its sandbox, under the dispatch
/// record's run, node and domain: the command the relay's environment names runs once
/// with the request's argv and input, in the launch checkout, with the dispatch's
/// live area, `ONEPIPELINE_RELAYED=1` and no spool, whatever the worker forged; the
/// worker exits with its status and standard error and none of its standard output;
/// nothing of the draft is appended anywhere; a request spooled once the dispatch has
/// ended runs nothing; and a relay with no command configured answers
/// `follow-up-draft-unconfigured` and runs nothing.
#[test]
fn a_sealed_workers_follow_up_draft_is_filed_under_its_dispatch_record() {
    let world = sealed_world("follow-up-draft");
    let config_env = onepipeline::sealed::send::CONFIG_ENV;
    world.script("turn.report-env", config_env);
    std::fs::write(world.root.join("filing.report-env"), config_env)
        .expect("the filing environment to record");
    world.script("harness.work", "public work");
    let filing = world.root.join("filing.py");
    std::fs::write(&filing, FILING).expect("the filing command");
    std::fs::write(world.root.join("filing.status"), "7").expect("its status");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&filing, std::fs::Permissions::from_mode(0o755))
            .expect("the filing command is executable");
    }
    let run = "follow-up-draft";
    draft_from_a_sealed_worker(&world, run, Some(&filing));
    let records = filed(&world);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(
        record["argv"],
        json!(["--title", format!("draft {DRAFT_CANARY}")])
    );
    assert_eq!(record["stdin"], format!("## What\nFile {DRAFT_CANARY}.\n"));
    let launch: Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file(run, "launch.json")).expect("the launch record"),
    )
    .expect("a document");
    assert_eq!(
        std::fs::canonicalize(record["cwd"].as_str().unwrap_or_default()).ok(),
        std::fs::canonicalize(launch["dir"].as_str().unwrap_or_default()).ok(),
        "{record}"
    );
    let env = &record["env"];
    assert_eq!(env["ONEHARNESS_DOMAIN"], DOMAIN, "{record}");
    assert_eq!(env["ONEPIPELINE_RUN_ID"], run, "{record}");
    assert_eq!(env["ONEPIPELINE_NODE_ID"], "vaulted", "{record}");
    let config = PathBuf::from(
        env[config_env]
            .as_str()
            .expect("the filing command receives the sealed configuration"),
    );
    assert!(config.is_absolute(), "{record}");
    assert_eq!(
        std::fs::canonicalize(&config).expect("the sealed configuration exists"),
        std::fs::canonicalize(world.graphs().join("oneharness-worker.toml"))
            .expect("the member's configuration exists"),
    );
    let turns: Vec<_> = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "turn-env"
                && call["args"][1] == config_env
                && call["args"][0]
                    .as_str()
                    .is_some_and(|prompt| prompt.contains("Ship vaulted."))
        })
        .collect();
    assert!(!turns.is_empty(), "the worker recorded no configuration");
    for turn in turns {
        assert_eq!(turn["args"][2], "set", "{turn}");
        assert_eq!(turn["args"][3], env[config_env], "{turn}");
    }
    assert_eq!(env["ONEPIPELINE_RELAYED"], "1", "{record}");
    assert_eq!(env["ONEPIPELINE_RELAY_SPOOL"], Value::Null, "{record}");
    let live = PathBuf::from(env["_ONEHARNESS_DOMAIN_LIVE"].as_str().unwrap_or_default());
    assert_eq!(
        live.parent(),
        Some(world.root.join("vault-root").join("live").as_path()),
        "the draft ran with no live area of the dispatch's: {record}"
    );
    let read = |name: &str| {
        std::fs::read_to_string(world.root.join(format!("{run}-{name}"))).unwrap_or_default()
    };
    assert_eq!(read("exit").trim(), "7");
    assert_eq!(read("stderr"), "filed-stderr\n");
    assert_eq!(read("stdout"), "");
    assert_eq!(
        holding(&world.run_file("", "."), DRAFT_CANARY),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
    // Spooled once the dispatch has ended: nothing serves it.
    let late = live.join("relay");
    std::fs::create_dir_all(late.join("in")).expect("the ended dispatch's spool");
    std::fs::create_dir_all(late.join("out")).expect("the ended dispatch's spool");
    std::fs::write(
        late.join("in").join("late.json"),
        json!({"verb": "follow-up-draft", "args": ["late"], "stdin": ""}).to_string(),
    )
    .expect("the late request");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(
        !late.join("out").join("late.json").exists(),
        "a late request was answered"
    );
    assert_eq!(
        filed(&world).len(),
        1,
        "a request spooled after the dispatch ended ran"
    );
    // A relay whose environment names no command runs nothing.
    world.script("harness.work", "public work, again");
    let unconfigured = "follow-up-draft-unset";
    draft_from_a_sealed_worker(&world, unconfigured, None);
    let read = |name: &str| {
        std::fs::read_to_string(world.root.join(format!("{unconfigured}-{name}")))
            .unwrap_or_default()
    };
    assert_eq!(read("exit").trim(), "2");
    assert!(
        read("stderr").contains("follow-up-draft-unconfigured"),
        "{}",
        read("stderr")
    );
    assert_eq!(
        filed(&world).len(),
        1,
        "an unconfigured relay ran a command"
    );
}

/// A domain process's send the export cannot carry, or whose domain cannot be
/// opened, is refused before anything is appended: a reply to a flow, a phase
/// raise, and a send given no sealed configuration to open its domain from, which
/// fails `(domain-error)`.
#[test]
fn a_send_the_reply_export_cannot_screen_is_refused() {
    let world = steered("reply-unscreenable");
    let run = "reply-unscreenable";
    let context = world.root.join("phase-context.json");
    std::fs::write(
        &context,
        json!({"owner": {"session": REPLY_CANARY}}).to_string(),
    )
    .expect("the phase context");
    let context = context.display().to_string();
    let before = stores(&world);
    let envelope =
        json!({"version": 2, "commands": [{"op": "amend", "id": "later", "text": "clean"}]})
            .to_string();
    let flow = world.run_with_stdin_on(in_domain(&world, &["reply", "--flow", "f-1"]), &envelope);
    flow.exited(2);
    assert!(flow.stderr.contains("never a flow"), "{}", flow.stderr);
    let phase = world.run_on(
        in_domain(
            &world,
            &[
                "human-items",
                "raise",
                "--phase",
                "design",
                "--context",
                &context,
            ],
        ),
        "a domain process's phase raise",
    );
    phase.exited(2);
    assert!(
        phase.stderr.contains("raises no phase item"),
        "{}",
        phase.stderr
    );
    let mut unopened = in_domain(&world, &["reply", run]);
    unopened.env_remove("ONEPIPELINE_SEALED_CONFIG");
    let unopened = world.run_with_stdin_on(unopened, &envelope);
    unopened.exited(2);
    assert!(
        unopened
            .stderr
            .contains("reply export fail (domain-error): nothing was appended"),
        "{}",
        unopened.stderr
    );
    // A live area named but unreadable gives no history to screen against.
    let mut arealess = in_domain(&world, &["reply", run]);
    arealess.env("_ONEHARNESS_DOMAIN_LIVE", world.root.join("no-such-area"));
    let arealess = world.run_with_stdin_on(arealess, &envelope);
    arealess.exited(2);
    assert!(
        arealess.stderr.contains("reply export fail (domain-error)"),
        "{}",
        arealess.stderr
    );
    // `--as` states whose words these are before the export: a contradiction is
    // refused, and nothing is checked.
    let checked = check_calls(&world).len();
    let stated = json!({"version": 2, "provenance": "user", "commands": [{"op": "amend", "id": "later", "text": "clean"}]});
    let conflicting = world.run_with_stdin_on(
        in_domain(&world, &["reply", run, "--as", "manager"]),
        &stated.to_string(),
    );
    conflicting.exited(2);
    assert_eq!(check_calls(&world).len(), checked);
    assert_eq!(moved(&before, &stores(&world)), Vec::<PathBuf>::new());
    // And agreeing, the provenance it states is part of the value exported.
    world
        .run_with_stdin_on(
            in_domain(&world, &["reply", run, "--as", "manager"]),
            &envelope,
        )
        .exited(0);
    let calls = check_calls(&world);
    assert_eq!(calls.len(), checked + 1);
    assert_eq!(
        calls[checked]["content"]["envelope"]["commands"][0]["text"], "clean",
        "{}",
        calls[checked]
    );
}

/// `onepipeline relay`, serving no dispatch, runs a `follow-up-draft` under its own
/// environment in its own working directory: a command named by no absolute path is
/// `follow-up-draft-unconfigured`, one that cannot start is refused, neither runs
/// anything; a configured one runs with the relay's variables, `ONEPIPELINE_RELAYED=1`
/// and no spool; a failing one whose sealed configuration does not open is answered as
/// it failed; and `onepipeline follow-up-draft`, which no command line of this
/// binary spells, spools nothing.
// Its child is sandboxed by `bwrap`, which is Linux's.
#[cfg(target_os = "linux")]
#[test]
fn the_relay_serving_no_dispatch_runs_a_follow_up_draft_under_its_own_environment() {
    let world = sealed_world("follow-up-draft-relay");
    let filing = world.root.join("filing.py");
    std::fs::write(&filing, FILING).expect("the filing command");
    std::fs::write(world.root.join("filing.status"), "0").expect("its status");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&filing, std::fs::Permissions::from_mode(0o755))
            .expect("the filing command is executable");
    }
    let drafting = world.root.join("drafting.py");
    std::fs::write(&drafting, DRAFTING).expect("the drafting client");
    let results = spool(&world).join("results");
    let one = crate::harness::binary().display().to_string();
    let script = format!(
        "python3 '{drafting}' --title relayed < /dev/null > '{r}/stdout' 2> '{r}/stderr'; echo $? > '{r}/exit'\n\
         '{one}' follow-up-draft --title spelled > '{r}/spelled' 2>&1; echo \"exit $?\" >> '{r}/spelled'\n",
        drafting = drafting.display(),
        r = results.display(),
    );
    let read = |name: &str| std::fs::read_to_string(results.join(name)).unwrap_or_default();
    for (configured, why) in [
        ("filing.py".to_owned(), "follow-up-draft-unconfigured"),
        (
            world.root.join("no-such-filing").display().to_string(),
            "could not start",
        ),
    ] {
        relay(
            &world,
            &script,
            &[("ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT", configured)],
        )
        .exited(0);
        assert_eq!(read("exit").trim(), "2");
        assert!(read("stderr").contains(why), "{}", read("stderr"));
        assert!(
            filed(&world).is_empty(),
            "a misconfigured relay ran a command"
        );
    }
    relay(
        &world,
        &script,
        &[
            (
                "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT",
                filing.display().to_string(),
            ),
            ("ONEPIPELINE_RUN_ID", "relays-run".to_owned()),
        ],
    )
    .exited(0);
    assert_eq!(read("exit").trim(), "0", "{}", read("stderr"));
    let records = filed(&world);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(record["argv"], json!(["--title", "relayed"]));
    assert_eq!(
        record["env"]["ONEPIPELINE_RUN_ID"], "relays-run",
        "{record}"
    );
    assert_eq!(record["env"]["ONEHARNESS_DOMAIN"], DOMAIN, "{record}");
    assert_eq!(record["env"]["ONEPIPELINE_RELAYED"], "1", "{record}");
    assert_eq!(
        record["env"]["ONEPIPELINE_RELAY_SPOOL"],
        Value::Null,
        "{record}"
    );
    assert_eq!(
        std::fs::canonicalize(record["cwd"].as_str().unwrap_or_default()).ok(),
        std::env::current_dir()
            .ok()
            .and_then(|dir| std::fs::canonicalize(dir).ok()),
        "{record}"
    );
    let spelled = read("spelled");
    assert!(!spelled.ends_with("exit 0\n"), "{spelled}");
    assert_eq!(
        filed(&world).len(),
        1,
        "`onepipeline follow-up-draft` was spooled"
    );
    // A command ended by a signal answers exit 2.
    std::fs::write(world.root.join("filing.status"), "signal").expect("its status");
    relay(
        &world,
        &script,
        &[(
            "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT",
            filing.display().to_string(),
        )],
    )
    .exited(0);
    assert_eq!(read("exit").trim(), "2", "{}", read("stderr"));
    assert_eq!(filed(&world).len(), 2);
    // A failing command whose sealed configuration does not open is answered with its own
    // exit and words, and no check named.
    std::fs::write(world.root.join("filing.status"), "7").expect("its status");
    relay(
        &world,
        &script,
        &[
            (
                "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT",
                filing.display().to_string(),
            ),
            (
                onepipeline::sealed::send::CONFIG_ENV,
                world.root.join("no-such-config").display().to_string(),
            ),
        ],
    )
    .exited(0);
    assert_eq!(read("exit").trim(), "7", "{}", read("stderr"));
    assert_eq!(read("stderr"), "filed-stderr\n");
    assert_eq!(filed(&world).len(), 3);
    // A command that fills its standard error before it reads its input, given more
    // input than a pipe holds, still finishes: the input is written beside the wait.
    std::fs::write(world.root.join("filing.status"), "flood").expect("its status");
    let body = world.root.join("flood-body.md");
    std::fs::write(&body, "i".repeat(262_144)).expect("the long body");
    let flooding = format!(
        "python3 '{drafting}' --title flooded < '{body}' > '{r}/stdout' 2> '{r}/stderr'; echo $? > '{r}/exit'\n",
        drafting = drafting.display(),
        body = body.display(),
        r = results.display(),
    );
    relay(
        &world,
        &flooding,
        &[(
            "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT",
            filing.display().to_string(),
        )],
    )
    .exited(0);
    assert_eq!(read("exit").trim(), "0", "{}", read("stderr").len());
    assert_eq!(read("stderr").len(), 262_144 + "filed-stderr\n".len());
    let records = filed(&world);
    assert_eq!(records.len(), 4, "{}", records.len());
    assert_eq!(records[3]["stdin"].as_str().map(str::len), Some(262_144));
}
