//! Profiling tooling shared by the spikes on this host's command speed. A command, not a
//! test: `just host-history <verb>` builds and runs it.
//!
//!   generate ROOT [--scale PERCENT] [--unrelated TIMES]
//!   run ROOT [--binary PATH] [--repeat N] [--host-delay MS] [--stdin FILE] [--each SCRIPT] -- ARGS...
//!   here [--binary PATH] [--repeat N] -- ARGS...       the same, over this host's own state, read only
//!   driver ROOT [--binary PATH] [--seconds N] [--settle N] [--repeat N] [--attached] [--store-refuses] [--host-delay MS]
//!   drivers [--seconds N]                              this host's running drivers, from /proc
//!
//!   journey ROOT [--scale PERCENT] [--binary PATH]     one driver's life at one size, ROOT empty: generated, adopted, swept, settled
//!   relay RUN [--times N] [--attribute]                 a driver's minutely read of one of this host's runs' settled sessions, read only
//!   arenas ROOT [--threads N] [--rounds N] [--arenas N] [--trim]  what landing reads on short-lived threads leave held
//!
//! `--tree` counts what every process under the command did, for a recipe.
//! `--cold DIR` drops the pages of every file under DIR ahead of each execution.
//! `--env NAME=VALUE`, as often as wanted, sets a variable of the measured program, and
//! `--attribute` runs it once more under `attribute.c` and prints which call paths read its
//! bytes and hold its memory, which needs a `--binary` that kept its symbols.
//!
//! `run`, `here` and `driver` print one JSON record a line on stdout and, on stderr, the
//! kinds of file opened, the programs started and the load.

#![cfg(target_os = "linux")]

#[path = "../journal_workload/generate.rs"]
#[allow(dead_code)]
mod generate;
mod history;
mod host;
mod profile;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

struct Args {
    words: Vec<String>,
    after: Vec<String>,
}

impl Args {
    fn option(&self, name: &str) -> Option<String> {
        self.words.iter().position(|word| word == name).map(|at| self.words.get(at + 1).unwrap_or_else(|| panic!("{name} takes a value")).clone())
    }
    fn env(&self) -> Vec<(String, String)> {
        self.words.windows(2).filter(|pair| pair[0] == "--env").map(|pair| pair[1].split_once('=').expect("--env takes NAME=VALUE")).map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
    }
    fn number(&self, name: &str, otherwise: usize) -> usize {
        self.option(name).map_or(otherwise, |value| value.parse().unwrap_or_else(|_| panic!("{name} takes a whole number")))
    }
    fn binary(&self) -> PathBuf {
        let name = self.option("--binary").unwrap_or_else(|| "onepipeline".into());
        let found = if name.contains('/') { PathBuf::from(&name) } else {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join(&name)).find(|path| path.is_file()).unwrap_or_else(|| panic!("no {name} on PATH"))
        };
        native(&std::fs::canonicalize(&found).unwrap_or_else(|e| panic!("{}: {e}", found.display())))
    }
}

/// The program a launcher script starts, so what is measured is the program: npm installs
/// a small script beside a package per platform that holds the binary.
fn native(path: &Path) -> PathBuf {
    if std::fs::read(path).is_ok_and(|bytes| bytes.starts_with(b"\x7fELF")) {
        return path.to_owned();
    }
    let modules = path.ancestors().find(|dir| dir.ends_with("node_modules")).unwrap_or_else(|| panic!("{} is a script outside node_modules; name the program itself", path.display()));
    let name = path.file_stem().expect("a name").to_string_lossy().into_owned();
    std::fs::read_dir(modules)
        .expect("node_modules")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|dir| dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{name}-cli-linux"))))
        .map(|dir| dir.join("bin").join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no platform package of {name} beside {}", path.display()))
}

/// `attribute.c` built beside this program, and what a command needs to run under it.
struct Attribution {
    dir: PathBuf,
    binary: PathBuf,
    env: Vec<(String, String)>,
}

impl Attribution {
    fn over(binary: &Path, scratch: &Path) -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/host_history/attribute.c");
        let library = scratch.join("attribute.so");
        let dir = scratch.join("attributed");
        std::fs::create_dir_all(&dir).expect("a directory");
        assert!(Command::new("cc").args(["-O2", "-shared", "-fPIC", "-o"]).arg(&library).arg(&source).args(["-ldl", "-lpthread"]).status().expect("cc").success(), "attribute.c did not build");
        let binary = std::fs::canonicalize(binary).expect("the program");
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let env = vec![("LD_PRELOAD".into(), text(&library)), ("HOST_HISTORY_ATTRIBUTE".into(), text(&dir)), ("HOST_HISTORY_PROGRAM".into(), text(&binary))];
        Self { dir, binary, env }
    }
    fn say(&self) {
        let named = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/host_history/attribute.py");
        let said = Command::new("python3").arg(named).arg(&self.binary).arg(&self.dir).output().expect("python3");
        eprint!("{}{}", String::from_utf8_lossy(&said.stdout), String::from_utf8_lossy(&said.stderr));
    }
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg").unwrap_or_default().split_whitespace().next().unwrap_or("?").to_owned()
}

fn show(counts: &profile::Counts, status: Option<i32>) {
    let mut kinds: Vec<_> = counts.by_kind.iter().collect();
    kinds.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    eprintln!("  exit {status:?}, load {}, opened {:?}, started {:?}", load(), &kinds[..kinds.len().min(8)], counts.programs);
}

/// One of this host's own runs by what it is, so no record or command line names it:
/// `@large` its largest whose driver is gone, `@live` its largest a driver holds.
fn own(word: &str) -> String {
    let root = PathBuf::from(std::env::var_os("ONEPIPELINE_RUNS_DIR").expect("ONEPIPELINE_RUNS_DIR"));
    let mut runs: Vec<(u64, bool, String)> = std::fs::read_dir(&root).expect("the runs root").filter_map(|entry| {
        let dir = entry.ok()?.path();
        let launch: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("launch.json")).ok()?).ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", launch["pid"])).unwrap_or_default();
        let started = stat.rsplit_once(") ").and_then(|(_, rest)| rest.split_whitespace().nth(19)).map(|at| format!("linux-proc-stat:{at}"));
        let live = started.is_some() && started.as_deref() == launch["started"].as_str();
        Some((std::fs::metadata(dir.join("events.jsonl")).ok()?.len(), live, dir.file_name()?.to_string_lossy().into_owned()))
    }).collect();
    runs.sort();
    let live = match word { "@large" => false, "@live" => true, _ => panic!("{word} names no run of this host") };
    runs.into_iter().rev().find(|(_, is, _)| *is == live).expect("such a run").2
}

/// The loopback GitHub, started for one measurement and gone when this is dropped.
struct Loopback {
    child: std::process::Child,
    env: Vec<(String, String)>,
    log: PathBuf,
}

impl Loopback {
    /// `delay` is in milliseconds, and holds each answer that long.
    fn start(scratch: &Path, delay: usize) -> Self {
        let dir = scratch.join("loopback");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let log = dir.join("requests");
        let child = Command::new("python3").arg(source.join("e2e/github_loopback.py")).arg(&dir)
            .env("GITHUB_LOOPBACK_DELAY_SECONDS", format!("{}", delay as f64 / 1000.0)).env("GITHUB_LOOPBACK_REQUEST_LOG", &log)
            .stdin(Stdio::null()).stderr(Stdio::null()).spawn().expect("the loopback starts");
        let endpoint = (0..200).find_map(|_| { std::thread::sleep(Duration::from_millis(25)); std::fs::read_to_string(dir.join("endpoint")).ok() }).expect("the loopback publishes its address");
        let env = vec![("ONEVCS_GH".into(), source.join("host_history/gh").to_string_lossy().into_owned()), ("HOST_HISTORY_ENDPOINT".into(), endpoint)];
        Self { child, env, log }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Sample every driver running on this host from `/proc` alone, once a second, and say how
/// its reads and processor time were spread: a mean hides a driver that works in bursts.
fn drivers(seconds: usize) {
    let running: Vec<u32> = std::fs::read_dir("/proc").expect("/proc").filter_map(|entry| {
        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let words: Vec<&[u8]> = line.split(|b| *b == 0).collect();
        (words.first()?.ends_with(b"/onepipeline") || words.first()? == b"onepipeline").then_some(())?;
        (words.get(1)? == b"drive-run").then_some(pid)
    }).collect();
    let look = |pid: u32| -> Option<(u64, u64)> {
        let io = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let read = io.lines().find_map(|line| line.strip_prefix("rchar: "))?.parse().ok()?;
        Some((read, stat.rsplit_once(") ")?.1.split_whitespace().skip(11).take(2).filter_map(|n| n.parse::<u64>().ok()).sum()))
    };
    let mut seen: Vec<Vec<(u64, u64)>> = vec![Vec::new(); running.len()];
    for _ in 0..=seconds {
        for (at, pid) in running.iter().enumerate() {
            seen[at].extend(look(*pid));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    for (at, pid) in running.iter().enumerate() {
        let steps: Vec<(u64, u64)> = seen[at].windows(2).map(|pair| (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1)).collect();
        let busy: Vec<&(u64, u64)> = steps.iter().filter(|step| step.0 > 1_000_000).collect();
        let peak = std::fs::read_to_string(format!("/proc/{pid}/status")).ok().and_then(|text| text.lines().find_map(|line| line.strip_prefix("VmHWM:")).map(|v| v.trim().to_owned()));
        println!("driver {at}: {} s sampled, {:.1} MB/s read, {:.1}% of a core, {} s in which it read over 1 MB, {:.1} MB/s in those, peak {}", steps.len(),
            steps.iter().map(|s| s.0).sum::<u64>() as f64 / 1e6 / steps.len().max(1) as f64, steps.iter().map(|s| s.1).sum::<u64>() as f64 / steps.len().max(1) as f64,
            busy.len(), busy.iter().map(|s| s.0).sum::<u64>() as f64 / 1e6 / busy.len().max(1) as f64, peak.unwrap_or_default());
    }
}

/// One driver's life over a host of one size, each part timed: what a budget's journey costs.
fn journey(args: &Args, scratch: &Path) {
    let began = std::time::Instant::now();
    let fake = std::env::current_exe().expect("this program").ancestors().nth(2).expect("a target directory").join("fake-claude");
    let host = host::write(Path::new(args.words.first().expect("a root")), &host::HostShape::full(args.number("--scale", 100), 1), &fake);
    let generated = began.elapsed().as_secs_f64();
    std::fs::create_dir_all(scratch).expect("a scratch directory");
    let (binary, loopback) = (args.binary(), Loopback::start(scratch, 0));
    let command = |words: &[&str]| {
        let mut command = host.command(&binary);
        command.args(words).envs(loopback.env.clone()).env("ONEPIPELINE_LOAD1", "0").envs(args.env());
        command
    };
    let run = host.root.join("runs").join(&host.idle);
    let reply = |commands: serde_json::Value| {
        let asked = std::time::Instant::now();
        let mut child = command(&["reply", &host.idle]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn().expect("a reply starts");
        std::io::Write::write_all(&mut child.stdin.take().expect("a pipe"), serde_json::json!({"version": 3, "commands": commands}).to_string().as_bytes()).expect("a reply");
        assert!(child.wait().expect("a reply").success(), "the reply was refused");
        asked.elapsed().as_secs_f64()
    };
    let started = std::time::Instant::now();
    let attribution = args.words.iter().any(|word| word == "--attribute").then(|| Attribution::over(&binary, scratch));
    let mut adopting = command(&["adopt", &host.idle]);
    adopting.envs(attribution.iter().flat_map(|attribution| attribution.env.clone()));
    let mut driver = profile::Driver::start(adopting, scratch);
    let until = |what: &str, driver: &mut profile::Driver, met: &dyn Fn() -> bool| {
        let from = std::time::Instant::now();
        while !met() {
            assert!(driver.running() && from.elapsed() < Duration::from_secs(300), "{what} never came: {}", std::fs::read_to_string(scratch.join("driver.log")).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let marker = run.join("maintenance.json");
    until("the first sweep", &mut driver, &|| marker.exists());
    let adopted = started.elapsed().as_secs_f64();
    until("the sweep's end", &mut driver, &|| !marker.exists());
    let swept = started.elapsed().as_secs_f64() - adopted;
    let waiting = serde_json::from_slice::<serde_json::Value>(&std::fs::read(run.join("plan.json")).expect("a plan")).expect("json")["tasks"].as_array().expect("tasks").last().expect("a task")["id"].clone();
    let amended = reply(serde_json::json!([{"op": "amend", "id": waiting, "text": "## What\nDo it.\n\n## Acceptance criteria\n- It is done."}]));
    let (cpu, read, peak) = driver.so_far();
    if let Some(attribution) = &attribution {
        // From here on, so what is read closing out stands apart.
        std::fs::write(attribution.dir.join("reset"), "").expect("a mark");
        std::thread::sleep(Duration::from_millis(1_500));
    }
    // The stand-in observers hold until released, and a driver leaving waits out its patience with them.
    std::fs::write(host.root.join("fakes/observer.go"), "").expect("a release");
    let settling = std::time::Instant::now();
    // The last two nodes: the one waiting is cancelled, and the draft it waits on stated done.
    let draft = generate::DRAFTED;
    let cancelled = reply(serde_json::json!([{"op": "cancel", "id": waiting}, {"op": "settle", "id": draft, "outcome": "done", "evidence": "the journey is over"}]));
    let mut ended = (cpu, read, peak);
    while driver.running() && settling.elapsed() < Duration::from_secs(120) {
        ended = driver.try_so_far().unwrap_or(ended);
        std::thread::sleep(Duration::from_millis(10));
    }
    let closing = settling.elapsed().as_secs_f64();
    assert!(!driver.running(), "the driver did not end: {}", std::fs::read_to_string(scratch.join("driver.log")).unwrap_or_default());
    println!("{}", serde_json::json!({"command": "journey", "load": load(), "driver_read_bytes_closing": ended.1.saturating_sub(read), "generate_seconds": generated, "adopt_to_first_sweep_seconds": adopted, "sweep_seconds": swept,
        "amend_answered_seconds": amended, "settle_answered_seconds": cancelled, "settle_to_driver_exit_seconds": closing, "driver_cpu_seconds": ended.0, "driver_read_bytes": ended.1,
        "driver_peak_rss_bytes": ended.2, "whole_seconds": began.elapsed().as_secs_f64()}));
    if let Some(attribution) = &attribution {
        attribution.say();
    }
    let _ = command(&["stop", &host.idle, "--force"]).stdin(Stdio::null()).output();
}

/// What a driver reads each minute of a run: every record of each settled node's session, as
/// `relay_releases` opens it. The run is a path or an id, and neither it nor a session is printed.
fn relay(args: &Args, scratch: &Path) {
    let run = Path::new(args.words.first().expect("a run"));
    if args.words.iter().any(|word| word == "--attribute") {
        std::fs::create_dir_all(scratch).expect("a scratch directory");
        let attribution = Attribution::over(&std::env::current_exe().expect("this program"), scratch);
        assert!(Command::new(&attribution.binary).arg("relay").arg(run).envs(attribution.env.clone()).status().expect("this program starts").success());
        attribution.say();
        return;
    }
    let (mut sessions, mut settled) = (std::collections::BTreeMap::new(), std::collections::BTreeSet::new());
    for line in std::fs::read_to_string(run.join("events.jsonl")).expect("a journal").lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let Some(node) = record["labels"]["node"].as_str().map(str::to_owned) else { continue };
        match record["kind"].as_str() {
            Some("session-opened") => { sessions.insert(node, record["payload"]["token"].as_str().expect("a token").to_owned()); }
            Some("node-settled") => { settled.insert(node); }
            _ => {}
        }
    }
    for nth in 0..args.number("--times", 2) {
        for (at, (_, token)) in sessions.iter().filter(|(node, _)| settled.contains(*node)).enumerate() {
            let (began, before) = (std::time::Instant::now(), profile::rchar(std::process::id()));
            let token = onevcs::SessionToken(token.clone());
            let records = onevcs::EventStream::open_filtered(&token, onevcs::EventFilter::default()).and_then(|mut stream| stream.read()).map(|records| records.len());
            println!("{}", serde_json::json!({"pass": nth, "session": at, "records": records.ok(), "seconds": began.elapsed().as_secs_f64(), "read_bytes": profile::rchar(std::process::id()) - before}));
        }
    }
}

/// What a driver's memory comes to after rounds of landing reads, each on `threads` threads
/// that end: onevcs's own read over this host, under the allocator the driver has. A driver
/// starts such threads for each pass over several repositories and for each dispatch.
fn arenas(host: &host::Host, args: &Args) {
    for (name, value) in &host.env {
        std::env::set_var(name, value);
    }
    let arenas = args.number("--arenas", 0);
    // SAFETY: settings and statistics of the allocator, with no thread of this process yet started.
    unsafe {
        if arenas > 0 {
            libc::mallopt(libc::M_ARENA_MAX, arenas as i32);
        }
    }
    let kb = |key: &str| std::fs::read_to_string("/proc/self/status").expect("status").lines().find_map(|line| line.strip_prefix(key)).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()).expect("a figure");
    let (threads, trim) = (args.number("--threads", 4), args.words.iter().any(|word| word == "--trim"));
    for round in 0..=args.number("--rounds", 3) {
        if round > 0 {
            std::thread::scope(|scope| {
                for at in 0..threads {
                    scope.spawn(move || onevcs::landing_statuses(&[&format!("work/undecided-{:05}", at % 20)], &format!("github.com/synthetic/r{}", at % 20)).expect("an answer"));
                }
            });
        }
        // SAFETY: as above, with every other thread joined.
        if trim {
            unsafe { libc::malloc_trim(0) };
        }
        // SAFETY: as above.
        let used = unsafe { libc::mallinfo2() }.uordblks;
        println!("{}", serde_json::json!({"arena_limit": arenas, "trimmed": trim, "threads": threads, "round": round, "live_heap_bytes": used, "rss_bytes": kb("VmRSS:") * 1024, "peak_rss_bytes": kb("VmHWM:") * 1024}));
    }
}

/// Ask the kernel to drop the cached pages of every file under `dir`, its directory entries kept.
fn forget_pages(dir: &Path) {
    use std::os::fd::AsRawFd;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => forget_pages(&entry.path()),
            Ok(kind) if kind.is_file() => if let Ok(file) = std::fs::File::open(entry.path()) {
                let _ = file.sync_data();
                // SAFETY: advice about an open descriptor.
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
            },
            _ => {}
        }
    }
}

/// How a process's resident memory divides, from its maps: its program's own pages, the
/// allocator's arenas and first heap, and the rest.
fn maps(pid: u32) -> serde_json::Value {
    let (mut kinds, mut kind, mut arenas) = (std::collections::BTreeMap::<&str, u64>::new(), "other", 0);
    for line in std::fs::read_to_string(format!("/proc/{pid}/smaps")).unwrap_or_default().lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some((from, _)) = words.first().filter(|word| !word.ends_with(':')).and_then(|word| word.split_once('-')) {
            let aligned = u64::from_str_radix(from, 16).is_ok_and(|at| at % (64 << 20) == 0);
            kind = match words.get(5) {
                Some(&"[heap]") => "heap_bytes",
                Some(_) => "files_and_stacks_bytes",
                None if aligned => { arenas += 1; "arena_bytes" }
                None => "other_bytes",
            };
        } else if words.first() == Some(&"Rss:") {
            *kinds.entry(kind).or_default() += words[1].parse::<u64>().unwrap_or(0) * 1024;
        }
    }
    serde_json::json!({"arenas": arenas, "resident": kinds})
}

/// A stand-in for each live run's driver: a sleeping process its launch record names, gone
/// when this is dropped.
struct Standing(Vec<std::process::Child>);

impl Standing {
    fn behind(host: &host::Host) -> Self {
        Self(host.live.iter().map(|run| {
            let child = Command::new("sleep").arg("86400").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("sleep starts");
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).expect("its stat");
            let started = stat.rsplit_once(") ").expect("a stat line").1.split_whitespace().nth(19).expect("a start time").to_owned();
            let path = host.root.join("runs").join(run).join("launch.json");
            let mut launch: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).expect("a launch record")).expect("json");
            launch["pid"] = child.id().into();
            launch["started"] = format!("linux-proc-stat:{started}").into();
            std::fs::write(&path, serde_json::to_vec_pretty(&launch).expect("json")).expect("a launch record");
            child
        }).collect())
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

fn main() {
    let mut words: Vec<String> = std::env::args().skip(1).collect();
    let after = words.iter().position(|word| word == "--").map(|at| words.split_off(at)[1..].to_vec()).unwrap_or_default();
    let verb = if words.is_empty() { "help".into() } else { words.remove(0) };
    let args = Args { words, after };
    let root = || std::fs::canonicalize(args.words.first().expect("a root")).expect("the host's root");
    let scratch = std::env::temp_dir().join(format!("host-history-{}", std::process::id()));
    match verb.as_str() {
        "generate" => {
            let fake = std::env::current_exe().expect("this program").ancestors().nth(2).expect("a target directory").join("fake-claude");
            let made = host::write(Path::new(args.words.first().expect("a root")), &host::HostShape::full(args.number("--scale", 100), args.number("--unrelated", 1)), &fake);
            println!("{}", made.facts);
        }
        "here" if args.option("--name").is_some() => println!("{}", own(&args.option("--name").expect("a word"))),
        "run" | "here" => {
            let binary = args.binary();
            let host = (verb == "run").then(|| host::Host::read(&root()));
            let _standing = host.as_ref().map(Standing::behind);
            std::fs::create_dir_all(&scratch).expect("a scratch directory");
            let loopback = host.as_ref().map(|_| Loopback::start(&scratch, args.number("--host-delay", 0)));
            let words: Vec<String> = args.after.iter().map(|word| match &host {
                Some(host) => word.replace("@large", &host.large).replace("@queued", &host.queued).replace("@live", &host.live[1]).replace("@idle", &host.idle).replace("@branch", &host.branch),
                None if word.starts_with('@') => own(word),
                None => word.clone(),
            }).collect();
            let command = || {
                let mut command = match &host {
                    Some(host) => host.command(&binary),
                    None => Command::new(&binary),
                };
                command.args(&words);
                if host.is_none() {
                    // `strace` is handed only what is set here, so set what this shell has.
                    command.envs(std::env::vars_os()).current_dir(std::env::current_dir().expect("a directory"));
                }
                command.envs(loopback.iter().flat_map(|loopback| loopback.env.clone())).envs(args.env());
                command
            };
            let each = args.option("--each");
            let cold = args.option("--cold").map(PathBuf::from);
            let before = || {
                if let Some(script) = &each {
                    assert!(Command::new("sh").args(["-c", script]).status().expect("sh").success(), "--each failed");
                }
                if let Some(dir) = &cold {
                    forget_pages(dir);
                }
            };
            let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
            for _ in 0..args.number("--repeat", 1) {
                let (record, counts, status) = profile::measure(&profile::Asked {
                    label: args.after.join(" "),
                    command: &command,
                    before: &before,
                    roots: vec![host.as_ref().map_or(home.clone(), |host| host.root.clone())],
                    scratch: scratch.clone(),
                    loopback: loopback.as_ref().map(|loopback| loopback.log.clone()),
                    stdin: args.option("--stdin").map(PathBuf::from),
                    tree: args.words.iter().any(|word| word == "--tree"),
                });
                println!("{}", serde_json::to_string(&record).expect("json"));
                show(&counts, Some(status));
                if status != 0 {
                    eprintln!("  said: {}", String::from_utf8_lossy(&std::fs::read(scratch.join("output")).unwrap_or_default()).chars().take(600).collect::<String>());
                }
            }
            if args.words.iter().any(|word| word == "--attribute") {
                let attribution = Attribution::over(&binary, &scratch);
                before();
                command().envs(attribution.env.clone()).stdin(args.option("--stdin").map_or_else(Stdio::null, |path| std::fs::File::open(path).expect("the stdin file").into())).stdout(Stdio::null()).stderr(Stdio::null()).status().expect("the command starts");
                attribution.say();
            }
        }
        "driver" => {
            std::fs::create_dir_all(&scratch).expect("a scratch directory");
            let host = host::Host::read(&root());
            let binary = args.binary();
            let mut command = host.command(&binary);
            // What a detached launch leaves running, as every driver of this host is; `--attached` adopts
            // and follows instead, as a launch without `--detach` does.
            let attached = args.words.iter().any(|word| word == "--attached");
            command.args([if attached { "adopt" } else { "drive-run" }, &host.idle]);
            std::fs::create_dir_all(&scratch).expect("a scratch directory");
            let loopback = Loopback::start(&scratch, args.number("--host-delay", 0));
            command.envs(loopback.env.clone()).envs(args.env());
            let attribution = args.words.iter().any(|word| word == "--attribute").then(|| Attribution::over(&binary, &scratch));
            command.envs(attribution.iter().flat_map(|attribution| attribution.env.clone()));
            // A store setting its plugin refuses, so every write of the run to its board fails.
            let settings = host.root.join("onetaskgraph.yaml");
            let refusing = args.words.iter().any(|word| word == "--store-refuses");
            std::fs::write(&settings, if refusing { "sources:\n  plans:\n    config:\n      status_mapping:\n        cancelled: Cancelled\n" } else { "{}\n" }).expect("a store configuration");
            let mut driver = profile::Driver::start(command, &scratch);
            std::thread::sleep(Duration::from_secs(args.number("--settle", 30) as u64));
            if !driver.running() {
                panic!("the driver ended: {}", std::fs::read_to_string(scratch.join("driver.log")).unwrap_or_default());
            }
            if let Some(attribution) = &attribution {
                std::fs::write(attribution.dir.join("reset"), "").expect("a mark");
                std::thread::sleep(Duration::from_millis(1_500));
            }
            for _ in 0..args.number("--repeat", 1) {
                let (record, counts) = driver.window(if attached { "adopt @idle, idle window" } else { "drive-run @idle, idle window" }, Duration::from_secs(args.number("--seconds", 60) as u64), std::slice::from_ref(&host.root), Some(&loopback.log));
                println!("{}", serde_json::to_string(&record).expect("json"));
                show(&counts, None);
                eprintln!("  memory {}", maps(driver.pid()));
            }
            if let Some(attribution) = &attribution {
                std::thread::sleep(Duration::from_millis(1_500));
                attribution.say();
            }
            // The verb ends the observers too, which are in process groups of their own.
            std::fs::write(host.root.join("fakes/observer.go"), "").expect("a release");
            let stopped = host.command(&binary).args(["stop", &host.idle, "--force"]).stdin(Stdio::null()).output().expect("stop runs");
            if !stopped.status.success() {
                eprintln!("  stop answered {:?}: {}", stopped.status.code(), String::from_utf8_lossy(&stopped.stderr));
            }
            driver.stop();
            std::thread::sleep(Duration::from_millis(500));
            let _ = std::fs::remove_file(host.root.join("fakes/observer.go"));
            std::fs::write(&settings, "{}\n").expect("a store configuration");
        }
        "journey" => journey(&args, &scratch),
        "relay" => relay(&args, &scratch),
        "arenas" => arenas(&host::Host::read(&root()), &args),
        "drivers" => drivers(args.number("--seconds", 170)),
        _ => eprintln!("generate | run | here | driver: see tests/host_history/main.rs"),
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
