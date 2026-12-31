//! Profiling tooling shared by the spikes on this host's command speed. A command, not a
//! test: `just host-history <verb>` builds and runs it.
//!
//!   generate ROOT [--scale PERCENT] [--unrelated TIMES]
//!   run ROOT [--binary PATH] [--repeat N] [--loopback LOG] [--stdin FILE] [--each SCRIPT] -- ARGS...
//!   here [--binary PATH] [--repeat N] -- ARGS...       the same, over this host's own state, read only
//!   driver ROOT [--binary PATH] [--seconds N] [--settle N]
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
            let words: Vec<String> = args.after.iter().map(|word| match &host {
                Some(host) => word.replace("@large", &host.large).replace("@queued", &host.queued).replace("@live", &host.live[1]).replace("@idle", &host.idle).replace("@branch", &host.branch),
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
                if let Some(endpoint) = args.option("--set") {
                    let (key, value) = endpoint.split_once('=').expect("--set takes KEY=VALUE");
                    command.env(key, value);
                }
                command
            };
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
                    loopback: args.option("--loopback").map(PathBuf::from),
                    stdin: args.option("--stdin").map(PathBuf::from),
                });
                println!("{}", serde_json::to_string(&record).expect("json"));
                show(&counts, Some(status));
                if status != 0 {
                    eprintln!("  said: {}", String::from_utf8_lossy(&std::fs::read(scratch.join("output")).unwrap_or_default()).chars().take(600).collect::<String>());
                }
            }
        }
        "driver" => {
            let host = host::Host::read(&root());
            let binary = args.binary();
            let mut command = host.command(&binary);
            command.args(["adopt", &host.idle]);
            let mut driver = profile::Driver::start(command, &scratch);
            std::thread::sleep(Duration::from_secs(args.number("--settle", 30) as u64));
            if !driver.running() {
                panic!("the driver ended: {}", std::fs::read_to_string(scratch.join("driver.log")).unwrap_or_default());
            }
            let loopback = args.option("--loopback").map(PathBuf::from);
            let (record, counts) = driver.window("adopt @idle, idle window", Duration::from_secs(args.number("--seconds", 60) as u64), std::slice::from_ref(&host.root), loopback.as_deref());
            println!("{}", serde_json::to_string(&record).expect("json"));
            show(&counts, None);
            driver.stop();
        }
        _ => eprintln!("generate | run | here | driver: see tests/host_history/main.rs"),
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
