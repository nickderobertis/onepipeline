//! What `just host-history` says, held to programs that do a stated amount of work; its
//! synthetic host, held to the real commands that read one; the loopback GitHub's delay and
//! log; and `just host-past`, held to records whose times are known.
//!
//! Each journey runs the recipe a person runs, over the debug tree, and holds no command of the
//! engine's to a time. Linux only, as the profiler is.

#![cfg(target_os = "linux")]

#[allow(dead_code)] // the record is what is read here; the measuring is the recipe's
mod profile;
#[path = "../stop_verdict/strace.rs"]
#[allow(dead_code)] // `profile` names it, and nothing here counts a call
mod strace;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use profile::Record;
use serde_json::{json, Value};

/// What a program reads beside the files it is told to: its libraries' headers, and `/proc`.
const LOADING: u64 = 64 * 1024;

fn recipe(name: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new("just");
    command
        .arg(name)
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("HOST_HISTORY_PROFILE", "dev")
        .stdin(Stdio::null());
    // What cargo sets for a running test is not what a build runs in: a dependency's build script
    // tracks some of it, and the recipe's build would recompile from there up, every time.
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        let of_this_test = [
            "CARGO_PKG_",
            "CARGO_BIN_",
            "CARGO_MANIFEST_",
            "CARGO_CRATE_",
        ];
        if of_this_test.iter().any(|prefix| text.starts_with(prefix)) {
            command.env_remove(&name);
        }
    }
    command
}

fn host_history(arguments: &[&str]) -> Output {
    let output = recipe("host-history", arguments).output();
    output.expect("just starts")
}

fn said(output: &Output) -> (String, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&output.stdout), text(&output.stderr))
}

/// What the recipe printed, which must have worked.
fn answered(arguments: &[&str]) -> (String, String) {
    let output = host_history(arguments);
    let (stdout, stderr) = said(&output);
    assert!(
        output.status.success(),
        "`just host-history {}` ended with {}:\n{stdout}\n{stderr}",
        arguments.join(" "),
        output.status
    );
    (stdout, stderr)
}

/// The one record a measurement printed, read as budget reporters' JSON and as the Rust type,
/// which must be one document.
fn record(stdout: &str) -> Record {
    let document: Value = serde_json::from_str(stdout).expect("one JSON document on stdout");
    let record: Record = serde_json::from_str(stdout).expect("the record's own shape");
    assert_eq!(serde_json::to_value(&record).expect("JSON"), document);
    let mut fields: Vec<&str> = document
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "command",
            "cpu_seconds",
            "exit_status",
            "host_requests",
            "opens",
            "peak_rss_bytes",
            "processes",
            "read_bytes",
            "repeat_opens",
            "schema",
            "spans",
            "wall_seconds"
        ],
        "a budget reporter reads these fields and no others"
    );
    assert_eq!(document["schema"], 1);
    record
}

/// A directory of this journey's own, and `work.c` built in it.
struct Scene {
    dir: PathBuf,
    work: String,
}

impl Scene {
    fn new(name: &str) -> Self {
        let root = std::env::var_os("ONEPIPELINE_NODE_SCRATCH_DIR")
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = root.join(format!("host-history-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let work = dir.join("work").display().to_string();
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_history/work.c");
        // At no optimisation its functions stay apart, so each is a name in a call path.
        let built = Command::new("cc")
            .args(["-O0", "-o", &work, source])
            .status();
        assert!(built.expect("cc starts").success(), "work.c did not build");
        Self { dir, work }
    }

    fn text(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }

    fn file(&self, name: &str, bytes: usize) {
        std::fs::write(self.dir.join(name), vec![b'x'; bytes]).expect("a file");
    }

    /// The first number the program wrote of itself: the timed execution's.
    fn first(&self, name: &str) -> f64 {
        let text = std::fs::read_to_string(self.dir.join(name)).expect("what the program wrote");
        let line = text.lines().next().expect("a line");
        line.parse().expect("a number")
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn near(got: u64, expected: u64, over: u64, what: &str) {
    assert!(
        (expected..=expected + over).contains(&got),
        "{what}: {got}, where the command's own was {expected}"
    );
}

/// Every figure of a record is true of a command that did a known amount of work, and each of
/// the three lists of call paths begins with the function that did the most of it.
#[test]
fn a_record_is_true_of_what_the_command_did() {
    let scene = Scene::new("spend");
    let dir = scene.text("");
    for (name, bytes) in [
        ("known", 6_000_000),
        ("once", 1_000_000),
        ("child", 3_000_000),
        ("left", 5_000_000),
    ] {
        scene.file(name, bytes);
    }
    let clock = Instant::now();
    let (stdout, stderr) = answered(&[
        "command",
        "--runs",
        &dir,
        "--binary",
        &scene.work,
        "--github-delay",
        "150",
        "--attribute",
        "--",
        "spend",
        &dir,
    ]);
    let took = clock.elapsed().as_secs_f64();
    let record = record(&stdout);

    assert_eq!(record.command, "spend PATH", "no path of the host is in it");
    assert_eq!(record.exit_status, 0);
    // Its own file three times, another once, and the child it waited for's: 22 MB. The one it
    // left running read 5 MB before it ended, which is no part of it.
    near(record.read_bytes, 22_000_000, LOADING, "read_bytes");
    assert_eq!(
        (record.opens, record.repeat_opens, record.processes),
        (4, 2, 2)
    );
    assert_eq!(record.host_requests, 3);
    let reported = scene.first("cpu");
    assert!(
        (record.cpu_seconds - reported).abs() <= reported / 10.0,
        "cpu_seconds: {} where the command counted {reported}",
        record.cpu_seconds
    );
    // 1.1 s of work, 0.7 s of waiting, and three answers held 150 ms one after another.
    assert!(
        (2.25..=took).contains(&record.wall_seconds),
        "wall_seconds: {} inside {took}",
        record.wall_seconds
    );
    near(record.peak_rss_bytes, 88 << 20, 4 << 20, "peak_rss_bytes");
    assert!(record.spans.is_empty(), "{:?}", record.spans);

    for (list, function) in [
        ("bytes read", "reads_known_file"),
        ("memory held at its largest", "holds_known_block"),
        ("processor time", "runs_known_loop"),
    ] {
        let first = stderr
            .lines()
            .skip_while(|line| !line.starts_with(list))
            .nth(1)
            .unwrap_or_else(|| panic!("no list of {list}:\n{stderr}"));
        let most = format!("spend > {function}");
        assert!(first.ends_with(&most), "{list} begins with {first}");
        assert!(stderr.contains(" > does_a_little"), "{stderr}");
    }
    // What another program read is the reading of the path that started it.
    let child = stderr
        .lines()
        .find(|line| line.ends_with(" [a child it started]"));
    let child = child.unwrap_or_else(|| panic!("no child's reading:\n{stderr}"));
    let read: f64 = child
        .split_whitespace()
        .nth(1)
        .and_then(|read| read.parse().ok())
        .expect("megabytes");
    assert!(
        child.contains(" MB  main > spend [") && (3.0..3.1).contains(&read),
        "{child}"
    );
}

/// A small command's memory is its own, and not the larger program's that started it.
#[test]
fn a_small_commands_memory_is_its_own() {
    let scene = Scene::new("nothing");
    let dir = scene.text("");
    let measured = ["command", "--runs", &dir, "--binary", &scene.work, "--"];
    let (stdout, _) = answered(&[&measured[..], &["nothing", &dir]].concat());
    let (got, own) = (record(&stdout).peak_rss_bytes, scene.first("peak") as u64);
    // What is over the command's own is the library pages its last steps bring in, and the 32
    // pages by which the kernel's counts of file and of anonymous memory may each lag: a bound
    // on this command, whatever the size of the program that measures it.
    near(got, own, 256 * 1024, "peak_rss_bytes");
}

/// A command that fails is reported as failed in its own words; one whose state is not put back
/// between its two executions is refused, and measured once a script puts it back.
#[test]
fn a_failure_is_reported_and_state_is_put_back() {
    let scene = Scene::new("fail");
    let dir = scene.text("");
    let over = ["command", "--runs", &dir, "--binary"];

    let failed = host_history(&[&over[..], &[&scene.work, "--", "fail"]].concat());
    let (stdout, stderr) = said(&failed);
    assert_eq!(failed.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("failed with 3: work: it was asked to fail"));
    assert_eq!(record(&stdout).exit_status, 3);

    let made = scene.text("made");
    let once = host_history(&[&over[..], &["/bin/mkdir", "--", &made]].concat());
    let (stdout, stderr) = said(&once);
    assert_eq!(once.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("ACTION: give --before"), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");

    let put_back = format!("rm -rf {made}");
    let (stdout, _) = answered(
        &[
            &over[..],
            &["/bin/mkdir", "--before", &put_back, "--", &made],
        ]
        .concat(),
    );
    assert_eq!(record(&stdout).exit_status, 0);

    let refused = host_history(&["command", "--", "runs"]);
    let (_, stderr) = said(&refused);
    assert_eq!(refused.status.code(), Some(2), "{stderr}");
}

/// A command is run with the variable, the input and the watched directory it was given.
#[test]
fn a_command_is_run_as_it_was_asked_to_be() {
    let scene = Scene::new("asked");
    let dir = scene.text("");
    let (runs, beside) = (scene.text("runs"), scene.text("beside"));
    for made in [&runs, &beside] {
        std::fs::create_dir(made).expect("a directory");
    }
    std::fs::write(Path::new(&beside).join("sourced"), "HAD=yes\n").expect("a file");
    std::fs::write(scene.dir.join("input"), "given").expect("an input");
    let script = format!(
        r#". {beside}/sourced; read -r line; [ "$line $HAD $WANTED $ONEPIPELINE_RUNS_DIR" = "given yes set {runs}" ]"#
    );
    let over = ["command", "--runs", &runs, "--binary", "sh"];
    let more = ["--env", "WANTED=set", "--watch", &beside, "--stdin"];
    let input = scene.text("input");
    let (stdout, _) = answered(&[&over[..], &more, &[&input, "--", "-c", &script]].concat());
    let got = record(&stdout);
    assert_eq!((got.exit_status, got.opens), (0, 1), "{got:?}");
    assert!(got.command.starts_with("-c . PATH; read -r line;"));
    assert!(!got.command.contains(&dir), "{}", got.command);

    std::fs::write(scene.dir.join("launcher"), "#!/bin/sh\n").expect("a script");
    let launcher = scene.text("launcher");
    for (asked, reason) in [
        (
            vec!["command", "--runs", &runs, "--binary", &launcher, "--", "x"],
            "name the program itself",
        ),
        (
            vec!["command", "--host", &runs, "--", "runs"],
            "generate the host first",
        ),
        (vec!["generate", &dir], "must be empty"),
        (
            vec!["generate", &runs, "--scale", "1", "--undecided", "4"],
            "4 undecided branches: a host of",
        ),
    ] {
        let refused = host_history(&asked);
        let (stdout, stderr) = said(&refused);
        assert_eq!(refused.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(reason) && stdout.is_empty(), "{stderr}");
    }
}

fn generate(root: &str, more: &[&str]) -> Value {
    let (stdout, _) = answered(&[&["generate", root, "--scale", "1"], more].concat());
    serde_json::from_str(&stdout).expect("what the host holds")
}

/// A window of a driver holds what the driver did inside it, and nothing from before it.
#[test]
fn a_window_holds_what_a_driver_did_inside_it() {
    let scene = Scene::new("window");
    let root = scene.text("host");
    generate(&root, &["--human-items", "0"]);
    scene.file("known", 6_000_000);
    let run = Path::new(&root).join("runs/synthetic-idle");
    let launch = run.join("launch.json");
    let launch_bytes = std::fs::metadata(&launch).expect("a launch record").len();
    // As the driver starts it reads its journal and its launch record, and works for half a
    // second. Cued, it reads the known file twice and the launch record again, and works as long.
    let before = format!("cp {} {}", scene.text("known"), run.join("known").display());
    let (stdout, _) = answered(&[
        "driver",
        "--host",
        &root,
        "--binary",
        &scene.work,
        "--attached",
        "--settle",
        "1",
        "--seconds",
        "2",
        "--before",
        &before,
        "--during",
        r#"touch "$ONEPIPELINE_RUNS_DIR/$HOST_HISTORY_RUN/cue""#,
    ]);
    let got = record(&stdout);
    assert_eq!(got.command, "adopt @idle, 2 s from 1 s");
    near(
        got.read_bytes,
        12_000_000 + launch_bytes,
        4_096,
        "read_bytes",
    );
    assert_eq!((got.opens, got.repeat_opens, got.processes), (3, 2, 0));
    assert!(
        (0.45..=0.6).contains(&got.cpu_seconds),
        "cpu_seconds: {}",
        got.cpu_seconds
    );
    assert!(
        (2.0..2.5).contains(&got.wall_seconds),
        "wall_seconds: {}",
        got.wall_seconds
    );
    assert_eq!(running(&scene.work), 0, "the driver outlived the recipe");

    // One that ends before its window does is a failure, with no record of it.
    let ended = host_history(&["driver", "--host", &root, "--binary", "/bin/true"]);
    let (stdout, stderr) = said(&ended);
    assert_eq!(ended.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("the driver ended before its window did"));
    assert!(stdout.is_empty(), "{stdout}");
}

/// The engine's own driver is measured the same way: answering an amendment inside its window, it
/// reads the run's command queue, and the call paths it reads by are named.
#[test]
fn a_window_of_the_engines_own_driver_holds_the_queue_it_read() {
    const AMENDMENT: usize = 1_000_000;
    let scene = Scene::new("driver");
    let root = scene.text("host");
    generate(&root, &["--human-items", "0"]);
    let task = "known words ".repeat(AMENDMENT / 12);
    let text = format!("## What\n{task}\n\n## Acceptance criteria\n- It is done.");
    let amend = json!({"version": 4, "author": "planner", "commands": [
        {"op": "amend", "id": "t23-synthesized-workload-node", "text": text}]});
    std::fs::write(scene.dir.join("amend.json"), amend.to_string()).expect("an envelope");
    let during = format!(
        r#""$HOST_HISTORY_BINARY" reply "$HOST_HISTORY_RUN" < {}"#,
        scene.text("amend.json")
    );
    let (stdout, stderr) = answered(&[
        "driver",
        "--host",
        &root,
        "--settle",
        "1",
        "--seconds",
        "3",
        "--during",
        &during,
        "--attribute",
    ]);
    let got = record(&stdout);
    assert!(got.read_bytes >= AMENDMENT as u64, "{got:?}");
    assert!(got.opens > 0 && got.repeat_opens <= got.opens, "{got:?}");
    assert!(
        got.cpu_seconds > 0.0 && got.cpu_seconds < got.wall_seconds,
        "{got:?}"
    );
    let reads = stderr.split("memory held").next().expect("the reads");
    assert!(
        reads.contains("onemessagebus::queue::RawQueue::"),
        "{stderr}"
    );
    let left = Path::new(&root).join("project");
    let drivers = std::fs::read_dir("/proc").expect("/proc").filter(|entry| {
        let process = entry.as_ref().expect("a process").path();
        let arguments = std::fs::read(process.join("cmdline")).unwrap_or_default();
        let environment = std::fs::read(process.join("environ")).unwrap_or_default();
        String::from_utf8_lossy(&arguments).contains("drive-run")
            && String::from_utf8_lossy(&environment).contains(&*left.to_string_lossy())
    });
    assert_eq!(drivers.count(), 0, "the driver outlived the recipe");
}

/// How many processes of `program` this host is running.
fn running(program: &str) -> usize {
    let processes = std::fs::read_dir("/proc").expect("/proc");
    processes
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path().join("exe")).ok())
        .filter(|exe| exe == Path::new(program))
        .count()
}

/// The numbers before `after` on the lines of `text` that hold `holding`.
fn numbers(text: &str, holding: &str, after: &str) -> Vec<u64> {
    text.lines()
        .filter(|line| line.contains(holding))
        .filter_map(|line| {
            line.split(after)
                .next()?
                .rsplit([' ', '('])
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

fn over(host: &str, arguments: &[&str]) -> (String, String) {
    answered(&[&["exec", "--host", host, "--"], arguments].concat())
}

/// The real commands accept the synthetic host, and each thing that had hidden a cost is there
/// in the number asked for, in the command that shows it.
#[test]
fn the_real_commands_accept_the_synthetic_host() {
    let scene = Scene::new("accepted");
    let host = scene.text("host");
    let asked = [
        "--undecided",
        "46",
        "--queued-notes",
        "31",
        "--unrelated",
        "2",
    ];
    let held = generate(&host, &asked);
    assert_eq!(held["shape"]["human_items"], 105);

    let (listed, skipped) = over(&host, &["runs"]);
    let rows: BTreeMap<&str, &str> = listed
        .lines()
        .filter_map(|line| line.strip_prefix("* ")?.split_once(' '))
        .collect();
    let kept: Vec<String> = std::fs::read_dir(Path::new(&host).join("runs"))
        .expect("the runs")
        .map(|entry| {
            entry
                .expect("a run")
                .file_name()
                .into_string()
                .expect("a name")
        })
        .filter(|name| name.starts_with("synthetic-"))
        .collect();
    // Twice the 36 settled runs, and the three live and one idle.
    assert_eq!(held["shape"]["runs"], 40);
    assert_eq!(kept.len(), 2 * 36 + 4);
    for run in &kept {
        assert!(
            rows.contains_key(run.as_str()),
            "{run} is not in:\n{listed}"
        );
    }
    assert!(!skipped.contains("skipped"), "{skipped}");
    let (stdout, _) = answered(&["command", "--host", &host, "--", "runs"]);
    let spans = record(&stdout).spans;
    assert_eq!(spans.get("verb"), Some(&json!("runs")), "{spans:?}");

    // The undecided branches, each held by one settled run and spread over many.
    let owing: Vec<u64> = rows
        .iter()
        .filter(|(run, _)| run.starts_with("synthetic-run-"))
        .flat_map(|(_, row)| {
            assert!(row.contains("SETTLED"), "{row}");
            numbers(row, "not landed", " not landed")
        })
        .collect();
    assert_eq!(owing.iter().sum::<u64>(), 46, "{listed}");
    assert!(owing.len() >= 23, "spread over {} runs", owing.len());

    // The notes answered `queued`, in the largest settled run's queue of several megabytes.
    let (settled, _) = over(&host, &["status", "@large"]);
    assert!(settled.contains("SETTLED"), "{settled}");
    let earlier = numbers(&settled, "earlier note(s) answered queued", " earlier");
    let shown = settled.matches("answered queued — note-delivered").count() as u64;
    assert_eq!(earlier.iter().sum::<u64>() + shown, 31, "{settled}");
    let (live, _) = over(&host, &["status", "@live"]);
    assert!(live.contains("is alive"), "{live}");

    let (items, _) = over(&host, &["human-items", "report"]);
    assert!(items.contains("Human items: 105 listed"), "{items}");

    // Five settled sessions, each recorded after its node's dispatch, and none landed.
    let (results, _) = over(&host, &["results", "@idle"]);
    assert_eq!(results.matches("NOT landed").count(), 5, "{results}");
    let (events, _) = over(&host, &["monitor", "--all", "@idle"]);
    let mut dispatched = false;
    let mut after = 0;
    for event in events.lines() {
        if event.contains(" session-opened") {
            assert!(dispatched, "a session before its node's dispatch: {event}");
            (dispatched, after) = (false, after + 1);
        } else if event.contains(" node-dispatched") {
            dispatched = true;
        }
    }
    assert_eq!(after, 5, "{events}");

    a_driver_adopts_sweeps_and_is_stopped(&host);
}

/// A driver of the idle run, over a board that refuses its writes: the schedule's sweep is under
/// way and then done, the refusal is raised, and `stop` ends it.
fn a_driver_adopts_sweeps_and_is_stopped(host: &str) {
    let adopting = ["exec", "--host", host, "--routed", "--board-refuses"];
    let mut driver = recipe(
        "host-history",
        &[&adopting[..], &["--", "adopt", "@idle"]].concat(),
    );
    // In a group of its own, which is what `Ended` ends: the recipe's program is under `just`.
    let driver = driver.stdout(Stdio::null()).stderr(Stdio::null());
    let driver = driver.process_group(0).spawn();
    let mut driver = Ended(driver.expect("just starts"));
    let sweep = Path::new(host).join("runs/synthetic-idle/maintenance.json");
    until("the scheduled sweep begins", || sweep.exists());
    until("the scheduled sweep ends", || !sweep.exists());
    let (status, _) = over(host, &["status", "@idle"]);
    assert!(status.contains("driver: live, adopted"), "{status}");
    let (surfaced, _) = over(host, &["next", "@idle"]);
    assert!(
        surfaced.contains("did not take this run's projection"),
        "{surfaced}"
    );
    over(host, &["stop", "@idle"]);
    until("the driver ends", || {
        driver.0.try_wait().expect("the driver").is_some()
    });
    let (status, _) = over(host, &["status", "@idle"]);
    assert!(status.contains("ENDED stopped"), "{status}");
}

/// A process, and the group it leads if it leads one, killed if the journey ends before it does.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // SAFETY: the signal goes to the group of this test's own unreaped child, if any.
            unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(what: &str, mut met: impl FnMut() -> bool) {
    let began = Instant::now();
    while !met() {
        assert!(began.elapsed() < Duration::from_secs(120), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The loopback GitHub, started as the journeys that use it start it.
struct Loopback {
    child: Ended,
    at: String,
}

impl Loopback {
    fn start(dir: &Path, set: &[(&str, &str)]) -> Self {
        std::fs::create_dir_all(dir).expect("a directory");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/e2e/github_loopback.py");
        let child = Command::new("python3")
            .arg(source)
            .arg(dir)
            .envs(set.iter().copied())
            .stdout(Stdio::null())
            .spawn();
        let child = Ended(child.expect("python3 starts"));
        let endpoint = dir.join("endpoint");
        until("the loopback says where it answers", || endpoint.exists());
        let at = std::fs::read_to_string(endpoint).expect("an address");
        let at = at.strip_prefix("http://").expect("an address").to_owned();
        Self { child, at }
    }

    /// One request's answer, and how long it took.
    fn ask(&self, request: &str) -> (String, f64) {
        let began = Instant::now();
        let mut stream = TcpStream::connect(&self.at).expect("the loopback answers");
        stream.write_all(request.as_bytes()).expect("a request");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("an answer");
        let (_, body) = answer.split_once("\r\n\r\n").expect("a body");
        (body.to_owned(), began.elapsed().as_secs_f64())
    }

    fn read_issue(&self) -> (String, f64) {
        let body = json!({"query": "query($id: ID!) { node(id: $id) { id } }",
            "variables": {"id": "work"}})
        .to_string();
        let length = body.len();
        self.ask(&format!(
            "POST /graphql HTTP/1.0\r\nContent-Length: {length}\r\n\r\n{body}"
        ))
    }
}

/// With a delay the loopback GitHub holds each answer that long, side by side, and logs when each
/// request came and was answered. With neither set it answers the same and keeps no log.
#[test]
fn the_loopback_holds_and_logs_only_when_asked_to() {
    let scene = Scene::new("loopback");
    let log = scene.text("requests");
    let plain = Loopback::start(&scene.dir.join("plain"), &[]);
    let (expected, quick) = plain.read_issue();
    assert!(expected.contains("\"data\""), "{expected}");
    assert!(quick < 0.4, "an answer nothing holds took {quick} s");
    assert_eq!(
        std::fs::read_dir(scene.dir.join("plain"))
            .expect("it")
            .count(),
        1
    );

    let held = Loopback::start(
        &scene.dir.join("held"),
        &[
            ("GITHUB_LOOPBACK_DELAY_SECONDS", "0.5"),
            ("GITHUB_LOOPBACK_REQUEST_LOG", &log),
        ],
    );
    let began = Instant::now();
    let answers = std::thread::scope(|scope| {
        let asked: Vec<_> = (0..3).map(|_| scope.spawn(|| held.read_issue())).collect();
        let answers = asked.into_iter().map(|one| one.join().expect("an answer"));
        answers.collect::<Vec<_>>()
    });
    assert!(
        began.elapsed().as_secs_f64() < 1.5,
        "held one after another"
    );
    for (answer, took) in answers {
        assert_eq!(answer, expected);
        assert!(took >= 0.5, "held {took} s");
    }
    // A journey's own control is neither held nor logged.
    let (_, control) = held.ask("GET /state HTTP/1.0\r\n\r\n");
    assert!(control < 0.4, "a control was held {control} s");

    let lines = || std::fs::read_to_string(&log).unwrap_or_default();
    until("each answer is logged", || lines().lines().count() == 6);
    let mut requests: BTreeMap<u64, (f64, f64)> = BTreeMap::new();
    for line in lines().lines() {
        let entry: Value = serde_json::from_str(line).expect("a JSON line");
        let number = entry["request"].as_u64().expect("a number");
        let times = requests.entry(number).or_default();
        if let Some(arrived) = entry["arrived"].as_f64() {
            assert_eq!(
                (&entry["method"], &entry["path"]),
                (&json!("POST"), &json!("/graphql"))
            );
            times.0 = arrived;
        } else {
            times.1 = entry["ended"].as_f64().expect("an end");
        }
    }
    assert_eq!(requests.len(), 3);
    for (arrived, ended) in requests.values() {
        assert!(*arrived > 0.0 && ended - arrived >= 0.5, "{requests:?}");
    }
    drop((plain.child, held.child));
}

/// `2026-10-01T00:00:00Z` and `seconds` after it.
fn at(seconds: u64) -> String {
    format!(
        "2026-10-01T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// A Claude transcript, one record after another on a clock of its own. Whatever it holds that
/// no report may print says `private`.
#[derive(Default)]
struct Transcript {
    records: Vec<String>,
    clock: u64,
    calls: usize,
}

impl Transcript {
    fn put(&mut self, role: &str, content: Value, more: Value) {
        let mut record = json!({
            "type": role, "uuid": format!("private-{}", self.records.len()),
            "timestamp": at(self.clock), "cwd": "/home/private-person/private-repository",
            "message": {"role": role, "content": content},
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            record[name] = value.clone();
        }
        self.records.push(record.to_string());
    }

    /// A model's second, and then its call of `tool`, answered `took` seconds later.
    fn call(&mut self, tool: &str, input: Value, took: u64, more: Value) -> String {
        let id = format!("private-call-{}", self.calls);
        self.calls += 1;
        self.clock += 1;
        let asked = json!([{"type": "tool_use", "id": id, "name": tool, "input": input}]);
        self.put("assistant", asked, json!({}));
        self.clock += took;
        let answer = json!([{"type": "tool_result", "tool_use_id": id, "content": "private"}]);
        self.put("user", answer, more);
        id
    }

    fn shell(&mut self, script: &str, took: u64) {
        self.call("Bash", json!({"command": script}), took, json!({}));
    }

    /// A command sent to the background in a second and ended `later` after that.
    fn background(&mut self, script: &str, later: u64, as_text: bool) {
        let sent = json!({"toolUseResult": {"backgroundTaskId": "private-task"}});
        let id = self.call("Bash", json!({"command": script}), 1, sent);
        self.clock += later;
        let notice = format!(
            "<task-notification>\n<tool-use-id>{id}</tool-use-id>\n<status>completed</status>\n</task-notification>"
        );
        let content = if as_text {
            json!([{"type": "text", "text": notice}])
        } else {
            json!(notice)
        };
        self.put("user", content, json!({}));
    }
}

/// One run's journal. Each kind is one its producer writes, and the engine's payloads and a turn's
/// start are held to the shape their producers publish; onevcs publishes none for its own.
struct Journal {
    records: Vec<String>,
    pipeline: BTreeMap<String, Value>,
}

impl Journal {
    fn new() -> Self {
        let bundle = concat!(env!("CARGO_MANIFEST_DIR"), "/schemas/events.json");
        let bundle = std::fs::read_to_string(bundle).expect("the engine's event schemas");
        let bundle: Value = serde_json::from_str(&bundle).expect("JSON");
        let schemas = bundle["schemas"].as_array().expect("schemas");
        let pipeline = schemas.iter().filter_map(|entry| {
            let id = entry["id"].as_str()?.strip_prefix("agent.pipeline.")?;
            Some((id.split('@').next()?.to_owned(), entry["schema"].clone()))
        });
        Self {
            records: Vec::new(),
            pipeline: pipeline.collect(),
        }
    }

    fn put(&mut self, source: &str, clock: u64, node: &str, kind: &str, payload: Value) {
        match source {
            "pipeline" => {
                let schema = self.pipeline.get(kind).expect("a kind the engine writes");
                if let Err(refused) = jsonschema::validate(schema, &payload) {
                    panic!("{kind} is not as the engine writes it: {refused}");
                }
            }
            "vcs" => {
                serde_json::from_value::<onevcs::EventKind>(json!(kind)).expect("onevcs's kind");
            }
            _ => match kind {
                "turn-started" => {
                    serde_json::from_value::<oneagentgraph::event::TurnStarted>(payload.clone())
                        .expect("a turn's start, as oneagentgraph writes it");
                }
                _ => {
                    serde_json::from_value::<oneagentgraph::event::EventKind>(json!(kind))
                        .expect("oneagentgraph's kind");
                }
            },
        }
        self.records.push(
            json!({"v": 2, "ts": at(clock), "stream": "private", "seq": self.records.len(),
                "source": source, "kind": kind, "payload": payload, "artifacts": [],
                "labels": {"run_id": "private-run", "node": node, "member": "worker"}})
            .to_string(),
        );
    }
}

/// The past-time analysis gives each command, wait, model turn and unresolved call the time its
/// timestamps say, under the caller's names alone.
#[test]
fn past_time_is_what_the_timestamps_say() {
    let scene = Scene::new("past");
    let names = json!({
        "commands": {"listing": ["just runs", "onepipeline runs"], "checking": ["just check-plan"]},
        "waits": {"watching": ["just watch"]}, "models": {"reviewing": ["just review-plan"]},
        "checks": {"gating": ["just gate"]}, "sleeps": ["sleep"],
        "ignored": ["cd", "tail", "echo", "cat"], "wrappers": {"timeout": 1},
    });
    std::fs::write(scene.dir.join("names.json"), names.to_string()).expect("names");

    let mut told = Transcript::default();
    told.put("user", json!("a private prompt"), json!({}));
    for (script, took) in [
        ("just runs", 10),
        (
            "cd /home/private-person && timeout 60 onepipeline runs --json private-run | tail -3",
            20,
        ),
        ("just check-plan private-plan", 7),
        // What a quoted string substitutes runs; what one only says, or a document holds, does not.
        ("echo \"$(just runs)\"", 6),
        ("cat <<'END'\njust watch private-run\nEND\njust runs", 9),
        ("echo 'just gate'", 5),
        // A literal sleep its text proves is a wait, and the rest is the command's.
        ("just runs; sleep 5", 35),
        ("sleep 1m", 60),
        ("just watch private-run", 100),
        ("just gate; just watch private-run", 70),
        ("just review-plan private-plan", 40),
        ("just gate", 50),
        ("private-program --flag", 3),
        // No timestamp parts these: that a sleep ran at all is up to the command before it.
        ("just runs && sleep 5", 15),
        ("just runs && just check-plan", 200),
        ("while true; do just runs; sleep 5; done", 300),
        ("just runs; just watch private-run", 400),
    ] {
        told.shell(script, took);
    }
    let other_tools = at(told.clock);
    told.call("Agent", json!({"prompt": "private"}), 15, json!({}));
    told.call("AskUserQuestion", json!({}), 8, json!({}));
    told.call("Read", json!({"file_path": "private"}), 2, json!({}));
    told.background("just check-plan", 24, false);
    told.background("just runs", 11, true);
    told.clock += 30;
    told.put("user", json!("another private prompt"), json!({}));
    let last_answer = at(told.clock);
    told.clock += 2;
    let answer = json!([{"type": "text", "text": "private"}]);
    told.put("assistant", answer, json!({}));
    let transcripts = scene.dir.join("transcripts/private-project");
    std::fs::create_dir_all(&transcripts).expect("a directory");
    // A resumed session's transcript repeats the one it resumed.
    for name in ["first.jsonl", "resumed.jsonl"] {
        let text = told.records.join("\n") + "\nnot a record\n";
        std::fs::write(transcripts.join(name), text).expect("a transcript");
    }

    // One that is gone by the time it is read.
    let gone = scene.text("private-and-gone");
    std::os::unix::fs::symlink(gone, transcripts.join("gone.jsonl")).expect("a link");

    let mut ran = Journal::new();
    let held = json!({"reasons": [{"kind": "private"}]});
    let settled = || json!({"status": "done"});
    let turn = |from: u64| json!({"turn": 1, "role": "assistant", "instruction": "private", "started_at": at(from)});
    let command = json!({"command": ["just", "check-plan", "private-plan"], "log": "/private"});
    let ended = json!({"ending": "exited", "exit_code": 0, "duration_ms": 8_000});
    for (source, clock, kind, payload) in [
        ("pipeline", 0, "node-ready", json!({})),
        ("pipeline", 4, "node-dispatched", json!({"attempt": 1})),
        ("vcs", 10, "session-opened", json!({"branch": "private"})),
        ("vcs", 10, "lock-wait", json!({"elapsed": 2.5})),
        ("agentgraph", 20, "turn-started", turn(18)),
        ("agentgraph", 95, "turn-completed", json!({})),
        ("pipeline", 95, "command-started", command),
        ("pipeline", 104, "command-exited", ended),
        ("pipeline", 110, "node-held", held),
        ("pipeline", 140, "node-unheld", json!({"released": []})),
        ("vcs", 200, "gate-run", json!({"seconds": 45})),
        ("pipeline", 210, "node-settled", settled()),
    ] {
        ran.put(source, clock, "private-node", kind, payload);
    }
    for (source, clock, kind, payload) in [
        ("vcs", 310, "push", json!({})),
        ("vcs", 312, "change-opened", json!({"url": "private"})),
        ("vcs", 313, "change-drafted", json!({})),
        ("vcs", 318, "change-described", json!({})),
        ("vcs", 320, "session-closed", json!({})),
        ("pipeline", 321, "node-settled", settled()),
        ("agentgraph", 330, "graph-settled", json!({})),
        ("agentgraph", 333, "graph-started", json!({})),
        // A model's turn since leaves no step to the engine.
        ("vcs", 340, "push", json!({})),
        ("agentgraph", 341, "turn-started", turn(341)),
        ("agentgraph", 351, "turn-completed", json!({})),
        ("vcs", 352, "change-opened", json!({})),
        ("vcs", 400, "release-probed", json!({"elapsed_ms": 1_500})),
        (
            "vcs",
            401,
            "worktree-provisioned",
            json!({"duration_ms": 2_500}),
        ),
        (
            "pipeline",
            420,
            "pool-maintenance",
            json!({"started_at": at(408), "identities": []}),
        ),
        (
            "pipeline",
            424,
            "driver-exited",
            json!({"pid": 1, "settlement": "complete"}),
        ),
    ] {
        ran.put(source, clock, "private-other", kind, payload);
    }
    // A node whose command the names call nothing worth ranking.
    let command = json!({"command": ["sleep", "9"], "log": "/private"});
    ran.put("pipeline", 425, "private-third", "command-started", command);
    let ended = json!({"ending": "exited", "duration_ms": 9_000});
    ran.put("pipeline", 434, "private-third", "command-exited", ended);
    ran.records.push("not a record".into());
    let run = scene.dir.join("runs/private-run");
    std::fs::create_dir_all(&run).expect("a run");
    std::fs::write(run.join("events.jsonl"), ran.records.join("\n")).expect("a journal");

    let (names, transcripts, runs) = (
        scene.text("names.json"),
        scene.text("transcripts"),
        scene.text("runs"),
    );
    let past = |more: &[&str]| {
        let asked = ["--names", &names, "--transcripts", &transcripts];
        let output = recipe("host-past", &[&asked[..], more].concat()).output();
        let output = output.expect("just starts");
        (output.status.code(), said(&output))
    };
    let (_, (printed, stderr)) = past(&["--runs", &runs, "--json"]);
    let found: Value = serde_json::from_str(&printed).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    let holds = |value: &Value, count: u64, seconds: f64| {
        let got = (value["count"].as_u64(), value["seconds"].as_f64());
        assert_eq!(got, (Some(count), Some(seconds)), "{found:#}");
    };

    let told = &found["transcripts"];
    let listing = 10.0 + 20.0 + 6.0 + 9.0 + 30.0 + 12.0;
    holds(&told["command"]["listing"], 6, listing);
    holds(&told["command"]["checking"], 2, 7.0 + 25.0);
    holds(&told["waited"]["wait"], 4, 5.0 + 60.0 + 100.0 + 70.0);
    // The model's second before each of 22 calls, its last answer, and the command that waits
    // for one.
    holds(&told["waited"]["model"], 24, 22.0 + 2.0 + 40.0);
    holds(&told["waited"]["check"], 1, 50.0);
    holds(&told["waited"]["other"], 1, 3.0);
    holds(&told["waited"]["ignored"], 1, 5.0);
    holds(&told["waited"]["agent"], 1, 15.0);
    holds(&told["waited"]["tool"], 1, 2.0);
    // Asked a question, and then silent until each background command ended and a prompt came.
    holds(&told["waited"]["person"], 4, 8.0 + 24.0 + 11.0 + 30.0);
    holds(&told["unresolved"], 4, 915.0);
    holds(&told["unresolved"]["named"]["listing"], 4, 915.0);
    holds(&told["unresolved"]["named"]["checking"], 1, 200.0);
    assert_eq!(told["read"]["unreadable files"], 1);
    // In each of the two transcripts.
    assert_eq!(told["read"]["unreadable records"], 2);

    let told = &found["runs"];
    holds(&told["command"]["checking"], 1, 8.0);
    for (step, seconds) in [
        ("a ready node to its dispatch", 4.0),
        ("a dispatch to its session", 6.0),
        ("a push to its change request", 2.0),
        ("a draft to its description", 5.0),
        ("a closed session to its node's settlement", 1.0),
        ("one graph's end to the next one's start", 3.0),
        ("the last settlement to the driver's end", 103.0),
        ("waiting for a lock", 2.5),
        ("asking whether a release is out", 1.5),
        ("a worktree's own provisioning", 2.5),
        ("a maintenance sweep", 12.0),
    ] {
        holds(&told["engine"][step], 1, seconds);
    }
    holds(&told["waited"]["model"], 2, 77.0 + 10.0);
    holds(&told["waited"]["held"], 1, 30.0);
    holds(&told["waited"]["other"], 1, 9.0);
    holds(&told["waited"]["check"], 1, 45.0);
    assert_eq!(told["read"]["unreadable records"], 1);

    let (status, (report, stderr)) = past(&["--runs", &runs]);
    assert_eq!(status, Some(0), "{stderr}");
    assert!(report.contains("listing") && report.contains("Unresolved: 4 calls of 915.0 s"));
    for text in [&printed, &report] {
        assert!(!text.contains("private"), "{text}");
    }

    // What began outside the period asked about is in neither end of it.
    let period = ["--since", &other_tools, "--until", &last_answer, "--json"];
    let (_, (printed, stderr)) = past(&period);
    let within: Value = serde_json::from_str(&printed).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    let told = &within["transcripts"];
    assert_eq!(told["command"]["listing"]["seconds"], 12.0, "{within:#}");
    assert_eq!(told["waited"]["model"]["seconds"], 5.0, "{within:#}");
    assert_eq!(told["unresolved"]["count"], 0, "{within:#}");

    std::fs::write(&names, r#"{"command": {}}"#).expect("names");
    let (status, (stdout, stderr)) = past(&[]);
    assert_eq!(status, Some(2), "{stderr}");
    assert!(stderr.contains("and nothing else") && stdout.is_empty());
}
