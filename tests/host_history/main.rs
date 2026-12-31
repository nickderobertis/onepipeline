//! Profiling tooling shared by the spikes on this host's command speed. A command, not a
//! test: `just host-history <verb>` builds and runs it.
//!
//!   generate ROOT [--scale PERCENT] [--unrelated TIMES]
//!   run ROOT [--binary PATH] [--repeat N] [--host-delay MS] [--stdin FILE] [--each SCRIPT] -- ARGS...
//!       [--driven RUN] [--env NAME=VALUE]... [--linger SECONDS] [--requests] [--print]     and what it left running asks of GitHub
//!   here [--binary PATH] [--repeat N] -- ARGS...       the same, over this host's own state, read only
//!   driver ROOT [--binary PATH] [--seconds N] [--settle N] [--repeat N] [--attached] [--store-refuses] [--host-delay MS]
//!   drivers [--seconds N]                              this host's running drivers, from /proc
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
    fn every(&self, name: &str) -> Vec<String> {
        self.words.windows(2).filter(|pair| pair[0] == name).map(|pair| pair[1].clone()).collect()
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

/// The GitHub schema the linked plugin pins, where cargo unpacked it.
fn board_schema() -> PathBuf {
    let registry = PathBuf::from(std::env::var_os("CARGO_HOME").map_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cargo"), PathBuf::from)).join("registry/src");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&registry).expect("the registry").filter_map(|index| std::fs::read_dir(index.ok()?.path()).ok()).flatten()
        .filter_map(|entry| Some(entry.ok()?.path())).filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("onetaskgraph-github-projects-")))
        .map(|path| path.join("tests/fixtures/schema.graphql")).filter(|path| path.is_file()).collect();
    found.sort();
    found.pop().expect("the linked plugin's schema")
}

impl Loopback {
    /// `delay` is in milliseconds, and holds each answer that long.
    fn start(scratch: &Path, delay: usize) -> Self {
        let dir = scratch.join("loopback");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let log = dir.join("requests");
        let child = Command::new("python3").arg(source.join("host_history/front.py")).arg(&dir).arg(board_schema())
            .env("GITHUB_LOOPBACK_DELAY_SECONDS", format!("{}", delay as f64 / 1000.0))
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
        "run" | "here" => {
            let binary = args.binary();
            let host = (verb == "run").then(|| host::Host::read(&root()));
            let _standing = host.as_ref().map(Standing::behind);
            std::fs::create_dir_all(&scratch).expect("a scratch directory");
            let loopback = host.as_ref().map(|_| Loopback::start(&scratch, args.number("--host-delay", 0)));
            // `onetaskgraph.board.yaml` is the store with a board, whose address is this measurement's.
            if let (Some(host), Some(loopback)) = (&host, &loopback) {
                if let Ok(text) = std::fs::read_to_string(host.root.join("onetaskgraph.board.yaml")) {
                    std::fs::write(host.root.join("onetaskgraph.yaml"), text.replace("@endpoint", &loopback.env[1].1)).expect("a store configuration");
                }
            }
            let words: Vec<String> = args.after.iter().map(|word| match &host {
                Some(host) => word.replace("@large", &host.large).replace("@queued", &host.queued).replace("@live", &host.live[1]).replace("@idle", &host.idle).replace("@root", &host.root.to_string_lossy()).replace("@branch", &host.branch),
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
                command.envs(loopback.iter().flat_map(|loopback| loopback.env.clone()));
                command.envs(args.every("--env").into_iter().map(|pair| { let (name, value) = pair.split_once('=').expect("--env takes NAME=VALUE"); (name.to_owned(), value.to_owned()) }));
                command
            };
            // A driver holding a run while the command is measured, asking the same GitHub.
            let driven = |host: &host::Host| args.option("--driven").expect("a run").replace("@idle", &host.idle);
            let mut driver = host.as_ref().filter(|_| args.option("--driven").is_some()).map(|host| {
                let mut drive = host.command(&binary);
                drive.envs(args.every("--env").into_iter().map(|pair| { let (name, value) = pair.split_once('=').expect("--env takes NAME=VALUE"); (name.to_owned(), value.to_owned()) }));
                drive.args(["drive-run", &driven(host)]).envs(loopback.iter().flat_map(|loopback| loopback.env.clone()));
                std::fs::create_dir_all(scratch.join("driver")).expect("a scratch directory");
                let mut driver = profile::Driver::start(drive, &scratch.join("driver"));
                std::thread::sleep(Duration::from_secs(args.number("--settle", 8) as u64));
                assert!(driver.running(), "the driver ended: {}", std::fs::read_to_string(scratch.join("driver/driver.log")).unwrap_or_default());
                driver
            });
            let each = args.option("--each");
            let before = || if let Some(script) = &each {
                assert!(Command::new("sh").args(["-c", script]).status().expect("sh").success(), "--each failed");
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
                    linger: args.number("--linger", 0) as f64,
                });
                println!("{}", serde_json::to_string(&record).expect("json"));
                show(&counts, Some(status));
                if status != 0 || args.words.iter().any(|word| word == "--print") {
                    eprintln!("  said: {}", String::from_utf8_lossy(&std::fs::read(scratch.join("output")).unwrap_or_default()).chars().take(2600).collect::<String>());
                }
            }
            if let (true, Some(loopback)) = (args.words.iter().any(|word| word == "--requests"), &loopback) {
                eprint!("{}", std::fs::read_to_string(&loopback.log).unwrap_or_default());
            }
            if let (Some(driver), Some(host)) = (driver.take(), &host) {
                let _ = host.command(&binary).args(["stop", &driven(host), "--force"]).stdin(Stdio::null()).output();
                driver.stop();
            }
        }
        "driver" => {
            let host = host::Host::read(&root());
            let binary = args.binary();
            let mut command = host.command(&binary);
            // What a detached launch leaves running, as every driver of this host is; `--attached` adopts
            // and follows instead, as a launch without `--detach` does.
            let attached = args.words.iter().any(|word| word == "--attached");
            command.args([if attached { "adopt" } else { "drive-run" }, &host.idle]);
            std::fs::create_dir_all(&scratch).expect("a scratch directory");
            let loopback = Loopback::start(&scratch, args.number("--host-delay", 0));
            command.envs(loopback.env.clone());
            // A store setting its plugin refuses, so every write of the run to its board fails.
            let settings = host.root.join("onetaskgraph.yaml");
            let refusing = args.words.iter().any(|word| word == "--store-refuses");
            std::fs::write(&settings, if refusing { "sources:\n  plans:\n    config:\n      status_mapping:\n        cancelled: Cancelled\n" } else { "{}\n" }).expect("a store configuration");
            let mut driver = profile::Driver::start(command, &scratch);
            std::thread::sleep(Duration::from_secs(args.number("--settle", 30) as u64));
            if !driver.running() {
                panic!("the driver ended: {}", std::fs::read_to_string(scratch.join("driver.log")).unwrap_or_default());
            }
            for _ in 0..args.number("--repeat", 1) {
                let (record, counts) = driver.window(if attached { "adopt @idle, idle window" } else { "drive-run @idle, idle window" }, Duration::from_secs(args.number("--seconds", 60) as u64), std::slice::from_ref(&host.root), Some(&loopback.log));
                println!("{}", serde_json::to_string(&record).expect("json"));
                show(&counts, None);
            }
            // The verb ends the observers too, which are in process groups of their own.
            let _ = host.command(&binary).args(["stop", &host.idle, "--force"]).stdin(Stdio::null()).output();
            driver.stop();
            std::fs::write(&settings, "{}\n").expect("a store configuration");
        }
        "drivers" => drivers(args.number("--seconds", 170)),
        _ => eprintln!("generate | run | here | driver: see tests/host_history/main.rs"),
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
