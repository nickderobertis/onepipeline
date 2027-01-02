//! A synthetic host a person acts on: a plan over eight hosted repositories, a live run of it,
//! the people a board files tasks for, and one loopback GitHub behind all of it.
//!
//! The host is `tests/host_history`'s, whatever its size, so a journey over the smallest and
//! the budget over the full one read the same records.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::host::{self, Host, HostShape, Programs};
use crate::profile::ending_with_this;

/// The repositories the plan names, `synthetic/r0` to `r7`, as the host registers them.
pub const REPOSITORIES: usize = 8;
/// The steps of the plan: each names one of the repositories and a check of its merge path.
pub const STEPS: usize = 20;
/// The check every repository requires, until a journey says otherwise.
pub const REQUIRED: &str = "test";
/// The board human tasks are filed on, and the repository that holds its issues.
const BOARD: u64 = 1;
const PEOPLE: &str = "synthetic/people";
const TOKEN: &str = "HOST_ACTIONS_BOARD_TOKEN";
/// The threads of the read of what was released of its run's work the driver `pid` has open —
/// the one it starts, and those that one starts, which the kernel names after it — and whether
/// the driver is waiting for the lock of one of `held`.
pub fn reading(pid: u32, held: &[std::fs::File]) -> (BTreeSet<std::ffi::OsString>, bool) {
    let threads = std::fs::read_dir(format!("/proc/{pid}/task")).expect("the driver's threads");
    let reads = threads
        .filter_map(Result::ok)
        .filter(|thread| {
            // One that has just ended has no name to read.
            let name = std::fs::read_to_string(thread.path().join("comm")).unwrap_or_default();
            name.trim_end() == "release-relay"
        })
        .map(|thread| thread.file_name())
        .collect();
    let held: Vec<String> = held
        .iter()
        .map(|file| file.metadata().expect("a held lock").ino().to_string())
        .collect();
    let locks = std::fs::read_to_string("/proc/locks").expect("the kernel's locks");
    // `1: -> FLOCK  ADVISORY  WRITE 4242 08:01:99 0 EOF` is one that waits.
    let waits = locks.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let file = fields.get(6).and_then(|file| file.rsplit(':').next());
        fields.get(1) == Some(&"->")
            && fields.get(5) == Some(&pid.to_string().as_str())
            && file.is_some_and(|inode| held.iter().any(|held| held == inode))
    });
    (reads, waits)
}

/// How long anything here is waited for before the journey fails, saying what.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long after GitHub answered a reply's command that run's driver may decide by the answer.
const USED_FOR: Duration = Duration::from_secs(60);

pub fn identity(repository: usize) -> String {
    format!("github.com/synthetic/r{repository}")
}

/// What GitHub says, and how late: `front.py`'s `facts.json`.
#[derive(Clone)]
pub struct Facts(pub Value);

impl Facts {
    pub fn plain() -> Self {
        Self(json!({
            "visibility": {}, "required": {}, "board": "answers", "holds": null, "read_ms": 0,
            "question_ms": 0,
        }))
    }

    pub fn with(mut self, field: &str, value: Value) -> Self {
        self.0[field] = value;
        self
    }
}

/// One request GitHub was sent.
#[derive(Debug, Clone)]
pub struct Request {
    pub arrived: f64,
    pub ended: f64,
    pub path: String,
    pub asks: String,
}

pub struct World {
    pub host: Host,
    pub binary: PathBuf,
    front: Child,
    endpoint: String,
    /// Removed with this, unless the journey failed.
    dir: PathBuf,
    /// The runs whose drivers this started, stopped with it.
    driven: Vec<String>,
}

/// What a host runs of this build.
const PROGRAMS: [&str; 3] = ["onepipeline", "onevcs", "fake-claude"];

/// The directory this build's programs are in: two above this test binary's own, or the
/// checkout's debug tree where that one lacks any. A failed test is run again from an archive of
/// the test binaries, which carries no dependency's program, beside the tree the first run built.
fn built() -> PathBuf {
    let own = std::env::current_exe().expect("this test has a path");
    let own = own.ancestors().nth(2).expect("a build directory");
    if PROGRAMS.iter().all(|name| own.join(name).is_file()) {
        return own.to_owned();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug")
}

impl World {
    /// The smallest host that has every kind of run.
    pub fn small(name: &str) -> Self {
        let shape = HostShape {
            runs: 40,
            journal_bytes: 5_000_000,
            repositories: 20,
            sessions: 60,
            undecided_branches: 5,
            queued_notes: 4,
            human_items: 0,
            settled_history_bytes: 0,
            own_sessions: 0,
            seed: crate::host::seed(),
            every_state: false,
            unrelated: 1,
            idle_bytes: 0,
        };
        Self::of(name, &shape, &built())
    }

    /// A host of `shape`, run by the programs in `programs`.
    pub fn of(name: &str, shape: &HostShape, programs: &Path) -> Self {
        let dir = std::env::temp_dir().join(format!("host-actions-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory for the host");
        let named = |name: &str| {
            let path = programs.join(name);
            assert!(path.is_file(), "{} is not built", path.display());
            path
        };
        let [onepipeline, onevcs, fake_claude] = PROGRAMS.map(named);
        let programs = Programs {
            onepipeline,
            onevcs,
            fake_claude,
        };
        let mut host = host::write(&dir.join("host"), shape, &programs).expect("a host");
        let (front, endpoint) = serve(&dir, &Facts::plain());
        let env = &mut host.env;
        env.insert(TOKEN.into(), "loopback-token".into());
        env.insert(
            "ONEVCS_GH".into(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_history/gh").into(),
        );
        env.insert("HOST_HISTORY_GITHUB".into(), endpoint.clone());
        // No pass is due until a journey says one is.
        env.insert(
            "ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS".into(),
            "86400".into(),
        );
        env.insert(
            "ONEPIPELINE_HUMAN_ITEM_RETRY_SECONDS".into(),
            "0.001".into(),
        );
        // What a dispatch fetches comes from the host's own repositories.
        env.insert(
            "GIT_CONFIG_GLOBAL".into(),
            host.routed.to_string_lossy().into_owned(),
        );
        let world = Self {
            binary: programs.onepipeline,
            host,
            front,
            endpoint,
            dir,
            driven: Vec::new(),
        };
        world.configure();
        world.know(&programs.onevcs, shape.repositories);
        world
    }

    /// Have the host keep what one in use does: that each of its repositories is public, for one
    /// nobody has asked about is private, and its owner's name then a private term.
    fn know(&self, onevcs: &Path, repositories: usize) {
        for repository in 0..repositories {
            let mut command = self.host.command(onevcs);
            command.args(["boundary", "inspect", "--input", "-"]);
            let asked = json!({"repository": identity(repository)}).to_string();
            let said = Ran::of(&["boundary", "inspect"], feed(command, Some(&asked)));
            assert_eq!(said.ok().json()["visibility"], "public", "{}", said.said());
        }
        // And the index of its event streams, which the first read of a host's sessions
        // writes once and every later one reads, whatever has been appended since. The launch
        // that writes it takes longer, once on a host, and no figure here covers that.
        let mut command = self.host.command(onevcs);
        command.args(["session", "holders", &identity(0)]);
        Ran::of(&["session", "holders"], feed(command, None)).ok();
        let index = "vcs/home/cache/recoverable/v1/streams-stamps.json";
        assert!(self.root().join(index).is_file(), "no {index}");
    }

    pub fn root(&self) -> &Path {
        &self.host.root
    }

    fn put(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        std::fs::write(path, text).expect("a file of the host");
    }

    /// Repositories that publish through a change request, so their required checks are their
    /// merge path; a board human tasks are filed on; and an approval authority beside it.
    fn configure(&self) {
        self.put(
            "vcs/home/rules.yml",
            "version: 1\nrules: []\ndefault: {publication: change-auto, approvals: none}\n",
        );
        self.put(
            "onetaskgraph.yaml",
            &json!({
                "sources": {
                    "people": {
                        "plugin": "github-projects",
                        "visibility": "public",
                        "task_projection": {
                            "host": std::fs::read_to_string("/proc/sys/kernel/hostname")
                                .expect("a host name").trim(),
                            "directory": self.root().join("intents"),
                            "project": "home",
                        },
                        "config": {
                            "owner": "synthetic",
                            "project_number": BOARD,
                            "repository": PEOPLE,
                            "token_env": TOKEN,
                            "endpoint": format!("{}/board/{BOARD}/graphql", self.endpoint),
                            "status_mapping": {
                                "todo": "Todo", "queued": "Queued", "in-progress": "In Progress",
                                "unknown": "Needs Attention", "done": "Done",
                                "cancelled": "Canceled",
                            },
                            "priority_mapping": {
                                "urgent": "Urgent", "high": "High", "medium": "Medium",
                                "low": "Low",
                            },
                        },
                    },
                },
            })
            .to_string(),
        );
        // Every worker holds its turn until the run is stopped.
        self.put("fakes/turn.hold", "");
        self.put("authority.py", AUTHORITY);
        let authority = |verb: &str| {
            json!([
                "python3",
                self.root().join("authority.py"),
                self.root(),
                verb
            ])
        };
        self.put(
            "xdg/onepipeline/config.yaml",
            &json!({
                "human_items": {
                    "enabled": true,
                    "task_source": "people",
                    "approval_adapters": {
                        "board": {"command": authority("approve"), "undo": authority("undo")},
                    },
                    "hooks": [{
                        "phase": "design", "kind": "task", "title": "Approve the design",
                        "body": "Read it and say.", "priority": "high",
                        "block": {"scope": "nothing"}, "approval": {"adapter": "board"},
                    }],
                },
            })
            .to_string(),
        );
    }

    /// What GitHub says from here on.
    pub fn github(&self, facts: &Facts) {
        let path = self.dir.join("github/facts.json");
        let staged = path.with_extension("staged");
        std::fs::write(&staged, facts.0.to_string()).expect("GitHub's facts");
        std::fs::rename(staged, path).expect("GitHub's facts");
    }

    /// Whether GitHub was sent what `mark` names since this was last asked: `asked` for any
    /// request to the board, `creating` for a create of a task on it.
    pub fn reached(&self, mark: &str) -> bool {
        std::fs::remove_file(self.dir.join("github").join(mark)).is_ok()
    }

    /// Every request GitHub was sent, in the order it answered them.
    pub fn requests(&self) -> Vec<Request> {
        let text =
            std::fs::read_to_string(self.dir.join("github/requests.jsonl")).unwrap_or_default();
        text.lines()
            .map(|line| {
                let line: Value = serde_json::from_str(line).expect("a logged request");
                let said = |field: &str| line[field].as_str().expect("text").to_owned();
                Request {
                    arrived: line["arrived"].as_f64().expect("a moment"),
                    ended: line["ended"].as_f64().expect("a moment"),
                    path: said("path"),
                    asks: said("asks"),
                }
            })
            .collect()
    }

    /// The issues on the people's board titled `title`.
    pub fn filed(&self, title: &str) -> usize {
        let address = self.endpoint.strip_prefix("http://").expect("a URL");
        let mut socket = std::net::TcpStream::connect(address).expect("GitHub listens");
        write!(
            socket,
            "GET /state HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )
        .expect("asked");
        let mut answer = String::new();
        std::io::Read::read_to_string(&mut socket, &mut answer).expect("answered");
        let (_, body) = answer.split_once("\r\n\r\n").expect("a response");
        let state: Value = serde_json::from_str(body).expect("the model");
        state["issues"]
            .as_object()
            .expect("issues")
            .values()
            .filter(|issue| issue["title"] == title)
            .count()
    }

    /// Have what is kept of every repository be two days old, so the next command asks, once
    /// the driver of `run`, a run of the plan `plan`, has nothing left to ask for itself.
    pub fn forget_visibility(&self, run: &str, plan: &str) {
        self.written_back(run, plan);
        // llmlint: ignore[tests_mirror_real_usage] the age of a kept answer is the condition, and
        // onevcs takes no clock: the only other way to one two days old is two days.
        let path = self.root().join("vcs/home/registry.json");
        let mut registry: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("the registry")).expect("JSON");
        for identity in registry["identities"]
            .as_object_mut()
            .expect("identities")
            .values_mut()
        {
            if identity["observed_at"].is_string() {
                identity["observed_at"] = json!("2026-12-01T00:00:00.000Z");
            }
        }
        std::fs::write(path, registry.to_string()).expect("the registry");
    }

    /// Put a plan in the store: [`STEPS`] parked steps over the eight repositories, each with a
    /// criterion its merge path verifies, `edit`ed as a journey wants it. With `held`, one more
    /// step that works in no repository and whose worker holds its turn, which is what keeps a
    /// driver of a run of it live.
    pub fn plan(&self, name: &str, held: bool, edit: impl Fn(usize, &mut Value)) {
        self.put(
            &format!("store/projects/{name}.md"),
            &front(&json!({"title": name, "metadata": {
                "onepipeline.schema_version": 3,
                "onepipeline.goal": {"text": "Act on eight repositories"},
                "onepipeline.concurrency": 8,
            }})),
        );
        for at in 0..STEPS {
            let mut step = json!({
                "front": {
                    "title": format!("feat: step {at}"), "project": name,
                    "depends_on": if at == 0 { json!([]) } else {
                        json!([format!("{name}/{:03}-step", at - 1)])
                    },
                    "repositories": [identity(at % REPOSITORIES)],
                    "metadata": {
                        "onepipeline.id": format!("step-{at}"),
                        "onepipeline.persona": "engineer", "onepipeline.parked": true,
                    },
                },
                "check": REQUIRED,
            });
            edit(at, &mut step);
            let check = step["check"].as_str().expect("a check");
            self.put(
                &format!("store/tasks/{name}/{at:03}-step.md"),
                &format!(
                    "{}\n{}",
                    front(&step["front"]),
                    gated(&format!("step {at}"), check)
                ),
            );
        }
        if held {
            self.put(
                &format!("store/tasks/{name}/900-held.md"),
                &format!(
                    "{}\n{}",
                    front(&json!({"title": "Hold", "project": name, "metadata": {
                        "onepipeline.id": "held", "onepipeline.persona": "engineer"}})),
                    plain("hold"),
                ),
            );
        }
    }

    /// Put a plan in the store whose every step a person takes: two tasks and a question.
    pub fn people(&self, name: &str) {
        let project = json!({"title": name, "metadata": {
            "onepipeline.schema_version": 3, "onepipeline.goal": {"text": "Ask three people"},
            "onepipeline.concurrency": 8,
        }});
        self.put(&format!("store/projects/{name}.md"), &front(&project));
        for (at, (id, kind)) in [("sign", "task"), ("waive", "task"), ("choose", "question")]
            .into_iter()
            .enumerate()
        {
            let mut item = json!({"kind": kind, "priority": "high",
                "title": format!("Decide {id}"), "body": format!("What {id} needs.")});
            if kind == "question" {
                item["choices"] = choices();
            }
            let step = json!({"title": format!("Decide {id}"), "project": name, "metadata": {
                "onepipeline.id": id, "onepipeline.kind": "human",
                "onepipeline.human_item": item,
            }});
            let text = format!("{}\nDo {id}, which only a person can do.\n", front(&step));
            self.put(&format!("store/tasks/{name}/{at:03}-{id}.md"), &text);
        }
    }

    pub fn command(&self, arguments: &[&str]) -> Command {
        let mut command = self.host.command(&self.binary);
        command.args(arguments);
        command
    }

    pub fn run(&self, arguments: &[&str]) -> Ran {
        self.run_with(arguments, &[], None)
    }

    pub fn run_with(&self, arguments: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Ran {
        let mut command = self.command(arguments);
        command.envs(env.iter().copied());
        Ran::of(arguments, feed(command, stdin))
    }

    /// Send `commands` to `run` as one envelope, and wait for its driver's answer as long as
    /// anything here is waited for.
    pub fn reply(&self, run: &str, commands: &Value) -> Ran {
        let envelope = json!({"version": 4, "author": "planner", "commands": commands});
        let patience = PATIENCE.as_secs().to_string();
        let waits = [("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", patience.as_str())];
        self.run_with(&["reply", run], &waits, Some(&envelope.to_string()))
    }

    /// Launch the plan `name` and wait until its driver holds the run and its held step works.
    /// Answers the run's id.
    pub fn drive(&mut self, name: &str) -> String {
        let run = self.launch(name);
        self.until("the held step to be dispatched", || {
            self.journal(&run).contains("\"kind\":\"node-dispatched\"")
        });
        run
    }

    /// Launch the plan `name`, and answer its run's id.
    pub fn launch(&mut self, name: &str) -> String {
        self.launch_with(name, &[])
    }

    pub fn launch_with(&mut self, name: &str, flags: &[&str]) -> String {
        let project = format!("plans:{name}");
        let start = [&["start", &project, "--detach"], flags].concat();
        self.detached(&start, &[]).0
    }

    /// Start or adopt a run as `arguments` say, and answer it and the driver left driving it. A
    /// command waits thirty seconds for its driver to claim the run and then refuses, and the
    /// driver claims it all the same: on a machine that slow, it is waited for here.
    pub fn detached(&mut self, arguments: &[&str], env: &[(&str, &str)]) -> (String, u32) {
        let ran = self.run_with(arguments, env, None);
        let late = ran
            .stderr
            .split_once("the driver retained for run '")
            .and_then(|(_, said)| said.split_once("' did not claim it"));
        let (run, driver) = if let Some((run, _)) = late {
            eprintln!("{}", ran.said());
            let mut driver = 0;
            self.until("the run's driver to claim it", || {
                let launch = std::fs::read(self.host.run(run).join("launch.json"));
                let launch: Value =
                    serde_json::from_slice(&launch.unwrap_or_default()).unwrap_or_default();
                driver = launch["pid"].as_u64().unwrap_or_default();
                // Until then it names whatever the record named before.
                std::fs::read_to_string(format!("/proc/{driver}/cmdline"))
                    .is_ok_and(|command| command.contains("drive-run") && command.contains(run))
            });
            (run.to_owned(), driver)
        } else {
            let said = ran.ok().json();
            let run = said["run_id"].as_str().expect("a run id").to_owned();
            (run, said["pid"].as_u64().expect("a pid"))
        };
        self.driven.push(run.clone());
        (run, driver as u32)
    }

    pub fn journal(&self, run: &str) -> String {
        std::fs::read_to_string(self.host.run(run).join("events.jsonl")).unwrap_or_default()
    }

    /// Wait until the driver of `run`, a run of the plan `plan`, has written to the plan's store
    /// everything it was sent, which it does after it answers and may ask GitHub about: an
    /// amendment nobody sent before is there only once all that came ahead of it is.
    fn written_back(&self, run: &str, plan: &str) {
        let text = format!(
            "Written back after {}.",
            self.queue(run, "commands.jsonl").len()
        );
        self.reply(run, &json!([{"op": "amend", "id": "step-9", "text": text}]))
            .ok();
        let step = self.root().join(format!("store/tasks/{plan}/009-step.md"));
        let operations = self.host.run(run).join("store-operations.jsonl");
        self.until("the driver to write its run back", || {
            let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
            let last = read(&operations);
            read(&step).contains(&text)
                && last
                    .lines()
                    .last()
                    .is_some_and(|last| last.contains("\"operation\":\"end-command\""))
        });
    }

    /// Hold every repository's own read lock, as another process reading where its work landed
    /// does, until what this answers is dropped.
    pub fn hold_reads(&self) -> Vec<std::fs::File> {
        let workspaces = self.root().join("vcs/home/workspaces");
        std::fs::read_dir(workspaces)
            .expect("the repositories' directories")
            .map(|repository| {
                let path = repository.expect("one").path().join("onevcs-reads.lock");
                let mut options = std::fs::OpenOptions::new();
                let lock = options.create(true).truncate(false).write(true).open(path);
                let lock = lock.expect("a repository's lock");
                lock.lock().expect("the lock");
                lock
            })
            .collect()
    }

    /// Have the approval authority answer nobody until what this answers is dropped, as it is
    /// where a journey fails meanwhile: the approval is still waited for then.
    pub fn hold_approvals(&self) -> HeldApprovals {
        let _ = std::fs::remove_file(self.root().join("authority.asked"));
        let hold = self.root().join("authority.hold");
        std::fs::write(&hold, "").expect("the authority holds");
        HeldApprovals(hold)
    }

    pub fn channel(&self, run: &str) -> PathBuf {
        self.host.run(run).join("channel")
    }

    /// The records of one of `run`'s queues.
    pub fn queue(&self, run: &str, file: &str) -> Vec<Value> {
        std::fs::read_to_string(self.channel(run).join(file))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("a queue's record"))
            .collect()
    }

    pub fn until(&self, what: &str, met: impl FnMut() -> bool) {
        until(what, met);
    }

    /// Raise `item`, which must be taken, and answer its id.
    pub fn raise(&self, item: &Value) -> String {
        let ran = self.raised(item, &[]);
        ran.ok();
        ran.json()["item"]["item"]["id"]
            .as_str()
            .expect("an id")
            .to_owned()
    }

    pub fn raised(&self, item: &Value, env: &[(&str, &str)]) -> Ran {
        let arguments = ["human-items", "raise", "--input", "-"];
        self.run_with(&arguments, env, Some(&item.to_string()))
    }

    /// Raise a design whose version `key` names, for the configured authority to approve.
    pub fn design(&self, key: &str) -> String {
        self.design_at(key, "board:I_1")
    }

    /// The same, its version on the board at `copy`: the item it names is raised again where
    /// that moved.
    pub fn design_at(&self, key: &str, copy: &str) -> String {
        let context = json!({
            "owner": {"session": "synthetic", "run": null, "plan": null}, "dedup_key": key,
            "approval": {"board_copy": copy, "key": key},
        });
        let arguments = [
            "human-items",
            "raise",
            "--phase",
            "design",
            "--context",
            "-",
        ];
        let ran = self.run_with(&arguments, &[], Some(&context.to_string()));
        ran.ok();
        ran.json()["item"]["item"]["id"]
            .as_str()
            .expect("an id")
            .to_owned()
    }

    /// The item `id` as the store holds it.
    pub fn item(&self, id: &str) -> Value {
        let ran = self.run(&["human-items", "show", id, "--json"]);
        ran.ok();
        ran.json()["item"].clone()
    }

    fn finish_log(&self) -> String {
        std::fs::read_to_string(self.root().join("runs/human-items/finish.log")).unwrap_or_default()
    }

    /// How much the processes commands left running have said, to read what follows.
    pub fn finishing(&self) -> usize {
        self.finish_log().len()
    }

    /// The processes left running since `from`.
    pub fn left(&self, from: usize) -> Vec<u32> {
        self.finish_log()
            .get(from..)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (before, _) = line.split_once(" is left to finish: ")?;
                before.rsplit_once("process ")?.1.parse().ok()
            })
            .collect()
    }

    /// Wait for every process left running since `from` to end, and answer how many there were.
    pub fn finished(&self, from: usize) -> usize {
        let left = self.left(from);
        for pid in &left {
            self.until(&format!("process {pid} to finish"), || ended(*pid));
        }
        left.len()
    }

    /// End a driver this world started, and forget its run. A stop that did not see every
    /// process end in the five seconds it watches says so, and is asked for again.
    pub fn forget(&mut self, run: &str) {
        self.until("the run to stop", || {
            self.run(&["stop", run, "--force"]).code == 0
        });
        self.driven.retain(|driven| driven != run);
        std::fs::remove_dir_all(self.host.run(run)).expect("the run's directory");
    }

    pub fn driving(&mut self, run: &str) {
        self.driven.push(run.to_owned());
    }
}

/// The file that holds the approval authority, for as long as this lives.
pub struct HeldApprovals(PathBuf);

impl Drop for HeldApprovals {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for run in &self.driven {
            let _ = feed(self.command(&["stop", run, "--force"]), None);
        }
        for pid in self.left(0) {
            let began = Instant::now();
            while !ended(pid) && began.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.front.kill();
        let _ = self.front.wait();
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether `pid`, a process a command of this world left behind, has ended.
pub fn ended(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit_once(") ")
        .is_none_or(|(_, rest)| rest.starts_with('Z'))
}

pub fn until(what: &str, mut met: impl FnMut() -> bool) {
    let began = Instant::now();
    while !met() {
        assert!(began.elapsed() < PATIENCE, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What `act` answers, done inside the minute a driver may decide by what a command read: one
/// that took longer is done again, told how many times it was before, for the driver was then
/// right to ask for itself.
pub fn while_usable<T>(mut act: impl FnMut(usize) -> T) -> T {
    let (mut round, mut answer) = (0, None);
    until("a reply to be decided inside a minute", || {
        let began = Instant::now();
        answer = Some(act(round));
        round += 1;
        began.elapsed() < USED_FOR
    });
    answer.expect("it was done")
}

/// Run `command` to its end, `stdin` written to it.
pub fn feed(mut command: Command, stdin: Option<&str>) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    let mut input = child.stdin.take().expect("a stdin");
    // A command that reads none may have ended already.
    let _ = input.write_all(stdin.unwrap_or_default().as_bytes());
    drop(input);
    child.wait_with_output().expect("the binary ends")
}

/// A command that ended.
pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    arguments: String,
}

impl Ran {
    pub fn of(arguments: &[&str], output: Output) -> Self {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Self {
            code: output.status.code().unwrap_or(-1),
            stdout: text(&output.stdout),
            stderr: text(&output.stderr),
            arguments: arguments.join(" "),
        }
    }

    pub fn said(&self) -> String {
        format!(
            "`onepipeline {}` ended with {}:\n{}\n{}",
            self.arguments, self.code, self.stdout, self.stderr
        )
    }

    pub fn ok(&self) -> &Self {
        assert_eq!(self.code, 0, "{}", self.said());
        self
    }

    /// It ended with `code`, and said `why` on either stream.
    pub fn refused(&self, code: i32, why: &str) -> &Self {
        assert_eq!(self.code, code, "{}", self.said());
        let said = format!("{}\n{}", self.stdout, self.stderr);
        assert!(
            said.contains(why),
            "it does not say {why:?}: {}",
            self.said()
        );
        self
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim())
            .unwrap_or_else(|why| panic!("{why}: {}", self.said()))
    }
}

/// Front matter of `fields`, one entry to a line, so that a run's driver can write its own
/// beside them.
fn front(fields: &Value) -> String {
    let mut text = String::from("---\n");
    for (name, value) in fields.as_object().expect("fields") {
        match value.as_object() {
            None => text += &format!("{name}: {value}\n"),
            Some(nested) => {
                text += &format!("{name}:\n");
                for (name, value) in nested {
                    text += &format!("  {name}: {value}\n");
                }
            }
        }
    }
    text + "---\n"
}

/// A task body whose one criterion `check` verifies on its repository's merge path.
pub fn gated(what: &str, check: &str) -> String {
    format!(
        "## What\nDo {what}.\n\n## Why\nSo the plan has it.\n\n## Acceptance criteria\n\n\
         ### Merge-path-verified\n\n- It is done.\n  Check: `tests/step.rs`, run on the merge \
         path by `{check}`.\n"
    )
}

pub fn plain(what: &str) -> String {
    format!(
        "## What\nDo {what}.\n\n## Why\nSo the plan has it.\n\n## Acceptance criteria\n\n\
         - It is done.\n"
    )
}

/// An `add` of a parked step in `repository` whose criterion `check` verifies.
pub fn add(id: &str, repository: usize, check: &str) -> Value {
    json!({"op": "add", "node": {
        "id": id, "title": "feat: added", "persona": "engineer", "parked": true,
        "repo": identity(repository), "task": gated(id, check),
    }})
}

/// An item a person is asked for, as a session raises one.
pub fn asked(key: &str, kind: &str) -> Value {
    let mut item = json!({
        "schema_version": 1, "dedup_key": key, "kind": kind, "title": format!("Decide {key}"),
        "body": format!("What {key} needs from a person."), "priority": "medium",
        "owner": {"session": "synthetic", "run": null, "plan": null},
        "block": {"scope": "nothing"}, "approval": null,
    });
    if kind == "question" {
        item["choices"] = choices();
    }
    item
}

fn choices() -> Value {
    ["yes", "no"]
        .map(|id| json!({"id": id, "title": id, "description": id}))
        .into()
}

/// Start the loopback GitHub, which ends with this process.
fn serve(dir: &Path, facts: &Facts) -> (Child, String) {
    let at = dir.join("github");
    std::fs::create_dir_all(&at).expect("GitHub's directory");
    std::fs::write(at.join("facts.json"), facts.0.to_string()).expect("GitHub's facts");
    let mut repositories: serde_json::Map<String, Value> = (0..20)
        .map(|n| (format!("synthetic/r{n}"), json!("public")))
        .collect();
    repositories.insert(PEOPLE.into(), json!("public"));
    let seed = json!({
        "owner": "synthetic", "repositories": repositories,
        "boards": {BOARD.to_string(): {"public": true, "priority": true}},
        "issues": [{
            "id": "home", "repository": PEOPLE, "title": "Human work", "board": BOARD,
            "status": "Todo", "parent": null,
            "body": "## Plan\n- Work for people.\n\n<!-- onetaskgraph.metadata\n{}\n-->",
        }],
    });
    let seeded = at.join("seed.json");
    std::fs::write(&seeded, seed.to_string()).expect("the board's seed");
    let mut front = ending_with_this(&mut Command::new("python3"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/host_actions/front.py"
        ))
        .arg(&at)
        .arg(&seeded)
        .arg(schema())
        .stdin(Stdio::null())
        .spawn()
        .expect("python3 starts");
    let endpoint = at.join("endpoint");
    until("the loopback GitHub to listen", || {
        assert!(
            front.try_wait().expect("its status").is_none(),
            "the loopback GitHub ended"
        );
        endpoint.is_file()
    });
    let endpoint = std::fs::read_to_string(endpoint).expect("its address");
    (front, endpoint)
}

/// The GitHub schema the linked board plugin validates its own documents against.
fn schema() -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--offline", "--locked", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo starts");
    let metadata: Value = serde_json::from_slice(&output.stdout).expect("cargo's metadata");
    metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|package| package["name"] == "onetaskgraph-github-projects")
        .and_then(|package| package["manifest_path"].as_str())
        .map(|manifest| Path::new(manifest).with_file_name("tests/fixtures/schema.graphql"))
        .expect("the linked board plugin")
}

/// The approval authority: it holds an approval where it is asked to, refuses where it is told
/// to, and keeps what the board would hold in `approvals`, one line for each.
const AUTHORITY: &str = r#"import json, os, pathlib, sys, time
root, verb = pathlib.Path(sys.argv[1]), sys.argv[2]
asked = json.load(sys.stdin)
named = {"board_copy": asked["board_copy"], "key": asked["key"]}
held = root / "approvals"
if verb == "approve":
    (root / "authority.asked").touch()
    time.sleep(float((root / "authority.takes").read_text()) if (root / "authority.takes").exists() else 0)
    while (root / "authority.hold").exists():
        time.sleep(0.01)
    if (root / "authority.refuses").exists():
        sys.exit("the board refused the approval")
lines = held.read_text().splitlines() if held.exists() else []
line = json.dumps(named, sort_keys=True)
lines = lines + [line] if verb == "approve" else [one for one in lines if one != line]
staged = root / ("approvals.%d" % os.getpid())
staged.write_text("".join(one + "\n" for one in lines))
staged.replace(held)
print(json.dumps(named))
"#;
