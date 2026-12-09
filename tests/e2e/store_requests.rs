//! Every plan-store request a backend did not answer, on the journal of the run whose driver
//! sent it: `store-request-unanswered`.
//!
//! Each journey drives the compiled binary through a run launched from a home on the loopback
//! GitHub board (`github_loopback.py`), whose every request goes through the linked
//! `github-projects` source, and induces each outcome on that board: a write answered with a
//! non-success status, one whose connection is closed with nothing sent back, and one refused
//! by a rate limit and then answered. The profile assertions read the journals those runs
//! wrote. The closure's and the home's own requests are `closures.rs`'s.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary
// over the real `onetaskgraph` and a real HTTP server on loopback. `harness.rs` carries the
// full rationale.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::harness::World;
use crate::linear_writeback::{from_the_launch_directory, GitHubEndpoint};

/// The variable the board's source reads its token from, and the token every journey sets.
const TOKEN_ENV: &str = "ONEPIPELINE_LOOPBACK_BOARD_TOKEN";
const TOKEN: &str = "loopback-token-7f3a";

/// The run a board home's plan is read as, named for the home's title.
const RUN: &str = "github-edits";

/// The board home, by its qualified id.
const HOME: &str = "board:plan";

/// The kind under test.
const KIND: &str = "store-request-unanswered";

/// The task whose write-back each journey faults, named so that neither its title nor its body
/// can be mistaken for a word of a report.
const TASK: &str = "quartzwork";

/// The twelve members of the store's report, which are the payload's.
const FIELDS: [&str; 12] = [
    "source",
    "sent_at",
    "operation",
    "kind",
    "attempt",
    "request_bytes",
    "response_bytes",
    "idle_ms",
    "elapsed_ms",
    "outcome",
    "http_status",
    "error",
];

/// A world whose loopback board holds [`TASK`], and `anchor` blocked by it, under a home open at
/// `In Progress`, and the launch directory whose `onetaskgraph.yaml` declares that board alone.
fn board_world(name: &str) -> (World, GitHubEndpoint, PathBuf) {
    let world = World::new(name).with_env(TOKEN_ENV, TOKEN);
    let served = GitHubEndpoint::serve_plan(
        &world,
        &json!({"tasks": {TASK: [], "anchor": [TASK]}, "status": "In Progress"}),
    );
    let launch = world.root.join("launch");
    std::fs::create_dir_all(&launch).expect("the launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  board:\n    plugin: github-projects\n    config:\n      owner: generic\n      \
             project_number: 1\n      token_env: {TOKEN_ENV}\n      endpoint: {}/graphql\n      \
             status_mapping:\n        todo: Todo\n        queued: Queued\n        \
             in-progress: In Progress\n        unknown: Needs Attention\n        \
             done: {{ task: Done, project: Shipped }}\n        cancelled: Canceled\n",
            served.url.trim()
        ),
    )
    .expect("the store configuration");
    (world, served, launch)
}

/// `args` of the binary, configured by the launch directory alone.
fn from_launch(world: &World, launch: &Path, args: &[&str]) -> crate::harness::Run {
    let command = from_the_launch_directory(world, launch, args);
    world.run_on(command, &args.join(" "))
}

/// The board's card for `task`.
fn card(served: &GitHubEndpoint, task: &str) -> Value {
    served.state()["issues"][task]["status"].clone()
}

/// Drive the run to its end with the write-back of [`TASK`]'s settlement meeting `faults`, one
/// write each: [`TASK`] is dispatched and held, the faults are armed once that dispatch's
/// projection has landed, [`TASK`] is let go, and `anchor` — which it unblocks, and which keeps
/// the driver, and so the write-back's retries, alive — only once the board has met every fault
/// and shows [`TASK`] done. Read after the driver has exited.
fn driven_through(name: &str, faults: &[&str]) -> (World, GitHubEndpoint) {
    let (world, served, launch) = board_world(name);
    world.script(&format!("{TASK}.wait"), "hold");
    world.script("anchor.wait", "hold");
    from_launch(&world, &launch, &["start", HOME, "--detach"]).exited(0);
    world.until("the dispatch to be projected", |_| {
        card(&served, TASK) == "In Progress"
    });
    if !faults.is_empty() {
        served.task_faults(faults);
    }
    world.release(&format!("{TASK}.go"));
    world.until(
        "the board to meet every fault and take the settlement",
        |_| served.unanswered().len() == faults.len() && card(&served, TASK) == "Done",
    );
    world.release("anchor.go");
    world.until("the run to settle", |world| {
        world.run_file(RUN, "result.json").is_file()
    });
    world.until_driver_exited(RUN);
    (world, served)
}

/// The payload of every event of the kind under test in the run's journal, each held to the
/// report's twelve members and no other.
fn journalled(world: &World) -> Vec<Value> {
    world
        .events_of(RUN, KIND)
        .into_iter()
        .map(|event| {
            let payload = event["payload"].as_object().expect("a payload").clone();
            let mut named: Vec<&str> = payload.keys().map(String::as_str).collect();
            named.sort_unstable();
            let mut stated = FIELDS.to_vec();
            stated.sort_unstable();
            assert_eq!(named, stated, "{event}");
            Value::Object(payload)
        })
        .collect()
}

/// The one journalled payload whose `outcome` is `outcome`.
fn the_one(payloads: &[Value], outcome: &str) -> Value {
    let matching: Vec<&Value> = payloads
        .iter()
        .filter(|payload| payload["outcome"] == outcome)
        .collect();
    assert_eq!(matching.len(), 1, "{outcome}: {payloads:#?}");
    matching[0].clone()
}

/// The lines `monitor` prints of the kind under test, read through `filter` — or the shipped
/// default where there is none.
fn shown(world: &World, filter: Option<&str>) -> Vec<String> {
    let mut args = vec!["monitor", RUN];
    if let Some(filter) = filter {
        args.extend(["--filter", filter]);
    }
    let monitor = world.run(&args);
    monitor.exited(0);
    monitor
        .stdout
        .lines()
        .filter(|line| line.contains(KIND))
        .map(str::to_owned)
        .collect()
}

/// A board that answers one write of a settlement's write-back with an HTTP 502 and closes the
/// connection of another with nothing sent back, and answers everything else: the journal
/// holds exactly one event for each of the two — `refused` with the status the board sent, and
/// `transport-error` with no status and the error's text — and none for any request the board
/// answered. Neither names the credential, the task's title or its body. Both are shown by the
/// default profile and by `detailed`.
#[test]
fn a_request_the_board_refuses_or_closes_is_journalled_once_and_an_answered_one_never() {
    let (world, served) = driven_through("store-requests-unanswered", &["fail-once", "close"]);
    let payloads = journalled(&world);
    let unanswered = served.unanswered();
    assert_eq!(unanswered.len(), 2, "{unanswered:#?}");
    assert_eq!(payloads.len(), unanswered.len(), "{payloads:#?}");
    let answered = served.state()["log"].as_array().map_or(0, Vec::len) - unanswered.len();
    assert!(answered > 0, "the board answered nothing");

    let refused = the_one(&payloads, "refused");
    assert_eq!(refused["http_status"], unanswered[0]["status"], "{refused}");
    assert_eq!(refused["http_status"], 502, "{refused}");
    assert_eq!(refused["error"], Value::Null, "{refused}");
    let closed = the_one(&payloads, "transport-error");
    assert_eq!(unanswered[1]["status"], Value::Null, "{unanswered:#?}");
    assert_eq!(closed["http_status"], Value::Null, "{closed}");
    assert!(closed["error"].is_string(), "{closed}");
    for payload in &payloads {
        assert_eq!(payload["source"], "board", "{payload}");
        assert_eq!(payload["kind"], "mutation", "{payload}");
        assert!(payload["sent_at"].is_string(), "{payload}");
        assert!(payload["operation"].is_string(), "{payload}");
        assert!(payload["attempt"].is_u64(), "{payload}");
        assert!(payload["request_bytes"].is_u64(), "{payload}");
        assert!(payload["elapsed_ms"].is_u64(), "{payload}");
    }

    for event in world.events_of(RUN, KIND) {
        let text = event.to_string();
        for private in [TOKEN, TASK, "So the run can settle"] {
            assert!(
                !text.contains(private),
                "an event holds {private:?}: {text}"
            );
        }
        assert_eq!(event["labels"].get("significance"), None, "{event}");
    }
    for filter in [None, Some("detailed")] {
        let lines = shown(&world, filter);
        assert_eq!(lines.len(), 2, "{filter:?}: {lines:#?}");
        for outcome in ["refused", "transport-error"] {
            assert_eq!(
                lines.iter().filter(|line| line.contains(outcome)).count(),
                1,
                "{filter:?} {outcome}: {lines:#?}"
            );
        }
    }
}

/// A board that refuses one write with a rate limit and answers the retry of it: the journal
/// holds exactly one event, for the first attempt — `rate-limited`, with the status the board
/// sent and stamped `significance: progress` — and none for the retry, and the board took the
/// write once. The default profile leaves that event out and `detailed` shows it.
#[test]
fn a_rate_limited_request_is_journalled_as_progress_and_its_answered_retry_is_not() {
    let (world, served) = driven_through("store-requests-rate-limited", &["rate-limit"]);
    let events = world.events_of(RUN, KIND);
    let payloads = journalled(&world);
    assert_eq!(payloads.len(), 1, "{payloads:#?}");
    let limited = &payloads[0];
    assert_eq!(limited["outcome"], "rate-limited", "{limited}");
    assert_eq!(limited["attempt"], 1, "{limited}");
    assert_eq!(limited["http_status"], 429, "{limited}");
    assert_eq!(
        events[0]["labels"]["significance"], "progress",
        "{events:#?}"
    );

    // The write as the board logged it: sent twice, refused once, so taken once.
    let unanswered = served.unanswered();
    assert_eq!(unanswered.len(), 1, "{unanswered:#?}");
    let sent = served.state()["log"]
        .as_array()
        .expect("the board's log")
        .iter()
        .filter(|request| {
            request["query"] == unanswered[0]["query"]
                && request["variables"] == unanswered[0]["variables"]
        })
        .count();
    assert_eq!(
        sent - unanswered.len(),
        1,
        "the write landed {sent} times less one"
    );

    assert_eq!(shown(&world, None), Vec::<String>::new());
    let detailed = shown(&world, Some("detailed"));
    assert_eq!(detailed.len(), 1, "{detailed:#?}");
    assert!(detailed[0].contains("rate-limited"), "{detailed:#?}");
}

/// A run whose every request the board answers journals none.
#[test]
fn a_run_whose_every_request_is_answered_journals_none() {
    let (world, served) = driven_through("store-requests-answered", &[]);
    assert_eq!(served.unanswered(), Vec::<Value>::new());
    assert!(!served.state()["log"]
        .as_array()
        .expect("the log")
        .is_empty());
    assert_eq!(world.events_of(RUN, KIND), Vec::<Value>::new());
}

/// Every file under `root`, by its path, with its length and when it was last written.
fn files_under(root: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)
            .expect("a readable directory")
            .flatten()
        {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if let Ok(modified) = metadata.modified() {
                found.insert(entry.path(), (metadata.len(), modified));
            }
        }
    }
    found
}

/// `plan review` over the board home, its hook passing every record, where the board closes the
/// connection of the first attestation write with nothing sent back — a verb that drives no
/// run. It exits non-zero and its stderr carries the store's own error for that request, naming
/// the operation and how long the source had been idle; the runs root holds no run and no
/// journal, and no file the command created or changed anywhere under the world holds a record
/// of the kind under test or a member of that request's report.
#[test]
fn a_verb_outside_any_run_prints_the_stores_error_and_journals_nothing() {
    let (world, served, launch) = board_world("store-requests-no-run");
    let hook = crate::harness::posix_script(&world.root, "review-hook", "cat > /dev/null\nexit 0");
    served.task_faults(&["close"]);
    let before = files_under(&world.root);
    let review = from_launch(
        &world,
        &launch,
        &[
            "plan",
            "review",
            HOME,
            "--kind",
            "plan-review",
            "--bar",
            "sha256:the-bar",
            "--by",
            "review-plan",
            "--plan-edit-hook",
            &hook.display().to_string(),
        ],
    );
    assert_ne!(review.code, 0, "{}", review.stderr);
    let unanswered = served.unanswered();
    assert_eq!(unanswered.len(), 1, "{unanswered:#?}");
    assert_eq!(unanswered[0]["status"], Value::Null, "{unanswered:#?}");
    for said in [
        "GitHub GraphQL request failed while updating an issue",
        "after this source's previous response",
        "connection closed before message completed",
    ] {
        assert!(review.stderr.contains(said), "{said:?}: {}", review.stderr);
    }

    assert!(
        !world.runs.exists() || files_under(&world.runs).is_empty(),
        "the runs root holds {:#?}",
        files_under(&world.runs)
    );
    for (path, written) in files_under(&world.root) {
        if before.get(&path) == Some(&written) {
            continue;
        }
        let text =
            String::from_utf8_lossy(&std::fs::read(&path).expect("a readable file")).into_owned();
        for member in [
            KIND,
            "transport-error",
            "request_bytes",
            "idle_ms",
            "elapsed_ms",
            "sent_at",
        ] {
            assert!(
                !text.contains(member),
                "{} holds {member:?}: {text}",
                path.display()
            );
        }
    }
}
