//! A synthetic host: run directories from the journal workload's generator, over onevcs's own
//! synthetic history, with the open human items and the board its commands read, and the
//! environment they read them in.
//!
//! Every figure here is an aggregate of a host in use for months: how large its journals are
//! at each quantile, and how many of each thing that had hidden a cost it held.

// llmlint: ignore-file[contracts_have_one_source_or_a_drift_gate] the run directories are
// written as an earlier release left them, as `tests/journal_workload/generate.rs` says of the
// part it writes, because a host in use holds runs of many releases. Their drift gate is
// journeys.rs, which reads every one of these records back through the engine's own commands.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use onevcs_testing::history::{self, HistoryBranch, HistoryShape};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::command_queue::command_queue;
use crate::generate::{
    self, stamp, Rng, DRAFTED, HISTORY_ENDS_MS, HISTORY_NODES, LAST, LIVE_NODES, NODES,
    RUN_STARTED_BYTES,
};
use crate::profile::{ending_with_this, read_lossy, tail, Outcome};

/// Runs a live process stands behind while a command is measured.
const LIVE: usize = 3;
/// The smallest host that has every kind of run.
const FEWEST_RUNS: usize = 40;
/// The smallest journal the run generator writes.
const SMALLEST_JOURNAL: f64 = 130_000.0;
/// A journal above this is in the tail, which is scaled until the whole is the bytes asked for.
const BODY: f64 = 400_000.0;
/// The bytes of the largest settled run's command queue, and of a live run's.
const LARGE_QUEUE: usize = 3_680_000;
const LIVE_QUEUE: usize = 2_600_000;
/// What each session's stream is asked to be, which comes to 16,700 bytes a session on disk with
/// what the history writes beside them: 100 MB for 6,000.
const BYTES_PER_SESSION: usize = 15_450;
/// The text of one record of the history a settled run holds beside what its size gives it.
const PADDING_TEXT: usize = 8_000;
/// When each run reached the state it is in: after every record the generator relays, which in a
/// small journal run some minutes past the end of its history.
const CLOSED_MS: i64 = HISTORY_ENDS_MS + 3_600_000;

/// How much host to write.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostShape {
    pub runs: usize,
    pub journal_bytes: u64,
    pub repositories: usize,
    pub sessions: usize,
    /// Branches whose landing no record settles, each held by one settled run.
    pub undecided_branches: usize,
    /// Notes the largest settled run's queue holds answered `queued`; a live run's holds a
    /// quarter as many.
    pub queued_notes: usize,
    /// How many of the sessions that still have a record [`SESSION`] launched, its streams at
    /// the history's own mean; the rest are other managers' sessions. Zero is all of them.
    #[serde(default)]
    pub own_sessions: usize,
    /// What the history is drawn from.
    #[serde(default = "seed")]
    pub seed: u64,
    /// Open human items, five tasks to two questions.
    pub human_items: usize,
    /// Journal bytes the largest settled runs hold beside `journal_bytes`: history no answer
    /// about another run needs.
    #[serde(default)]
    pub settled_history_bytes: u64,
    /// Also hold one run of each state the rest of the host has none of: paused on a person,
    /// with a driver that died, with a reworked node, and unreadable.
    #[serde(default)]
    pub every_state: bool,
    /// Multiplies the settled runs and the sessions that no answer names, and nothing else.
    pub unrelated: usize,
    /// The bytes of the idle run's journal, beside `journal_bytes`; `0` for a live run's.
    #[serde(default)]
    pub idle_bytes: u64,
}

/// The seed of a host nobody names one for.
pub fn seed() -> u64 {
    20_261_231
}

/// What a later command needs of the host: `host.json`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Host {
    pub root: PathBuf,
    pub shape: HostShape,
    pub env: BTreeMap<String, String>,
    /// Git settings that route the synthetic addresses to the local repositories. A command
    /// that fetches needs them, and onevcs keeps no proof about a repository so routed, so
    /// one that only reads is measured without.
    pub routed: PathBuf,
    pub live: Vec<String>,
    /// The live run with the large command queue.
    pub queued: String,
    /// The largest settled run.
    pub large: String,
    /// A run a driver adopts and then has nothing to do in: every node it could dispatch is
    /// settled, and none of their branches has landed.
    pub idle: String,
    /// One undecided branch.
    pub branch: String,
    /// What was put in each run, by run, for a journey to hold the commands' answers to.
    pub facts: BTreeMap<String, Facts>,
    /// The sessions with a record that [`SESSION`] launched, and the bytes of their streams.
    pub own: (usize, u64),
    pub journal_bytes: u64,
    pub generation_seconds: f64,
}

/// What one generated run is.
#[derive(Debug, Serialize, Deserialize)]
pub struct Facts {
    /// The word its state reads as, or none for a run nothing can read.
    pub word: Option<String>,
    pub goal: String,
    pub repositories: Vec<String>,
    /// Its nodes by status.
    pub statuses: BTreeMap<String, usize>,
    /// Each node holding a change that has not landed and that nobody replaced, with the
    /// change request.
    pub unlanded: BTreeMap<String, String>,
    /// Each node whose change is held as a draft, the same.
    pub drafted: BTreeMap<String, String>,
    /// The nodes whose change landed.
    pub landed: Vec<String>,
    /// The nodes a rework replaced.
    pub replaced: Vec<String>,
}

/// The programs of this build the host runs.
pub struct Programs {
    pub onepipeline: PathBuf,
    pub onevcs: PathBuf,
    pub fake_claude: PathBuf,
}

impl Host {
    pub fn read(root: &Path) -> Outcome<Self> {
        let path = root.join("host.json");
        let text = std::fs::read(&path).map_err(|e| {
            format!(
                "{}: {e}\nACTION: generate the host first, with `generate`",
                path.display()
            )
        })?;
        let host: Self =
            serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if std::fs::canonicalize(root).ok().as_deref() != Some(&host.root) {
            return Err(format!(
                "this host was generated at {} and holds that path throughout\nACTION: generate \
                 it again where it is to be used",
                host.root.display()
            ));
        }
        Ok(host)
    }

    pub fn command(&self, binary: &Path) -> Command {
        let mut command = Command::new(binary);
        command.env_clear().envs(&self.env).current_dir(&self.root);
        command
    }

    /// `word` with the host's own names in place of `@large`, `@live`, `@queued`, `@idle` and
    /// `@branch`.
    pub fn named(&self, word: &str) -> String {
        [
            ("@large", &self.large),
            ("@live", &self.live[1]),
            ("@queued", &self.queued),
            ("@idle", &self.idle),
            ("@branch", &self.branch),
        ]
        .iter()
        .fold(word.to_owned(), |word, (name, own)| word.replace(name, own))
    }

    pub fn run(&self, run: &str) -> PathBuf {
        self.root.join("runs").join(run)
    }

    /// Whether a driver of `run` says it is in a maintenance sweep.
    pub fn sweeping(&self, run: &str) -> bool {
        self.run(run).join("maintenance.json").exists()
    }

    fn settings(&self) -> PathBuf {
        self.root.join("onetaskgraph.yaml")
    }

    /// Have the board refuse every write of a run to it, or take them again: a source that
    /// names a status its plugin has no word for is refused as it is opened.
    pub fn board_refuses(&self, refuses: bool) {
        let settings = if refuses { REFUSING_BOARD } else { "{}\n" };
        std::fs::write(self.settings(), settings).expect("the store's settings");
    }

    /// Let the observers' held turns end. One left holding keeps `stop` waiting its patience out.
    pub fn release_observers(&self) {
        std::fs::write(self.root.join(RELEASE), "").expect("the double's script");
    }

    /// Put the idle run back as it was generated, for a driver to take up again.
    pub fn restore_idle(&self) -> Outcome<()> {
        let _ = std::fs::remove_file(self.root.join(RELEASE));
        let run = self.run(&self.idle);
        std::fs::remove_dir_all(&run).map_err(|e| format!("{}: {e}", run.display()))?;
        copy(&self.root.join("idle-as-generated"), &run)
            .map_err(|e| format!("{}: {e}", run.display()))
    }
}

const RELEASE: &str = "fakes/observer.go";

const REFUSING_BOARD: &str = "sources:\n  plans:\n    config:\n      status_mapping:\n        \
                              cancelled: Cancelled\n";

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// A stand-in for each live run's driver: a sleeping process its launch record names, ended
/// when this is dropped.
pub struct Standing(Vec<Child>);

impl Standing {
    pub fn behind(host: &Host) -> Outcome<Self> {
        let mut standing = Self(Vec::new());
        for run in &host.live {
            let child = ending_with_this(&mut Command::new("sleep"))
                .arg("86400")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("sleep did not start: {e}"))?;
            let pid = child.id();
            standing.0.push(child);
            let path = format!("/proc/{pid}/stat");
            let stat = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            let started = stat
                .rsplit_once(") ")
                .and_then(|(_, rest)| rest.split_whitespace().nth(19))
                .ok_or_else(|| format!("{path} holds no start time"))?;
            edit_launch(&host.run(run), |launch| {
                launch["pid"] = pid.into();
                launch["started"] = format!("linux-proc-stat:{started}").into();
            });
        }
        Ok(standing)
    }
}

impl Drop for Standing {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn edit_launch(run: &Path, edit: impl FnOnce(&mut Value)) {
    let path = run.join("launch.json");
    let mut launch = serde_json::from_slice(&std::fs::read(&path).expect("a launch record"))
        .expect("a launch record is JSON");
    edit(&mut launch);
    std::fs::write(&path, launch.to_string()).expect("a launch record");
}

/// A journal's bytes at quantile `u`.
fn journal_bytes(u: f64) -> f64 {
    const AT: [(f64, f64); 9] = [
        (0.0, 30_000.0),
        (0.1, 39_000.0),
        (0.25, 48_600.0),
        (0.5, 82_000.0),
        (0.75, 199_000.0),
        (0.9, 356_000.0),
        (0.95, 1_018_000.0),
        (0.99, 11_570_000.0),
        (1.0, 43_430_000.0),
    ];
    let next = AT
        .iter()
        .position(|(q, _)| u <= *q)
        .unwrap_or(AT.len() - 1)
        .max(1);
    let ((q0, a), (q1, b)) = (AT[next - 1], AT[next]);
    a + (b - a) * (u - q0) / (q1 - q0)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Settled,
    Live,
    Idle,
    /// Waiting on a person, and let go of by its driver.
    Paused,
    /// Its driver died with nodes at work.
    Dead,
    /// A node landed, one reworked, one not landed and one held as a draft.
    Reworked,
    /// A settled run whose launch record was cut short.
    Unreadable,
}

/// The node a [`Kind::Reworked`] run's landed change is of, the one reworked, and the one that
/// replaced it.
const LANDED: &str = LIVE_NODES[0];
const REPLACED: &str = LIVE_NODES[1];
const REPLACEMENT: &str = "synthesized-rework-1";

/// One run to write.
struct Planned {
    run: String,
    kind: Kind,
    bytes: u64,
    /// Bytes of one node's activity its journal holds beside those.
    padding: u64,
    /// Branches no record settles, one to a node.
    owed: Vec<HistoryBranch>,
    /// The bytes of its command queue, and the notes in it answered `queued`.
    queue: Option<(usize, usize)>,
}

/// Write a host of `shape` under `root`, which must be empty or absent.
pub fn write(root: &Path, shape: &HostShape, programs: &Programs) -> Outcome<Host> {
    let began = std::time::Instant::now();
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let root = std::fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut held = std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    if held.next().is_some() {
        return Err(format!("{} must be empty", root.display()));
    }
    if shape.runs < FEWEST_RUNS || shape.unrelated == 0 {
        return Err(format!("a host has at least {FEWEST_RUNS} runs, once over"));
    }
    let settled = shape.runs - LIVE - 1;
    if !(idle_nodes().len()..=2 * small_runs(settled)).contains(&shape.undecided_branches) {
        return Err(unheld(settled, shape.undecided_branches));
    }
    let made = history::write(
        &root.join("vcs"),
        &HistoryShape {
            repositories: shape.repositories,
            sessions: shape.sessions * shape.unrelated,
            bytes_per_session: BYTES_PER_SESSION,
            undecided_branches: shape.undecided_branches,
            seed: shape.seed,
        },
    )
    .map_err(|e| format!("onevcs's history was not written: {e}"))?;
    let own = disown(&made.home, shape.own_sessions)?;
    for dir in [
        "runs",
        "store/projects",
        "graphs",
        "project",
        "fakes",
        "state",
        "xdg",
        "tmp",
    ] {
        std::fs::create_dir_all(root.join(dir)).expect("a directory of the host");
    }
    graphs(&root);
    let (planned, large) = plan(shape, &made.undecided)?;
    let hostname = read_lossy(Path::new("/proc/sys/kernel/hostname"));
    let written = side_by_side(planned.len(), |at| {
        write_run(&root, hostname.trim(), &planned[at], at as u64)
    });
    let bytes: u64 = written.iter().map(|(bytes, _)| bytes).sum();
    let facts = planned
        .iter()
        .zip(written)
        .map(|(one, (_, facts))| (one.run.clone(), facts))
        .collect();

    let named = |kind: Kind| planned.iter().filter(move |one| one.kind == kind);
    let plain = "[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n[maintenance]\n\t\
                 auto = false\n[gc]\n\tauto = 0\n";
    let routed = root.join("gitconfig-routed");
    let including = format!("{plain}[include]\n\tpath = {}\n", made.git_config.display());
    std::fs::write(root.join("gitconfig"), plain).expect("git's settings");
    std::fs::write(&routed, including).expect("git's settings");
    let host = Host {
        env: environment(&root, &made.home, programs),
        routed,
        live: named(Kind::Live).map(|one| one.run.clone()).collect(),
        queued: named(Kind::Live).next().expect("a live run").run.clone(),
        large,
        idle: named(Kind::Idle).next().expect("an idle run").run.clone(),
        branch: made.undecided[0].branch.clone(),
        facts,
        own,
        journal_bytes: bytes,
        generation_seconds: 0.0,
        shape: shape.clone(),
        root: root.clone(),
    };
    host.board_refuses(false);
    raise_items(&host, programs, shape.human_items)?;
    copy(&host.run(&host.idle), &root.join("idle-as-generated")).expect("the idle run is kept");
    let host = Host {
        generation_seconds: began.elapsed().as_secs_f64(),
        ..host
    };
    let text = serde_json::to_string_pretty(&host).expect("the host is JSON");
    std::fs::write(root.join("host.json"), text).expect("host.json");
    Ok(host)
}

/// How far the streams of the sessions the host's own manager launched may be from the
/// history's mean, as a part of it.
const OWN_WITHIN: f64 = 0.01;

/// Leave `own` of the history's recorded sessions to [`SESSION`], which launched every one of
/// them as the history writes it, and give the rest to other managers. Answers how many it
/// keeps and their streams' bytes.
///
/// What a command about one manager's sessions reads is that manager's own history, so a
/// budget about unrelated history holds this part still. The sessions kept are those whose
/// streams together come closest to the history's mean: sizes are heavy-tailed, and one stream
/// of megabytes among them, which is a matter of the seed, would be most of what is read.
fn disown(home: &Path, own: usize) -> Outcome<(usize, u64)> {
    let size = |path: &Path| std::fs::metadata(path).map_or(0, |about| about.len());
    let listed = |dir: &str| -> Outcome<Vec<PathBuf>> {
        let dir = home.join(dir);
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        Ok(paths)
    };
    let streams = listed("streams")?;
    let streams = streams.iter().filter(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("s-")
    });
    let sizes: Vec<u64> = streams.map(|path| size(path)).collect();
    let mean = sizes.iter().sum::<u64>() as f64 / sizes.len() as f64;
    let mut others: Vec<(u64, PathBuf)> = listed("sessions")?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .map(|path| {
            let token = path.file_stem().expect("a token").to_string_lossy();
            (size(&home.join(format!("streams/{token}.ndjson"))), path)
        })
        .collect();
    if own == 0 {
        return Ok((others.len(), others.iter().map(|(bytes, _)| bytes).sum()));
    }
    if own > others.len() {
        return Err(format!("{own} sessions of {} recorded", others.len()));
    }
    // Any `own` of them, then the one exchange that brings the whole nearest, until it is near.
    let wanted = (mean * own as f64) as i64;
    let mut mine: Vec<(u64, PathBuf)> = others.split_off(others.len() - own);
    let kept = loop {
        let kept: u64 = mine.iter().map(|(bytes, _)| bytes).sum();
        let off = kept as i64 - wanted;
        let exchange = |(at, with): (usize, usize)| {
            (off - mine[at].0 as i64 + others[with].0 as i64).unsigned_abs()
        };
        let best = (0..mine.len())
            .flat_map(|at| (0..others.len()).map(move |with| (at, with)))
            .min_by_key(|pair| exchange(*pair));
        match best {
            Some((at, with)) if exchange((at, with)) < off.unsigned_abs() => {
                std::mem::swap(&mut mine[at], &mut others[with]);
            }
            _ => break kept,
        }
    };
    if (kept as i64 - wanted).unsigned_abs() as f64 > OWN_WITHIN * wanted as f64 {
        return Err(format!(
            "the {own} sessions kept hold {kept} bytes, where as many of the history's mean \
             size hold {wanted}"
        ));
    }
    for (at, (_, path)) in others.iter().enumerate() {
        relabel(home, path, &format!("another-manager-{}", at % 40))?;
    }
    Ok((own, kept))
}

/// Write the session record at `path` again, by onevcs's own writer, as launched by `manager`.
fn relabel(home: &Path, path: &Path, manager: &str) -> Outcome<()> {
    let about = |e: String| format!("{}: {e}", path.display());
    let text = std::fs::read(path).map_err(|e| about(e.to_string()))?;
    let record: Value = serde_json::from_slice(&text).map_err(|e| about(e.to_string()))?;
    let of = |field: &str| record[field].as_str().unwrap_or_default().to_owned();
    let seed = onevcs::testing::SessionSeed {
        token: of("token").try_into().map_err(about)?,
        identity: of("identity"),
        alias: of("alias"),
        branch: of("branch").try_into().map_err(about)?,
        checkout: of("execution_checkout").into(),
        clone: of("clone").into(),
        worktree: of("worktree").into(),
        state: onevcs::Lifecycle::Closed,
        labels: BTreeMap::from([("launcher".to_owned(), manager.to_owned())]),
    };
    onevcs::testing::write_session(home, &seed).map_err(|e| about(e.to_string()))
}

/// Every run, and the name of the largest settled one.
fn plan(shape: &HostShape, undecided: &[HistoryBranch]) -> Outcome<(Vec<Planned>, String)> {
    let settled = shape.runs - LIVE - 1;
    let mut sizes: Vec<f64> = (0..settled)
        .map(|at| journal_bytes((at as f64 + 0.5) / settled as f64).max(SMALLEST_JOURNAL))
        .collect();
    let live_bytes = shape.journal_bytes as f64 / 25.0;
    let (body, tail): (Vec<f64>, Vec<f64>) = sizes.iter().partition(|size| **size <= BODY);
    let left =
        shape.journal_bytes as f64 - body.iter().sum::<f64>() - live_bytes * (LIVE + 1) as f64;
    let padding = shape.settled_history_bytes / (tail.len() * shape.unrelated).max(1) as u64;
    let scale = (left / tail.iter().sum::<f64>()).max(0.05);
    let largest: Vec<bool> = sizes.iter().map(|size| *size > BODY).collect();
    for size in sizes.iter_mut().filter(|size| **size > BODY) {
        *size *= scale;
    }
    let owing = owing_runs(settled, undecided)?;
    let mut planned = Vec::new();
    for copy in 0..shape.unrelated {
        for (at, size) in sizes.iter().enumerate() {
            let first = copy == 0;
            planned.push(Planned {
                run: format!("synthetic-run-{copy}-{at:04}"),
                kind: Kind::Settled,
                bytes: *size as u64,
                padding: if largest[at] { padding } else { 0 },
                owed: owing
                    .get(&at)
                    .filter(|_| first)
                    .cloned()
                    .unwrap_or_default(),
                queue: (first && at == settled - 1).then_some((LARGE_QUEUE, shape.queued_notes)),
            });
        }
    }
    let large = planned[settled - 1].run.clone();
    for (at, owed) in undecided.iter().take(LIVE).enumerate() {
        planned.push(Planned {
            run: format!("synthetic-live-{at}"),
            kind: Kind::Live,
            bytes: live_bytes as u64,
            padding: 0,
            owed: vec![owed.clone()],
            queue: (at == 0).then_some((LIVE_QUEUE, shape.queued_notes.div_ceil(4))),
        });
    }
    // Each of another repository, as a long run's landings are.
    planned.push(Planned {
        run: "synthetic-idle".into(),
        kind: Kind::Idle,
        bytes: match shape.idle_bytes {
            0 => live_bytes as u64,
            bytes => bytes,
        },
        padding: 0,
        owed: undecided.iter().take(idle_nodes().len()).cloned().collect(),
        queue: None,
    });
    if shape.every_state {
        for (kind, name, owed) in [
            (Kind::Paused, "paused", 0),
            (Kind::Dead, "dead", 1),
            (Kind::Reworked, "reworked", 3),
            (Kind::Unreadable, "unreadable", 0),
        ] {
            planned.push(Planned {
                run: format!("synthetic-{name}"),
                kind,
                bytes: SMALLEST_JOURNAL as u64,
                padding: 0,
                owed: undecided.iter().take(owed).cloned().collect(),
                queue: None,
            });
        }
    }
    Ok((planned, large))
}

/// The settled runs that may hold an undecided branch: all but the largest tenth.
fn small_runs(settled: usize) -> usize {
    settled * 9 / 10
}

fn unheld(settled: usize, undecided: usize) -> String {
    format!(
        "{undecided} undecided branches: a host of {settled} settled runs holds from {} to about {}",
        idle_nodes().len(),
        2 * small_runs(settled)
    )
}

/// Which settled runs hold which undecided branches: about two to a run, each run's all of one
/// repository, the runs spread evenly over all but the largest tenth.
fn owing_runs(
    settled: usize,
    undecided: &[HistoryBranch],
) -> Outcome<BTreeMap<usize, Vec<HistoryBranch>>> {
    let mut by_repository: BTreeMap<&str, Vec<&HistoryBranch>> = BTreeMap::new();
    for owed in undecided {
        by_repository
            .entry(&owed.repository)
            .or_default()
            .push(owed);
    }
    let shares: Vec<Vec<HistoryBranch>> = by_repository
        .values()
        .flat_map(|owed| owed.chunks(2))
        .map(|share| share.iter().map(|owed| (*owed).clone()).collect())
        .collect();
    let small = small_runs(settled);
    if shares.len() > small {
        return Err(unheld(settled, undecided.len()));
    }
    let apart = small / shares.len();
    Ok(shares
        .into_iter()
        .enumerate()
        .map(|(nth, share)| (nth * apart, share))
        .collect())
}

/// `work` for each of `0..count` over a few threads, answered in order.
fn side_by_side<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers.min(8))
            .map(|_| {
                scope.spawn(|| {
                    let claim = || Some(next.fetch_add(1, Ordering::Relaxed));
                    std::iter::from_fn(claim)
                        .take_while(|at| *at < count)
                        .map(|at| (at, work(at)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("a run is written"))
            .collect()
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, value)| value).collect()
}

fn environment(root: &Path, onevcs_home: &Path, programs: &Programs) -> BTreeMap<String, String> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let under = |path: &str| text(&root.join(path));
    [
        ("PATH", "/usr/local/bin:/usr/bin:/bin".to_owned()),
        ("HOME", text(root)),
        ("TMPDIR", under("tmp")),
        ("XDG_CONFIG_HOME", under("xdg")),
        ("XDG_STATE_HOME", under("state")),
        ("GIT_CONFIG_GLOBAL", under("gitconfig")),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        // The addresses are hosted in form: nothing of this host may be asked of a real one.
        ("GIT_ALLOW_PROTOCOL", "file".into()),
        // No `gh` of this host's may look for a credential in the desktop's keyring.
        ("DBUS_SESSION_BUS_ADDRESS", "disabled:".into()),
        ("ONEVCS_HOME", text(onevcs_home)),
        ("ONEPIPELINE_RUNS_DIR", under("runs")),
        ("ONEPIPELINE_ONEVCS_BIN", text(&programs.onevcs)),
        // A driver starts no maintenance sweep on a busy host, and this one's work is its own.
        ("ONEPIPELINE_LOAD1", "0".into()),
        ("ONEPIPELINE_LAUNCHER", "e2e".into()),
        ("ONEPIPELINE_LAUNCHER_SESSION", SESSION.into()),
        ("ONEPIPELINE_PROJECT_DIR", under("project")),
        ("ONEPIPELINE_NODE_GRAPH", under("graphs/node-scope.yaml")),
        ("ONETASKGRAPH_DEFAULT_SOURCES", "plans".into()),
        ("ONETASKGRAPH_SOURCES__PLANS__PLUGIN", "local-md".into()),
        ("ONETASKGRAPH_SOURCES__PLANS__CONFIG__ROOT", under("store")),
        ("ONEAGENTGRAPH_STATE_DIR", under("state/graphs")),
        ("ONEHARNESS_BIN_CLAUDE_CODE", text(&programs.fake_claude)),
        ("ONEPIPELINE_FAKE_DIR", under("fakes")),
        // Longer than any window: an observer whose turn ends is started again.
        ("ONEPIPELINE_FAKE_RENDEZVOUS_SECONDS", "3600".into()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

pub const SESSION: &str = "synthetic";

/// Raise `count` items through the engine, over an empty runs root so that no raise folds the
/// host's runs, and put them beside the runs.
fn raise_items(host: &Host, programs: &Programs, count: usize) -> Outcome<()> {
    let apart = host.root.join("items");
    std::fs::create_dir_all(&apart).expect("a directory for the items");
    let config = host.root.join("xdg/onepipeline/config.yaml");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("the settings' directory");
    std::fs::write(&config, "human_items:\n  enabled: true\n").expect("the engine's settings");
    let mut rng = Rng::new(count as u64);
    for nth in 0..count {
        let question = nth % 7 >= 5;
        let mut item = json!({
            "schema_version": 1, "dedup_key": format!("synthetic-{nth}"),
            "kind": if question { "question" } else { "task" },
            "title": format!("Decide synthetic matter {nth}"), "body": generate::prose(&mut rng, 1_100),
            "priority": "medium", "owner": {"session": SESSION, "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null,
        });
        if question {
            item["choices"] = ["yes", "no"]
                .map(|id| json!({"id": id, "title": id, "description": id}))
                .into();
        }
        let input = host.root.join("tmp/item.json");
        std::fs::write(&input, item.to_string()).expect("an item");
        let raised = host
            .command(&programs.onepipeline)
            .args(["human-items", "raise", "--input"])
            .arg(&input)
            .env("ONEPIPELINE_RUNS_DIR", &apart)
            .output()
            .map_err(|e| format!("{}: {e}", programs.onepipeline.display()))?;
        if !raised.status.success() {
            let said = String::from_utf8_lossy(&raised.stderr).into_owned();
            return Err(format!("an item was not raised: {}", tail(&said)));
        }
    }
    let held = apart.join("human-items");
    if held.exists() {
        std::fs::rename(held, host.root.join("runs/human-items")).expect("the items are moved");
    }
    std::fs::remove_dir_all(apart).expect("the empty runs root is removed");
    Ok(())
}

/// The nodes of the idle run that hold a branch, its draft first.
fn idle_nodes() -> Vec<&'static str> {
    [DRAFTED].into_iter().chain(LIVE_NODES).collect()
}

impl Planned {
    /// The branch `node` holds.
    fn owes(&self, node: &str) -> Option<&HistoryBranch> {
        let nodes = match self.kind {
            Kind::Idle => idle_nodes(),
            Kind::Reworked => vec![REPLACED, LIVE_NODES[2], DRAFTED],
            _ => LIVE_NODES.to_vec(),
        };
        let node = if node == REPLACEMENT { REPLACED } else { node };
        self.owed.get(nodes.iter().position(|id| *id == node)?)
    }
}

impl Planned {
    /// What [`close`] leaves this run as, over `plan`.
    fn facts(&self, plan: &Value) -> Facts {
        let (word, rest) = match self.kind {
            Kind::Settled => (Some("SETTLED"), vec![("done", 6)]),
            // Nothing has been written to a live run's journal for months.
            Kind::Live => (
                Some("PARKED"),
                vec![("done", 1), ("running", 3), ("ready", 1), ("pending", 1)],
            ),
            Kind::Dead => (
                Some("DRIVER DEAD"),
                vec![("done", 1), ("running", 3), ("ready", 1), ("pending", 1)],
            ),
            Kind::Idle => (
                Some("DRIVER DEAD"),
                vec![("done", 4), ("complete-but-draft", 1), ("pending", 1)],
            ),
            Kind::Paused => (Some("PAUSED"), vec![("done", 5), ("waiting", 1)]),
            // The replacement is a node more than the plan has.
            Kind::Reworked => (
                Some("DRIVER DEAD"),
                vec![("done", 6), ("complete-but-draft", 1)],
            ),
            Kind::Unreadable => (None, vec![]),
        };
        let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
        for (status, count) in rest.into_iter().chain([("done", HISTORY_NODES)]) {
            *statuses.entry(status.to_owned()).or_default() += count;
        }
        let holding = |nodes: &[&str]| {
            let held = nodes.iter().filter_map(|node| {
                let owed = self.owes(node)?;
                Some(((*node).to_owned(), owed.change_url.to_string()))
            });
            held.collect::<BTreeMap<String, String>>()
        };
        let mut unlanded = match self.kind {
            Kind::Reworked => holding(&[REPLACEMENT, LIVE_NODES[2]]),
            Kind::Live | Kind::Dead => holding(&LIVE_NODES[..1]),
            _ => holding(&LIVE_NODES),
        };
        if self.kind == Kind::Unreadable {
            unlanded.clear();
        }
        let tasks = plan["tasks"].as_array().expect("tasks");
        let repositories: std::collections::BTreeSet<String> = tasks
            .iter()
            .filter_map(|task| Some(task["repo"].as_str()?.to_owned()))
            .collect();
        let reworked = |node: &str| match self.kind {
            Kind::Reworked => vec![node.to_owned()],
            _ => Vec::new(),
        };
        Facts {
            word: word.map(str::to_owned),
            goal: plan["goal"]["text"].as_str().expect("a goal").to_owned(),
            repositories: repositories.into_iter().collect(),
            statuses,
            unlanded,
            drafted: holding(&[DRAFTED]),
            landed: reworked(LANDED),
            replaced: reworked(REPLACED),
        }
    }
}

/// The generator's plan at the weight a host's median plan has, its nodes naming the
/// repositories of the branches the run holds.
fn small_plan(rng: &mut Rng, one: &Planned) -> Value {
    let mut plan = generate::plan(rng, &one.run);
    for task in plan["tasks"].as_array_mut().expect("tasks") {
        let id = task["id"].as_str().expect("an id").to_owned();
        task["task"] = json!(format!(
            "## What\nDo {id}.\n{}\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} is done.",
            generate::prose(rng, 1_400)
        ));
        if let Some(owed) = one.owes(&id) {
            task["repo"] = json!(owed.repository);
        }
        if one.kind == Kind::Paused && id == LAST {
            task["kind"] = json!("human");
            task.as_object_mut().expect("a task").remove("persona");
        }
    }
    plan
}

/// Write one run, and answer its journal's bytes and what is in it.
fn write_run(root: &Path, hostname: &str, one: &Planned, seed: u64) -> (u64, Facts) {
    let mut rng = Rng::new(seed + 7);
    let plan = small_plan(&mut rng, one);
    let store_project = match one.kind {
        Kind::Live | Kind::Idle => store(root, &one.run, &plan),
        _ => format!("plans:board-{:04}", seed / 3),
    };
    let paths = generate::Paths {
        runs: root.join("runs"),
        project: root.join("project"),
        dag_graph: root.join("graphs/dag-scope.yaml"),
        node_graph: root.join("graphs/node-scope.yaml"),
        store_project,
        session: SESSION.into(),
        host: hostname.into(),
    };
    // The generator takes its own calibrated plan's bytes off the size it is asked for.
    let weight = plan.to_string().len() as u64;
    let bytes = (one.bytes + RUN_STARTED_BYTES).saturating_sub(weight);
    let made = generate::generate(&paths, &one.run, &plan, bytes, seed);
    if matches!(one.kind, Kind::Live | Kind::Idle) {
        // `stop` refuses a run whose dispatch registry it cannot list.
        std::fs::create_dir_all(made.dir.join("dispatches")).expect("a registry");
        edit_launch(&made.dir, |launch| {
            launch["maintenance_config"] = json!({"version": 1, "default": {"every": "1d"}});
        });
    }
    let mut journal = Journal::append_to(&made.dir, &one.run, format!("{hostname}-close"));
    journal.pad(&generate::prose(&mut rng, PADDING_TEXT), one.padding);
    close(&mut journal, root, one, &plan);
    if let Some((bytes, notes)) = one.queue {
        fill_queue(&made.dir, &mut journal, &mut rng, bytes, notes);
    }
    drop(journal);
    if one.kind == Kind::Unreadable {
        let launch = made.dir.join("launch.json");
        let text = std::fs::read_to_string(&launch).expect("a launch record");
        std::fs::write(&launch, &text[..text.len() / 2]).expect("a launch record");
    }
    let written = std::fs::metadata(made.dir.join("events.jsonl"));
    (written.expect("a journal").len(), one.facts(&plan))
}

/// The end of a generated journal, which these records follow.
struct Journal {
    file: std::fs::File,
    run: String,
    stream: String,
    seq: i64,
}

impl Journal {
    fn append_to(dir: &Path, run: &str, stream: String) -> Self {
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("events.jsonl"))
            .expect("a journal");
        Self {
            file,
            run: run.into(),
            stream,
            seq: 0,
        }
    }

    fn put(&mut self, mut record: Value) {
        record["ts"] = json!(stamp(CLOSED_MS + self.seq * 50));
        writeln!(self.file, "{record}").expect("a record");
        self.seq += 1;
    }

    fn say(&mut self, kind: &str, node: Option<&str>, payload: Value) {
        let mut labels = json!({"run_id": self.run});
        if let Some(node) = node {
            labels["node"] = json!(node);
        }
        self.put(json!({
            "v": 2, "ts": null, "stream": self.stream, "seq": self.seq, "source": "pipeline",
            "kind": kind, "labels": labels, "payload": payload, "artifacts": [],
        }));
    }

    /// `bytes` of one node's activity as its dispatch relayed it, each record the same `text`.
    fn pad(&mut self, text: &str, bytes: u64) {
        let record = json!({
            "v": 1, "ts": stamp(HISTORY_ENDS_MS), "stream": "graph-padding", "seq": 0,
            "source": "agentgraph", "kind": "turn-activity",
            "labels": {"run_id": self.run, "node": generate::node_id(0), "member": "worker"},
            "payload": {"kind": "tool_result", "name": null, "detail": "ran it", "output": text},
            "artifacts": [],
        })
        .to_string();
        let (before, after) = record.split_once("\"seq\":0").expect("its seq");
        let mut out = std::io::BufWriter::new(&self.file);
        for seq in 0..bytes / record.len() as u64 {
            writeln!(out, "{before}\"seq\":{seq}{after}").expect("a record");
        }
        out.flush().expect("the records");
    }

    /// A node dispatched, and then the session it worked in, as onevcs's own record relayed: a
    /// driver keeps reading the streams for a landing of a settled node it has a session of.
    fn dispatch(&mut self, root: &Path, node: &str, owed: Option<&HistoryBranch>) {
        self.say("node-ready", Some(node), json!({}));
        let first = json!({"persona": "engineer", "attempt": 1});
        self.say("node-dispatched", Some(node), first);
        let Some(owed) = owed else { return };
        let held = root.join("vcs/sessions").join(&owed.session);
        self.put(json!({
            "v": 1, "ts": null, "stream": owed.session, "seq": 1, "source": "vcs",
            "kind": "session-opened", "phase": "development",
            "labels": {"run_id": self.run, "node": node, "persona": "engineer",
                "session": owed.session, "identity": owed.repository},
            "payload": {"token": owed.session, "identity": owed.repository, "branch": owed.branch,
                "base": "main", "worktree": held.join("worktree"), "clone": held.join("clone")},
            "artifacts": [],
        }));
    }

    fn settle(&mut self, node: &str, owed: Option<&HistoryBranch>) {
        let (status, outcome) = match node {
            DRAFTED => ("complete-but-draft", "change-draft"),
            _ => ("done", "change-open"),
        };
        let payload = match owed {
            Some(owed) => json!({
                "status": status, "outcome": outcome, "landing": "unlanded", "base": "main",
                "branch": owed.branch, "head": owed.head, "change_url": owed.change_url,
            }),
            None => json!({"status": "done"}),
        };
        self.say("node-settled", Some(node), payload);
    }
}

/// Take a generated run from where the generator leaves it, four nodes yet to dispatch, to the
/// state its kind is in.
fn close(journal: &mut Journal, root: &Path, one: &Planned, plan: &Value) {
    // A small journal's last relayed records follow their node's settlement, which reads as that
    // node at work again.
    for index in 0..HISTORY_NODES {
        journal.settle(&generate::node_id(index), None);
    }
    for (at, node) in LIVE_NODES.iter().enumerate() {
        journal.dispatch(root, node, one.owes(node));
        if one.kind == Kind::Reworked && *node == LANDED {
            let landed = json!({"status": "done", "outcome": "merged", "landing": "landed"});
            journal.say("node-settled", Some(node), landed);
        } else if !matches!(one.kind, Kind::Live | Kind::Dead) || at == 0 {
            journal.settle(node, one.owes(node));
        }
    }
    match one.kind {
        Kind::Settled | Kind::Unreadable | Kind::Paused => {
            journal.settle(DRAFTED, None);
            if one.kind != Kind::Paused {
                journal.settle(LAST, None);
            }
            let end = json!({"pid": 4_194_000, "settlement": "complete", "reason": null,
                "last_answered_command": 0});
            journal.say("driver-exited", None, end);
        }
        Kind::Idle => {
            journal.dispatch(root, DRAFTED, one.owes(DRAFTED));
            journal.settle(DRAFTED, one.owes(DRAFTED));
        }
        Kind::Reworked => {
            let tasks = plan["tasks"].as_array().expect("tasks");
            let mut node = tasks
                .iter()
                .find(|task| task["id"] == REPLACED)
                .expect("the reworked node")
                .clone();
            node["id"] = json!(REPLACEMENT);
            let rework = json!({"op": "rework", "id": REPLACED, "reason": "review asked",
                "instruction": "say what review asked", "comments": []});
            let operations = json!([
                {"kind": "node-added", "node": node, "retry_of": REPLACED},
                {"kind": "rework-requested", "node": REPLACED, "replacement": REPLACEMENT,
                    "reason": "review asked", "instruction": "say what review asked",
                    "comments": []},
            ]);
            let committed = json!({"author": "planner", "command": rework,
                "operations": operations,
                "operation_kinds": ["node-added", "rework-requested"]});
            journal.say("edit-committed", None, committed);
            journal.dispatch(root, REPLACEMENT, one.owes(REPLACEMENT));
            journal.settle(REPLACEMENT, one.owes(REPLACEMENT));
            journal.dispatch(root, DRAFTED, one.owes(DRAFTED));
            journal.settle(DRAFTED, one.owes(DRAFTED));
            journal.settle(LAST, None);
        }
        Kind::Live | Kind::Dead => {}
    }
}

/// Fill a run's command queue to `bytes` with answered envelopes, `notes` of them each one
/// note answered `queued`.
fn fill_queue(dir: &Path, journal: &mut Journal, rng: &mut Rng, bytes: usize, notes: usize) {
    let channel = dir.join("channel");
    let read = |name: &str| std::fs::read_to_string(channel.join(name)).expect("a queue");
    let (mut commands, mut outcomes) = (read("commands.jsonl"), read("command-outcomes.jsonl"));
    let wanted = bytes.saturating_sub(commands.len());
    let more = command_queue(
        &mut |bytes| generate::prose(rng, bytes),
        commands.lines().count(),
        LAST,
        wanted,
        notes,
    );
    commands += &more.commands;
    outcomes += &more.outcomes;
    for committed in more.committed {
        journal.say("edit-committed", None, committed);
    }
    let surfaces: String = (0..200)
        .map(|id| {
            let surface = json!({
                "event": "queued", "id": id, "kind": "finding", "source": "proposal",
                "message": generate::prose(rng, 900), "blocking": false,
                "queued_at": CLOSED_MS + id,
            });
            format!("{surface}\n")
        })
        .collect();
    for (name, text) in [
        ("commands.jsonl", commands),
        ("command-outcomes.jsonl", outcomes),
        ("commands-cursor.json", more.next.to_string()),
        ("surfaces.jsonl", surfaces),
    ] {
        std::fs::write(channel.join(name), text).expect("a queue");
    }
}

/// The run's plan as a project of the host's store, which an adopting driver reads and writes.
fn store(root: &Path, run: &str, plan: &Value) -> String {
    let project = format!("{run}-board");
    let item = |path: PathBuf, front: Value, body: &str| {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a store");
        // JSON is YAML, so the front matter is one document on one line.
        std::fs::write(path, format!("---\n{front}\n---\n\n{body}\n")).expect("a store item");
    };
    let store = root.join("store");
    item(
        store.join("projects").join(format!("{project}.md")),
        json!({"title": run, "metadata": {
            "onepipeline.schema_version": plan["schema_version"],
            "onepipeline.goal": plan["goal"], "onepipeline.concurrency": plan["concurrency"]}}),
        "",
    );
    let tasks = plan["tasks"].as_array().expect("tasks");
    assert_eq!(tasks.len(), NODES);
    let file = |id: &Value| {
        let at = tasks.iter().position(|task| task["id"] == *id);
        format!("{:03}-{}", at.expect("a task"), id.as_str().expect("an id"))
    };
    for task in tasks {
        let deps = task["deps"].as_array().into_iter().flatten();
        let deps: Vec<String> = deps.map(|dep| format!("{project}/{}", file(dep))).collect();
        let mut front = json!({"title": "", "project": project, "depends_on": deps,
            "metadata": {"onepipeline.id": task["id"], "onepipeline.persona": "engineer"}});
        if task["repo"].is_string() {
            front["metadata"]["onepipeline.repo"] = task["repo"].clone();
        }
        let path = store.join("tasks").join(&project);
        let path = path.join(format!("{}.md", file(&task["id"])));
        item(path, front, task["task"].as_str().expect("a task"));
    }
    format!("plans:{project}")
}

/// The observer graph a host's runs have, a monitor and a check-in, over the harness double,
/// which holds each of their turns open until the run is stopped.
fn graphs(root: &Path) {
    let graphs = root.join("graphs");
    let put = |name: &str, text: String| {
        std::fs::write(graphs.join(name), text).expect("a graph");
    };
    std::fs::write(root.join("fakes/observer.wait"), "hold").expect("the double's script");
    let mut members = String::new();
    for member in ["monitor", "check-in"] {
        put(
            &format!("oneharness-{member}.toml"),
            format!("run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n\n[env]\nONEPIPELINE_FAKE_MEMBER = \"{member}\"\n"),
        );
        members += &format!("  {member}:\n    kind: oneharness\n    oneharness_config: ./oneharness-{member}.toml\n    task: \"{{task}} Observe this run.\"\n");
    }
    let version = oneagentgraph::config::FIRST_TASK_TOKEN_VERSION;
    put(
        "dag-scope.yaml",
        format!("version: {version}\nname: dag-scope\nmembers:\n{members}env:\n  ONEPIPELINE_RUN_ID: ${{ONEPIPELINE_RUN_ID}}\n  ONEPIPELINE_RUNS_DIR: ${{ONEPIPELINE_RUNS_DIR}}\n"),
    );
    // A worker's turn is its own, and not one of the observers' held open.
    put(
        "oneharness-worker.toml",
        "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n".into(),
    );
    put(
        "node-scope.yaml",
        "version: 1\nname: node-scope\nmembers:\n  worker:\n    kind: oneharness\n    oneharness_config: ./oneharness-worker.toml\n".into(),
    );
}
