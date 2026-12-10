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

use super::{
    RelayRequest, RelayResponse, RelayVerb, FOLLOW_UP_DRAFT_UNCONFIGURED, RELAYED_ENV,
    RELAY_FOLLOW_UP_DRAFT_ENV, RELAY_SPOOL_ENV,
};

/// How often either half looks at the spool.
const POLL: Duration = Duration::from_millis(100);

/// The largest request the relay reads, in bytes: a sandbox fills no more of the
/// relay's memory than this per request.
pub const MAX_REQUEST_BYTES: u64 = 4 * 1024 * 1024;

/// How many requests the relay runs at once; the rest wait in the spool, so a
/// sandbox spooling many starts no more processes outside it than this.
pub const MAX_IN_FLIGHT: usize = 8;

/// The verbs the relay admits: [`super::RELAY_VERBS`], the human-item verbs and
/// `follow-up-draft`.
pub fn admits(verb: &str) -> bool {
    RelayVerb::named(verb).is_some()
}

/// A request's name in the spool: unique to this process and moment.
fn request_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Write `value` to `path` by rename, so a reader never meets half a document. The
/// partial is a name of this write's own, created afresh: it never opens a file or
/// a link already standing in the spool, and the rename replaces whatever stands at
/// `path` rather than writing through it.
fn write_renamed(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let partial = path.with_extension(format!("{}.partial", request_id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&partial)?;
    file.write_all(&serde_json::to_vec(value).map_err(std::io::Error::other)?)?;
    file.sync_all()?;
    std::fs::rename(partial, path)
}

/// Read the request at `path` only where it is a regular file with one link, at
/// most [`MAX_REQUEST_BYTES`] of UTF-8: never through a symlink or a hard link a
/// sandboxed process planted, from a pipe or device, or past the bound.
fn read_request(path: &Path) -> std::io::Result<String> {
    let refused = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, why.to_owned());
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a spooled request is a link",
        ));
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(refused("a spooled request is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(refused("a spooled request is a hard link"));
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_REQUEST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_REQUEST_BYTES {
        return Err(refused("a spooled request is too large"));
    }
    String::from_utf8(bytes).map_err(|_| refused("a spooled request is not UTF-8"))
}

/// One of a spool's directories, held by descriptor where the platform allows, so
/// a sandboxed process that swaps it for a link once the relay serves it moves
/// nothing the relay reads or writes; elsewhere refused where it is a link.
struct Anchored {
    path: PathBuf,
    #[cfg(target_os = "linux")]
    _held: std::fs::File,
}

impl Anchored {
    fn at(dir: &Path) -> std::io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(dir)?;
            Ok(Self {
                path: PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd())),
                _held: held,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let metadata = std::fs::symlink_metadata(dir)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "a spool directory is a link or no directory",
                ));
            }
            Ok(Self {
                path: dir.to_path_buf(),
            })
        }
    }
}

/// `verb args…` parsed as this binary parses its own command line.
fn parsed(verb: RelayVerb, args: &[String]) -> Result<crate::cli::Command, clap::Error> {
    use clap::Parser;
    crate::cli::Cli::try_parse_from(
        std::iter::once("onepipeline")
            .chain(std::iter::once(verb.as_str()))
            .chain(args.iter().map(String::as_str)),
    )
    .map(|cli| cli.command)
}

/// The path a human-item write's `--input` names for its standard input.
const STDIN_PATH: &str = crate::human_items::STDIN_INPUT;

/// The path a parsed relay verb would read, and whether it names a flow: what the
/// serving half, outside the sandbox, must never do on a sandboxed process's behalf.
/// A human-item write's `--input -` is its standard input, and reads no path.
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
            }
            .filter(|path| *path != Path::new(STDIN_PATH));
            (args.sample.as_deref().or(path), false)
        }
        _ => (None, false),
    }
}

/// A request's arguments with any file it names read here, inside the sandbox,
/// and carried as its standard input instead — so the serving half never reads a
/// path a sandboxed process names — and that input, or standard input where no
/// file is named. An unreadable file or input refuses rather than sending part of it.
fn inlined(verb: RelayVerb, args: &[String]) -> std::result::Result<(Vec<String>, String), String> {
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
    // A human-item write's `--input` is required, so its file is named `-`, read
    // from standard input on the relay's side.
    if let Some(at) = kept
        .iter()
        .position(|arg| *arg == format!("--input={path}"))
    {
        kept[at] = format!("--input={STDIN_PATH}");
    } else if let Some(at) = kept
        .windows(2)
        .position(|pair| pair[0] == "--input" && pair[1] == path)
    {
        kept[at + 1] = STDIN_PATH.to_owned();
    } else if let Some(at) = kept.iter().position(|arg| *arg == flag) {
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

/// Why the serving half refuses `request`, where it does: arguments this binary
/// would not parse, or a request that would have it read a path or reach a flow
/// on a sandboxed process's behalf. A verb it does not admit never parses as a
/// request at all, and a `follow-up-draft`'s arguments are never parsed here.
fn refusal(request: &RelayRequest) -> Option<String> {
    match parsed(request.verb, &request.args) {
        Err(why) => Some(format!("the relayed arguments do not parse: {why}")),
        // A watch advances a manager session's delivery cursor and may never end.
        Ok(crate::cli::Command::HumanItems(args))
            if matches!(
                args.command,
                crate::human_items::HumanItemsCommand::Watch { .. }
            ) =>
        {
            Some("the relay runs no human-items watch for a sandboxed process".to_owned())
        }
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
    let verb = RelayVerb::named(args.first()?).filter(|verb| *verb != RelayVerb::FollowUpDraft)?;
    let (args, stdin) = match inlined(verb, &args[1..]) {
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

/// What a `follow-up-draft` request's command is run with, besides the relay's own
/// environment: the values the dispatch record names, laid over it whatever the
/// sandbox's environment held, and the working directory.
#[derive(Debug, Clone)]
pub(crate) struct FollowUp {
    /// `ONEHARNESS_DOMAIN`, the live area's variables, the run and the node.
    pub(crate) env: Vec<(String, String)>,
    /// The run's launch checkout.
    pub(crate) dir: PathBuf,
}

/// Run a `follow-up-draft` request: the command the relay's own
/// [`RELAY_FOLLOW_UP_DRAFT_ENV`] names — an absolute path, never one the request
/// names — with the request's arguments as its argv and no shell, its input on
/// standard input, in `follow_up.dir`, under the relay's environment with the
/// spool removed and `follow_up.env` and [`RELAYED_ENV`] set. Answered with the
/// command's exit and standard error, and none of its standard output.
fn follow_up_draft(follow_up: &FollowUp, request: &RelayRequest) -> RelayResponse {
    let refused = |why: String| RelayResponse {
        exit: crate::error::EXIT_REFUSED,
        stdout: String::new(),
        stderr: format!("onepipeline: refused: {why}\n"),
    };
    let Some(program) = std::env::var_os(RELAY_FOLLOW_UP_DRAFT_ENV)
        .map(PathBuf::from)
        .filter(|program| program.is_absolute())
    else {
        return refused(format!(
            "{FOLLOW_UP_DRAFT_UNCONFIGURED}: this relay's {RELAY_FOLLOW_UP_DRAFT_ENV} names no \
             absolute command, so nothing ran"
        ));
    };
    let child = std::process::Command::new(&program)
        .args(&request.args)
        .current_dir(&follow_up.dir)
        .env_remove(RELAY_SPOOL_ENV)
        .envs(
            follow_up
                .env
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .env(RELAYED_ENV, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(why) => {
            return refused(format!(
                "the follow-up-draft command could not start: {why}"
            ))
        }
    };
    // Written beside the wait, so a command that writes its standard error before it
    // reads all of its input never blocks the relay on a full pipe.
    let input = child.stdin.take().map(|mut stdin| {
        let text = request.stdin.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        })
    });
    let output = child.wait_with_output();
    if let Some(input) = input {
        let _ = input.join();
    }
    match output {
        Ok(output) => RelayResponse {
            exit: output.status.code().unwrap_or(crate::error::EXIT_REFUSED),
            stdout: String::new(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(why) => refused(format!("the follow-up-draft command did not finish: {why}")),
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
    /// the direct path, outside the sandbox — or, for a `follow-up-draft`, as
    /// [`follow_up_draft`] runs it under `follow_up`, and answered in `out/`.
    pub(crate) fn serve(
        spool: PathBuf,
        env: Vec<(String, String)>,
        program: PathBuf,
        follow_up: FollowUp,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        // Anchored before the command it serves starts, so what it reads and writes
        // is the spool as the engine laid it out, whatever a sandbox does to it after.
        let anchored = Anchored::at(&spool.join("in"))
            .and_then(|inbox| Ok((inbox, Anchored::at(&spool.join("out"))?)));
        let serving = std::thread::spawn(move || {
            let Ok((inbox, outbox)) = anchored else {
                eprintln!("onepipeline: the relay spool is not two directories; nothing is served");
                return;
            };
            let in_flight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            while !stopping.load(Ordering::SeqCst) {
                let mut spooled: Vec<PathBuf> = std::fs::read_dir(&inbox.path)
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
                    if stopping.load(Ordering::SeqCst)
                        || in_flight.load(Ordering::SeqCst) >= MAX_IN_FLIGHT
                    {
                        break;
                    }
                    let Some(id) = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                    else {
                        continue;
                    };
                    let read = read_request(&path);
                    // Claimed before it runs, so no request is submitted twice; an entry
                    // that is unreadable is claimed too — unlinking the entry itself,
                    // never what it points at — and answered refused, so its sender
                    // never waits on it and it is never read again.
                    if std::fs::remove_file(&path).is_err() {
                        continue;
                    }
                    let answer = outbox.path.join(format!("{id}.json"));
                    let (env, program, follow_up) =
                        (env.clone(), program.clone(), follow_up.clone());
                    let held = Arc::clone(&in_flight);
                    held.fetch_add(1, Ordering::SeqCst);
                    std::thread::spawn(move || {
                        let refused = |why: &str| RelayResponse {
                            exit: crate::error::EXIT_REFUSED,
                            stdout: String::new(),
                            stderr: format!("onepipeline: refused: {why}\n"),
                        };
                        let response = match read {
                            Err(why) => refused(&format!("the spooled request: {why}")),
                            Ok(text) => match serde_json::from_str::<RelayRequest>(&text) {
                                Ok(request) if request.verb == RelayVerb::FollowUpDraft => {
                                    follow_up_draft(&follow_up, &request)
                                }
                                Ok(request) => match refusal(&request) {
                                    Some(why) => refused(&why),
                                    None => submit(&program, &env, &request),
                                },
                                Err(_) => refused(
                                    "the relay request is not a {verb, args, stdin} document \
                                     naming ask, surface, decline-ruling, reply, the \
                                     human-item verbs or follow-up-draft",
                                ),
                            },
                        };
                        let _ = write_renamed(&answer, &response);
                        held.fetch_sub(1, Ordering::SeqCst);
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
        .arg(request.verb.as_str())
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
    // No dispatch record stands behind this relay: a `follow-up-draft` runs under
    // the relay's own environment, which whoever started it set, in its own
    // working directory.
    let dir = std::env::current_dir().map_err(|source| crate::Error::Ledger {
        path: PathBuf::from("."),
        source,
    })?;
    let relay = Relay::serve(
        spool.to_path_buf(),
        Vec::new(),
        me,
        FollowUp {
            env: Vec::new(),
            dir,
        },
    );
    let status = std::process::Command::new(program)
        .args(args)
        .env(RELAY_SPOOL_ENV, spool)
        .status()
        .map_err(|why| crate::Error::Invalid(format!("relay could not start {program}: {why}")))?;
    drop(relay);
    Ok(status.code().unwrap_or(crate::error::EXIT_REFUSED))
}
