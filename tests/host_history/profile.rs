//! One measured command, or a window of a driver, as one JSON document.
//!
//! **Two executions.** `strace` slows what it watches, so time, memory and bytes come from an
//! execution nothing traces and the counts from a second, traced one. What changes the state
//! it reads is given `before`, which puts that state back ahead of each.

use std::collections::BTreeSet;
use std::fs::File;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::strace;

pub type Outcome<T> = Result<T, String>;

pub const SCHEMA: u32 = 1;

/// What one command, or one window of a driver, cost. Budget reporters read this document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: u32,
    /// The arguments after the binary, no path of the host.
    pub command: String,
    /// The command's own, or 128 and the signal that ended it. `0` for a window of a driver,
    /// which was still running when its window closed.
    pub exit_status: i32,
    pub wall_seconds: f64,
    pub cpu_seconds: f64,
    /// The largest single process, by its own counter.
    pub peak_rss_bytes: u64,
    /// Every byte a read call returned, cached or not, to the process and to the children it
    /// waited for: the disk's own figure would depend on what happened to be cached.
    pub read_bytes: u64,
    /// Files opened to read under the workload's roots.
    pub opens: u64,
    /// Of those, opens of a file this process had already opened.
    pub repeat_opens: u64,
    /// Direct children started.
    pub processes: u64,
    /// GitHub requests that reached the loopback host.
    pub host_requests: u64,
    /// onepipeline's own span record; empty for another binary, and for a window of a driver,
    /// whose engine writes its record as it ends, over its whole life.
    pub spans: Map<String, Value>,
}

/// What is measured, whichever way.
pub struct Subject<'a> {
    pub label: String,
    /// Builds the command afresh for each execution.
    pub command: &'a dyn Fn() -> Command,
    /// Puts back what the command changes, ahead of each execution.
    pub before: &'a dyn Fn() -> Outcome<()>,
    /// Where an opened file counts.
    pub roots: Vec<PathBuf>,
    pub scratch: PathBuf,
    /// The loopback host's request log.
    pub requests: Option<PathBuf>,
}

/// Where the command's input comes from and its output goes, for each execution.
fn wire(command: &mut Command, stdin: Option<&Path>, output: &Path) -> Outcome<()> {
    let create = |kind: &str| {
        let path = output.with_extension(kind);
        File::create(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    command.stdout(create("stdout")?).stderr(create("stderr")?);
    command.stdin(match stdin {
        Some(path) => File::open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .into(),
        None => Stdio::null(),
    });
    Ok(())
}

/// What one execution of a command cost, nothing tracing it: a [`Record`]'s figures but the
/// counts, for a journey that runs each command too often, or too soon, to run it again.
pub struct Timed {
    pub exit_status: i32,
    pub wall_seconds: f64,
    pub cpu_seconds: f64,
    pub peak_rss_bytes: u64,
    pub read_bytes: u64,
    /// When it started and ended, in seconds since the epoch.
    pub within: (f64, f64),
    pub spans: Map<String, Value>,
}

/// Run `command` once, its output under `scratch` as `timed.stdout` and `timed.stderr`.
pub fn once(mut command: Command, stdin: Option<&Path>, scratch: &Path) -> Outcome<Timed> {
    let spans = scratch.join("spans");
    std::fs::create_dir_all(&spans).map_err(|e| format!("{}: {e}", spans.display()))?;
    wire(&mut command, stdin, &scratch.join("timed"))?;
    command.env("ONEPIPELINE_PROFILE_SPANS", &spans);
    let began = now();
    let ended = run_untraced(&mut command)?;
    Ok(Timed {
        exit_status: ended.status,
        wall_seconds: ended.wall,
        cpu_seconds: ended.cpu,
        peak_rss_bytes: ended.peak,
        read_bytes: ended.read,
        within: (began, now()),
        spans: spans_of(&spans, ended.pid),
    })
}

/// Run the command once, untraced, and answer what it spent, with no count of its calls, and
/// what it wrote to stderr.
pub fn timed(subject: &Subject<'_>, stdin: Option<&Path>) -> Outcome<(Record, String)> {
    (subject.before)()?;
    let ended = once((subject.command)(), stdin, &subject.scratch)?;
    let (began, over) = ended.within;
    let record = Record {
        schema: SCHEMA,
        command: subject.label.clone(),
        exit_status: ended.exit_status,
        wall_seconds: ended.wall_seconds,
        cpu_seconds: ended.cpu_seconds,
        peak_rss_bytes: ended.peak_rss_bytes,
        read_bytes: ended.read_bytes,
        opens: 0,
        repeat_opens: 0,
        processes: 0,
        host_requests: requests_between(subject.requests.as_deref(), began, over),
        spans: ended.spans,
    };
    Ok((record, read_lossy(&subject.scratch.join("timed.stderr"))))
}

/// Run the command twice and answer what it did, and what its first execution wrote to stderr.
pub fn command(subject: &Subject<'_>, stdin: Option<&Path>) -> Outcome<(Record, String)> {
    let (timed, said) = timed(subject, stdin)?;
    (subject.before)()?;
    let inner = (subject.command)();
    let into = subject.scratch.join("trace");
    let mut traced = strace::under(&inner, &TRACED, &into);
    let output = subject.scratch.join("traced");
    wire(&mut traced, stdin, &output)?;
    let again = traced
        .status()
        .map_err(|e| format!("strace did not start: {e}"))?;
    let again = status_of(again);
    if again != timed.exit_status {
        return Err(format!(
            "the command ended with {} and, run again to be counted, with {again}: {}\nACTION: \
             give --before a script that puts back what the command changes",
            timed.exit_status,
            tail(&read_lossy(&output.with_extension("stderr")))
        ));
    }
    let counts = Counts::of(&into, &inner, &subject.roots, (0.0, f64::INFINITY));
    let record = Record {
        opens: counts.opens,
        repeat_opens: counts.repeats,
        processes: counts.processes,
        ..timed
    };
    Ok((record, said))
}

/// Have `command` end when this process does, however it does: a child left behind by a
/// measurement that was killed would stand for a live driver, or answer as GitHub, for good.
pub fn ending_with_this(command: &mut Command) -> &mut Command {
    // SAFETY: `prctl` with these arguments sets one attribute of the calling process and
    // allocates nothing, so it may run between the fork and the exec.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    }
}

/// The last of what a program said, which is where it says why it failed.
pub fn tail(said: &str) -> &str {
    let from = said.len().saturating_sub(4_000);
    let from = (from..said.len()).find(|at| said.is_char_boundary(*at));
    said[from.unwrap_or(0)..].trim()
}

pub fn read_lossy(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
}

fn status_of(status: std::process::ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

struct Ended {
    pid: u32,
    status: i32,
    wall: f64,
    cpu: f64,
    peak: u64,
    read: u64,
}

/// Run `command` to its end and read the kernel's own counters of it.
///
/// The kernel drops a process's I/O and memory counters as it exits, so this process is stopped
/// for at that one point (`PTRACE_O_TRACEEXIT`), and at no call it makes before: a command runs
/// at its own speed. The bytes include those of every child it waited for and no other's,
/// because the kernel adds a child's as it is reaped.
fn run_untraced(command: &mut Command) -> Outcome<Ended> {
    // SAFETY: `ptrace(PTRACE_TRACEME)` is a system call that allocates nothing, so it may run
    // between the fork and the exec. It stops the child at its exec, before its first
    // instruction, so no command is too short to be measured.
    unsafe {
        command.pre_exec(|| {
            let nothing = std::ptr::null_mut::<libc::c_void>();
            match libc::ptrace(libc::PTRACE_TRACEME, 0, nothing, nothing) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let began = Instant::now();
    let child = command.spawn().map_err(|e| {
        format!(
            "{} did not start: {e}",
            command.get_program().to_string_lossy()
        )
    })?;
    let pid = child.id();
    let id = pid as i32;
    let (mut read, mut own, mut stops) = (0, 0, 0u64);
    // SAFETY: `id` is a child of this thread that nothing else waits for, and `wait4` and
    // `ptrace` are given live values of the types they take.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        let mut status = 0;
        loop {
            if libc::wait4(id, &mut status, libc::__WALL, &mut usage) != id {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("the command could not be waited for: {error}"));
            }
            if !libc::WIFSTOPPED(status) {
                break;
            }
            let nothing = std::ptr::null_mut::<libc::c_void>();
            let mut signal = libc::WSTOPSIG(status);
            stops += 1;
            if stops == 1 {
                let options = libc::PTRACE_O_TRACEEXIT as usize as *mut libc::c_void;
                libc::ptrace(libc::PTRACE_SETOPTIONS, id, nothing, options);
                signal = 0;
            } else if status >> 16 == libc::PTRACE_EVENT_EXIT {
                read = bytes_read(pid)?;
                own = peak_rss(&pid.to_string())?;
                signal = 0;
            }
            let signal = signal as usize as *mut libc::c_void;
            libc::ptrace(libc::PTRACE_CONT, id, nothing, signal);
        }
        let wall = began.elapsed().as_secs_f64();
        let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        // Linux starts a child with its parent's peak, and its rusage never forgets it. So
        // that figure says something of the command's children only above this process's own.
        let with_children = usage.ru_maxrss as u64 * 1024;
        let inherited = peak_rss("self")?;
        Ok(Ended {
            pid,
            status: if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status)
            } else {
                128 + libc::WTERMSIG(status)
            },
            wall,
            cpu: seconds(usage.ru_utime) + seconds(usage.ru_stime),
            peak: if with_children > inherited {
                own.max(with_children)
            } else {
                own
            },
            read,
        })
    }
}

fn proc_field(pid: &str, file: &str, field: &str) -> Outcome<u64> {
    let path = format!("/proc/{pid}/{file}");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    text.lines()
        .find_map(|line| line.strip_prefix(field)?.split_whitespace().next())
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("{path} has no {field}"))
}

/// A process's peak resident memory since it started its program.
fn peak_rss(pid: &str) -> Outcome<u64> {
    proc_field(pid, "status", "VmHWM:").map(|kb| kb * 1024)
}

fn bytes_read(pid: u32) -> Outcome<u64> {
    proc_field(&pid.to_string(), "io", "rchar:")
}

/// The record `pid` left: a command that starts `onepipeline` again leaves one for each.
fn spans_of(dir: &Path, pid: u32) -> Map<String, Value> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| std::fs::read(entry.ok()?.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
        .find(|record| record.get("pid").and_then(Value::as_u64) == Some(u64::from(pid)))
        .unwrap_or_default()
}

/// How many requests the loopback logged as arriving between two instants.
fn requests_between(log: Option<&Path>, from: f64, to: f64) -> u64 {
    let text = log.map(read_lossy).unwrap_or_default();
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|entry| entry["arrived"].as_f64())
        .filter(|at| (from..to).contains(at))
        .count() as u64
}

/// Each call stamped, each descriptor with the file it is open on.
const TRACED: [&str; 3] = ["--seccomp-bpf", "-ttt", "-y"];

struct Counts {
    opens: u64,
    repeats: u64,
    processes: u64,
}

impl Counts {
    /// What the program `command` starts did between two instants, from its traces.
    fn of(into: &Path, command: &Command, roots: &[PathBuf], within: (f64, f64)) -> Self {
        let program = Path::new(command.get_program())
            .file_name()
            .expect("a program name")
            .to_string_lossy();
        let mut calls = strace::read(into, &program);
        calls
            .opened
            .retain(|open| !open.directory && roots.iter().any(|root| under(&open.path, root)));
        calls
            .opened
            .sort_by(|a, b| a.at.partial_cmp(&b.at).expect("instants"));
        let inside = |at: Option<f64>| at.is_some_and(|at| (within.0..within.1).contains(&at));
        let (mut opens, mut repeats, mut seen) = (0, 0, BTreeSet::new());
        for open in calls.opened {
            let counted = u64::from(inside(open.at));
            opens += counted;
            if !seen.insert(open.path) {
                repeats += counted;
            }
        }
        let processes = calls.started.iter().filter(|child| inside(child.at));
        Self {
            opens,
            repeats,
            processes: processes.count() as u64,
        }
    }
}

fn under(path: &str, root: &Path) -> bool {
    Path::new(path).starts_with(root)
}

/// The part of a driver's life that is measured.
pub struct Window<'a> {
    /// Whether the driver is in a maintenance sweep. The one it starts with is waited out
    /// rather than timed, because a traced driver takes several times as long over it.
    pub sweeping: &'a dyn Fn() -> bool,
    /// From then to the window's start.
    pub settle: Duration,
    pub length: Duration,
    /// What is done to the driver as its window opens.
    pub during: &'a dyn Fn() -> Outcome<()>,
    /// Builds the command that ends the driver, and whatever it started.
    pub stop: &'a dyn Fn() -> Command,
}

impl Window<'_> {
    /// Let a driver that has just started come to where its window opens.
    pub fn open(&self, running: &mut Running) -> Outcome<()> {
        let began = Instant::now();
        for sweeping in [true, false] {
            while (self.sweeping)() != sweeping {
                running.stay(Duration::from_millis(5))?;
                if began.elapsed() > STARTING {
                    return Err("the driver never finished its first maintenance sweep".into());
                }
            }
        }
        running.stay(self.settle)
    }
}

/// How long a driver is given to start, its first sweep of a full-size host included.
const STARTING: Duration = Duration::from_secs(600);

/// Start the driver twice, and answer what it did within its window.
pub fn driver(subject: &Subject<'_>, window: &Window<'_>) -> Outcome<Record> {
    (subject.before)()?;
    let mut running = Running::start((subject.command)(), &subject.scratch)?;
    window.open(&mut running)?;
    let pid = running.child.id();
    let (began, clock) = (now(), Instant::now());
    let (cpu, read) = (cpu_seconds(pid)?, bytes_read(pid)?);
    (window.during)()?;
    running.stay(window.length.saturating_sub(clock.elapsed()))?;
    let wall = clock.elapsed().as_secs_f64();
    let (cpu, read) = (cpu_seconds(pid)? - cpu, bytes_read(pid)? - read);
    let peak = peak_rss(&pid.to_string())?;
    let host_requests = requests_between(subject.requests.as_deref(), began, now());
    running.end(window.stop)?;

    (subject.before)()?;
    let inner = (subject.command)();
    let into = subject.scratch.join("trace");
    // The driver itself stays this process's child, and the tracer a process beside it (`-D`)
    // that lets go when it is asked to (`-I2`).
    let traced = strace::under(&inner, &["-D", "-I2", "-ttt", "-y"], &into);
    let mut running = Running::start(traced, &subject.scratch)?;
    window.open(&mut running)?;
    let (from, clock) = (now(), Instant::now());
    (window.during)()?;
    running.stay(window.length.saturating_sub(clock.elapsed()))?;
    let to = now();
    running.untrace()?;
    running.end(window.stop)?;
    let counts = Counts::of(&into, &inner, &subject.roots, (from, to));
    Ok(Record {
        schema: SCHEMA,
        command: subject.label.clone(),
        exit_status: 0,
        wall_seconds: wall,
        cpu_seconds: cpu,
        peak_rss_bytes: peak,
        read_bytes: read,
        opens: counts.opens,
        repeat_opens: counts.repeats,
        processes: counts.processes,
        host_requests,
        spans: Map::new(),
    })
}

/// The processor time of a process and the children it waited for.
fn cpu_seconds(pid: u32) -> Outcome<f64> {
    let path = format!("/proc/{pid}/stat");
    let stat = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    // The name before the `)` may hold anything; user and system time, its own and its
    // children's, are the twelfth to fifteenth fields after it.
    let fields = stat.rsplit_once(") ").map_or("", |(_, rest)| rest);
    let ticks: Vec<f64> = fields
        .split_whitespace()
        .skip(11)
        .take(4)
        .filter_map(|ticks| ticks.parse().ok())
        .collect();
    if ticks.len() != 4 {
        return Err(format!("{path} holds no processor time"));
    }
    // SAFETY: sysconf reads a constant of the running system.
    Ok(ticks.iter().sum::<f64>() / unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64)
}

/// A driver this process started, in a process group of its own, ended when this is dropped.
pub struct Running {
    child: Child,
    log: PathBuf,
}

/// How long a driver asked to end is waited for.
const PATIENCE: Duration = Duration::from_secs(30);

impl Running {
    pub fn start(mut command: Command, scratch: &Path) -> Outcome<Self> {
        let log = scratch.join("driver.stderr");
        wire(&mut command, None, &log.with_extension(""))?;
        let child = ending_with_this(&mut command)
            .process_group(0)
            .spawn()
            .map_err(|e| format!("the driver did not start: {e}"))?;
        Ok(Self { child, log })
    }

    fn running(&mut self) -> Outcome<bool> {
        let ended = self.child.try_wait();
        Ok(ended.map_err(|e| format!("the driver: {e}"))?.is_none())
    }

    /// Let it run for `time`. A driver that ends meanwhile is a failure, with what it said.
    pub fn stay(&mut self, time: Duration) -> Outcome<()> {
        let began = Instant::now();
        loop {
            if !self.running()? {
                return Err(format!(
                    "the driver ended before its window did: {}",
                    tail(&read_lossy(&self.log))
                ));
            }
            let left = time.saturating_sub(began.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }

    /// End the tracer and leave the driver running: a stop pauses what it ends and looks for it
    /// paused, and a traced process never reads as that.
    fn untrace(&self) -> Outcome<()> {
        let began = Instant::now();
        loop {
            let tracer = proc_field(&self.child.id().to_string(), "status", "TracerPid:")?;
            if tracer == 0 {
                return Ok(());
            }
            if began.elapsed() > PATIENCE {
                return Err("the tracer did not let the driver go".into());
            }
            // SAFETY: the tracer of this process's own child is the one started for it.
            unsafe { libc::kill(tracer as i32, libc::SIGTERM) };
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Run `stop` and wait for the driver to be gone. The driver is reaped as `stop` waits: it
    /// is this process's child, and would otherwise still be listed once it had ended.
    pub fn end(mut self, stop: &dyn Fn() -> Command) -> Outcome<()> {
        let output = self.log.with_file_name("stop");
        let mut command = stop();
        wire(&mut command, None, &output)?;
        let mut stop = command
            .spawn()
            .map_err(|e| format!("stop did not start: {e}"))?;
        let (began, mut stopped) = (Instant::now(), None);
        while self.running()? || stopped.is_none() {
            stopped = stop.try_wait().map_err(|e| format!("stop: {e}"))?;
            if stopped.is_some_and(|status| !status.success()) || began.elapsed() > PATIENCE {
                let _ = stop.kill();
                let _ = stop.wait();
                let said = read_lossy(&output.with_extension("stderr"));
                return Err(format!("the driver was not stopped: {}", tail(&said)));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

impl Drop for Running {
    /// Reached with the driver alive only where something failed.
    fn drop(&mut self) {
        let group = -(self.child.id() as i32);
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            let began = Instant::now();
            while self.running().unwrap_or(false) && began.elapsed() < Duration::from_secs(5) {
                // SAFETY: the group is the one `start` made for its own unreaped child.
                unsafe { libc::kill(group, signal) };
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Run `command` once to its end for what something else records of it.
pub fn watched(command: &mut Command, stdin: Option<&Path>, scratch: &Path) -> Outcome<()> {
    let output = scratch.join("watched");
    wire(command, stdin, &output)?;
    let status = command.status().map_err(|e| e.to_string())?;
    match status.success() {
        true => Ok(()),
        false => Err(format!(
            "the command failed as its call paths were read: {}",
            tail(&read_lossy(&output.with_extension("stderr")))
        )),
    }
}
