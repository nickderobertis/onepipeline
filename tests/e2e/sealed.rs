//! Sealed nodes: a node whose dispatch graph is sealed in a oneharness
//! confidentiality domain, run through the real `oneagentgraph`, the real linked
//! `oneharness-core` and `onevcs`, with only the paid model turn replaced by
//! `fake-claude`.
//!
//! Each journey declares its domain in its own oneharness configuration under the
//! world's temporary directory, with a fixture `branch` export check that fails on a
//! synthetic canary string and records every call it gets.

// llmlint: ignore-file[e2e_not_mocked] the layer under test is the engine's sealed
// dispatch and closeout, and every layer of it is real: the sibling's compiled binary
// runs the sealed member, the linked `oneharness-core` opens the domain and runs its
// export checks, and the linked `onevcs` places, prepares and releases the sealed
// session against a real bare origin. The paid model turn is the only stand-in.

use std::path::{Path, PathBuf};

use crate::harness::{git, lifecycle, plan_of, World};

// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the sandboxed relay journeys
// run the real Claude Code and Codex CLIs against the engine's sealed dispatch, its
// relay and its export path together, so they sit behind the crate's edge as these do.
#[path = "sealed_sandbox.rs"]
mod sandbox;

// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the open-network journeys run
// the real Claude Code and Codex CLIs in a sealed two-party node through the engine's dispatch,
// its publication and its retry together, so they sit behind the crate's edge as these do.
// Linux alone, as the sandboxed relay journeys' helpers they use are.
#[cfg(target_os = "linux")]
#[path = "sealed_network.rs"]
mod network;

// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the reply-export journeys drive
// `driver`'s reply arm, `human_items`' writes, the sealed relay and `executor`'s dispatch relay
// against the linked `oneharness-core` domain, so the crate is the narrowest edge they can
// honestly sit behind — the grounds `mod sealed` states in `tests/e2e/main.rs`.
#[path = "sealed_reply.rs"]
mod reply;

// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] these journeys hold a sealed
// branch through the engine's dispatch, closeout, domain store and human items together, so
// they sit behind the crate's edge as `mod reply` does.
#[path = "sealed_held_by.rs"]
mod held_by;

// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] these journeys run a host's
// command between the engine's dispatch and its export, hold and re-export of a sealed branch,
// so they sit behind the crate's edge as `mod held_by` does.
#[path = "sealed_command.rs"]
mod command;
use serde_json::{json, Value};

/// The synthetic value only a sealed node's work carries.
const CANARY: &str = "CANARY-7f3a9c";

/// The value a sealed turn's history holds and nothing the check is told about:
/// a check finds it only by reading the export's `history_ids`.
const HIDDEN: &str = "HIDDEN-41c9e2";

/// The fixture export check every journey's domain runs, for every kind it
/// declares: it records each call's input under `checks/`, and fails one whose
/// outbound text carries [`CANARY`] — a `branch`'s added line passing where the base
/// already holds that line at that path, read with `git -C <checkout> show` — or
/// carries any `HIDDEN-` value the sealed sessions its `history_ids` name hold, read
/// with `oneharness history show --domain`, its conversation records alone. Flag files in the world's root change
/// it: `check.late` is written into the live worktree on the first call only, which
/// then passes; `check.restless` writes a new file there on every call, which
/// passes; `check.pass` passes every call.
const CHECK: &str = r#"import json, os, re, subprocess, sys, glob
root, cli, config = sys.argv[1], sys.argv[2], sys.argv[3]
calls = os.path.join(root, "checks")
os.makedirs(calls, exist_ok=True)
request = json.load(sys.stdin)
n = len(os.listdir(calls))
with open(os.path.join(calls, "call-%d.json" % n), "w") as out:
    json.dump(request, out)
if os.path.exists(os.path.join(root, "check.restless")):
    for worktree in glob.glob(os.path.join(os.environ["ONEHARNESS_DOMAIN_ROOT"], "live", "*", "work", "onevcs", "*", "*", "worktree")):
        with open(os.path.join(worktree, "restless-%d.md" % n), "w") as out:
            out.write("public %d\n" % n)
    sys.exit(0)
late = os.path.join(root, "check.late")
if n == 0 and os.path.exists(late):
    for worktree in glob.glob(os.path.join(os.environ["ONEHARNESS_DOMAIN_ROOT"], "live", "*", "work", "onevcs", "*", "*", "worktree")):
        with open(os.path.join(worktree, "late.md"), "w") as out:
            out.write(open(late).read())
    sys.exit(0)
if os.path.exists(os.path.join(root, "check.pass")):
    sys.exit(0)
content = request["content"]
if request["kind"] == "branch":
    path, outbound = None, []
    for line in content["diff"].splitlines():
        if line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else None
        elif line.startswith("+") and not line.startswith("+++"):
            outbound.append((path, line[1:]))
else:
    outbound = [(None, str(value)) for value in content.values()]
base = content.get("base") if isinstance(content, dict) else None
history = ""
for history_id in request["history_ids"]:
    shown = subprocess.run([cli, "history", "show", "--domain", os.environ["ONEHARNESS_DOMAIN"], "--config", config, "--format", "json", "--all-time", history_id], capture_output=True, text=True)
    # The conversation's own records: what the turns were handed and did, never the
    # live area's files the session's archive also carries.
    for record in shown.stdout.splitlines():
        try:
            parsed = json.loads(record)
        except ValueError:
            continue
        if parsed.get("type") in ("run-started", "event"):
            history += record
for path, line in outbound:
    if "CANARY" in line:
        held = ""
        if base and path:
            held = subprocess.run(["git", "-C", base["checkout"], "show", "%s:%s" % (base["commit"], path)], capture_output=True, text=True).stdout
        if line not in held.splitlines():
            sys.exit(1)
    for value in re.findall(r"HIDDEN-[0-9a-f]+", line):
        if value in history:
            sys.exit(1)
sys.exit(0)
"#;

/// A canary a surface kind can carry: a kind is lowercase.
const KIND_CANARY: &str = "canary-7f3a9c";

/// The domain every journey here seals its node in.
const DOMAIN: &str = "vault";

/// A world whose node-scope worker can be sealed in [`DOMAIN`]: the domain declared
/// in the worker's own oneharness configuration — its root and key under the world —
/// with a fixture `branch` check that records each call's input under
/// `checks/` and fails one carrying [`CANARY`]. The domain is initialised.
fn sealed_world(name: &str) -> World {
    sealed_world_on(name, Harness::ClaudeCode)
}

/// Which harness a sealed world's worker runs on, through its cleared API-key twin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Harness {
    ClaudeCode,
    Codex,
}

impl Harness {
    /// The harness id oneharness selects it by.
    fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }

    /// The variable its API key is read from.
    fn key_env(self) -> &'static str {
        match self {
            Self::ClaudeCode => "ANTHROPIC_API_KEY",
            Self::Codex => "OPENAI_API_KEY",
        }
    }
}

/// [`sealed_world`], its worker on `harness`.
fn sealed_world_on(name: &str, harness: Harness) -> World {
    let world = World::new(name);
    crate::harness::human_items_on(&world);
    world.write_graphs();
    world.repository("local-direct", &[]);
    let checks = world.root.join("checks");
    std::fs::create_dir_all(&checks).expect("the checks directory");
    let check = world.root.join("check.py");
    std::fs::write(&check, CHECK).expect("the check is written");
    let root = world.root.join("vault-root");
    let key = world.root.join("vault.key");
    // The worker's own configuration, written whole: an API-key-billed domain and
    // the cleared Claude Code variant a sealed run selects, with a synthetic key the
    // double's account handshake answers to.
    let config = format!(
        "run_mode = \"fallback\"\nharnesses = [\"{id}:cleared\"]\n\n\
         [env]\n{key_env} = \"synthetic-key\"\n\n\
         [domains.{DOMAIN}]\nroot = {root:?}\nkey = {{ file = {key:?} }}\nbilling = \"api-key\"\n\n\
         [[domains.{DOMAIN}.export.branch]]\nname = \"canary\"\ncommand = [\"python3\", {check:?}, {world_root:?}, {cli:?}, {config:?}]\n\n\
         [harness.{id}.variant.cleared]\nbilling = \"api-key\"\ncleared_domains = [\"{DOMAIN}\"]\n",
        id = harness.id(),
        key_env = harness.key_env(),
        root = root.display().to_string(),
        key = key.display().to_string(),
        check = check.display().to_string(),
        world_root = world.root.display().to_string(),
        cli = crate::harness::double("oneharness-cli").display().to_string(),
        config = world.graphs().join("oneharness-worker.toml").display().to_string(),
    );
    std::fs::write(world.graphs().join("oneharness-worker.toml"), &config)
        .expect("the domain is declared");
    let mut parsed =
        oneharness_core::domain::config::parse(&config).expect("the declaration parses");
    parsed.domain = Some(DOMAIN.to_owned());
    oneharness_core::io::confidentiality::Domain::from_config(&parsed)
        .expect("the domain is declared")
        .expect("the domain is named")
        .init()
        .expect("the domain initialises");
    // The node-scope graph at the runner's own schema, which is the one a member's
    // `domain` is read at.
    std::fs::write(
        world.graphs().join("node-scope.yaml"),
        format!(
            "version: {}\nname: node-scope\nmembers:\n  worker:\n    kind: oneharness\n    \
             oneharness_config: ./oneharness-worker.toml\n",
            oneagentgraph::config::SCHEMA_VERSION
        ),
    )
    .expect("the node-scope graph is written");
    world
}

/// A lifecycle node sealed in [`DOMAIN`] by its one `onepipeline.sets` entry.
fn sealed(id: &str) -> Value {
    let mut node = lifecycle(id, &[]);
    node["sets"] = json!([format!("members.worker.domain={DOMAIN}")]);
    node
}

/// Every text-free item a sealed node's failed export raised, as the host's
/// human-item journal recorded each one raised.
fn sealed_items(world: &World) -> Vec<Value> {
    let journal = world
        .run_file("", ".")
        .join("human-items")
        .join("events.ndjson");
    std::fs::read_to_string(&journal)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["kind"] == "human-item-raised")
        .map(|event| event["payload"].clone())
        .filter(|item| item["item"]["title"] == "A sealed node is waiting on a cleared person")
        .collect()
}

/// The one item a held `kind` export of node `vaulted` raised names only the node,
/// its domain, the kind, the verdict and its sealed history ids, blocks the node's
/// work at priority `high`, and carries no canary.
fn one_text_free_item(world: &World, kind: &str, item_kind: &str, verdict: &str) {
    let items = sealed_items(world);
    assert_eq!(items.len(), 1, "{items:?}\n{}", world.dump());
    let item = &items[0]["item"];
    assert!(
        !item.to_string().contains(CANARY),
        "the item carries the canary: {item}"
    );
    assert_eq!(item["kind"], item_kind, "{item}");
    assert_eq!(item["priority"], "high", "{item}");
    assert_eq!(item["block"]["node"], "vaulted", "{item}");
    let body = item["body"].as_str().unwrap_or_default();
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines[0], "node: vaulted", "{body}");
    assert_eq!(lines[1], format!("domain: {DOMAIN}"), "{body}");
    assert_eq!(lines[2], format!("kind: {kind}"), "{body}");
    assert_eq!(lines[3], format!("verdict: {verdict}"), "{body}");
    assert!(lines[4].starts_with("sealed history ids: "), "{body}");
    assert!(
        body.contains(&format!("oneharness history show --domain {DOMAIN} <id>")),
        "{body}"
    );
}

/// Every check call's input, in call order.
pub(super) fn check_calls(world: &World) -> Vec<Value> {
    let dir = world.root.join("checks");
    let mut calls: Vec<(usize, Value)> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let n = name
                        .strip_prefix("call-")?
                        .strip_suffix(".json")?
                        .parse()
                        .ok()?;
                    let text = std::fs::read_to_string(entry.path()).ok()?;
                    Some((n, serde_json::from_str(&text).ok()?))
                })
                .collect()
        })
        .unwrap_or_default();
    calls.sort_by_key(|(n, _)| *n);
    calls.into_iter().map(|(_, call)| call).collect()
}

/// Every file under `dir`, read as bytes, that holds `needle`.
fn holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(kind)
                    if kind.is_file()
                        && std::fs::read(&path).is_ok_and(|bytes| {
                            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
                        }) =>
                {
                    found.push(path);
                }
                _ => {}
            }
        }
    }
    found
}

/// Whether any object `repo` holds — loose or packed, reachable or not — carries
/// `needle` once decompressed.
fn objects_holding(world: &World, repo: &Path, needle: &str) -> Vec<String> {
    let listed = git(
        world,
        repo,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ],
    );
    listed
        .lines()
        .filter(|id| git(world, repo, &["cat-file", "-p", id]).contains(needle))
        .map(str::to_owned)
        .collect()
}

/// A sealed node whose worktree is canary-free passes its `branch` check and is
/// published to the bare origin as one commit on the base carrying the node's
/// title; the check received the branch's diff, its paths and the base checkout and
/// commit; the node's dispatch is journalled with its domain; no live area is left.
#[cfg(unix)]
#[test]
fn a_sealed_nodes_clean_branch_is_released_as_one_commit_on_the_base() {
    let world = sealed_world("sealed-release");
    world.script("harness.work", "public work");
    let drafting = world.pr_author_graph();
    let run = "sealed-release";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let base = git(
        &world,
        &world.root.join("origin.git"),
        &["rev-parse", "main"],
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .exited(0)
        .settled();

    let origin = world.root.join("origin.git");
    let log = git(&world, &origin, &["log", "--format=%P %s", "main"]);
    let first = log.lines().next().expect("main has a commit");
    assert_eq!(
        first,
        format!("{} feat: ship vaulted", base.trim()),
        "main's tip is not one commit on the base carrying the title: {log}\n{}",
        world.dump()
    );
    let calls = check_calls(&world);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let content = &calls[0]["content"];
    assert_eq!(calls[0]["kind"], "branch");
    assert_eq!(content["title"], "feat: ship vaulted");
    assert_eq!(content["paths"], json!(["work.md"]));
    assert!(
        content["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("+public work")),
        "{content}"
    );
    assert_eq!(content["base"]["commit"], json!(base.trim()));
    assert!(
        Path::new(content["base"]["checkout"].as_str().unwrap_or_default()).is_absolute(),
        "{content}"
    );
    let dispatched: Vec<Value> = world
        .events_of(run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "vaulted")
        .collect();
    assert_eq!(dispatched[0]["payload"]["domain"], DOMAIN, "{dispatched:?}");
    let live = world.root.join("vault-root").join("live");
    assert_eq!(
        std::fs::read_dir(&live).map(Iterator::count).unwrap_or(0),
        0,
        "a live area outlived the run"
    );
}

/// A sealed node whose work carries the canary fails its `branch` check: nothing is
/// published, the node settles `export-held`, the bundle is kept only in the domain
/// store, no live area is left, the text-free item is raised, and the canary is in
/// no object of the shared execution checkout or the bare origin, and nowhere in
/// the run's directory.
#[cfg(unix)]
#[test]
fn a_sealed_nodes_failing_branch_is_held_and_nothing_crosses() {
    let world = sealed_world("sealed-held");
    world.script("harness.work", &format!("secret {CANARY}"));
    let drafting = world.pr_author_graph();
    let run = "sealed-held";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let origin = world.root.join("origin.git");
    let base = git(&world, &origin, &["rev-parse", "main"]);
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();

    assert_eq!(
        git(&world, &origin, &["rev-parse", "main"]),
        base,
        "a held branch was published"
    );
    let settled: Vec<Value> = world
        .events_of(run, "node-settled")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "vaulted")
        .collect();
    assert_eq!(
        settled.last().map(|e| &e["payload"]["outcome"]),
        Some(&json!("export-held"))
    );
    assert!(
        settled
            .last()
            .is_some_and(|e| e["payload"].get("detail").is_none()),
        "{settled:?}"
    );
    for repo in [origin.clone(), world.root.join("service")] {
        assert_eq!(
            objects_holding(&world, &repo, CANARY),
            Vec::<String>::new(),
            "{}",
            repo.display()
        );
    }
    assert_eq!(
        holding(&world.run_file(run, "."), CANARY),
        Vec::<PathBuf>::new()
    );
    let live = world.root.join("vault-root").join("live");
    assert_eq!(
        std::fs::read_dir(&live).map(Iterator::count).unwrap_or(0),
        0
    );
    let held = std::fs::read_to_string(
        world
            .run_file(run, ".")
            .join("sealed")
            .join("vaulted.held.json"),
    )
    .expect("the held branch is recorded");
    assert!(held.contains("vault:onepipeline-held/"), "{held}");
    // The domain's check has a name of its own, which no record repeats.
    let other = json!([{"check": "other"}]);
    let record: Value = serde_json::from_str(&held).expect("the held record is JSON");
    assert_eq!(record["held_by"], other, "{held}");
    assert_eq!(settled[settled.len() - 1]["payload"]["held_by"], other);
    let item = sealed_items(&world)[0]["item"]["body"].to_string();
    assert!(
        item.contains("\\nheld by: other\\n") && !item.contains("canary"),
        "{item}"
    );
    assert_eq!(
        holding(&world.root.join("vault-root"), CANARY),
        Vec::<PathBuf>::new(),
        "the domain store holds plaintext"
    );
    one_text_free_item(&world, "branch", "task", "fail");
}

/// A plan whose node's members resolve to different domains is refused at load,
/// naming each member's, and nothing is launched.
#[cfg(unix)]
#[test]
fn a_node_whose_members_resolve_to_different_domains_is_refused_at_load() {
    let world = sealed_world("sealed-mixed");
    std::fs::write(
        world.graphs().join("two-members.yaml"),
        format!(
            "version: {}\nname: two-members\nmembers:\n  worker:\n    kind: oneharness\n    \
             oneharness_config: ./oneharness-worker.toml\n  helper:\n    kind: oneharness\n    \
             oneharness_config: ./oneharness-worker.toml\n",
            oneagentgraph::config::SCHEMA_VERSION
        ),
    )
    .expect("the two-member graph is written");
    let mut node = sealed("mixed");
    node["agent_graph"] = json!(world
        .graphs()
        .join("two-members.yaml")
        .display()
        .to_string());
    let run = "sealed-mixed";
    let path = world.plan(run, &plan_of(run, vec![node]));
    // `plan check` refuses it as `start` does, naming the node and its members.
    let checked = world.run(&["plan", "check", &path, "--json"]);
    let answer: Value = serde_json::from_str(checked.stdout.trim()).expect("one object");
    assert_eq!(answer["accepted"], false, "{answer}");
    assert!(
        answer["refusals"]
            .as_array()
            .is_some_and(|refusals| refusals.iter().any(|refusal| {
                refusal["node"] == "mixed"
                    && refusal["reason"].as_str().is_some_and(|reason| {
                        reason.contains("members resolve to different domains")
                    })
            })),
        "`plan check` did not refuse the mixed node: {answer}"
    );
    assert_ne!(checked.code, 0, "{answer}");
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .exited(crate::harness::REFUSED)
        .err_has("members resolve to different domains")
        .err_has(&format!("worker={DOMAIN}"))
        .err_has("helper=none");
    assert!(
        !world.run_file(run, "launch.json").exists(),
        "a refused plan was launched"
    );
}

/// An edit that would change a node's domain — a `set-node-sets` into one or out of
/// one, a `set-run-node-sets` for every unsettled node at once, a `retry` and a
/// `requeue`'s `amend` — is rejected as `domain-change`, naming the node and both
/// domains, and commits nothing; an edit that keeps every node's domain commits.
#[cfg(unix)]
#[test]
fn an_edit_changing_a_nodes_domain_is_rejected_and_changes_nothing() {
    let world = sealed_world("sealed-edits");
    let run = "sealed-edits";
    world.script("held.wait", "hold");
    // Each node under the world's own node-scope graph, at the schema a member's
    // `domain` is read at.
    let graph = world.graphs().join("node-scope.yaml").display().to_string();
    let node = |id: &str, deps: &[&str]| {
        let mut node = crate::harness::agent(id, deps);
        node["agent_graph"] = json!(graph);
        node
    };
    let mut vaulted = node("vaulted", &["held"]);
    vaulted["sets"] = json!([format!("members.worker.domain={DOMAIN}")]);
    world.script("flaky.fail", "1");
    let mut parked = node("parked", &[]);
    parked["parked"] = json!(true);
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![
                node("held", &[]),
                node("plain", &["held"]),
                vaulted,
                node("flaky", &[]),
                parked,
            ],
        ),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("a node to be in flight", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    let reply = |commands: Value| {
        world.run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": commands}).to_string(),
        )
    };
    reply(json!([{"op": "set-node-sets", "id": "plain", "sets": [format!("members.worker.domain={DOMAIN}")]}]))
        .exited(crate::harness::REFUSED)
        .err_has(&format!("domain-change: plain none -> {DOMAIN}"));
    reply(json!([{"op": "set-node-sets", "id": "vaulted", "sets": []}]))
        .exited(crate::harness::REFUSED)
        .err_has(&format!("domain-change: vaulted {DOMAIN} -> none"));
    reply(
        json!([{"op": "set-run-node-sets", "sets": [format!("members.worker.domain={DOMAIN}")]}]),
    )
    .exited(crate::harness::REFUSED)
    .err_has("domain-change: ")
    .err_has(&format!("none -> {DOMAIN}"));
    world.until("the node to retry to fail", |world| {
        world.events_of(run, "node-settled").iter().any(|event| {
            event["labels"]["node"] == "flaky" && event["payload"]["status"] == "failed"
        })
    });
    let mut retried = node("flaky-again", &[]);
    retried["sets"] = json!([format!("members.worker.domain={DOMAIN}")]);
    reply(json!([{"op": "retry", "id": "flaky", "node": retried}]))
        .exited(crate::harness::REFUSED)
        .err_has(&format!("domain-change: flaky none -> {DOMAIN}"));
    reply(json!([{"op": "requeue", "id": "parked", "amend": {"sets": [format!("members.worker.domain={DOMAIN}")]}}]))
        .exited(crate::harness::REFUSED)
        .err_has(&format!("domain-change: parked none -> {DOMAIN}"));
    assert!(
        world.events_of(run, "edit-committed").is_empty(),
        "a rejected edit committed: {}",
        world.dump()
    );
    let committed_sets = || {
        world
            .events_of(run, "edit-committed")
            .iter()
            .filter(|event| event.to_string().contains("set-"))
            .count()
    };
    assert_eq!(committed_sets(), 0, "a rejected edit committed");
    // The same sealed node's sets, its domain kept: committed.
    reply(json!([{"op": "set-node-sets", "id": "vaulted", "sets": [format!("members.worker.domain={DOMAIN}"), "members.worker.oneharness_config=./oneharness-worker.toml"]}]))
        .exited(0);
    world.until("the domain-keeping edit to commit", |_| {
        committed_sets() == 1
    });
    world.release("held.go");
}

/// What a sealed worker's shell commits with: an identity of its own, since the
/// sealed environment gives its process a home of its own.
const COMMIT: &str = "git -c user.name=worker -c user.email=worker@example.invalid commit -q";

/// Run one sealed node whose worker runs `shell` in its worktree, and answer the
/// origin's `main` before the run.
fn run_sealed(world: &World, run: &str, shell: &str) -> String {
    world.script("harness.shell", shell);
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let base = git(
        world,
        &world.root.join("origin.git"),
        &["rev-parse", "main"],
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();
    base.trim().to_owned()
}

/// The outcome node `vaulted` last settled with.
fn outcome(world: &World, run: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == "vaulted")
        .map(|event| event["payload"]["outcome"].clone())
        .unwrap_or(Value::Null)
}

/// Nothing of [`CANARY`] in any object of the shared execution checkout or the bare
/// origin, and the origin's `main` still at `base`.
fn nothing_crossed(world: &World, base: &str) {
    let origin = world.root.join("origin.git");
    assert_eq!(
        git(world, &origin, &["rev-parse", "main"]).trim(),
        base,
        "a held branch was published"
    );
    for repo in [origin, world.root.join("service")] {
        assert_eq!(
            objects_holding(world, &repo, CANARY),
            Vec::<String>::new(),
            "{} holds the canary",
            repo.display()
        );
    }
}

/// A sealed worker that commits a canary line and removes it in a later commit
/// passes its `branch` check: what crosses is one commit on the base holding the
/// screened tree, and no object of the shared execution checkout or the bare origin
/// carries the canary or either original commit message.
#[cfg(unix)]
#[test]
fn a_canary_committed_and_removed_crosses_as_neither_commit() {
    let world = sealed_world("sealed-squash");
    let base = run_sealed(
        &world,
        "sealed-squash",
        &format!(
            "printf 'secret {CANARY}\\n' > notes.md && git add notes.md && {COMMIT} -m 'note {CANARY}' \
             && git rm -q notes.md && {COMMIT} -m 'forget the {CANARY} note' \
             && printf 'public\\n' > public.md && git add public.md && {COMMIT} -m public"
        ),
    );
    assert_eq!(
        outcome(&world, "sealed-squash"),
        json!("merged"),
        "{}",
        world.dump()
    );
    let origin = world.root.join("origin.git");
    assert_eq!(
        git(&world, &origin, &["log", "--format=%P %s", "-1", "main"]).trim(),
        format!("{base} feat: ship vaulted")
    );
    assert_eq!(
        git(
            &world,
            &origin,
            &["show", "--format=", "--name-only", "main"]
        )
        .trim(),
        "public.md"
    );
    for repo in [origin, world.root.join("service")] {
        let found = objects_holding(&world, &repo, CANARY);
        assert_eq!(found, Vec::<String>::new(), "{}", repo.display());
    }
}

/// A sealed worker whose committed tip is canary-free but which leaves the canary
/// in an uncommitted edit of a tracked file — or in a new untracked file — fails its
/// `branch` check: it settles `export-held` and nothing crosses.
#[cfg(unix)]
#[test]
fn uncommitted_and_untracked_canaries_are_screened_and_held() {
    for (run, leaves) in [
        (
            "sealed-uncommitted",
            format!("printf '{CANARY}\\n' >> tracked.md"),
        ),
        (
            "sealed-untracked",
            format!("printf '{CANARY}\\n' > untracked.md"),
        ),
    ] {
        let world = sealed_world(run);
        let base = run_sealed(
            &world,
            run,
            &format!(
                "printf 'clean\\n' > tracked.md && git add tracked.md && {COMMIT} -m clean && {leaves}"
            ),
        );
        assert_eq!(
            outcome(&world, run),
            json!("export-held"),
            "{run}: {}",
            world.dump()
        );
        let calls = check_calls(&world);
        assert_eq!(calls.len(), 1, "{run}: {calls:?}");
        assert!(
            calls[0].to_string().contains(CANARY),
            "{run}: the check never saw the candidate"
        );
        nothing_crossed(&world, &base);
        one_text_free_item(&world, "branch", "task", "fail");
    }
}

/// A sealed worker adding a binary file, and one modifying a binary file the base
/// holds, each with the canary only inside its bytes, and one adding text whose
/// bytes are not UTF-8, each fails its `branch` export as
/// `binary-unscreened` before any check runs: the fixture check records no call, the
/// node settles `export-held`, and nothing crosses.
#[cfg(unix)]
#[test]
fn a_binary_change_fails_unscreened_before_any_check() {
    let bytes =
        format!("printf 'x\\000{CANARY}\\000' > blob.bin && git add blob.bin && {COMMIT} -m bytes");
    // Text git does not call binary, but whose bytes are not UTF-8: no check could
    // read it as it would cross.
    let latin1 = format!(
        "printf 'caf\\351 {CANARY}\\n' > notes.txt && git add notes.txt && {COMMIT} -m text"
    );
    for (run, modifies, shell) in [
        ("sealed-binary-added", false, &bytes),
        ("sealed-binary-modified", true, &bytes),
        ("sealed-not-utf8-added", false, &latin1),
    ] {
        let world = sealed_world(run);
        if modifies {
            let checkout = world.root.join("service");
            std::fs::write(checkout.join("blob.bin"), b"base\0bytes\0").expect("the base blob");
            git(&world, &checkout, &["add", "blob.bin"]);
            git(&world, &checkout, &["commit", "-qm", "a binary"]);
            git(&world, &checkout, &["push", "-q", "origin", "HEAD:main"]);
        }
        let base = run_sealed(&world, run, shell);
        assert_eq!(
            outcome(&world, run),
            json!("export-held"),
            "{run}: {}",
            world.dump()
        );
        assert_eq!(
            check_calls(&world),
            Vec::<Value>::new(),
            "{run}: a check screened a binary"
        );
        nothing_crossed(&world, &base);
        one_text_free_item(&world, "branch", "task", "fail (binary-unscreened)");
    }
}

/// Every output a person or another agent reads a run through, for `run`.
fn every_view(world: &World, run: &str) -> Vec<(String, String)> {
    let mut seen = Vec::new();
    for args in [
        vec!["status", run],
        vec!["status", run, "--json"],
        vec!["monitor", run],
        vec!["transcript", run],
        vec!["transcript", run, "vaulted"],
        vec!["agents", run],
        vec!["results", run],
        vec!["channel", "queue", run],
        vec!["watch", run, "--timeout", "1"],
    ] {
        let ran = world.run(&args);
        seen.push((args.join(" "), format!("{}\n{}", ran.stdout, ran.stderr)));
    }
    seen
}

/// A run of one sealed node beside an unsealed one, the sealed turn reasoning,
/// running and saying a canary: no canary reaches the run's directory — journal,
/// channel queues, reports, write-back — the host's human-item journal, the plan
/// store, or any view, while the unsealed node's content still shows.
#[cfg(unix)]
#[test]
fn a_sealed_nodes_content_reaches_no_journal_store_or_view() {
    let world = sealed_world("sealed-shape");
    world.script("harness.work", "public work");
    world.script("harness.says", &format!("reading {CANARY} now"));
    let drafting = world.pr_author_graph();
    let run = "sealed-shape";
    let path = world.plan(
        run,
        &plan_of(run, vec![sealed("vaulted"), lifecycle("open", &[])]),
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .exited(0)
        .settled();
    assert!(
        world
            .invocations()
            .iter()
            .any(|call| call["tool"] == "claude-says"),
        "the sealed turn never said the canary: {}",
        world.dump()
    );
    let runs_root = world.run_file(run, ".").join("..");
    let leaked = holding(&runs_root, CANARY);
    assert_eq!(leaked, Vec::<PathBuf>::new(), "{}", world.dump());
    assert_eq!(
        holding(&world.root.join("store"), CANARY),
        Vec::<PathBuf>::new()
    );
    for (view, said) in every_view(&world, run) {
        assert!(!said.contains(CANARY), "`{view}` shows the canary:\n{said}");
    }
    // The node's domain and its shape's counts are what every reader gets.
    let reading = world.run(&["status", run, "--json"]).json();
    let node = |id: &str| {
        reading["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["id"] == id).cloned())
            .unwrap_or_else(|| panic!("status lists no {id}: {reading}"))
    };
    assert_eq!(node("vaulted")["domain"], DOMAIN, "{reading}");
    assert!(node("open").get("domain").is_none(), "{reading}");
    let paths = onepipeline::views::RunPaths::under(&world.runs, run);
    let view = onepipeline::views::RunView::open(&paths).expect("the run folds");
    let activity = &view.state.activity["vaulted"];
    assert_eq!(activity.domain.as_deref(), Some(DOMAIN));
    let sealed = activity
        .sealed
        .expect("a sealed node's activity is counted");
    assert!(
        sealed.turns >= 1 && sealed.tool_calls >= 1 && sealed.messages >= 1,
        "{sealed:?}"
    );
    assert!(sealed.chars > 0 && sealed.last_at.is_some(), "{sealed:?}");
    // What it is doing is never its turns' text: at most the publication step the
    // engine's own closeout reached.
    assert!(
        activity.doing.as_ref().is_none_or(|doing| doing
            .said()
            .is_some_and(|said| said.starts_with("publication "))),
        "a sealed node's doing holds its text: {:?}",
        activity.doing
    );
    assert!(view.state.activity["open"].sealed.is_none());
    // `transcript` prints a shape line per sealed record; `agents` names a sealed
    // session by its domain and history id alone.
    let transcript = world.run(&["transcript", run, "vaulted"]);
    assert!(
        transcript
            .stdout
            .contains(&format!("sealed in {DOMAIN}: turn-activity")),
        "{}",
        transcript.stdout
    );
    let agents = world.run(&["agents", run]);
    assert!(
        agents.stdout.contains(&format!("sealed in {DOMAIN}")),
        "{}",
        agents.stdout
    );
    let open = world.run(&["transcript", run, "open"]);
    assert!(
        open.stdout.contains("Ran what the task asked for."),
        "the unsealed node's content does not show:\n{}",
        open.stdout
    );
}

/// A `branch` export carries the sealed history ids its content came from: a check
/// that reads them fails a branch carrying a value only the sealed turn's history
/// holds, and passes the same branch carrying a value of that shape the history
/// never held.
#[cfg(unix)]
#[test]
fn a_branch_export_carries_the_history_its_content_came_from() {
    for (run, written, published) in [
        ("sealed-history-held", HIDDEN, false),
        ("sealed-history-clean", "HIDDEN-000000", true),
    ] {
        let world = sealed_world(run);
        world.script("harness.says", &format!("the value is {HIDDEN}"));
        let base = run_sealed(&world, run, &format!("printf '{written}\\n' > found.md"));
        let calls = check_calls(&world);
        assert_eq!(calls.len(), 1, "{run}: {calls:?}");
        assert!(
            calls[0]["history_ids"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty()),
            "{run}: the export named no sealed history: {}",
            calls[0]
        );
        if published {
            assert_eq!(
                outcome(&world, run),
                json!("merged"),
                "{run}: {}",
                world.dump()
            );
        } else {
            assert_eq!(
                outcome(&world, run),
                json!("export-held"),
                "{run}: {}",
                world.dump()
            );
            assert_eq!(
                git(
                    &world,
                    &world.root.join("origin.git"),
                    &["rev-parse", "main"]
                )
                .trim(),
                base
            );
        }
    }
}

/// The `branch` export names the base checkout and commit, so a check reads the
/// base tree: a canary line the base already holds at that path passes when the
/// branch moves it, and the same line added at a new path fails.
#[cfg(unix)]
#[test]
fn a_branch_check_reads_the_base_tree_it_is_measured_against() {
    for (run, shell, published) in [
        (
            "sealed-base-moved",
            "printf 'alpha\\nid CANARY-7f3a9c\\n' > ledger.md".to_owned(),
            true,
        ),
        (
            "sealed-base-added",
            "printf 'id CANARY-7f3a9c\\n' > other.md".to_owned(),
            false,
        ),
    ] {
        let world = sealed_world(run);
        let checkout = world.root.join("service");
        std::fs::write(checkout.join("ledger.md"), format!("id {CANARY}\nalpha\n"))
            .expect("the base ledger");
        git(&world, &checkout, &["add", "ledger.md"]);
        git(&world, &checkout, &["commit", "-qm", "a ledger"]);
        git(&world, &checkout, &["push", "-q", "origin", "HEAD:main"]);
        run_sealed(&world, run, &shell);
        let calls = check_calls(&world);
        assert_eq!(calls.len(), 1, "{run}: {calls:?}");
        assert!(
            calls[0]["content"]["diff"]
                .as_str()
                .is_some_and(|diff| diff.contains(&format!("+id {CANARY}"))),
            "{run}: the canary line is not an added line: {}",
            calls[0]
        );
        let expected = if published { "merged" } else { "export-held" };
        assert_eq!(
            outcome(&world, run),
            json!(expected),
            "{run}: {}",
            world.dump()
        );
    }
}

/// When the `branch` check, on its first call only, writes a file into the live
/// worktree and passes, onevcs refuses the release as `candidate-changed` and the
/// engine screens the replacement first: the check records a second call holding
/// the new file, and what is published is that call's tree. When the file carries
/// the canary the second export fails, the node is held, and nothing is published.
#[cfg(unix)]
#[test]
fn a_candidate_that_changed_after_its_pass_is_screened_again_before_release() {
    for (run, late, published) in [
        ("sealed-late-clean", "late public\n".to_owned(), true),
        ("sealed-late-canary", format!("late {CANARY}\n"), false),
    ] {
        let world = sealed_world(run);
        std::fs::write(world.root.join("check.late"), &late).expect("the late flag");
        world.script("harness.work", "public work");
        let base = run_sealed(&world, run, "true");
        let calls = check_calls(&world);
        assert_eq!(calls.len(), 2, "{run}: {calls:?}\n{}", world.dump());
        assert!(
            calls[1]["content"]["paths"]
                .as_array()
                .is_some_and(|paths| paths.contains(&json!("late.md"))),
            "{run}: the second call never saw the late file: {}",
            calls[1]
        );
        let origin = world.root.join("origin.git");
        if published {
            assert_eq!(
                outcome(&world, run),
                json!("merged"),
                "{run}: {}",
                world.dump()
            );
            let files = git(
                &world,
                &origin,
                &["show", "--format=", "--name-only", "main"],
            );
            let mut files: Vec<&str> = files.lines().collect();
            files.sort_unstable();
            let mut screened: Vec<String> = calls[1]["content"]["paths"]
                .as_array()
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            screened.sort();
            assert_eq!(files, screened, "{run}");
            assert_eq!(
                git(&world, &origin, &["show", "main:late.md"]),
                late,
                "{run}: the published tree is not the screened one"
            );
        } else {
            assert_eq!(
                outcome(&world, run),
                json!("export-held"),
                "{run}: {}",
                world.dump()
            );
            nothing_crossed(&world, &base);
        }
    }
}

/// A worktree that changes after every screened candidate is never released: once
/// the engine has screened its limit of replacements, the branch is held as
/// `candidate-changed`, raises the text-free item, and nothing crosses.
#[cfg(unix)]
#[test]
fn a_candidate_that_never_stops_changing_is_held_and_never_released() {
    let run = "sealed-restless";
    let world = sealed_world(run);
    std::fs::write(world.root.join("check.restless"), "").expect("the restless flag");
    world.script("harness.work", "public work");
    let base = run_sealed(&world, run, "true");
    let calls = check_calls(&world);
    assert_eq!(calls.len(), 5, "{calls:?}\n{}", world.dump());
    assert_eq!(
        outcome(&world, run),
        json!("export-held"),
        "{}",
        world.dump()
    );
    nothing_crossed(&world, &base);
    one_text_free_item(&world, "branch", "task", "fail (candidate-changed)");
}

/// A sealed worker whose turn fails after saying the canary settles with outcome
/// words alone: nothing of it reaches the runs root, its live area's plaintext is
/// removed, and the sessions it wrote are still recorded for a cleared person.
#[cfg(unix)]
#[test]
fn a_failed_sealed_attempt_leaves_no_plaintext_and_records_its_sessions() {
    let run = "sealed-failed";
    let world = sealed_world(run);
    world.script("harness.says", &format!("reading {CANARY} now"));
    world.script("harness.fail", &format!("failed while reading {CANARY}"));
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();
    assert!(
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "vaulted"),
        "the failed sealed node never settled: {}",
        world.dump()
    );
    assert!(
        world
            .invocations()
            .iter()
            .any(|call| call["tool"] == "claude-says"),
        "the failing turn never said the canary: {}",
        world.dump()
    );
    let runs_root = world.run_file(run, ".").join("..");
    assert_eq!(
        holding(&runs_root, CANARY),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
    let live = world.root.join("vault-root").join("live");
    assert_eq!(
        std::fs::read_dir(&live).map(Iterator::count).unwrap_or(0),
        0,
        "a failed attempt left its live area"
    );
    let sessions: Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file(run, "sealed").join("vaulted.sessions.json"))
            .expect("the failed attempt's sessions are recorded"),
    )
    .expect("the sessions record parses");
    assert!(
        sessions["history_ids"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty()),
        "the failed attempt recorded no sealed session: {sessions}"
    );
}

/// A sealed node launched in a domain that shares `terms.yaml`, stored there as
/// `oneharness-core` `release` itself wrote it (`tests/fixtures/sealed-domain/`), opens
/// its live area: its worker reads the file decrypted, and what it copied is published.
#[cfg(unix)]
fn launches_over_shared_files_written_by(release: &str) {
    let run = format!("sealed-files-{}", release.replace('.', "-"));
    let world = sealed_world(&run);
    let config = world.graphs().join("oneharness-worker.toml");
    let declared = std::fs::read_to_string(&config).expect("the worker's config");
    let root = format!("[domains.{DOMAIN}]\n");
    assert!(declared.contains(&root), "{declared}");
    std::fs::write(
        &config,
        declared.replace(&root, &format!("{root}files = [\"terms.yaml\"]\n")),
    )
    .expect("the shared file is declared");
    // The key the fixtures were recorded under, in place of the one `init` drew.
    std::fs::write(world.root.join("vault.key"), [0x5a; 32]).expect("the recorded key");
    let files = world.root.join("vault-root").join("files");
    std::fs::create_dir_all(&files).expect("the domain's shared files");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sealed-domain")
            .join(format!("oneharness-core-{release}"))
            .join("terms.yaml.sealed"),
        files.join("terms.yaml"),
    )
    .expect("the recorded shared file");

    run_sealed(
        &world,
        &run,
        &format!(
            "cp \"$ONEHARNESS_DOMAIN_FILES/terms.yaml\" terms.md && git add terms.md \
             && {COMMIT} -m terms"
        ),
    );
    assert_eq!(outcome(&world, &run), json!("merged"), "{}", world.dump());
    assert_eq!(
        git(
            &world,
            &world.root.join("origin.git"),
            &["show", "main:terms.md"]
        ),
        format!("written-by: oneharness-core {release}\n")
    );
}

/// The format a current `oneharness` CLI writes a domain's shared files in.
#[cfg(unix)]
#[test]
fn a_sealed_launch_opens_shared_files_in_the_binary_format() {
    launches_over_shared_files_written_by("0.44.4");
}

/// The format of a domain no `oneharness` has written to since its binary one shipped.
#[cfg(unix)]
#[test]
fn a_sealed_launch_opens_shared_files_in_the_older_json_format() {
    launches_over_shared_files_written_by("0.44.2");
}

/// Declare the fixture check for `kind` too, beside the `branch` one.
fn checks_kind(world: &World, kind: &str) {
    let path = world.graphs().join("oneharness-worker.toml");
    let config = std::fs::read_to_string(&path).expect("the worker's config");
    let branch = config
        .lines()
        .find(|line| line.starts_with("command = [\"python3\""))
        .expect("the branch check's command")
        .to_owned();
    std::fs::write(
        &path,
        format!("{config}\n[[domains.{DOMAIN}.export.{kind}]]\nname = \"canary\"\n{branch}\n"),
    )
    .expect("the check is declared");
}

/// What one of the sealed worker's sends printed and exited with, by its name.
fn sent(world: &World, name: &str) -> String {
    std::fs::read_to_string(world.root.join(format!("sent-{name}"))).unwrap_or_default()
}

/// A sealed worker's sends, through the relay its dispatch serves and directly: a
/// canary-free question reaches the ordinary channel carrying `domain`, asked as the
/// dispatch whatever `ONEPIPELINE_CHANNEL_ASKER` says, and its reply is the ask's
/// output; a question carrying the canary — in its words or only in `--about` —
/// raises only the text-free question item, whose answer is the ask's output, and
/// one sent directly, past the relay, fails its export and is refused; a canary-free proposal is raised with `domain`, a canary
/// proposal and a canary declined-ruling reason raise only the text-free task item;
/// a canary only in `--kind` is refused as `surface-kind-unknown`; a reply, in a
/// domain declaring no `reply` check, fails its export closed and is refused with
/// nothing appended; and no canary reaches any journal, channel, workstream or
/// human-item record.
#[cfg(unix)]
#[test]
fn a_sealed_workers_sends_leave_only_through_their_export() {
    let world = sealed_world("sealed-sends");
    for kind in ["question", "proposal"] {
        checks_kind(&world, kind);
    }
    let one = crate::harness::binary().display().to_string();
    let out = |name: &str| {
        world
            .root
            .join(format!("sent-{name}"))
            .display()
            .to_string()
    };
    world.script("harness.work", "public work");
    world.script(
        "harness.shell",
        &format!(
            "ONEPIPELINE_CHANNEL_ASKER=asker-{CANARY} {one} ask 'which table holds it?' > {a} 2>&1; \
             {one} ask 'is {CANARY} the key?' > {b} 2>/dev/null; \
             {one} ask --about about-{CANARY} 'which index?' > {c} 2>/dev/null; \
             env -u ONEPIPELINE_RELAY_SPOOL {one} ask --about direct-{CANARY} 'which column?' > {d} 2>&1; echo \"exit $?\" >> {d}; \
             {one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'split the parser' > {e} 2>&1; \
             {one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'the {CANARY} is here' > {f} 2>&1; \
             {one} surface \"$ONEPIPELINE_RUN_ID\" --kind kind-{KIND_CANARY} --message 'words' > {g} 2>&1; echo \"exit $?\" >> {g}; \
             env -u ONEPIPELINE_RELAY_SPOOL {one} surface \"$ONEPIPELINE_RUN_ID\" --kind kind-{KIND_CANARY} --message 'words' > {h} 2>&1; echo \"exit $?\" >> {h}; \
             {one} decline-ruling \"$ONEPIPELINE_RUN_ID\" --ruling r-1 --reason 'because {CANARY}' > {i} 2>&1; \
             echo '{{\"version\": 2, \"completion\": false}}' | {one} reply \"$ONEPIPELINE_RUN_ID\" > {j} 2>&1; echo \"exit $?\" >> {j}; \
             true",
            a = out("ask-clean"),
            b = out("ask-held"),
            c = out("ask-about"),
            d = out("ask-direct"),
            e = out("surface-clean"),
            f = out("surface-held"),
            g = out("kind-relayed"),
            h = out("kind-direct"),
            i = out("decline-held"),
            j = out("reply"),
        ),
    );
    let drafting = world.pr_author_graph();
    let run = "sealed-sends";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on(
            world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &drafting]),
            "start the sealed sender",
        )
        .exited(0);
    // Answer whatever the worker is waiting on, until its run ends: the clean
    // question on the channel, each held question through its item.
    let mut answered_items: Vec<String> = Vec::new();
    let mut clean_question: Option<Value> = None;
    world.until("the sealed worker's run to end", |world| {
        for surface in world.queued_surfaces(run) {
            if surface["kind"] == "planner-question" && clean_question.is_none() {
                let correlation = surface["correlation"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                world
                    .run_with_stdin(
                        &["reply", run, "--correlation", &correlation],
                        &json!({"version": 2, "completion": false, "message": "the fixtures table"})
                            .to_string(),
                    )
                    .exited(0);
                clean_question = Some(surface);
            }
        }
        for item in sealed_items(world) {
            let id = item["item"]["id"].as_str().unwrap_or_default().to_owned();
            if item["item"]["kind"] == "question" && !answered_items.contains(&id) {
                world
                    .run(&[
                        "human-items",
                        "answer",
                        &id,
                        "--text",
                        "ask the cleared person",
                    ])
                    .exited(0);
                answered_items.push(id);
            }
        }
        world.run_file(run, "result.json").is_file()
    });
    let clean = clean_question.expect("the clean question reached the channel");
    assert_eq!(clean["domain"], DOMAIN, "{clean}");
    assert!(!clean.to_string().contains(CANARY), "{clean}");
    assert!(
        sent(&world, "ask-clean").contains("the fixtures table"),
        "{}",
        sent(&world, "ask-clean")
    );
    // Sent directly from the sealed environment, the question fails its export and,
    // with no human-item store the sealed process can reach, is refused outright:
    // nothing is written.
    let direct = sent(&world, "ask-direct");
    assert!(
        direct.contains("held") && direct.contains("exit 2"),
        "{direct}"
    );
    assert!(!direct.contains(CANARY), "{direct}");
    for name in ["ask-held", "ask-about"] {
        assert!(
            sent(&world, name).contains("ask the cleared person"),
            "{name}: {}",
            sent(&world, name)
        );
    }
    for name in ["kind-relayed", "kind-direct"] {
        let said = sent(&world, name);
        assert!(
            said.contains("surface-kind-unknown") && said.contains("exit 2"),
            "{name}: {said}"
        );
    }
    let reply = sent(&world, "reply");
    assert!(
        reply.contains("reply export fail (no-check): nothing was appended")
            && reply.contains("exit 2"),
        "{reply}"
    );
    let findings: Vec<Value> = world
        .queued_surfaces(run)
        .into_iter()
        .filter(|surface| surface["kind"] == "finding")
        .collect();
    assert_eq!(findings.len(), 1, "{findings:?}\n{}", world.dump());
    assert_eq!(findings[0]["domain"], DOMAIN);
    let items = sealed_items(&world);
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| item["item"]["kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "question").count(),
        2,
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "task").count(),
        2,
        "{kinds:?}"
    );
    for item in &items {
        let body = item["item"]["body"].as_str().unwrap_or_default();
        assert!(
            body.starts_with("node: vaulted\ndomain: vault\nkind: "),
            "{body}"
        );
        assert!(!item.to_string().contains(CANARY), "{item}");
    }
    let runs_root = world.run_file(run, ".").join("..");
    assert_eq!(
        holding(&runs_root, CANARY),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
    assert_eq!(
        holding(&runs_root, KIND_CANARY),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
}

/// The verbs a sealed worker sends, each made through its dispatch's relay and
/// directly, by name: a submission its domain's checks pass and one the direct path
/// refuses, for `ask`, `surface`, `decline-ruling`, `reply` and the human-item writes.
/// A declined ruling declines `a0`, the ruling the first answered question minted.
/// Every human-item verb the relay admits is sent: each write submitted and refused,
/// and the reads — `show`, and `list`, `report` and `config`, whose only refusal is
/// an argument that does not parse, which the relay refuses as malformed by design
/// — over an item nothing here changes. A phase raise is refused in any domain, so
/// its relayed refusal is compared here and its submission outside one, in
/// `tests/e2e/sealed_sandbox.rs`.
/// Every one but a `reply` is sent with a standard input that is a pipe nothing
/// closes, as an agent's tool shell hands one; a `reply` reads its envelope from a file.
const RELAYED_SENDS: &[(&str, &str)] = &[
    ("ask", "ask --timeout 300 'which table holds it?' <&3"),
    ("ask-refused", "ask --timeout 300 '   ' <&3"),
    (
        "surface",
        "surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'split the parser' <&3",
    ),
    (
        "surface-refused",
        "surface another-run --kind finding --message 'split the parser' <&3",
    ),
    (
        "decline",
        "decline-ruling \"$ONEPIPELINE_RUN_ID\" --ruling a0 --reason 'the clean reason' <&3",
    ),
    (
        "decline-refused",
        "decline-ruling \"$ONEPIPELINE_RUN_ID\" --ruling r-1 --reason 'the clean reason' <&3",
    ),
    (
        "reply",
        "reply \"$ONEPIPELINE_RUN_ID\" < \"$root/amend.json\"",
    ),
    ("reply-refused", "reply another-run < \"$root/amend.json\""),
    (
        "raise",
        "human-items raise --input \"$root/raise-$route.json\" <&3",
    ),
    (
        "raise-refused",
        "human-items raise --input \"$root/raise-invalid.json\" <&3",
    ),
    (
        "raise-phase-refused",
        "human-items raise --phase review --context \"$root/context-$route.json\" <&3",
    ),
    (
        "answer",
        "human-items answer \"$(cat \"$root/item-answer-$route\")\" --text 'ask the cleared person' <&3",
    ),
    (
        "answer-refused",
        "human-items answer no-such-item --text 'ask the cleared person' <&3",
    ),
    (
        "answer-batch",
        "human-items answer-batch --input \"$root/batch-$route.json\" <&3",
    ),
    (
        "answer-batch-refused",
        "human-items answer-batch --input \"$root/batch-refused.json\" <&3",
    ),
    (
        "answer-batch-malformed-refused",
        "human-items answer-batch --input \"$root/batch-malformed.json\" <&3",
    ),
    (
        "dismiss",
        "human-items dismiss \"$(cat \"$root/item-dismiss-$route\")\" --reason 'not needed' <&3",
    ),
    (
        "dismiss-refused",
        "human-items dismiss no-such-item --reason 'not needed' <&3",
    ),
    (
        "note",
        "human-items note \"$(cat \"$root/item-dismiss-$route\")\" --text 'settled elsewhere' <&3",
    ),
    (
        "note-refused",
        "human-items note no-such-item --text 'settled elsewhere' <&3",
    ),
    (
        "complete",
        "human-items complete \"$(cat \"$root/item-complete-$route\")\" <&3",
    ),
    ("complete-refused", "human-items complete no-such-item <&3"),
    (
        "reopen",
        "human-items reopen \"$(cat \"$root/item-complete-$route\")\" <&3",
    ),
    (
        "reopen-refused",
        "human-items reopen \"$(cat \"$root/item-stable\")\" <&3",
    ),
    (
        "show",
        "human-items show \"$(cat \"$root/item-stable\")\" --json <&3",
    ),
    ("show-refused", "human-items show no-such-item --json <&3"),
    ("list", "human-items list --json --session s-stable <&3"),
    ("report", "human-items report --json --session s-stable <&3"),
    ("config", "human-items config --json <&3"),
];

/// What one of [`RELAYED_SENDS`] returned by `route`: its exit, standard output and
/// standard error.
fn returned(world: &World, name: &str, route: &str) -> (String, String, String) {
    let read = |stream: &str| {
        std::fs::read_to_string(world.root.join(format!("sent-{name}-{route}.{stream}")))
            .unwrap_or_else(|why| panic!("`{name}` sent {route} wrote no {stream}: {why}"))
    };
    (read("exit").trim().to_owned(), read("out"), read("err"))
}

/// `text` with every run of ASCII digits and hex letters holding a digit — an id, a
/// correlation, a ruling reference, a timestamp — made one placeholder, so two
/// submissions of one send compare equal where they differ only in what names them.
fn unnamed(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.chars().any(|c| c.is_ascii_digit()) {
            out.push('#');
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_hexdigit() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Each verb a sealed worker sends through its dispatch's relay returns as the same
/// call made directly does — from the sandbox, or, for a human-item write, which
/// reaches no store from there, in the domain as the dispatch from outside it — in a
/// domain whose checks pass it: `ask`, `surface`,
/// `decline-ruling`, `reply` and the human-item writes each exit 0 with the direct
/// call's output where submitted, and with the direct call's refusal, byte for byte,
/// where refused — and none waits on a standard input the direct call never reads.
/// A relayed `ask` raises its planner question carrying `domain`, and the answer
/// given to it is what the asking process prints.
#[cfg(unix)]
#[test]
fn each_relayed_verb_returns_as_its_direct_call_does() {
    let world = sealed_world("sealed-verbs");
    for kind in ["question", "proposal", "reply"] {
        checks_kind(&world, kind);
    }
    let root = world.root.display().to_string();
    std::fs::write(
        world.root.join("amend.json"),
        json!({"version": 2, "commands": [{"op": "amend", "id": "vaulted", "text": "keep the parser split"}]})
            .to_string(),
    )
    .expect("the envelope");
    let write = |name: &str, value: &Value| {
        std::fs::write(world.root.join(name), value.to_string()).expect("an input file");
    };
    // The item the reads are made over, owned by a session of its own and changed by
    // nothing, so a read made during the run and one made after it see the same.
    write(
        "raise-stable.json",
        &json!({
            "schema_version": 1, "dedup_key": "stable", "kind": "question",
            "title": "Decide the stable item", "body": "Nothing changes it.",
            "priority": "low", "owner": {"session": "s-stable", "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null
        }),
    );
    let stable = world.run(&[
        "human-items",
        "raise",
        "--input",
        &world.root.join("raise-stable.json").display().to_string(),
    ]);
    stable.exited(0);
    std::fs::write(
        world.root.join("item-stable"),
        stable.json()["item"]["item"]["id"]
            .as_str()
            .expect("the stable item's id"),
    )
    .expect("the item's id");
    write(
        "raise-invalid.json",
        &json!({"schema_version": 1, "kind": "question"}),
    );
    std::fs::write(world.root.join("batch-malformed.json"), "no answers here")
        .expect("the malformed batch");
    write(
        "batch-refused.json",
        &json!({"answers": [{"id": "no-such-item", "text": "ask the cleared person"}]}),
    );
    for route in ["relayed", "direct"] {
        for (what, kind) in [
            ("answer", "question"),
            ("batch", "question"),
            ("dismiss", "question"),
            ("complete", "task"),
        ] {
            let item = reply::raised(&world, &format!("{what}-{route}"), kind);
            if what == "batch" {
                write(
                    &format!("batch-{route}.json"),
                    &json!({"answers": [{"id": item, "text": "ask the cleared person"}]}),
                );
            } else {
                std::fs::write(world.root.join(format!("item-{what}-{route}")), item)
                    .expect("the item's id");
            }
        }
        write(
            &format!("raise-{route}.json"),
            &json!({
                "schema_version": 1, "dedup_key": format!("sealed-raise-{route}"), "kind": "question",
                "title": "Decide the parser", "body": "Which way it splits.",
                "priority": "low", "owner": {"session": "s-sealed", "run": null, "plan": null},
                "block": {"scope": "nothing"}, "approval": null
            }),
        );
        write(
            &format!("context-{route}.json"),
            &json!({"owner": {"session": "s-sealed", "run": null, "plan": null}, "dedup_key": format!("phase-{route}")}),
        );
    }
    let one = crate::harness::binary().display().to_string();
    let mut shell = format!(
        "root='{root}'\nmkfifo \"$root/held-stdin\" && exec 3<>\"$root/held-stdin\"\n\
         send() {{ name=$1; shift; \"$@\" > \"$root/sent-$name.out\" 2> \"$root/sent-$name.err\"; echo $? > \"$root/sent-$name.exit\"; }}\n"
    );
    // A human-item write's direct call is made outside the sandbox, below: the
    // sandbox reaches no human-item store, which is why its writes go by the relay.
    let mut outside = shell.replace("held-stdin", "held-stdin-outside");
    for (name, send) in RELAYED_SENDS {
        shell.push_str(&format!(
            "route=relayed; send {name}-relayed '{one}' {send}\n"
        ));
        if send.starts_with("human-items") {
            outside.push_str(&format!(
                "route=direct; send {name}-direct '{one}' {send}\n"
            ));
        } else {
            shell.push_str(&format!(
                "route=direct; send {name}-direct env -u ONEPIPELINE_RELAY_SPOOL '{one}' {send}\n"
            ));
        }
    }
    shell.push_str("exec 3>&-\ntrue\n");
    outside.push_str("exec 3>&-\n");
    world.script("harness.work", "public work");
    world.script("harness.shell", &shell);
    let drafting = world.pr_author_graph();
    let run = "sealed-verbs";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on(
            world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &drafting]),
            "start the sealed sender",
        )
        .exited(0);
    // Answer each question the worker asks, relayed and direct alike, until its run ends.
    let mut questions: Vec<Value> = Vec::new();
    world.until("the sealed worker's run to end", |world| {
        for surface in world.queued_surfaces(run) {
            if surface["kind"] == "planner-question"
                && !questions
                    .iter()
                    .any(|asked| asked["correlation"] == surface["correlation"])
            {
                let correlation = surface["correlation"].as_str().unwrap_or_default();
                world
                    .run_with_stdin(
                        &["reply", run, "--correlation", correlation],
                        &json!({"version": 2, "completion": false, "message": "the fixtures table"})
                            .to_string(),
                    )
                    .exited(0);
                questions.push(surface);
            }
        }
        world.run_file(run, "result.json").is_file()
    });
    // The human-item writes made directly, as the relay makes them: in the domain, as
    // the dispatch, from outside its sandbox.
    let mut direct = world.cmd_on(Path::new("sh"), &["-c", &outside]);
    direct
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env(
            "ONEPIPELINE_SEALED_CONFIG",
            world.graphs().join("oneharness-worker.toml"),
        )
        .env("ONEPIPELINE_RUN_ID", run)
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env_remove("ONEPIPELINE_RELAY_SPOOL");
    world
        .run_on(direct, "the human-item writes made directly")
        .exited(0);
    assert_eq!(questions.len(), 2, "{questions:?}\n{}", world.dump());
    for question in &questions {
        assert_eq!(question["domain"], DOMAIN, "{question}");
    }
    for (name, _) in RELAYED_SENDS {
        let relayed = returned(&world, name, "relayed");
        let direct = returned(&world, name, "direct");
        if name.ends_with("-refused") {
            assert_ne!(
                relayed.0, "0",
                "`{name}` relayed was not refused: {relayed:?}"
            );
            assert_eq!(
                relayed, direct,
                "`{name}` relayed returned unlike its direct call"
            );
        } else {
            assert_eq!(
                relayed.0, "0",
                "`{name}` relayed was not submitted: {relayed:?}"
            );
            // A human-item write's input names its route, so each route's is its own.
            let routed = |text: &str| unnamed(&text.replace("-relayed", "-direct"));
            assert_eq!(
                (routed(&relayed.1), routed(&relayed.2)),
                (unnamed(&direct.1), unnamed(&direct.2)),
                "`{name}` relayed returned unlike its direct call"
            );
            assert_eq!(relayed.0, direct.0, "`{name}`");
        }
    }
    let answer: Value = serde_json::from_str(&returned(&world, "ask", "relayed").1)
        .expect("the relayed ask prints its answer");
    assert_eq!(
        answer["reply"]["reply"]["message"], "the fixtures table",
        "{answer}"
    );
}

/// A domain declaring no `proposal` check fails every proposal closed: a canary-free
/// finding from a sealed worker raises the text-free task item, and nothing of it is
/// queued.
#[cfg(unix)]
#[test]
fn a_domain_with_no_proposal_check_holds_even_a_clean_proposal() {
    let world = sealed_world("sealed-no-proposal-check");
    let one = crate::harness::binary().display().to_string();
    world.script("harness.work", "public work");
    let run = "sealed-no-proposal-check";
    run_sealed(
        &world,
        run,
        &format!(
            "{one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'split the parser' \
             > {out} 2>&1; true",
            out = world.root.join("sent-proposal").display()
        ),
    );
    assert!(
        sent(&world, "proposal").contains("held"),
        "{}",
        sent(&world, "proposal")
    );
    assert!(
        world
            .queued_surfaces(run)
            .iter()
            .all(|surface| surface["kind"] != "finding"),
        "a proposal no check passed was queued"
    );
    one_text_free_item(&world, "proposal", "task", "fail (no-check)");
    // No check held it, so the journal's record of the hold names none.
    let held = world.events_of(run, "send-held");
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0]["payload"], json!({"export": "proposal"}));
}

/// `views::transcript::unseal` resolves a sealed node's records whole, with the
/// domain's key, and leaves an audit entry naming its reader; a wrong key fails;
/// every other read of the sealed worker's records answers its shape alone.
#[cfg(unix)]
#[test]
fn a_sealed_nodes_records_unseal_only_with_the_domains_key() {
    use oneharness_core::io::confidentiality::DomainKey;
    use onepipeline::views::transcript::{of_record, unseal, Resolved, Text, ToolKind};
    let world = sealed_world("sealed-unseal");
    world.script("harness.says", &format!("reading {CANARY} now"));
    let run = "sealed-unseal";
    world.script("turn.shell", "printf 'public\\n' > public.md");
    run_sealed(&world, run, "true");
    let paths = onepipeline::views::RunPaths::under(&world.runs, run);
    let view = onepipeline::views::RunView::open(&paths).expect("the run folds");
    let key: [u8; 32] = std::fs::read(world.root.join("vault.key"))
        .expect("the domain's key")
        .try_into()
        .expect("a 32-byte key");
    let unsealed = unseal(
        &view,
        "vaulted",
        &DomainKey::from_bytes(key),
        "a cleared person",
    )
    .expect("the right key unseals the node");
    // Each record form the real writer leaves resolves with its own fields: the
    // instruction, the turn's own words, and a tool call by name with its input.
    let entries: Vec<_> = unsealed.iter().filter_map(Resolved::entry).collect();
    assert!(
        entries
            .iter()
            .any(|entry| matches!(&entry.text, Text::Instruction(prompt) if !prompt.is_empty())),
        "the unsealed records hold no instruction: {unsealed:?}"
    );
    assert!(
        entries
            .iter()
            .any(|entry| matches!(&entry.text, Text::Message(said) if said.contains(CANARY))),
        "the unsealed records do not hold what the turn said: {unsealed:?}"
    );
    assert!(
        entries.iter().any(|entry| matches!(
            &entry.text,
            Text::Tool {
                kind: ToolKind::Call,
                name: Some(_),
                input: Some(_),
                ..
            }
        )),
        "the unsealed records hold no tool call with its name and input: {unsealed:?}"
    );
    // The file its shell command wrote is relayed as a kind and a size and shown as
    // those alone, and the key holder reads the summary and the diff whole.
    let (summary, patch) = entries
        .iter()
        .find_map(|entry| match &entry.text {
            Text::FileChanges { summary, patch } => Some((summary, patch)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the unsealed records hold no file change: {unsealed:?}"));
    assert_eq!((summary.added, summary.removed), (1, 0), "{summary:?}");
    assert_eq!(summary.files[0].path.as_str(), "public.md", "{summary:?}");
    let patch = patch.as_deref().expect("the change carries its diff");
    assert!(patch.contains("\n+public\n"), "{patch}");
    let changes: Vec<Value> = world
        .events_of(run, "turn-activity")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "vaulted")
        .filter(|event| event["payload"]["kind"] == "files_changed")
        .collect();
    let [change] = &changes[..] else {
        panic!("the sealed node relayed other than one file change: {changes:?}");
    };
    let chars = change["payload"]["chars"].as_u64().expect("its size");
    assert!(chars as usize > patch.len(), "{change}");
    assert_eq!(change["payload"]["domain"], DOMAIN, "{change}");
    for content in ["public.md", "+public"] {
        assert!(!change.to_string().contains(content), "{change}");
    }
    let shape = format!("sealed in {DOMAIN}: turn-activity, {chars} char(s)");
    let from_the_start = format!("1:{run}:0");
    let mut views = every_view(&world, run);
    for args in [
        vec!["monitor", run, "--all"],
        vec!["watch", run, "--cursor", &from_the_start, "--all"],
    ] {
        let ran = world.run(&args);
        assert!(
            ran.stdout.contains(&shape) || ran.stderr.contains(&shape),
            "`{args:?}` lacks {shape:?}: {}\n{}",
            ran.stdout,
            ran.stderr
        );
        views.push((args.join(" "), format!("{}\n{}", ran.stdout, ran.stderr)));
    }
    for (name, shown) in views {
        for content in ["+1 -0", "public.md", "+public"] {
            assert!(
                !shown.contains(content),
                "`{name}` shows {content:?}: {shown}"
            );
        }
        if name.starts_with("transcript") {
            assert!(shown.contains(&format!("sealed in {DOMAIN}: ")), "{shown}");
        }
    }
    // A node id names one record directly under the run's sealed records, never a
    // path reaching around them, even back to the same file.
    assert!(
        unseal(
            &view,
            "../sealed/vaulted",
            &DomainKey::from_bytes(key),
            "a cleared person"
        )
        .is_err(),
        "a node id reaching out of the sealed records was read"
    );
    let audit = std::fs::read_to_string(world.root.join("vault-root").join("audit.jsonl"))
        .expect("the domain audits its reads");
    assert!(audit.contains("a cleared person"), "{audit}");
    assert!(
        unseal(
            &view,
            "vaulted",
            &DomainKey::from_bytes([7; 32]),
            "a cleared person"
        )
        .is_err(),
        "a wrong key unsealed the node"
    );
    let records: Vec<_> = view
        .events
        .iter()
        .filter(|event| event.labels.node.as_deref() == Some("vaulted"))
        // The drafter's turns are not the sealed node's: they read the exported
        // branch alone, outside the domain.
        .filter(|event| event.labels.persona.as_deref() != Some("pr-author"))
        .filter_map(|event| of_record(&event.kind.0, &event.payload))
        .collect();
    assert!(
        !records.is_empty(),
        "the sealed node relayed no turn record"
    );
    for record in records {
        assert!(
            matches!(record, Ok(Resolved::Sealed { ref domain, .. }) if domain == DOMAIN),
            "a read of a sealed record answered more than its shape: {record:?}"
        );
    }

    // The same session with its change's summary unreadable refuses the whole read,
    // naming the line, rather than leaving the change out.
    let mut config = oneharness_core::domain::config::parse(
        &std::fs::read_to_string(world.graphs().join("oneharness-worker.toml"))
            .expect("the worker's configuration"),
    )
    .expect("the declaration parses");
    config.domain = Some(DOMAIN.to_owned());
    let store = oneharness_core::io::confidentiality::Domain::from_config(&config)
        .expect("the domain is declared")
        .expect("the domain is named")
        .store_with(DomainKey::from_bytes(key))
        .expect("the key opens the store");
    let sessions_file = world.run_file(run, "sealed").join("vaulted.sessions.json");
    let mut sessions: Value =
        serde_json::from_slice(&std::fs::read(&sessions_file).expect("the node's sessions"))
            .expect("the sessions are JSON");
    let (at, damaged) = sessions["history_ids"]
        .as_array()
        .expect("the sessions' ids")
        .iter()
        .find_map(|id| {
            let reference = format!("{DOMAIN}:history/{}", id.as_str().expect("an id"));
            let bytes = store
                .get(
                    &reference.try_into().expect("a reference"),
                    "a cleared person",
                )
                .expect("the session reads");
            let mut lines: Vec<Value> = String::from_utf8(bytes)
                .expect("the session is text")
                .lines()
                .map(|line| serde_json::from_str(line).expect("a history line is JSON"))
                .collect();
            let at = lines
                .iter()
                .position(|line| line["event"]["kind"] == "files_changed")?;
            // llmlint: ignore-block[tests_mirror_real_usage] no command writes a change whose
            // summary does not read: only a damaged store or a later oneharness holds one. The
            // session is a real turn's, resealed through the domain's public store, and the
            // refusal is asserted through the public `unseal`.
            lines[at]["event"]["input"] = json!("half");
            let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
            Some((at + 1, lines.join("\n")))
        })
        .expect("a sealed session holds the change");
    store
        .put("history", "unreadable-change", damaged.as_bytes())
        .expect("the damaged session is sealed");
    sessions["history_ids"] = json!(["unreadable-change"]);
    std::fs::write(&sessions_file, sessions.to_string()).expect("the sessions are written");
    // llmlint: ignore-end[tests_mirror_real_usage]
    let refused = unseal(
        &view,
        "vaulted",
        &DomainKey::from_bytes(key),
        "a cleared person",
    )
    .expect_err("an unreadable change was unsealed");
    assert!(
        refused.to_string().contains(&format!(
            "sealed session unreadable-change: line {at} holds no readable file change"
        )),
        "{refused}"
    );
}

/// Complete the newest open text-free item, as a cleared person does once they have
/// acted on it, and answer its id.
fn complete_newest_item(world: &World) -> String {
    let id = sealed_items(world)
        .last()
        .and_then(|item| item["item"]["id"].as_str().map(str::to_owned))
        .expect("a text-free item was raised");
    world.run(&["human-items", "complete", &id]).exited(0);
    id
}

/// Wait until node `vaulted` of `run` has settled `times` times in all.
fn settled_times(world: &World, run: &str, times: usize) {
    world.until("the held node to settle again", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .filter(|event| event["labels"]["node"] == "vaulted")
            .count()
            >= times
    });
}

/// A held branch waits on its item, the run open and the node blocked. Completing
/// the item with the domain's checks unchanged restores the bundle and exports it
/// again under the saved history ids — its content a value only those sealed
/// sessions hold, which a fresh live area's own ids would never find — which fails
/// and raises the item again; once
/// the domain's `branch` check is changed to pass it, completing that item publishes
/// the screened tree as one commit on the base.
#[cfg(unix)]
#[test]
fn a_held_branch_is_exported_again_when_its_item_is_completed() {
    let world = sealed_world("sealed-held-again");
    world.script("harness.says", &format!("noted {HIDDEN}"));
    // The branch carries a value only the sealed turn's history holds: the first
    // export and the re-export each fail only by reading the sessions they name.
    world.script("harness.work", &format!("noted {HIDDEN}"));
    let drafting = world.pr_author_graph();
    let run = "sealed-held-again";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let origin = world.root.join("origin.git");
    let base = git(&world, &origin, &["rev-parse", "main"])
        .trim()
        .to_owned();
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .exited(0);
    assert_eq!(
        outcome(&world, run),
        json!("export-held"),
        "{}",
        world.dump()
    );
    let statuses = world.run(&["status", run, "--json"]).json();
    assert!(
        statuses["nodes"].as_array().is_some_and(|nodes| nodes
            .iter()
            .any(|node| node["id"] == "vaulted" && node["status"] == "waiting")),
        "a held node is not waiting on its item: {statuses}"
    );
    assert_eq!(sealed_items(&world).len(), 1);
    one_text_free_item(&world, "branch", "task", "fail");

    // The checks unchanged: exported again, held again, a second item.
    complete_newest_item(&world);
    settled_times(&world, run, 2);
    assert_eq!(
        outcome(&world, run),
        json!("export-held"),
        "{}",
        world.dump()
    );
    let calls = check_calls(&world);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        calls[1]["history_ids"], calls[0]["history_ids"],
        "the re-export did not read the sessions its held content came from"
    );
    assert!(calls[1]["content"]["diff"]
        .as_str()
        .is_some_and(|diff| diff.contains(HIDDEN)));
    assert_eq!(
        sealed_items(&world).len(),
        2,
        "the item was not raised again"
    );
    assert_eq!(git(&world, &origin, &["rev-parse", "main"]).trim(), base);

    // The domain's check changed to pass: the next completion publishes.
    std::fs::write(world.root.join("check.pass"), "").expect("the check is changed");
    complete_newest_item(&world);
    world.until("the released branch to publish", |world| {
        outcome(world, run) == json!("merged")
    });
    assert_eq!(
        git(&world, &origin, &["log", "--format=%P %s", "-1", "main"]).trim(),
        format!("{base} feat: ship vaulted")
    );
    let calls = check_calls(&world);
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(
        git(
            &world,
            &origin,
            &["show", "--format=", "--name-only", "main"]
        )
        .trim(),
        calls[2]["content"]["paths"][0].as_str().unwrap_or_default()
    );
    assert!(!world.run_file(run, "sealed/vaulted.held.json").exists());
}

/// A held binary change fails as `binary-unscreened` again each time its item is
/// completed, no check ever called, a new item raised, and nothing crossing.
#[cfg(unix)]
#[test]
fn a_held_binary_change_is_refused_unscreened_again_on_completion() {
    let world = sealed_world("sealed-binary-again");
    let run = "sealed-binary-again";
    let base = run_sealed(
        &world,
        run,
        &format!(
            "printf 'x\\000{CANARY}\\000' > blob.bin && git add blob.bin && {COMMIT} -m bytes"
        ),
    );
    assert_eq!(
        outcome(&world, run),
        json!("export-held"),
        "{}",
        world.dump()
    );
    complete_newest_item(&world);
    settled_times(&world, run, 2);
    assert_eq!(
        outcome(&world, run),
        json!("export-held"),
        "{}",
        world.dump()
    );
    assert_eq!(
        check_calls(&world),
        Vec::<Value>::new(),
        "a check screened a binary"
    );
    let items = sealed_items(&world);
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(
        items[1]["item"]["body"]
            .as_str()
            .is_some_and(|body| body.contains("verdict: fail (binary-unscreened)")),
        "{items:?}"
    );
    nothing_crossed(&world, &base);
}

/// A sealed worker's `question` and `proposal` exports carry the sealed history ids
/// their content came from: a question and a proposal carrying a value only the
/// sealed turn's history holds each fail and raise only the text-free item, while
/// the same sends carrying a value of that shape the history never held pass.
#[cfg(unix)]
#[test]
fn question_and_proposal_exports_carry_the_history_their_content_came_from() {
    let world = sealed_world("sealed-send-history");
    for kind in ["question", "proposal"] {
        checks_kind(&world, kind);
    }
    world.script("harness.says", &format!("the value is {HIDDEN}"));
    world.script("harness.work", "public work");
    let one = crate::harness::binary().display().to_string();
    let out = |name: &str| {
        world
            .root
            .join(format!("sent-{name}"))
            .display()
            .to_string()
    };
    world.script(
        "harness.shell",
        &format!(
            "{one} ask 'is it {HIDDEN}?' > {a} 2>&1; \
             {one} ask 'is it HIDDEN-000000?' > {b} 2>&1; \
             {one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'use {HIDDEN}' > {c} 2>&1; \
             {one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding --message 'use HIDDEN-000000' > {d} 2>&1; \
             true",
            a = out("ask-hidden"),
            b = out("ask-clean"),
            c = out("proposal-hidden"),
            d = out("proposal-clean"),
        ),
    );
    let drafting = world.pr_author_graph();
    let run = "sealed-send-history";
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    world
        .run_on(
            world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &drafting]),
            "start the sealed sender",
        )
        .exited(0);
    let mut answered: Vec<String> = Vec::new();
    let mut replied = false;
    world.until("the sealed sender's run to end", |world| {
        for surface in world.queued_surfaces(run) {
            if surface["kind"] == "planner-question" && !replied {
                let correlation = surface["correlation"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                world
                    .run_with_stdin(
                        &["reply", run, "--correlation", &correlation],
                        &json!({"version": 2, "completion": false, "message": "no"}).to_string(),
                    )
                    .exited(0);
                replied = true;
            }
        }
        for item in sealed_items(world) {
            let id = item["item"]["id"].as_str().unwrap_or_default().to_owned();
            if item["item"]["kind"] == "question" && !answered.contains(&id) {
                world
                    .run(&["human-items", "answer", &id, "--text", "cleared answer"])
                    .exited(0);
                answered.push(id);
            }
        }
        world.run_file(run, "result.json").is_file()
    });
    // Each send's export named the sealed sessions it came from.
    let sends: Vec<Value> = check_calls(&world)
        .into_iter()
        .filter(|call| call["kind"] != "branch")
        .collect();
    assert_eq!(sends.len(), 4, "{sends:?}");
    for call in &sends {
        assert!(
            call["history_ids"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty()),
            "a send named no sealed history: {call}"
        );
    }
    assert!(
        sent(&world, "ask-hidden").contains("cleared answer"),
        "{}",
        sent(&world, "ask-hidden")
    );
    assert!(
        sent(&world, "ask-clean").contains("no"),
        "{}",
        sent(&world, "ask-clean")
    );
    assert!(replied, "the clean question never reached the channel");
    assert!(
        sent(&world, "proposal-hidden").contains("held"),
        "{}",
        sent(&world, "proposal-hidden")
    );
    let findings: Vec<Value> = world
        .queued_surfaces(run)
        .into_iter()
        .filter(|surface| surface["kind"] == "finding")
        .collect();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0]["message"], "use HIDDEN-000000");
    let kinds: Vec<String> = sealed_items(&world)
        .iter()
        .map(|item| {
            item["item"]["body"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .nth(2)
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(kinds, ["kind: question", "kind: proposal"], "{kinds:?}");
    let runs_root = world.run_file(run, ".").join("..");
    assert_eq!(
        holding(&runs_root, HIDDEN),
        Vec::<PathBuf>::new(),
        "{}",
        world.dump()
    );
}

/// A loopback stand-in for the OpenAI key check oneharness makes before a sealed
/// Codex turn — every request answered `200` — and its URL. It serves for as long
/// as the test process lives.
fn key_check_stub() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let body = "{\"data\":[]}";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}/v1/models")
}

/// On the Codex harness, its API-key twin standing in through `fake-codex`, a
/// sealed worker that never commits: canary-free, its uncommitted edit of a tracked
/// file and its new untracked file are screened, released and published as one
/// commit on the base whose tree holds both and is the tree its `branch` check
/// received; with the canary in either, the export fails and nothing is published.
#[cfg(unix)]
#[test]
fn a_sealed_codex_worker_that_never_commits_publishes_only_a_screened_tree() {
    let stub = key_check_stub();
    for (run, edit, untracked, published) in [
        (
            "sealed-codex-clean",
            "edited".to_owned(),
            "new".to_owned(),
            true,
        ),
        (
            "sealed-codex-edit",
            format!("edited {CANARY}"),
            "new".to_owned(),
            false,
        ),
        (
            "sealed-codex-new",
            "edited".to_owned(),
            format!("new {CANARY}"),
            false,
        ),
    ] {
        let world = sealed_world_on(run, Harness::Codex);
        let checkout = world.root.join("service");
        std::fs::write(checkout.join("tracked.md"), "base\n").expect("the tracked file");
        git(&world, &checkout, &["add", "tracked.md"]);
        git(&world, &checkout, &["commit", "-qm", "a tracked file"]);
        git(&world, &checkout, &["push", "-q", "origin", "HEAD:main"]);
        world.script(
            "codex.shell",
            &format!("printf '{edit}\\n' >> tracked.md && printf '{untracked}\\n' > untracked.md"),
        );
        let drafting = world.pr_author_graph();
        let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
        let origin = world.root.join("origin.git");
        let base = git(&world, &origin, &["rev-parse", "main"])
            .trim()
            .to_owned();
        let mut command =
            world.agentgraph_cmd(&["start", &path, "--attach", "--pr-author-graph", &drafting]);
        command
            .env("ONEHARNESS_BIN_CODEX", crate::harness::double("fake-codex"))
            .env("ONEHARNESS_CODEX_KEY_CHECK_URL", &stub);
        world.run_on(command, "start the sealed codex worker");
        assert!(
            world
                .invocations()
                .iter()
                .any(|call| call["tool"] == "codex"),
            "{run}: the worker's turn never reached codex: {}",
            world.dump()
        );
        let calls = check_calls(&world);
        assert_eq!(calls.len(), 1, "{run}: {calls:?}\n{}", world.dump());
        let mut screened: Vec<&str> = calls[0]["content"]["paths"]
            .as_array()
            .map(|paths| paths.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        screened.sort_unstable();
        assert_eq!(screened, ["tracked.md", "untracked.md"], "{run}");
        if published {
            assert_eq!(
                outcome(&world, run),
                json!("merged"),
                "{run}: {}",
                world.dump()
            );
            assert_eq!(
                git(&world, &origin, &["log", "--format=%P %s", "-1", "main"]).trim(),
                format!("{base} feat: ship vaulted")
            );
            let mut files: Vec<String> = git(
                &world,
                &origin,
                &["show", "--format=", "--name-only", "main"],
            )
            .lines()
            .map(str::to_owned)
            .collect();
            files.sort();
            assert_eq!(
                files, screened,
                "{run}: the published tree is not the screened one"
            );
            assert_eq!(
                git(&world, &origin, &["show", "main:tracked.md"]),
                "base\nedited\n"
            );
            assert_eq!(
                git(&world, &origin, &["show", "main:untracked.md"]),
                "new\n"
            );
        } else {
            assert_eq!(
                outcome(&world, run),
                json!("export-held"),
                "{run}: {}",
                world.dump()
            );
            nothing_crossed(&world, &base);
        }
    }
}
