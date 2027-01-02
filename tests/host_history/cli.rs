//! The verbs `host-history` is asked by, and what each one sets up around a measurement.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};

use crate::attribute::Attribution;
use crate::host::{self, Host, HostShape, Programs, Standing};
use crate::profile::{self, Outcome, Record, Subject, Window};

/// Profile one host command or a driver, over a synthetic host or a runs root you name.
#[derive(Parser)]
#[command(name = "host-history")]
struct Cli {
    #[command(subcommand)]
    verb: Verb,
}

#[derive(Subcommand)]
enum Verb {
    /// Write a synthetic host into an empty directory, and say what it holds.
    Generate(Generate),
    /// Run one command twice, once timed and once counted, and print its record.
    Command(OneCommand),
    /// Start a driver of the host's idle run, and print the record of one window of its life.
    Driver(OneDriver),
    /// Run one command over a synthetic host and hand back what it says.
    Exec(Exec),
    /// Measure the host-wide commands over hosts of a budget's own sizes, and write the
    /// record `tests/host_history/budgets.yaml` reads.
    Budget(Budget),
}

#[derive(Args)]
struct Generate {
    root: PathBuf,
    /// How large the runs and the onevcs history are, in parts of a hundred of a host in use
    /// for months.
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=400))]
    scale: u32,
    /// Hold this many times the settled runs and the sessions that no answer names.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=20))]
    unrelated: u32,
    /// Repositories the history and the runs work in.
    #[arg(long, default_value_t = REPOSITORIES)]
    repositories: usize,
    /// Branches whose landing no record settles.
    #[arg(long, default_value_t = UNDECIDED)]
    undecided: usize,
    /// Notes answered `queued` in the largest settled run's command queue.
    #[arg(long, default_value_t = 77)]
    queued_notes: usize,
    /// Open human items.
    #[arg(long, default_value_t = 105)]
    human_items: usize,
    /// Also write one run of each state the rest of the host has none of.
    #[arg(long)]
    every_state: bool,
}

#[derive(Args)]
struct Budget {
    figure: Figure,
    /// The program measured; this checkout's `onepipeline` if left out.
    #[arg(long)]
    binary: Option<PathBuf>,
    /// What the synthetic history is drawn from.
    #[arg(long, default_value_t = host::seed())]
    seed: u64,
    /// Where the record goes.
    out: PathBuf,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Figure {
    /// How long each command takes over a host of a real one's size, ten times.
    Seconds,
    /// What each command reads when the same runs stand beside ten times the history.
    Growth,
}

/// The recorded sessions the asked manager launched, at both sizes of the growth budget.
const OWN_SESSIONS: usize = 30;

/// The synthetic host's repositories and undecided branches, unless a caller says otherwise.
const REPOSITORIES: usize = 20;
const UNDECIDED: usize = 45;

/// What a measured program is run with.
#[derive(Args)]
struct Setting {
    /// The program measured: a path, or a name on PATH. This checkout's `onepipeline` if left
    /// out.
    #[arg(long)]
    binary: Option<PathBuf>,
    /// A variable set for the program, as often as wanted.
    #[arg(long = "env", value_name = "NAME=VALUE", value_parser = pair)]
    env: Vec<(String, String)>,
    /// Route the host's repository addresses to its local repositories, for a command that
    /// fetches. A driver always has them.
    #[arg(long)]
    routed: bool,
    /// Have the host's board refuse every write.
    #[arg(long)]
    board_refuses: bool,
}

#[derive(Args)]
struct Measured {
    #[command(flatten)]
    setting: Setting,
    /// Answer the program's GitHub requests from the loopback host, each held this many
    /// milliseconds. Over a synthetic host they always are, held for none unless this says so.
    #[arg(long, value_name = "MS", value_parser = clap::value_parser!(u32).range(0..=60_000))]
    github_delay: Option<u32>,
    /// A shell command that puts back what the measured one changes, run ahead of each
    /// execution.
    #[arg(long, value_name = "SCRIPT")]
    before: Option<String>,
    /// Also name, on stderr, the call paths that read the bytes, hold the memory and use the
    /// processor, from one more execution. The program must have kept its symbols.
    #[arg(long)]
    attribute: bool,
}

#[derive(Args)]
struct OneCommand {
    #[command(flatten)]
    over: Over,
    #[command(flatten)]
    measured: Measured,
    /// A directory, beside the host or the runs root, whose opened files count.
    #[arg(long, value_name = "DIR")]
    watch: Vec<PathBuf>,
    #[arg(long, value_name = "FILE")]
    stdin: Option<PathBuf>,
    /// The command's arguments, after `--`. Over a synthetic host `@large`, `@live`, `@queued`,
    /// `@idle` and `@branch` stand for its own runs and one undecided branch.
    #[arg(last = true, required = true)]
    arguments: Vec<String>,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct Over {
    /// A synthetic host `generate` wrote.
    #[arg(long, value_name = "ROOT")]
    host: Option<PathBuf>,
    /// Any runs root. The command runs in the caller's own environment, and may write there.
    #[arg(long, value_name = "ROOT")]
    runs: Option<PathBuf>,
}

#[derive(Args)]
struct OneDriver {
    /// A synthetic host `generate` wrote.
    #[arg(long, value_name = "ROOT")]
    host: PathBuf,
    #[command(flatten)]
    measured: Measured,
    /// Seconds from the end of the driver's first maintenance sweep to its window's start.
    #[arg(long, default_value_t = 45, value_parser = clap::value_parser!(u64).range(1..))]
    settle: u64,
    /// Seconds the window lasts.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    seconds: u64,
    /// A shell command run as the window opens, in the host's environment and directory, with
    /// HOST_HISTORY_BINARY and HOST_HISTORY_RUN naming the program and the run.
    #[arg(long, value_name = "SCRIPT")]
    during: Option<String>,
    /// Follow the run from the launching process, as a launch without `--detach` does, rather
    /// than run what a detached launch leaves behind.
    #[arg(long)]
    attached: bool,
}

#[derive(Args)]
struct Exec {
    /// A synthetic host `generate` wrote.
    #[arg(long, value_name = "ROOT")]
    host: PathBuf,
    #[command(flatten)]
    setting: Setting,
    /// As `command` takes them.
    #[arg(last = true, required = true)]
    arguments: Vec<String>,
}

fn pair(given: &str) -> Result<(String, String), String> {
    let (name, value) = given.split_once('=').ok_or("a variable is NAME=VALUE")?;
    if name.is_empty() {
        return Err("a variable has a name".into());
    }
    Ok((name.into(), value.into()))
}

pub fn main() -> ExitCode {
    let done = match Cli::parse().verb {
        Verb::Generate(asked) => generate(&asked),
        Verb::Command(asked) => command(&asked),
        Verb::Driver(asked) => driver(&asked),
        Verb::Exec(asked) => exec(&asked),
        Verb::Budget(asked) => budget(&asked),
    };
    done.unwrap_or_else(|reason| {
        eprintln!("host-history: {reason}");
        ExitCode::FAILURE
    })
}

/// The directory this build's programs are in: this one is an example of the same build.
fn built() -> PathBuf {
    let own = std::env::current_exe().expect("this program has a path");
    let build = own.ancestors().nth(2).expect("a build directory");
    build.to_owned()
}

fn programs() -> Programs {
    let built = built();
    Programs {
        onepipeline: built.join("onepipeline"),
        onevcs: built.join("onevcs"),
        fake_claude: built.join("fake-claude"),
    }
}

fn generate(asked: &Generate) -> Outcome<ExitCode> {
    let part = |whole: u64| (whole * u64::from(asked.scale) / 100) as usize;
    let shape = HostShape {
        runs: part(1_000).max(40),
        journal_bytes: part(500_000_000) as u64,
        repositories: asked.repositories,
        sessions: part(6_000).max(60).max(asked.undecided),
        undecided_branches: asked.undecided,
        queued_notes: asked.queued_notes,
        human_items: asked.human_items,
        settled_history_bytes: 0,
        own_sessions: 0,
        seed: host::seed(),
        every_state: asked.every_state,
        unrelated: asked.unrelated as usize,
        idle_bytes: 0,
    };
    let made = host::write(&asked.root, &shape, &programs())?;
    let said = serde_json::json!({
        "shape": made.shape, "journal_bytes": made.journal_bytes,
        "generation_seconds": made.generation_seconds,
    });
    println!("{said}");
    Ok(ExitCode::SUCCESS)
}

impl Setting {
    fn program(&self) -> Outcome<PathBuf> {
        let named = match &self.binary {
            None => built().join("onepipeline"),
            Some(path) if path.components().count() > 1 => path.clone(),
            Some(name) => std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|dir| dir.join(name))
                .find(|path| path.is_file())
                .ok_or_else(|| format!("no {} on PATH", name.display()))?,
        };
        let path =
            std::fs::canonicalize(&named).map_err(|e| format!("{}: {e}", named.display()))?;
        let text = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !text.starts_with(b"\x7fELF") {
            return Err(format!(
                "{} is a script that starts a program\nACTION: name the program itself",
                path.display()
            ));
        }
        Ok(path)
    }

    /// The command line over `host`, in the host's own environment.
    fn over(&self, host: &Host, program: &Path, arguments: &[String], routed: bool) -> Command {
        let mut command = host.command(program);
        command.args(arguments.iter().map(|word| host.named(word)));
        if routed || self.routed {
            command.env("GIT_CONFIG_GLOBAL", &host.routed);
        }
        command.envs(self.env.iter().cloned());
        command
    }
}

/// A host's board refusing every write for as long as this is held.
struct Refusing<'a>(&'a Host);

impl<'a> Refusing<'a> {
    fn asked(host: &'a Host, setting: &Setting) -> Option<Self> {
        setting.board_refuses.then(|| {
            host.board_refuses(true);
            Self(host)
        })
    }
}

impl Drop for Refusing<'_> {
    fn drop(&mut self) {
        self.0.board_refuses(false);
    }
}

/// A directory of this measurement's own, removed with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Outcome<Self> {
        let path = std::env::temp_dir().join(format!("host-history-{}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let path = std::fs::canonicalize(&path).map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The loopback GitHub, started for one measurement and ended with it.
struct Loopback {
    child: Child,
    endpoint: String,
    log: PathBuf,
}

impl Loopback {
    fn start(scratch: &Path, delay_ms: u32) -> Outcome<Self> {
        let dir = scratch.join("loopback");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let log = dir.join("requests");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/e2e/github_loopback.py");
        let child = profile::ending_with_this(&mut Command::new("python3"))
            .arg(source)
            .arg(&dir)
            .env(
                "GITHUB_LOOPBACK_DELAY_SECONDS",
                format!("{}", f64::from(delay_ms) / 1e3),
            )
            .env("GITHUB_LOOPBACK_REQUEST_LOG", &log)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| format!("python3 did not start: {e}"))?;
        let mut loopback = Self {
            child,
            endpoint: String::new(),
            log,
        };
        let began = Instant::now();
        while loopback.endpoint.is_empty() {
            let ended = loopback.child.try_wait().map_err(|e| e.to_string())?;
            if ended.is_some() || began.elapsed() > Duration::from_secs(30) {
                return Err("the loopback GitHub did not say where it answers".into());
            }
            std::thread::sleep(Duration::from_millis(20));
            loopback.endpoint = profile::read_lossy(&dir.join("endpoint"));
        }
        Ok(loopback)
    }

    fn serve(&self, command: &mut Command) {
        let gh = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_history/gh");
        command
            .env("ONEVCS_GH", gh)
            .env("HOST_HISTORY_GITHUB", &self.endpoint);
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn shell(script: Option<&str>, set: impl Fn(&mut Command)) -> Outcome<()> {
    let Some(script) = script else { return Ok(()) };
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    set(&mut command);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let status = command
        .status()
        .map_err(|e| format!("sh did not start: {e}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{script:?} ended with {status}")),
    }
}

/// The arguments as a record names them: every absolute path in one, a script's included, is
/// `PATH`. What is given relative to a directory names nothing of the host.
fn label(arguments: &[String]) -> String {
    let (mut shown, mut before, mut inside) = (String::new(), ' ', false);
    for c in arguments.join(" ").chars() {
        let part_of_a_word = before.is_alphanumeric() || ".:-_".contains(before);
        if c == '/' && !inside && !part_of_a_word {
            shown.push_str("PATH");
            inside = true;
        } else if inside && (c.is_whitespace() || "'\"`;|&<>()".contains(c)) {
            inside = false;
        }
        if !inside {
            shown.push(c);
        }
        before = c;
    }
    shown
}

fn print(record: &Record) {
    println!(
        "{}",
        serde_json::to_string(record).expect("a record is JSON")
    );
}

fn command(asked: &OneCommand) -> Outcome<ExitCode> {
    let measured = &asked.measured;
    let program = measured.setting.program()?;
    let scratch = Scratch::new()?;
    let host = asked.over.host.as_deref().map(Host::read).transpose()?;
    if host.is_none() && (measured.setting.routed || measured.setting.board_refuses) {
        return Err("--routed and --board-refuses are a synthetic host's".into());
    }
    let _standing = host.as_ref().map(Standing::behind).transpose()?;
    let _board = host
        .as_ref()
        .and_then(|host| Refusing::asked(host, &measured.setting));
    let delay = measured.github_delay.or(host.as_ref().map(|_| 0));
    let loopback = delay.map(|delay| Loopback::start(&scratch.0, delay));
    let loopback = loopback.transpose()?;

    let given = asked.over.runs.iter().chain(&asked.watch);
    let mut roots = given
        .map(|root| std::fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display())))
        .collect::<Outcome<Vec<_>>>()?;
    let runs = asked.over.runs.as_ref().map(|_| roots[0].clone());
    roots.extend(host.as_ref().map(|host| host.root.clone()));
    let build = || {
        let mut command = match &host {
            Some(host) => measured
                .setting
                .over(host, &program, &asked.arguments, false),
            None => {
                let mut command = Command::new(&program);
                // Set one by one, because the tracer is handed only what is set here.
                command.args(&asked.arguments).envs(std::env::vars_os());
                command.envs(runs.iter().map(|root| ("ONEPIPELINE_RUNS_DIR", root)));
                command.envs(measured.setting.env.iter().cloned());
                command
            }
        };
        if let Some(loopback) = &loopback {
            loopback.serve(&mut command);
        }
        command
    };
    let before = || shell(measured.before.as_deref(), |_| ());
    let subject = Subject {
        label: label(&asked.arguments),
        command: &build,
        before: &before,
        roots,
        scratch: scratch.0.clone(),
        requests: loopback.as_ref().map(|loopback| loopback.log.clone()),
    };
    let (record, said) = profile::command(&subject, asked.stdin.as_deref())?;
    print(&record);
    if record.exit_status != 0 {
        return Err(format!(
            "the command failed with {}: {}",
            record.exit_status,
            profile::tail(&said)
        ));
    }
    if measured.attribute {
        let attribution = Attribution::of(&program, &scratch.0)?;
        before()?;
        let mut watched = build();
        attribution.watch(&mut watched);
        profile::watched(&mut watched, asked.stdin.as_deref(), &scratch.0)?;
        eprint!("{}", attribution.report()?);
    }
    Ok(ExitCode::SUCCESS)
}

fn driver(asked: &OneDriver) -> Outcome<ExitCode> {
    let measured = &asked.measured;
    let program = measured.setting.program()?;
    let scratch = Scratch::new()?;
    let host = Host::read(&asked.host)?;
    let _standing = Standing::behind(&host)?;
    let _board = Refusing::asked(&host, &measured.setting);
    let loopback = Loopback::start(&scratch.0, measured.github_delay.unwrap_or(0))?;
    let verb = if asked.attached { "adopt" } else { "drive-run" };
    let arguments = [verb.to_owned(), "@idle".to_owned()];
    let over = |arguments: &[String]| {
        let mut command = measured.setting.over(&host, &program, arguments, true);
        loopback.serve(&mut command);
        command
    };
    let build = || over(&arguments);
    let before = || {
        host.restore_idle()?;
        shell(measured.before.as_deref(), |_| ())
    };
    let during = || {
        shell(asked.during.as_deref(), |command| {
            let set = over(&[]);
            command.env_clear().current_dir(&host.root);
            command.envs(
                set.get_envs()
                    .filter_map(|(name, value)| Some((name, value?))),
            );
            command.env("HOST_HISTORY_BINARY", &program);
            command.env("HOST_HISTORY_RUN", &host.idle);
        })
    };
    // The verb ends the run's observers too, which are in process groups of their own.
    let stop = || {
        host.release_observers();
        over(&["stop", "@idle", "--force"].map(str::to_owned))
    };
    let subject = Subject {
        label: format!(
            "{}, {} s from {} s",
            arguments.join(" "),
            asked.seconds,
            asked.settle
        ),
        command: &build,
        before: &before,
        roots: vec![host.root.clone()],
        scratch: scratch.0.clone(),
        requests: Some(loopback.log.clone()),
    };
    let window = Window {
        sweeping: &|| host.sweeping(&host.idle),
        settle: Duration::from_secs(asked.settle),
        length: Duration::from_secs(asked.seconds),
        during: &during,
        stop: &stop,
    };
    print(&profile::driver(&subject, &window)?);
    if measured.attribute {
        let attribution = Attribution::of(&program, &scratch.0)?;
        before()?;
        let mut watched = build();
        attribution.watch(&mut watched);
        let mut running = profile::Running::start(watched, &scratch.0)?;
        window.open(&mut running)?;
        attribution.restart()?;
        during()?;
        running.stay(window.length)?;
        attribution.settle();
        let report = attribution.report()?;
        running.end(&stop)?;
        eprint!("{report}");
    }
    host.restore_idle()?;
    Ok(ExitCode::SUCCESS)
}

fn exec(asked: &Exec) -> Outcome<ExitCode> {
    let program = asked.setting.program()?;
    let scratch = Scratch::new()?;
    let host = Host::read(&asked.host)?;
    let _standing = Standing::behind(&host)?;
    let _board = Refusing::asked(&host, &asked.setting);
    let loopback = Loopback::start(&scratch.0, 0)?;
    let mut command = asked.setting.over(&host, &program, &asked.arguments, false);
    loopback.serve(&mut command);
    let status = profile::ending_with_this(&mut command)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

/// The commands a person asks the whole host with, and the one each budget also asks of a run.
const HOST_READS: [(&str, &[&str]); 5] = [
    ("runs", &["runs"]),
    ("goals", &["goals"]),
    ("unwatched", &["unwatched", "--session", host::SESSION]),
    ("unpublished", &["unpublished", "--session", host::SESSION]),
    ("next", &["next", "@queued"]),
];
const RUN_READ: (&str, &[&str]) = ("status", &["status", "@live"]);

/// What `unwatched` ends with where the session it is asked about owes work.
const UNWATCHED_OWED: i32 = 6;

/// How many times each command is timed for the seconds budget.
const TIMES: usize = 10;

fn budget(asked: &Budget) -> Outcome<ExitCode> {
    let scratch = Scratch::new()?;
    let program = asked.binary.clone().unwrap_or(programs().onepipeline);
    let program =
        std::fs::canonicalize(&program).map_err(|e| format!("{}: {e}", program.display()))?;
    let measured_host = |shape: &HostShape, commands: &[(&str, &[&str])], count: Count| {
        measured_host(&scratch.0, &program, shape, commands, count)
    };
    let full = HostShape {
        runs: 1_000,
        journal_bytes: 500_000_000,
        repositories: REPOSITORIES,
        sessions: 6_000,
        undecided_branches: UNDECIDED,
        queued_notes: 77,
        human_items: 105,
        settled_history_bytes: 0,
        own_sessions: 0,
        seed: asked.seed,
        every_state: false,
        unrelated: 1,
        idle_bytes: 0,
    };
    let record = match asked.figure {
        Figure::Seconds => {
            let commands = HOST_READS.as_slice();
            serde_json::json!({
                "schema": 1, "times": TIMES,
                "host": measured_host(&full, commands, Count::Times(TIMES))?,
            })
        }
        Figure::Growth => {
            let few = HostShape {
                runs: 100,
                journal_bytes: 50_000_000,
                sessions: 600,
                own_sessions: OWN_SESSIONS,
                human_items: 0,
                ..full
            };
            let many = HostShape {
                sessions: 6_000,
                settled_history_bytes: 450_000_000,
                ..few.clone()
            };
            let commands = [HOST_READS.as_slice(), &[RUN_READ]].concat();
            serde_json::json!({
                "schema": 1,
                "few": measured_host(&few, &commands, Count::Calls)?,
                "many": measured_host(&many, &commands, Count::Calls)?,
            })
        }
    };
    if let Some(dir) = asked.out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&asked.out, format!("{record}\n"))
        .map_err(|e| format!("{}: {e}", asked.out.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// What is wanted of each command: so many timings, or one execution's bytes and opens.
#[derive(Clone, Copy)]
enum Count {
    Times(usize),
    Calls,
}

/// Write a host of `shape`, measure `commands` over it, and remove it.
fn measured_host(
    scratch: &Path,
    program: &Path,
    shape: &HostShape,
    commands: &[(&str, &[&str])],
    count: Count,
) -> Outcome<serde_json::Value> {
    let root = Scratch(scratch.join("host"));
    let host = host::write(&root.0, shape, &programs())?;
    let _standing = Standing::behind(&host)?;
    let apart = Scratch(scratch.join("measured"));
    std::fs::create_dir_all(&apart.0).map_err(|e| e.to_string())?;
    let loopback = Loopback::start(&apart.0, 0)?;
    let measure = |arguments: &[&str], count: Count| -> Outcome<Record> {
        let build = || {
            let mut command = host.command(program);
            command.args(arguments.iter().map(|word| host.named(word)));
            loopback.serve(&mut command);
            command
        };
        let subject = Subject {
            label: arguments.join(" "),
            command: &build,
            before: &|| Ok(()),
            roots: vec![host.root.clone()],
            scratch: apart.0.clone(),
            requests: None,
        };
        let (record, said) = match count {
            Count::Times(_) => profile::timed(&subject, None)?,
            Count::Calls => profile::command(&subject, None)?,
        };
        // `unwatched` ends with its own code where a session owes work, as this one does.
        let owing = arguments[0] == "unwatched" && record.exit_status == UNWATCHED_OWED;
        if record.exit_status != 0 && !owing {
            return Err(format!(
                "{} failed: {}",
                subject.label,
                profile::tail(&said)
            ));
        }
        Ok(record)
    };
    // A host in use has listed its runs before: the first listing folds each of them once.
    let first = measure(&["goals"], Count::Times(1))?;
    for (_, arguments) in commands {
        measure(arguments, Count::Times(1))?;
    }
    let mut measured = serde_json::Map::new();
    for (name, arguments) in commands {
        let times = match count {
            Count::Times(times) => times,
            Count::Calls => 1,
        };
        let records = (0..times)
            .map(|_| measure(arguments, count))
            .collect::<Outcome<Vec<Record>>>()?;
        measured.insert((*name).to_owned(), serde_json::json!(records));
    }
    Ok(serde_json::json!({
        "shape": host.shape, "journal_bytes": host.journal_bytes,
        "generation_seconds": host.generation_seconds,
        "own": {"sessions": host.own.0, "stream_bytes": host.own.1},
        "first_goals_seconds": first.wall_seconds,
        "load": profile::read_lossy(Path::new("/proc/loadavg")).split(' ').next(),
        "commands": measured,
    }))
}
