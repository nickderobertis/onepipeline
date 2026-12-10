//! The `reply` export's content, held against every record a domain-carrying
//! `onepipeline reply` appends: the contract says what is appended is exactly
//! what was checked, so no caller-supplied string — any key or value of the
//! envelope, command ids, addressees and op words included, or the identity its
//! environment carries — may reach a run's journal, its channel queues, its
//! notes, or the plan store's tasks and amendments unless that send's recorded
//! export carried it.
//!
//! The run is a real one, started through the real binary over the e2e
//! harness's world and paused on a person, so every send is applied by the
//! engine and written where the engine writes it.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its
// subprocess boundary and nothing inside the crate under test, which is driven as a real
// compiled binary; and no agent is dispatched here, because the run waits on its person
// throughout. `harness.rs` carries the same suppression and the full rationale.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use onepipeline_testfakes::profile::process::{Child, Stdio};
use serde_json::{json, Value};

use crate::harness::{agent, human, plan_of, World};

/// What every caller-supplied string of a send opens with, so the strings an
/// appended record holds can be read back out of the stores.
const SENT: &str = "sent-";

/// The session and login a cleared manager's sends run as: caller-supplied
/// strings its environment carries rather than its envelope.
const IDENTITY: [&str; 2] = ["sent-session", "sent-login"];

/// The domain a cleared manager's sends carry.
const DOMAIN: &str = "vault";

/// The `reply` check: records the export request it is handed, one file per
/// call in call order, and passes.
const RECORDING: &str = "import os, sys\n\
d = sys.argv[1]\n\
open(os.path.join(d, '%03d.json' % len(os.listdir(d))), 'w').write(sys.stdin.read())\n";

/// Every caller-supplied token — a run of `[a-z0-9-]` opening with [`SENT`] — in `text`.
pub(crate) fn tokens(text: &str) -> BTreeSet<String> {
    text.match_indices(SENT)
        .map(|(at, _)| {
            text[at..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
                .collect()
        })
        .collect()
}

/// Every string `value` holds — each string value and each object key, at every
/// depth — which for a sender's input is every caller-supplied string of it.
pub(crate) fn strings(value: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::String(text) => {
                found.insert(text.clone());
            }
            Value::Array(items) => stack.extend(items),
            Value::Object(fields) => {
                for (key, field) in fields {
                    found.insert(key.clone());
                    stack.push(field);
                }
            }
            _ => {}
        }
    }
    found.retain(|text| !text.is_empty());
    found
}

/// The lines a send wrote, by the file holding them: each line of a file it
/// created, appended to or rewrote that the file did not hold before it, so a
/// record appended to a journal and a task rewritten in the plan store are both
/// read, and nothing the stores held before the send is.
pub(crate) fn written(
    before: &BTreeMap<PathBuf, Vec<u8>>,
    after: &BTreeMap<PathBuf, Vec<u8>>,
) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    for (path, bytes) in after {
        let old = match before.get(path) {
            Some(old) if old == bytes => continue,
            Some(old) => String::from_utf8_lossy(old).into_owned(),
            None => String::new(),
        };
        let old: BTreeSet<&str> = old.lines().collect();
        let new = String::from_utf8_lossy(bytes);
        let lines: Vec<&str> = new.lines().filter(|line| !old.contains(line)).collect();
        if !lines.is_empty() {
            found.insert(path.clone(), lines.join("\n"));
        }
    }
    found
}

/// Every caller-supplied string of a send that a line it wrote holds — as written,
/// or escaped as a JSON string escapes it — and that its exported `content` does
/// not, with the file holding each. A string the content holds is one its export
/// carried, whole or inside a longer value it carried (an actor the engine spells
/// `session:<the caller's session>`).
pub(crate) fn uncarried(
    caller: &BTreeSet<String>,
    content: &Value,
    written: &BTreeMap<PathBuf, String>,
) -> Vec<(String, PathBuf)> {
    let exported = strings(content);
    caller
        .iter()
        .filter(|sent| {
            !exported
                .iter()
                .any(|carried| carried.contains(sent.as_str()))
        })
        .filter_map(|sent| {
            let escaped = Value::String(sent.clone()).to_string();
            let escaped = &escaped[1..escaped.len() - 1];
            written
                .iter()
                .find(|(_, lines)| lines.contains(sent.as_str()) || lines.contains(escaped))
                .map(|(path, _)| (sent.clone(), path.clone()))
        })
        .collect()
}

/// Every file under `roots`, by path.
pub(crate) fn stores(roots: &[PathBuf]) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut stack = roots.to_vec();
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

/// The caller-supplied tokens a send brought into the stores — held by bytes it
/// appended or rewrote and by nothing the stores held before it — by the file
/// that holds each.
pub(crate) fn appended(
    before: &BTreeMap<PathBuf, Vec<u8>>,
    after: &BTreeMap<PathBuf, Vec<u8>>,
) -> BTreeMap<String, PathBuf> {
    let held: BTreeSet<String> = before
        .values()
        .flat_map(|bytes| tokens(&String::from_utf8_lossy(bytes)))
        .collect();
    let mut found = BTreeMap::new();
    for (path, bytes) in after {
        if before.get(path) == Some(bytes) {
            continue;
        }
        for token in tokens(&String::from_utf8_lossy(bytes)) {
            if !held.contains(&token) {
                found.entry(token).or_insert_with(|| path.clone());
            }
        }
    }
    found
}

/// The world's `vault` domain, initialised, with a `reply` check recording into
/// `checks`; returns the sealed configuration a cleared manager opens it from.
fn domain(world: &World, checks: &Path) -> PathBuf {
    std::fs::create_dir_all(checks).expect("a checks directory");
    let check = world.root.join("reply-check.py");
    std::fs::write(&check, RECORDING).expect("the check");
    let declared = format!(
        "[domains.{DOMAIN}]\nroot = {:?}\nkey = {{ file = {:?} }}\nbilling = \"api-key\"\n\n\
         [[domains.{DOMAIN}.export.reply]]\nname = \"recorded\"\ncommand = [\"python3\", {:?}, {:?}]\n",
        world.root.join("vault").display().to_string(),
        world.root.join("vault.key").display().to_string(),
        check.display().to_string(),
        checks.display().to_string(),
    );
    let config = world.root.join("oneharness-sealed.toml");
    std::fs::write(&config, &declared).expect("the domain");
    let mut parsed = oneharness_core::domain::config::parse(&declared).expect("it parses");
    parsed.domain = Some(DOMAIN.to_owned());
    oneharness_core::io::confidentiality::Domain::from_config(&parsed)
        .expect("declared")
        .expect("named")
        .init()
        .expect("initialised");
    config
}

/// A question asked on `run` and left waiting, and its correlation.
fn asking(world: &World, run: &str) -> (Child, String) {
    let mut command = world.cmd(&["ask", "--timeout", "300", "what next?"]);
    command
        .env("ONEPIPELINE_RUN_ID", run)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("the ask starts");
    let mut correlation = String::new();
    world.until("the question to be queued", |world| {
        if let Some(asked) = world
            .queued_surfaces(run)
            .iter()
            .find(|surface| surface["kind"] == "planner-question")
        {
            correlation = asked["correlation"].as_str().unwrap_or_default().to_owned();
        }
        !correlation.is_empty()
    });
    (child, correlation)
}

/// The envelopes a cleared manager sends: a verdict carrying its message and
/// reason, and one of each command whose content is caller-supplied text — a
/// note, amended criteria, a requeue's amended task, an added replacement node
/// and a node's set values — every string in each of them a [`SENT`] token.
fn envelopes() -> Vec<Value> {
    let mut added = agent("sent-added", &["gate"]);
    added["task"] = json!(
        "## What\nsent-added-what\n\n## Why\nsent-added-why\n\n## Acceptance criteria\n- sent-added-criterion"
    );
    vec![
        json!({"version": 2, "completion": false,
               "message": "sent-verdict-message", "reason": "sent-verdict-reason"}),
        json!({"version": 2, "reason": "sent-note-reason", "commands": [
            {"op": "note", "id": "later", "addressee": "worker", "text": "sent-note-text"}]}),
        json!({"version": 2, "message": "sent-amend-message", "commands": [
            {"op": "amend", "id": "later", "text": "sent-amend-criteria"}]}),
        json!({"version": 2, "commands": [{"op": "requeue", "id": "spare", "amend": {"task":
            "## What\nsent-requeue-what\n\n## Why\nsent-requeue-why\n\n## Acceptance criteria\n- sent-requeue-criterion"}}]}),
        json!({"version": 2, "commands": [{"op": "add", "node": added}]}),
        json!({"version": 2, "commands": [{"op": "set-node-sets", "id": "later",
            "sets": ["members.worker.task=sent-set-task"]}]}),
    ]
}

/// Every domain-carrying `onepipeline reply` appends only caller-supplied strings
/// its own `reply` export carried, wherever the engine writes them.
#[test]
fn a_domain_carrying_reply_appends_nothing_its_reply_export_did_not_carry() {
    let world = World::new("contract-reply-export");
    // The graphs a node's members are read from, which a requeue and an add validate.
    world.write_graphs();
    let graph = world.graphs().join("node-scope.yaml").display().to_string();
    let world = world.with_env("ONEPIPELINE_NODE_GRAPH", &graph);
    let checks = world.root.join("checks");
    let config = domain(&world, &checks);
    let run = "reply-export";
    let plan = world.plan(
        run,
        &plan_of(
            run,
            vec![
                human("gate", &[]),
                agent("later", &["gate"]),
                agent("spare", &["gate"]),
            ],
        ),
    );
    world.run(&["start", &plan, "--attach"]).exited(0);
    world.waiting_driver(run);
    // The node a requeue reopens, cancelled by a send no domain screens.
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "cancel", "id": "spare"}]}).to_string(),
        )
        .exited(0);
    let roots = [world.run_file("", "."), world.store()];
    let mut last = stores(&roots);
    world.until("the run's stores to stand still", |_| {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let now = stores(&roots);
        let still = now == last;
        last = now;
        still
    });
    let (mut asked, correlation) = asking(&world, run);
    for (n, envelope) in envelopes().into_iter().enumerate() {
        let before = stores(&roots);
        // A verdict answers the pending question, and only a verdict does.
        let mut args = vec!["reply", run];
        if envelope.get("completion").is_some() {
            args.extend(["--correlation", correlation.as_str()]);
        }
        let mut command = world.cmd(&args);
        command
            .env("ONEHARNESS_DOMAIN", DOMAIN)
            .env("ONEPIPELINE_SEALED_CONFIG", &config)
            .env("ONEPIPELINE_LAUNCHER_SESSION", IDENTITY[0])
            .env("USER", IDENTITY[1])
            .env_remove("ONEPIPELINE_RELAY_SPOOL")
            .env_remove("ONEPIPELINE_RUN_ID")
            .env_remove("ONEPIPELINE_NODE_ID");
        let sent = world.run_with_stdin_on(command, &envelope.to_string());
        assert_eq!(sent.code, 0, "{envelope}: {}{}", sent.stdout, sent.stderr);
        // An applied edit's write-back to the plan store may land just after the
        // receipt: what this send appended is everything until the stores still.
        let mut after = stores(&roots);
        world.until("the send's writes to stand still", |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let now = stores(&roots);
            let still = now == after;
            after = now;
            still
        });
        let recorded: Value = serde_json::from_str(
            &std::fs::read_to_string(checks.join(format!("{n:03}.json")))
                .unwrap_or_else(|_| panic!("{envelope} was not checked")),
        )
        .expect("the export request");
        assert_eq!(recorded["kind"], "reply", "{recorded}");
        assert!(
            !checks.join(format!("{:03}.json", n + 1)).exists(),
            "{envelope} was checked more than once"
        );
        let content = &recorded["content"];
        assert!(content.get("envelope").is_some(), "{content}");
        // Every caller-supplied string of the send — each key and value of its
        // envelope, the command ids, addressees and op words among them — that a
        // line it wrote holds is one its export carried. The run and the
        // correlation it answers are addresses: each names what the engine
        // already holds, which the send's own record is filed under.
        let mut caller = strings(&envelope);
        caller.extend(IDENTITY.map(str::to_owned));
        let escaped = uncarried(&caller, content, &written(&before, &after));
        assert!(
            escaped.is_empty(),
            "{envelope} wrote caller-supplied strings its export never carried: {escaped:?}"
        );
        let carried = tokens(&content.to_string());
        let landed = appended(&before, &after);
        let sent_tokens = tokens(&envelope.to_string());
        // Every string the send carried reached some store, so the property below
        // is held over records the send really wrote.
        let unwritten: Vec<&String> = sent_tokens
            .iter()
            .filter(|token| !landed.contains_key(*token))
            .collect();
        assert!(
            unwritten.is_empty(),
            "{envelope} wrote none of {unwritten:?} anywhere"
        );
        let strays: Vec<(&String, &PathBuf)> = landed
            .iter()
            .filter(|(token, _)| !carried.contains(*token))
            .collect();
        assert!(
            strays.is_empty(),
            "{envelope} appended strings its export never carried: {strays:?}"
        );
    }
    let _ = asked.kill();
    let _ = asked.wait();
}
