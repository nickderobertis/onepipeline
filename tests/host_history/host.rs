//! A synthetic host: run directories from the journal workload's generator beside a
//! [`crate::history`] home, and the environment a command reads them in.
//!
//! Nothing in it was read from a host but aggregates: how large its journals are at each
//! quantile, and how many runs name a branch no record settles.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::generate::{self, stamp, Rng, DRAFTED, HISTORY_ENDS_MS, LAST, LIVE_NODES, NODES, RUN_STARTED_BYTES};
use crate::history::{self, side_by_side, HistoryBranch, HistoryShape};

/// Runs a live process stands behind, as on this host.
const LIVE: usize = 3;
/// Settled runs holding a node whose branch no record settles.
const OWING: usize = 22;
/// The bytes and `queued` notes of the live run's command queue, and of the largest run's:
/// `status` parses the queue twice for each such note, 36 and 154 times on this host.
const LIVE_QUEUE: (usize, usize) = (2_600_000, 18);
const LARGE_QUEUE: (usize, usize) = (3_680_000, 77);

#[derive(Debug, Clone)]
pub struct HostShape {
    pub runs: usize,
    pub journal_bytes: u64,
    pub history: HistoryShape,
    /// Multiplies the settled runs and the sessions that no answer names, and nothing else.
    pub unrelated: usize,
}

impl HostShape {
    /// This host's size, over `scale` parts in a hundred of it.
    pub fn full(scale: usize, unrelated: usize) -> Self {
        let part = |whole: usize| (whole * scale / 100).max(1);
        Self {
            runs: part(1_000).max(40),
            journal_bytes: part(500_000_000) as u64,
            history: HistoryShape { repositories: 20, sessions: part(6_000).max(60), bytes_per_session: 17_000, undecided_branches: 45, seed: 20_261_231 },
            unrelated,
        }
    }
}

/// What a later command needs of the host: `host.json`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Host {
    pub root: PathBuf,
    pub env: BTreeMap<String, String>,
    /// Runs a live process stands behind while a command is measured.
    pub live: Vec<String>,
    /// The live run with the large command queue.
    pub queued: String,
    /// The largest settled run.
    pub large: String,
    /// A run a driver adopts and then has nothing to do in.
    pub idle: String,
    /// One undecided branch, for a read of one piece of work.
    pub branch: String,
    pub facts: Value,
}

impl Host {
    pub fn read(root: &Path) -> Self {
        let path = root.join("host.json");
        serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}; generate the host first", path.display()))).expect("host.json")
    }
    pub fn command(&self, binary: &Path) -> Command {
        let mut command = Command::new(binary);
        command.env_clear().envs(&self.env).current_dir(&self.root);
        command
    }
}

/// A journal's bytes at quantile `u`, as this host's 923 were.
fn journal(u: f64) -> f64 {
    const AT: [(f64, f64); 9] = [(0.0, 30_000.0), (0.1, 39_000.0), (0.25, 48_600.0), (0.5, 82_000.0), (0.75, 199_000.0), (0.9, 356_000.0), (0.95, 1_018_000.0), (0.99, 11_570_000.0), (1.0, 43_430_000.0)];
    let next = AT.iter().position(|(q, _)| u <= *q).unwrap_or(AT.len() - 1).max(1);
    let ((q0, a), (q1, b)) = (AT[next - 1], AT[next]);
    a + (b - a) * (u - q0) / (q1 - q0)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Settled,
    Live,
    Idle,
}

pub fn write(root: &Path, shape: &HostShape, fake_claude: &Path) -> Host {
    std::fs::create_dir_all(root).expect("a root");
    let root = std::fs::canonicalize(root).expect("a root");
    assert!(std::fs::read_dir(&root).expect("a root").next().is_none(), "{} must be empty", root.display());
    let began = std::time::Instant::now();
    let sessions = HistoryShape { sessions: shape.history.sessions * shape.unrelated, ..shape.history.clone() };
    let made = history::write(&root.join("vcs"), &sessions).expect("a history");
    let history_seconds = began.elapsed().as_secs_f64();

    for dir in ["runs", "store/projects", "graphs", "project", "fakes", "state", "xdg", "tmp"] {
        std::fs::create_dir_all(root.join(dir)).expect("a directory");
    }
    graphs(&root);
    // Sizes, largest last, the tail scaled until the whole is the bytes asked for: the
    // generator writes no journal under about 130 KB, where half this host's are.
    let settled = shape.runs - LIVE - 1;
    let mut sizes: Vec<f64> = (0..settled).map(|at| journal((at as f64 + 0.5) / settled as f64).max(130_000.0)).collect();
    let (body, tail): (Vec<f64>, Vec<f64>) = sizes.iter().partition(|size| **size <= 400_000.0);
    let live_bytes = 20_000_000.0 * (shape.journal_bytes as f64 / 5e8);
    let left = shape.journal_bytes as f64 - body.iter().sum::<f64>() - live_bytes * (LIVE + 1) as f64;
    let scale = (left / tail.iter().sum::<f64>()).max(0.05);
    for size in sizes.iter_mut().filter(|size| **size > 400_000.0) {
        *size *= scale;
    }
    let mut plan: Vec<(String, Kind, u64, Vec<HistoryBranch>)> = Vec::new();
    for copy in 0..shape.unrelated {
        for (at, size) in sizes.iter().enumerate() {
            // The owing runs are spread over the small ones; only the first copy has any.
            let owes = copy == 0 && at < settled * 9 / 10 && at % (settled * 9 / 10 / OWING).max(1) == 0 && at / (settled * 9 / 10 / OWING).max(1) < OWING;
            let nth = at / (settled * 9 / 10 / OWING).max(1);
            // A run's branches are of one repository, as this host's owing runs' are.
            let mine = if owes { made.undecided.iter().filter(|owed| owed.repository == made.undecided[nth % sessions.repositories].repository).take(LIVE_NODES.len()).cloned().collect() } else { Vec::new() };
            plan.push((format!("synthetic-run-{copy}-{at:04}"), Kind::Settled, *size as u64, mine));
        }
    }
    let large = plan.iter().max_by_key(|(_, _, size, _)| *size).expect("a run").0.clone();
    let live: Vec<String> = (0..LIVE).map(|at| format!("synthetic-live-{at}")).collect();
    for (at, run) in live.iter().enumerate() {
        plan.push((run.clone(), Kind::Live, live_bytes as u64, vec![made.undecided[at].clone()]));
    }
    // Its branches are each of another repository, as a large run's of this host are: one of
    // a thousand has landings in twelve, and the live one that peaked above 1 GB in six.
    let idle = "synthetic-idle".to_owned();
    plan.push((idle.clone(), Kind::Idle, live_bytes as u64, made.undecided.iter().take(LIVE_NODES.len() + 1).cloned().collect()));

    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").expect("a hostname").trim().to_owned();
    let bytes: Vec<u64> = side_by_side::<_, onevcs::Error>(plan.len(), |at| {
        let (run, kind, size, owed) = &plan[at];
        Ok(write_run(&root, &host, run, *kind, *size, owed, at as u64, if *run == live[0] { Some(LIVE_QUEUE) } else if *run == large { Some(LARGE_QUEUE) } else { None }))
    })
    .expect("the runs");

    hosted_plan(&root);
    // The store's settings are looked for upwards from the working directory, so the host
    // holds its own rather than whichever a parent of its root has.
    std::fs::write(root.join("onetaskgraph.yaml"), "{}\n").expect("a store configuration");
    std::fs::write(root.join("gitconfig"), format!("[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n[url \"{}/\"]\n\tinsteadOf = https://github.com/synthetic/\n", root.join("vcs/origins").display())).expect("a gitconfig");
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let env = BTreeMap::from([
        ("PATH".to_owned(), "/usr/local/bin:/usr/bin:/bin".to_owned()),
        ("HOME".into(), text(root.clone())),
        ("TMPDIR".into(), text(root.join("tmp"))),
        ("ONEPIPELINE_RUNS_DIR".into(), text(root.join("runs"))),
        ("ONEVCS_HOME".into(), text(made.home.clone())),
        ("ONEPIPELINE_ONEVCS_BIN".into(), on_path("onevcs")),
        ("XDG_CONFIG_HOME".into(), text(root.join("xdg"))),
        ("XDG_STATE_HOME".into(), text(root.join("state"))),
        ("GIT_CONFIG_GLOBAL".into(), text(root.join("gitconfig"))),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("ONETASKGRAPH_DEFAULT_SOURCES".into(), "plans".into()),
        ("ONETASKGRAPH_SOURCES__PLANS__PLUGIN".into(), "local-md".into()),
        ("ONETASKGRAPH_SOURCES__PLANS__CONFIG__ROOT".into(), text(root.join("store"))),
        ("ONEPIPELINE_LAUNCHER".into(), "e2e".into()),
        ("ONEPIPELINE_LAUNCHER_SESSION".into(), "synthetic".into()),
        ("ONEPIPELINE_PROJECT_DIR".into(), text(root.join("project"))),
        ("ONEPIPELINE_NODE_GRAPH".into(), text(root.join("graphs/node-scope.yaml"))),
        ("ONEAGENTGRAPH_STATE_DIR".into(), text(root.join("state/graphs"))),
        ("ONEHARNESS_BIN_CLAUDE_CODE".into(), text(fake_claude.to_path_buf())),
        ("ONEPIPELINE_FAKE_DIR".into(), text(root.join("fakes"))),
        ("ONEPIPELINE_FAKE_RENDEZVOUS_SECONDS".into(), "3600".into()),
    ]);
    std::fs::write(root.join("fakes/observer.wait"), "hold").expect("a script");
    let made = Host {
        env,
        live,
        queued: "synthetic-live-0".into(),
        large,
        idle,
        branch: made.undecided[0].branch.clone(),
        facts: json!({
            "runs": plan.len(), "journal_bytes": bytes.iter().sum::<u64>(), "largest_journal": bytes.iter().max(),
            "sessions": sessions.sessions, "undecided": sessions.undecided_branches, "unrelated": shape.unrelated,
            "history_seconds": history_seconds, "generation_seconds": began.elapsed().as_secs_f64(),
        }),
        root: root.clone(),
    };
    std::fs::write(root.join("host.json"), serde_json::to_string_pretty(&made).expect("json")).expect("host.json");
    made
}

/// Where this process's own `PATH` finds `name`: the engine starts the installed `onevcs`.
fn on_path(name: &str) -> String {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join(name)).find(|path| path.is_file()).unwrap_or_else(|| panic!("no {name} on PATH")).to_string_lossy().into_owned()
}

/// The generator's plan at the weight this host's median plan has, its nodes naming the
/// repositories of the branches the run owes.
fn small_plan(rng: &mut Rng, run: &str, owed: &[HistoryBranch], idle: bool) -> Value {
    let mut plan = generate::plan(rng, run);
    for task in plan["tasks"].as_array_mut().expect("tasks") {
        let id = task["id"].as_str().expect("an id").to_owned();
        task["task"] = json!(format!("## What\nDo {id}.\n{}\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} is done.", generate::prose(rng, 1_400)));
        if let Some(at) = owing(&id, idle).filter(|at| *at < owed.len()) {
            task["repo"] = json!(owed[at].repository);
        }
    }
    plan
}

/// Which owed branch a node carries: the idle run's draft is the first.
fn owing(node: &str, idle: bool) -> Option<usize> {
    let nodes: Vec<&str> = if idle { [DRAFTED].into_iter().chain(LIVE_NODES).collect() } else { LIVE_NODES.to_vec() };
    nodes.iter().position(|id| *id == node)
}

#[allow(clippy::too_many_arguments)]
fn write_run(root: &Path, host: &str, run: &str, kind: Kind, size: u64, owed: &[HistoryBranch], seed: u64, queued: Option<(usize, usize)>) -> u64 {
    let mut rng = Rng::new(seed + 7);
    let plan = small_plan(&mut rng, run, owed, kind == Kind::Idle);
    let store_project = if kind == Kind::Settled { format!("plans:board-{:04}", seed / 3) } else { store(root, run, &plan) };
    let paths = generate::Paths {
        runs: root.join("runs"),
        project: root.join("project"),
        dag_graph: root.join("graphs/dag-scope.yaml"),
        node_graph: root.join("graphs/node-scope.yaml"),
        store_project,
        session: "synthetic".into(),
        host: host.into(),
    };
    // The generator takes the calibrated plan's bytes off the size it is asked for.
    let weight = serde_json::to_string(&plan).expect("json").len() as u64;
    let made = generate::generate(&paths, run, &plan, (size + RUN_STARTED_BYTES).saturating_sub(weight), seed);
    if kind != Kind::Settled {
        // `stop` refuses a run whose dispatch registry it cannot list, and would leave its observers.
        std::fs::create_dir_all(made.dir.join("dispatches")).expect("a registry");
        // The maintenance schedule this host's launches name: an idle driver sweeps on it.
        let path = made.dir.join("launch.json");
        let mut launch: Value = serde_json::from_slice(&std::fs::read(&path).expect("a launch record")).expect("json");
        launch["maintenance_config"] = json!({"version": 1, "default": {"every": "1d"}});
        std::fs::write(&path, serde_json::to_vec_pretty(&launch).expect("json")).expect("a launch record");
    }
    let mut journal = std::fs::OpenOptions::new().append(true).open(made.dir.join("events.jsonl")).expect("a journal");
    let mut seq = 0u64;
    // The session each owed branch was opened by, relayed as the library wrote it: a driver
    // keeps reading the streams for a landing of a settled node it has a session of.
    let opened = |node: &str, at: usize| {
        let owed = &owed[at];
        json!({"v": 1, "ts": stamp(HISTORY_ENDS_MS - 55_000 + at as i64), "stream": owed.session, "seq": 1, "source": "vcs", "kind": "session-opened", "phase": "development",
            "labels": {"run_id": run, "node": node, "persona": "engineer", "session": owed.session, "identity": owed.repository},
            "payload": {"token": owed.session, "identity": owed.repository, "branch": owed.branch, "base": "main",
                "worktree": root.join("vcs/sessions").join(&owed.session).join("worktree"), "clone": root.join("vcs/sessions").join(&owed.session).join("clone")}, "artifacts": []})
    };
    let mut say = |kind: &str, node: Option<&str>, payload: Value| {
        if kind == "session-opened" {
            // The library's own record whole, at its place among these: a dispatch forgets the session before it.
            let mut record = payload;
            record["ts"] = json!(stamp(HISTORY_ENDS_MS - 50_000 + seq as i64 * 100));
            writeln!(journal, "{record}").expect("a record");
            seq += 1;
            return;
        }
        let mut labels = json!({"run_id": run});
        if let Some(node) = node {
            labels["node"] = json!(node);
        }
        writeln!(journal, "{}", json!({"v": 2, "ts": stamp(HISTORY_ENDS_MS - 50_000 + seq as i64 * 100), "stream": format!("{host}-close"), "seq": seq, "source": "pipeline", "kind": kind, "labels": labels, "payload": payload, "artifacts": []})).expect("a record");
        seq += 1;
    };
    let settled = |at: Option<usize>, draft: bool| match at.filter(|at| *at < owed.len()) {
        Some(at) => json!({"status": if draft {"complete-but-draft"} else {"done"}, "outcome": if draft {"change-draft"} else {"change-open"}, "landing": "unlanded",
            "branch": owed[at].branch, "base": "main", "change_url": history::change_url(&owed[at].repository, owed[at].index), "head": owed[at].head}),
        None if draft => json!({"status": "complete-but-draft", "outcome": "change-draft"}),
        None => json!({"status": "done"}),
    };
    for node in LIVE_NODES {
        say("node-ready", Some(node), json!({}));
        say("node-dispatched", Some(node), json!({"persona": "engineer", "attempt": 1}));
        if let Some(at) = owing(node, kind == Kind::Idle).filter(|at| *at < owed.len()) {
            say("session-opened", None, opened(node, at));
        }
        if kind != Kind::Live || owing(node, false) == Some(0) {
            say("node-settled", Some(node), settled(owing(node, kind == Kind::Idle), false));
        }
    }
    match kind {
        Kind::Settled => {
            for node in [DRAFTED, LAST] {
                say("node-settled", Some(node), json!({"status": "done"}));
            }
            say("driver-exited", None, json!({"pid": 4_194_000, "settlement": "complete", "reason": null, "last_answered_command": 0}));
        }
        Kind::Idle => {
            say("node-ready", Some(DRAFTED), json!({}));
            say("node-dispatched", Some(DRAFTED), json!({"persona": "engineer", "attempt": 1}));
            say("session-opened", None, opened(DRAFTED, 0));
            say("node-settled", Some(DRAFTED), settled(Some(0), true));
        }
        Kind::Live => {}
    }
    drop(journal);
    if let Some((bytes, notes)) = queued {
        queue(&made.dir, &mut rng, bytes, notes);
    }
    std::fs::metadata(made.dir.join("events.jsonl")).expect("a journal").len()
}

/// Fill a run's command queue to `bytes` with answered envelopes, `notes` of them each a
/// note answered `queued`: a view reads the queue again for every one of those.
fn queue(dir: &Path, rng: &mut Rng, bytes: usize, notes: usize) {
    let path = dir.join("channel/commands.jsonl");
    let mut commands = std::fs::read_to_string(&path).expect("a queue");
    let mut outcomes = std::fs::read_to_string(dir.join("channel/command-outcomes.jsonl")).expect("outcomes");
    let mut id = commands.lines().count();
    let first = id;
    let mut put = |commands: &mut String, command: Value, outcome: &str| {
        let op = command["op"].clone();
        commands.push_str(&format!("{}\n", json!({"id": id, "author": "planner", "commands": [command]})));
        outcomes.push_str(&format!("{}\n", json!({"id": id, "applied": true, "results": [{"index": 0, "op": op, "outcome": outcome}]})));
        id += 1;
    };
    let run = dir.file_name().expect("a run").to_string_lossy().into_owned();
    let mut journal = std::fs::OpenOptions::new().append(true).open(dir.join("events.jsonl")).expect("a journal");
    for nth in 0..notes {
        let text = generate::prose(rng, 500);
        let command = json!({"op": "note", "id": LAST, "addressee": "worker", "text": text, "deliver": "next"});
        // The driver's record of where the note got to, which a view reads it back by.
        writeln!(journal, "{}", json!({"v": 2, "ts": stamp(HISTORY_ENDS_MS - 40_000 + nth as i64), "stream": "synthetic-notes", "seq": nth, "source": "pipeline", "kind": "edit-committed", "labels": {"run_id": run},
            "payload": {"author": "planner", "command": command, "operations": [{"kind": "note-delivered", "node": LAST, "addressee": "worker", "text": text, "reached": "carried", "envelope": first + nth, "index": 0}],
                "operation_kinds": ["note-delivered"], "envelope": first + nth}, "artifacts": []})).expect("a record");
        put(&mut commands, command, "queued");
    }
    while commands.len() < bytes {
        let text = format!("## What\nDo {LAST}.\n{}\n\n## Acceptance criteria\n- {LAST} is done.", generate::prose(rng, 12_000));
        put(&mut commands, json!({"op": "amend", "id": LAST, "text": text}), "applied");
    }
    std::fs::write(&path, commands).expect("a queue");
    // What `next` reads: as many surfaces as the longest live run here raised, none read yet.
    let surfaces: String = (0..200).map(|id| format!("{}\n", json!({"event": "queued", "id": id, "kind": "finding", "message": generate::prose(rng, 900), "source": "proposal", "blocking": false, "queued_at": HISTORY_ENDS_MS - 40_000 + id}))).collect();
    std::fs::write(dir.join("channel/surfaces.jsonl"), surfaces).expect("surfaces");
    std::fs::write(dir.join("channel/command-outcomes.jsonl"), outcomes).expect("outcomes");
    std::fs::write(dir.join("channel/commands-cursor.json"), id.to_string()).expect("a cursor");
}

/// The run's plan as a project of the `local-md` store, which an adopting driver reads.
fn store(root: &Path, run: &str, plan: &Value) -> String {
    let project = format!("{run}-board");
    let item = |path: PathBuf, front: Value, body: &str| {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a store");
        let mut text = String::from("---\n");
        for (key, value) in front.as_object().expect("front matter") {
            match value.as_object() {
                Some(fields) => {
                    text.push_str(&format!("{key}:\n"));
                    for (name, value) in fields {
                        text.push_str(&format!("  {name}: {value}\n"));
                    }
                }
                None => text.push_str(&format!("{key}: {value}\n")),
            }
        }
        std::fs::write(path, format!("{text}---\n\n{body}\n")).expect("a store item");
    };
    item(root.join("store/projects").join(format!("{project}.md")), json!({"title": run, "metadata": {
        "onepipeline.schema_version": plan["schema_version"], "onepipeline.goal": plan["goal"], "onepipeline.concurrency": plan["concurrency"]}}), "");
    let tasks = plan["tasks"].as_array().expect("tasks");
    assert_eq!(tasks.len(), NODES);
    let file = |id: &str| format!("{:03}-{id}", tasks.iter().position(|task| task["id"] == id).expect("a task"));
    for task in tasks {
        let id = task["id"].as_str().expect("an id");
        let mut front = json!({"title": "", "project": project});
        if let Some(deps) = task["deps"].as_array() {
            front["depends_on"] = deps.iter().map(|dep| json!(format!("{project}/{}", file(dep.as_str().expect("a dep"))))).collect();
        }
        front["metadata"] = json!({"onepipeline.id": id, "onepipeline.persona": "engineer"});
        if let Some(repo) = task["repo"].as_str() {
            front["metadata"]["onepipeline.repo"] = json!(repo);
        }
        item(root.join("store/tasks").join(&project).join(format!("{}.md", file(id))), front, task["task"].as_str().expect("a task"));
    }
    format!("plans:{project}")
}

/// `plans:hosted`: eight tasks in a row, each of its own hosted repository, for a check that
/// asks the host about each. The loopback answers for them.
fn hosted_plan(root: &Path) {
    let write = |path: PathBuf, text: String| {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a store");
        std::fs::write(path, text).expect("a store item");
    };
    write(root.join("store/projects/hosted.md"), format!("---\ntitle: hosted\nmetadata:\n  onepipeline.schema_version: {}\n  onepipeline.goal: {{\"text\": \"Check a plan over eight repositories\"}}\n  onepipeline.concurrency: 4\n---\n\n\n", onepipeline::plan::PLAN_SCHEMA_VERSION));
    for at in 0..8 {
        let after = if at == 0 { String::new() } else { format!("depends_on: [\"hosted/{:03}-step\"]\n", at - 1) };
        write(root.join(format!("store/tasks/hosted/{at:03}-step.md")), format!("---\ntitle: \"feat: step {at}\"\nproject: hosted\n{after}repositories: [\"github.com/synthetic/r{at}\"]\nmetadata:\n  onepipeline.id: step-{at}\n  onepipeline.persona: engineer\n---\n\n## What\nDo step {at}.\n\n## Why\nSo the plan has it.\n\n## Acceptance criteria\n- Step {at} is done.\n"));
    }
}

/// The observer graph this host's runs have, a monitor and a check-in, over the double.
fn graphs(root: &Path) {
    let graphs = root.join("graphs");
    let mut members = String::new();
    for member in ["monitor", "check-in"] {
        std::fs::write(graphs.join(format!("oneharness-{member}.toml")), format!("run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n\n[env]\nONEPIPELINE_FAKE_MEMBER = \"{member}\"\n")).expect("a config");
        members.push_str(&format!("  {member}:\n    kind: oneharness\n    oneharness_config: ./oneharness-{member}.toml\n    task: \"{{task}} Observe this run.\"\n"));
    }
    std::fs::write(graphs.join("dag-scope.yaml"), format!("version: {}\nname: dag-scope\nmembers:\n{members}env:\n  ONEPIPELINE_RUN_ID: ${{ONEPIPELINE_RUN_ID}}\n  ONEPIPELINE_RUNS_DIR: ${{ONEPIPELINE_RUNS_DIR}}\n", oneagentgraph::config::FIRST_TASK_TOKEN_VERSION)).expect("a graph");
    std::fs::write(graphs.join("node-scope.yaml"), "version: 1\nname: node-scope\nmembers:\n  worker:\n    kind: oneharness\n    oneharness_config: ./oneharness-monitor.toml\n").expect("a graph");
}
