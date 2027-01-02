//! What one program did, as `strace -ff` saw its calls: the files it opened to read and the
//! processes it started, each thread of it included and nothing its children did.
//!
//! Shared with `tests/host_history`, whose profiler counts the same two things.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// One file or directory opened read-only.
#[derive(Debug)]
pub struct Opened {
    /// Where the opened file is, when strace was asked to resolve it (`-y`), and otherwise
    /// the path as the program gave it.
    pub path: String,
    /// Whether the program asked for a directory (`O_DIRECTORY`).
    pub directory: bool,
    /// Seconds since the epoch, where strace was asked to stamp each call (`-ttt`).
    pub at: Option<f64>,
}

/// One process started directly by the program.
#[derive(Debug)]
pub struct Started {
    /// The file name of the first program it executed.
    pub program: String,
    /// As [`Opened::at`].
    pub at: Option<f64>,
}

/// What the program did, each list in no order between its threads.
#[derive(Debug, Default)]
pub struct Calls {
    pub opened: Vec<Opened>,
    pub started: Vec<Started>,
}

/// `command` under `strace -ff` with `options`, writing one file per thread into `into`. The
/// tracer's environment is the command's own and nothing else's.
pub fn under(command: &Command, options: &[&str], into: &Path) -> Command {
    let _ = std::fs::remove_dir_all(into);
    std::fs::create_dir_all(into).expect("a trace directory");
    let mut strace = Command::new("strace");
    strace
        .args(["-ff", "-qq"])
        .args(options)
        .args([
            "-e",
            "trace=execve,clone,clone3,fork,vfork,open,openat,openat2",
            "-o",
        ])
        .arg(into.join("trace"))
        .arg(command.get_program())
        .args(command.get_args())
        .env_clear();
    if let Some(directory) = command.get_current_dir() {
        strace.current_dir(directory);
    }
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            strace.env(key, value);
        }
    }
    strace
}

/// What one traced thread did.
#[derive(Default)]
struct Thread {
    threads: Vec<u32>,
    children: Vec<(u32, Option<f64>)>,
    executed: Vec<String>,
    opened: Vec<Opened>,
}

/// What `program` did, from the per-thread traces [`under`] left in `into`.
pub fn read(into: &Path, program: &str) -> Calls {
    let mut traced: BTreeMap<u32, Thread> = BTreeMap::new();
    for entry in std::fs::read_dir(into).expect("the traces") {
        let path = entry.expect("a trace").path();
        let Some(pid) = path
            .extension()
            .and_then(|pid| pid.to_str())
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let trace = std::fs::read(&path).expect("a trace");
        traced.insert(pid, thread(&String::from_utf8_lossy(&trace)));
    }
    let made: BTreeSet<u32> = traced
        .values()
        .flat_map(|thread| thread.children.iter().map(|(child, _)| *child))
        .collect();
    let root = traced
        .iter()
        .filter(|(pid, _)| !made.contains(pid))
        .find(|(_, thread)| thread.executed.first().map(String::as_str) == Some(program))
        .map(|(pid, _)| *pid)
        .unwrap_or_else(|| panic!("no traced process executed {program}"));
    let mut group = vec![root];
    let mut at = 0;
    while at < group.len() {
        // A thread killed as it was made leaves no trace of its own.
        let threads = traced[&group[at]].threads.iter().copied();
        group.extend(threads.filter(|thread| traced.contains_key(thread)));
        at += 1;
    }
    let mut calls = Calls::default();
    for member in &group {
        for (child, at) in &traced[member].children {
            let program = traced
                .get(child)
                .and_then(|child| child.executed.first())
                .cloned()
                .unwrap_or_else(|| "(no program)".to_owned());
            calls.started.push(Started { program, at: *at });
        }
    }
    for member in group {
        calls
            .opened
            .append(&mut traced.get_mut(&member).expect("a traced thread").opened);
    }
    calls
}

fn thread(trace: &str) -> Thread {
    let mut thread = Thread::default();
    for line in trace.lines() {
        let stamped = line
            .split_once(' ')
            .and_then(|(stamp, call)| Some((stamp.parse::<f64>().ok()?, call)));
        let (at, call) = match stamped {
            Some((at, call)) => (Some(at), call),
            None => (None, line),
        };
        let made = || {
            call.rsplit_once("= ")
                .and_then(|(_, pid)| pid.trim().parse::<u32>().ok())
        };
        match call.split_once('(').map_or("", |(name, _)| name) {
            "open" | "openat" | "openat2" => thread.opened.extend(opened(call, at)),
            "execve" if call.trim_end().ends_with("= 0") => {
                let executed = call.split('"').nth(1).expect("a path");
                thread.executed.push(
                    Path::new(executed)
                        .file_name()
                        .expect("a file name")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            "clone" | "clone3" | "fork" | "vfork" => {
                if let Some(made) = made() {
                    if call.contains("CLONE_THREAD") {
                        thread.threads.push(made);
                    } else {
                        thread.children.push((made, at));
                    }
                }
            }
            _ => {}
        }
    }
    thread
}

/// A successful read-only open, or nothing. The answer is a descriptor, followed by the file it
/// is open on where strace resolved it: `openat(AT_FDCWD</>, "a", O_RDONLY) = 3</a>`.
fn opened(call: &str, at: Option<f64>) -> Option<Opened> {
    let mut quoted = call.splitn(3, '"');
    let (_, given, rest) = (quoted.next()?, quoted.next()?, quoted.next()?);
    let (flags, answer) = rest.split_once(" = ")?;
    let answer = answer.trim();
    let digits = answer.len()
        - answer
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    if digits == 0 || !flags.contains("O_RDONLY") {
        return None;
    }
    let resolved = answer[digits..]
        .strip_prefix('<')
        .and_then(|path| path.strip_suffix('>'));
    Some(Opened {
        path: resolved.unwrap_or(given).to_owned(),
        directory: flags.contains("O_DIRECTORY"),
        at,
    })
}
