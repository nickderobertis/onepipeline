//! The relay, a sealed sandbox's one way out: a sealed process writes only its live
//! area, so its sends leave by spool. The client half runs inside the sandbox and
//! spools a verb; the serving half runs outside it, beside the dispatch, and submits
//! each through the direct path — the export checks, the text-free item, the
//! blocking answer — then answers the spool.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::{RelayRequest, RelayResponse, RELAY_SPOOL_ENV, RELAY_VERBS};

/// How often either half looks at the spool.
const POLL: Duration = Duration::from_millis(100);

/// The verbs the relay admits: [`RELAY_VERBS`] and the human-item verbs.
pub fn admits(verb: &str) -> bool {
    RELAY_VERBS.contains(&verb) || verb == "human-items"
}

/// A request's name in the spool: unique to this process and moment.
fn request_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Write `value` to `path` by rename, so a reader never meets half a document.
fn write_renamed(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = std::fs::File::create(&partial)?;
    file.write_all(&serde_json::to_vec(value).map_err(std::io::Error::other)?)?;
    file.sync_all()?;
    std::fs::rename(partial, path)
}

/// `verb args…` parsed as this binary parses its own command line.
fn parsed(verb: &str, args: &[String]) -> Result<crate::cli::Command, clap::Error> {
    use clap::Parser;
    crate::cli::Cli::try_parse_from(
        std::iter::once("onepipeline")
            .chain(std::iter::once(verb))
            .chain(args.iter().map(String::as_str)),
    )
    .map(|cli| cli.command)
}

/// The path a parsed relay verb would read, and whether it names a flow: what the
/// serving half, outside the sandbox, must never do on a sandboxed process's behalf.
fn reaches(command: &crate::cli::Command) -> (Option<&Path>, bool) {
    use crate::cli::Command;
    use crate::human_items::HumanItemsCommand;
    match command {
        Command::Ask(args) => (args.file.as_deref(), false),
        Command::Surface(args) => (args.file.as_deref(), args.flow.is_some()),
        Command::DeclineRuling(args) => (args.file.as_deref(), false),
        Command::Reply(args) => (args.file.as_deref(), args.flow.is_some()),
        Command::HumanItems(args) => {
            let path = match &args.command {
                HumanItemsCommand::Raise { input, context, .. } => {
                    input.as_deref().or(context.as_deref())
                }
                HumanItemsCommand::AnswerBatch { input, .. } => Some(input.as_path()),
                _ => None,
            };
            (args.sample.as_deref().or(path), false)
        }
        _ => (None, false),
    }
}

/// A request's arguments with any file it names read here, inside the sandbox,
/// and carried as its standard input instead — so the serving half never reads a
/// path a sandboxed process names — and that input, or standard input where no
/// file is named. An unreadable file or input refuses rather than sending part of it.
fn inlined(verb: &str, args: &[String]) -> std::result::Result<(Vec<String>, String), String> {
    let file = parsed(verb, args)
        .ok()
        .and_then(|command| reaches(&command).0.map(Path::to_path_buf));
    let Some(file) = file else {
        let mut stdin = String::new();
        if !std::io::stdin().is_terminal() {
            std::io::stdin()
                .read_to_string(&mut stdin)
                .map_err(|why| format!("cannot read standard input: {why}"))?;
        }
        return Ok((args.to_vec(), stdin));
    };
    let path = file.to_string_lossy().into_owned();
    let stdin =
        std::fs::read_to_string(&file).map_err(|why| format!("cannot read {path}: {why}"))?;
    let mut kept = args.to_vec();
    let flag = format!("--file={path}");
    if let Some(at) = kept.iter().position(|arg| *arg == flag) {
        kept.remove(at);
    } else if let Some(at) = kept
        .windows(2)
        .position(|pair| pair[0] == "--file" && pair[1] == path)
    {
        kept.drain(at..at + 2);
    } else if let Some(at) = kept.iter().rposition(|arg| *arg == path) {
        kept.remove(at);
    }
    Ok((kept, stdin))
}

/// Why the serving half refuses `request`, where it does: a verb it does not
/// admit, arguments this binary would not parse, or a request that would have it
/// read a path or reach a flow on a sandboxed process's behalf.
fn refusal(request: &RelayRequest) -> Option<String> {
    if !admits(&request.verb) {
        return Some(
            "the relay admits only ask, surface, decline-ruling, reply and the human-item verbs"
                .to_owned(),
        );
    }
    match parsed(&request.verb, &request.args) {
        Err(why) => Some(format!("the relayed arguments do not parse: {why}")),
        Ok(command) => match reaches(&command) {
            (None, false) => None,
            _ => Some(
                "the relay reads no file and reaches no flow for a sandboxed process".to_owned(),
            ),
        },
    }
}

/// The client half: where this process runs in a domain under a relay spool and was
/// asked for a verb the relay admits, spool it, wait for its answer, print it as a
/// direct call would, and answer the exit code. `None` everywhere else.
#[must_use]
pub fn client_from_env() -> Option<i32> {
    let spool = std::env::var_os(RELAY_SPOOL_ENV).map(PathBuf::from)?;
    super::send::ambient()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verb = args.first()?.clone();
    if !admits(&verb) {
        return None;
    }
    let (args, stdin) = match inlined(&verb, &args[1..]) {
        Ok(inlined) => inlined,
        Err(why) => {
            eprintln!("onepipeline: refused: {why}");
            return Some(crate::error::EXIT_REFUSED);
        }
    };
    let id = request_id();
    let request = RelayRequest { verb, args, stdin };
    if let Err(why) = write_renamed(&spool.join("in").join(format!("{id}.json")), &request) {
        eprintln!("onepipeline: the relay spool could not be written: {why}");
        return Some(crate::error::EXIT_REFUSED);
    }
    let answer = spool.join("out").join(format!("{id}.json"));
    loop {
        if let Ok(text) = std::fs::read_to_string(&answer) {
            if let Ok(response) = serde_json::from_str::<RelayResponse>(&text) {
                let _ = std::fs::remove_file(&answer);
                print!("{}", response.stdout);
                eprint!("{}", response.stderr);
                return Some(response.exit);
            }
        }
        std::thread::sleep(POLL);
    }
}

/// The serving half of one spool, held for as long as the dispatch it serves runs.
/// Dropping it stops it: nothing spooled after that is ever submitted.
#[derive(Debug)]
pub(crate) struct Relay {
    stop: Arc<AtomicBool>,
    serving: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    /// Serve `spool`: each admitted request is run as `program <verb> <args…>` with
    /// `env` laid over this process's environment and the spool variable removed —
    /// the direct path, outside the sandbox — and answered in `out/`.
    pub(crate) fn serve(spool: PathBuf, env: Vec<(String, String)>, program: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let serving = std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let mut spooled: Vec<PathBuf> = std::fs::read_dir(spool.join("in"))
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| entry.path())
                            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                            .collect()
                    })
                    .unwrap_or_default();
                spooled.sort();
                for path in spooled {
                    if stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let (Some(id), Ok(text)) = (
                        path.file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned()),
                        std::fs::read_to_string(&path),
                    ) else {
                        continue;
                    };
                    // Claimed before it runs, so no request is submitted twice.
                    if std::fs::remove_file(&path).is_err() {
                        continue;
                    }
                    let answer = spool.join("out").join(format!("{id}.json"));
                    let (env, program) = (env.clone(), program.clone());
                    std::thread::spawn(move || {
                        let refused = |why: &str| RelayResponse {
                            exit: crate::error::EXIT_REFUSED,
                            stdout: String::new(),
                            stderr: format!("onepipeline: refused: {why}\n"),
                        };
                        let response = match serde_json::from_str::<RelayRequest>(&text) {
                            Ok(request) => match refusal(&request) {
                                Some(why) => refused(&why),
                                None => submit(&program, &env, &request),
                            },
                            Err(_) => {
                                refused("the relay request is not a {verb, args, stdin} document")
                            }
                        };
                        let _ = write_renamed(&answer, &response);
                    });
                }
                std::thread::sleep(POLL);
            }
        });
        Self {
            stop,
            serving: Some(serving),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(serving) = self.serving.take() {
            let _ = serving.join();
        }
    }
}

/// Run one request through the direct path.
fn submit(program: &Path, env: &[(String, String)], request: &RelayRequest) -> RelayResponse {
    let mut command = std::process::Command::new(program);
    command
        .arg(&request.verb)
        .args(&request.args)
        .envs(
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .env_remove(RELAY_SPOOL_ENV)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = command.spawn().and_then(|mut child| {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(request.stdin.as_bytes());
        }
        child.wait_with_output()
    });
    match child {
        Ok(output) => RelayResponse {
            exit: output.status.code().unwrap_or(crate::error::EXIT_REFUSED),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(why) => RelayResponse {
            exit: crate::error::EXIT_REFUSED,
            stdout: String::new(),
            stderr: format!("onepipeline: the relay could not submit the request: {why}\n"),
        },
    }
}

/// `onepipeline relay --spool <dir> -- <command…>`: run `command` beside a relay
/// serving `spool`, the child told the spool, and exit as the command did. Nothing
/// it spools after it exits is submitted.
///
/// # Errors
///
/// A spool that cannot be made, and a command that cannot be started.
pub fn run(spool: &Path, command: &[String]) -> crate::Result<i32> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| crate::Error::Invalid("relay names no command to run".to_owned()))?;
    for dir in ["in", "out"] {
        std::fs::create_dir_all(spool.join(dir)).map_err(|source| crate::Error::Ledger {
            path: spool.join(dir),
            source,
        })?;
    }
    let me = std::env::current_exe().map_err(|source| crate::Error::Ledger {
        path: PathBuf::from("onepipeline"),
        source,
    })?;
    let relay = Relay::serve(spool.to_path_buf(), Vec::new(), me);
    let status = std::process::Command::new(program)
        .args(args)
        .env(RELAY_SPOOL_ENV, spool)
        .status()
        .map_err(|why| crate::Error::Invalid(format!("relay could not start {program}: {why}")))?;
    drop(relay);
    Ok(status.code().unwrap_or(crate::error::EXIT_REFUSED))
}
