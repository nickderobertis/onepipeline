//! The status, results and transcript read budgets: three commands, timed as subprocesses of
//! the release-built binary over [`generate`]'s corpus, with what each spent recorded beside it.
//! `status` and `results` read each run ten times, the live one's drafts beside 6,000 onevcs
//! sessions and a GitHub that takes 0.7 s to answer.
//!
//! Its own binary and its own Nx project (`tests/status_read/project.json`,
//! `onepipeline-status-read`, a budget tier), run only by that project's `test` target. The
//! recording is `target/budget-records/status-read.json`; `report.mjs` reads it and nothing
//! re-measures. This asserts what each command said and holds no time bound: the budgets do.

#![cfg(target_os = "linux")]

#[path = "../host_history/command_queue.rs"]
mod command_queue;
mod generate;
#[path = "../journal_workload/generate.rs"]
#[allow(
    dead_code,
    reason = "only its seeded generator primitives are reused; the rest serves its own project"
)]
mod workload;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use onevcs_testing::history::{self, HistoryShape};
use serde_json::{json, Value};

/// How long the stand-in provider CLI takes: what one sweep of an authenticated
/// `claude` cost on this host, so a read that starts it cannot pass.
const STAND_IN_SECONDS: u64 = 20;

/// How many times each command reads each run: every one of them is in the figure.
const READS: usize = 10;

/// How long GitHub takes to answer about a draft's comments.
const GITHUB_SECONDS: &str = "0.7";

/// The onevcs history the live run's drafts are of, beside the runs: 100 MB of streams on disk,
/// at what each session's own is asked to be.
const HISTORY: HistoryShape = HistoryShape {
    repositories: 20,
    sessions: 6_000,
    bytes_per_session: 15_450,
    undecided_branches: 20,
    seed: 20_261_231,
};

/// What guards the journey against a hang, and is no bound on any budget.
const HANG: Duration = Duration::from_secs(600);

/// The release-built binary: `STATUS_READ_BINARY`, which the project's `test` target builds.
fn binary() -> PathBuf {
    let binary = std::env::var_os("STATUS_READ_BINARY")
        .map(PathBuf::from)
        .expect("STATUS_READ_BINARY names the release-built binary; run `just status-read-budget`");
    assert!(binary.is_file(), "{} is not a file", binary.display());
    binary
}

struct World {
    dir: PathBuf,
    runs: PathBuf,
    starts: PathBuf,
    phases: PathBuf,
    spans: PathBuf,
    history: history::History,
    github: Github,
}

/// The loopback GitHub, answering as slowly as the real one, ended with this.
struct Github {
    child: std::process::Child,
    endpoint: String,
}

impl Github {
    fn start(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).expect("a directory");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/e2e/github_loopback.py");
        let child = Command::new("python3")
            .arg(source)
            .arg(dir)
            .env("GITHUB_LOOPBACK_DELAY_SECONDS", GITHUB_SECONDS)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("python3 starts");
        let mut github = Self {
            child,
            endpoint: String::new(),
        };
        let began = Instant::now();
        while github.endpoint.is_empty() {
            let ended = github.child.try_wait().expect("the loopback");
            assert!(ended.is_none(), "the loopback GitHub ended with {ended:?}");
            assert!(began.elapsed() < HANG, "the loopback GitHub never answered");
            std::thread::sleep(Duration::from_millis(20));
            github.endpoint = std::fs::read_to_string(dir.join("endpoint")).unwrap_or_default();
        }
        github
    }
}

impl Drop for Github {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl World {
    fn new() -> Self {
        let dir = std::env::var_os("STATUS_READ_WORK")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join(format!("onepipeline-status-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stand_ins = dir.join("bin");
        std::fs::create_dir_all(&stand_ins).expect("a directory");
        std::fs::create_dir_all(dir.join("home")).expect("a home");
        let starts = dir.join("claude-starts");
        let script = stand_ins.join("claude");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho started >> '{}'\nsleep {STAND_IN_SECONDS}\n",
                starts.display()
            ),
        )
        .expect("a stand-in");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        let history = history::write(&dir.join("vcs"), &HISTORY).expect("onevcs's history");
        std::fs::write(
            dir.join("gitconfig"),
            "[user]\n\tname = Fixture\n\temail = fixture@example.invalid\n",
        )
        .expect("git's settings");
        Self {
            runs: dir.join("runs"),
            phases: dir.join("phases"),
            spans: dir.join("spans"),
            github: Github::start(&dir.join("github")),
            history,
            starts,
            dir,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(binary());
        command
            .args(args)
            .current_dir(&self.dir)
            .env_clear()
            .env("ONEPIPELINE_RUNS_DIR", &self.runs)
            .env("ONEPIPELINE_HOST_PHASES", &self.phases)
            .env("ONEPIPELINE_PROFILE_SPANS", &self.spans)
            .env("HOME", self.dir.join("home"))
            .env("ONEVCS_HOME", &self.history.home)
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            // The addresses are hosted in form: nothing here may be asked of a real one.
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env(
                "ONEVCS_GH",
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_history/gh"),
            )
            .env("HOST_HISTORY_GITHUB", &self.github.endpoint)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.join("bin").display()),
            );
        command
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(&self.starts).map_or(0, |text| text.lines().count())
    }

    /// One read, timed, with the phases it recorded.
    fn read(&self, args: &[&str]) -> Read {
        let _ = std::fs::remove_file(&self.phases);
        let _ = std::fs::remove_dir_all(&self.spans);
        std::fs::create_dir_all(&self.spans).expect("a directory");
        let mut child = self
            .command(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary starts");
        let began = Instant::now();
        // Drained on threads as `wait_with_output` would, with a guard against a hang
        // that reads only the wall clock.
        let id = child.id();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = {
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                let began = Instant::now();
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if began.elapsed() > HANG {
                        let _ = Command::new("kill").arg(id.to_string()).status();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        };
        let _ = &mut child;
        let output = child.wait_with_output().expect("the binary ran");
        let seconds = began.elapsed().as_secs_f64();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        guard.join().expect("the guard");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Read {
            seconds,
            stdout: String::from_utf8(output.stdout).expect("text"),
            phases: std::fs::read_to_string(&self.phases)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .next_back()
                        .and_then(|line| serde_json::from_str(line).ok())
                })
                .unwrap_or(Value::Null),
            queue_reads: self.spans_of("channel:commands"),
            askers: self.spans_of("child:onepipeline"),
        }
    }

    /// How many spans of `name` the last command recorded.
    fn spans_of(&self, name: &str) -> u64 {
        let record = std::fs::read_dir(&self.spans)
            .expect("the spans")
            .next()
            .expect("the command's record")
            .expect("an entry");
        let record: Value =
            serde_json::from_slice(&std::fs::read(record.path()).expect("a record"))
                .expect("a record is JSON");
        let spans = record["spans"].as_array().expect("spans").iter();
        spans
            .filter(|span| span["name"] == name)
            .filter_map(|span| span["count"].as_u64())
            .sum()
    }

    /// Read `run` with `verb` [`READS`] times, each held to `holds`.
    fn reads(&self, verb: &str, run: &str, holds: &dyn Fn(&str)) -> Vec<Read> {
        let record = self.runs.join(run).join("review-comments.json");
        let reads = (0..READS).map(|_| {
            let read = self.read(&[verb, run]);
            // What the process this read left asking writes would let the next one print it
            // and wait for nothing: each read here meets a GitHub nobody has heard yet.
            if read.askers > 0 {
                let began = Instant::now();
                // It holds the run's plan for as long as it asks.
                let plan = std::fs::File::open(self.runs.join(run).join("plan.json"));
                let plan = plan.expect("the run's plan");
                while !record.exists() || plan.try_lock().is_err() {
                    assert!(began.elapsed() < HANG, "nothing heard GitHub out");
                    std::thread::sleep(Duration::from_millis(20));
                }
                std::fs::remove_file(&record).expect("the record is removed");
            }
            holds(&read.stdout);
            read
        });
        reads.collect()
    }
}

/// What a set of reads of one run came to.
fn summed(reads: &[Read]) -> Value {
    let mut seconds: Vec<f64> = reads.iter().map(|read| read.seconds).collect();
    seconds.sort_by(f64::total_cmp);
    let slowest = reads
        .iter()
        .max_by(|a, b| a.seconds.total_cmp(&b.seconds))
        .expect("a read");
    json!({
        "reads": reads.len(),
        "median": (seconds[(reads.len() - 1) / 2] + seconds[reads.len() / 2]) / 2.0,
        "slowest": slowest.seconds,
        "phases": slowest.phases,
        "queue_reads": reads.iter().map(|read| read.queue_reads).max(),
        "askers": reads.iter().map(|read| read.askers).max(),
    })
}

/// Have `run`'s launch record name this process as its driver, so it reads as being driven.
fn driven(run: &Path) {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("this process's state");
    let started = stat.rsplit_once(") ").expect("a name").1;
    let started = started.split_whitespace().nth(19).expect("a start time");
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").expect("a host name");
    let path = run.join("launch.json");
    let mut launch: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("a launch record")).expect("JSON");
    launch["pid"] = json!(std::process::id());
    launch["started"] = json!(format!("linux-proc-stat:{started}"));
    launch["host"] = json!(host.trim());
    std::fs::write(&path, launch.to_string()).expect("a launch record");
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Read {
    seconds: f64,
    stdout: String,
    phases: Value,
    queue_reads: u64,
    /// The processes it started to hear GitHub out.
    askers: u64,
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |about| about.len())
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg").map_or_else(
        |_| "unknown".to_owned(),
        |text| {
            text.split_whitespace()
                .next()
                .unwrap_or("unknown")
                .to_owned()
        },
    )
}

/// What a whole journal holds, read from its bytes: records and streams.
fn journal_shape(path: &Path) -> (u64, usize) {
    let text = std::fs::read_to_string(path).expect("a journal");
    let mut streams = std::collections::HashSet::new();
    let mut records = 0;
    for line in text.lines() {
        let record: Value = serde_json::from_str(line).expect("a record");
        streams.insert(record["stream"].as_str().expect("a stream").to_owned());
        records += 1;
    }
    (records, streams.len())
}

#[test]
fn status_results_and_transcript_read_a_long_run_and_record_what_each_spent() {
    let world = World::new();
    let store = world.dir.join("store");
    let generated = generate::corpus(&world.runs, &store, &world.history.undecided);
    driven(&world.runs.join(generate::LIVE));

    let large_dir = world.runs.join(generate::LARGE);
    let (records, streams) = journal_shape(&large_dir.join("events.jsonl"));

    // A real reader's checkpoint over the generated run, which the budget's read resumes.
    let primed = world.read(&["status", generate::LARGE, "--json"]);
    let reading: Value = serde_json::from_str(primed.stdout.trim()).expect("a reading");
    let nodes = reading["nodes"].as_array().expect("nodes");
    assert_eq!(nodes.len(), generate::LARGE_NODES, "{}", primed.stdout);
    assert!(
        nodes.iter().all(|node| node["status"] == "done"),
        "{}",
        primed.stdout
    );
    let checkpoint = large_dir.join("checkpoint.json");

    let checkpoint_fields: Vec<(String, usize)> = {
        let document: Value =
            serde_json::from_slice(&std::fs::read(&checkpoint).expect("a checkpoint"))
                .expect("a document");
        let mut fields: Vec<(String, usize)> = document["state"]
            .as_object()
            .expect("the fold")
            .iter()
            .map(|(field, value)| (field.clone(), value.to_string().len()))
            .collect();
        fields.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        fields.truncate(6);
        fields
    };

    // And a live run's, whose driver keeps its checkpoint.
    world.read(&["status", generate::LIVE, "--json"]);

    fn holding(expected: &[&'static str]) -> impl Fn(&str) + use<> {
        let expected = expected.to_vec();
        move |said: &str| {
            let expected = &expected;
            for one in expected {
                assert!(said.contains(one), "no {one:?} in: {said}");
            }
            assert!(!said.contains("providers:"), "{said}");
        }
    }
    let large = world.reads(
        "status",
        generate::LARGE,
        &holding(&["19/19 done", "earlier note(s) answered queued"]),
    );
    let small = world.reads("status", generate::SMALL, &holding(&["1/1 done"]));
    // GitHub answers after the view has stopped waiting for it, which the view says.
    let waiting = "GitHub has not answered yet, and no comments are known";
    let live = world.reads(
        "status",
        generate::LIVE,
        &holding(&["18/19 done, 2 not landed", waiting]),
    );
    let default_starts = world.starts();
    let results = world.reads("results", generate::LARGE, &holding(&[generate::LARGE]));
    let live_results = world.reads(
        "results",
        generate::LIVE,
        &holding(&["NOT landed", waiting]),
    );

    let transcript = world.read(&["transcript", generate::DISPATCH, generate::DISPATCH_NODE]);
    assert!(
        transcript.stdout.lines().count() >= generated.references,
        "every reference is a line of the transcript: {} lines",
        transcript.stdout.lines().count()
    );
    let unresolved = transcript
        .stdout
        .lines()
        .filter(|line| {
            line.ends_with(": missing-entry")
                || line.ends_with(": missing-file")
                || line.ends_with(": unreadable")
        })
        .count();

    let slowest = |sets: &[&[Read]]| {
        let all = sets.iter().flat_map(|reads| reads.iter());
        all.map(|read| read.seconds).fold(0.0, f64::max)
    };
    let queue = |run: &str| file_size(&world.runs.join(run).join("channel/commands.jsonl"));
    let record = json!({
        "schema": 2,
        "host_load": load(),
        "github_seconds": GITHUB_SECONDS,
        "status": {
            "seconds": slowest(&[&large, &small, &live]),
            "large": summed(&large),
            "small": summed(&small),
            "live": summed(&live),
            "queue_bytes": {"large": queue(generate::LARGE), "live": queue(generate::LIVE)},
            "onevcs_sessions": HISTORY.sessions,
            "checkpoint_bytes": file_size(&checkpoint),
            "checkpoint_largest_fields": checkpoint_fields,
            "journal_bytes": file_size(&large_dir.join("events.jsonl")),
            "upstream_journal_bytes": file_size(&world.runs.join(generate::UPSTREAM).join("events.jsonl")),
            "records": records,
            "streams": streams,
            "run_directories": std::fs::read_dir(&world.runs).expect("the root").count(),
            "stand_in_starts": default_starts,
        },
        "results": {
            "seconds": slowest(&[&results, &live_results]),
            "large": summed(&results),
            "live": summed(&live_results),
            "records": records,
            "streams": streams,
        },
        "transcript": {
            "seconds": transcript.seconds,
            "references": generated.references,
            "unresolved": unresolved,
            "session_bytes": generated.session_bytes,
            "session_files": generate::SESSION_FILES,
        },
    });
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/budget-records/status-read.json");
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("the records directory");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&record).expect("a record"),
    )
    .expect("written");
    println!("{record}");
}
