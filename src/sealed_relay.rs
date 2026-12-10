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
    let mut stdin = String::new();
    if !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().read_to_string(&mut stdin);
    }
    let id = request_id();
    let request = RelayRequest {
        verb,
        args: args[1..].to_vec(),
        stdin,
    };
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
                        let response = match serde_json::from_str::<RelayRequest>(&text) {
                            Ok(request) if admits(&request.verb) => {
                                submit(&program, &env, &request)
                            }
                            _ => RelayResponse {
                                exit: crate::error::EXIT_REFUSED,
                                stdout: String::new(),
                                stderr: "onepipeline: refused: the relay admits only ask, \
                                         surface, decline-ruling, reply and the human-item verbs\n"
                                    .to_owned(),
                            },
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
