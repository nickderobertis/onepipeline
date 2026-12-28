//! The host's `sealed_export_command`: run before every preparation of a sealed
//! branch's export, so content that went stale after the branch was last screened can
//! be refreshed before the export checks read it.
//!
//! It runs outside the harness sandbox, in the session worktree. A command that does
//! not exit 0 holds the branch; one that does leaves the engine to prepare and check
//! whatever the worktree then holds.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer};

use super::hold_reason::{ExportCommandEnding, HeldBy};
use super::Live;
use crate::executor::CancellationToken;
use crate::filter::Argv;
use crate::ledger::{LaunchRecord, RunPaths};

/// The host configuration's key naming the command.
pub(crate) const KEY: &str = "sealed_export_command";

/// How long the command may run where the configuration states no timeout.
const DEFAULT_TIMEOUT_SECONDS: NonZeroU64 = match NonZeroU64::new(600) {
    Some(seconds) => seconds,
    None => unreachable!(),
};

/// How long a stopped command's processes are waited for: the session does not close
/// over one still working in its worktree.
const STOPPED_WITHIN: Duration = Duration::from_secs(5);

/// The command as the host's configuration states it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportCommand {
    #[serde(deserialize_with = "command")]
    command: Argv,
    #[serde(default = "default_timeout")]
    timeout_seconds: NonZeroU64,
}

fn default_timeout() -> NonZeroU64 {
    DEFAULT_TIMEOUT_SECONDS
}

fn command<'de, D: Deserializer<'de>>(reader: D) -> Result<Argv, D::Error> {
    Argv::new(Vec::deserialize(reader)?).map_err(|_| {
        serde::de::Error::custom(format!(
            "`{KEY}.command` names no program: list the program to run, then its arguments"
        ))
    })
}

/// The command the configuration governing the run's launch directory names now, and that
/// directory.
///
/// # Errors
///
/// The launch record or the configuration that could not be read, in words.
pub(crate) fn configured(paths: &RunPaths) -> Result<(Option<ExportCommand>, PathBuf), String> {
    let launch =
        crate::ledger::read_json::<LaunchRecord>(&paths.launch()).map_err(|why| why.to_string())?;
    // A record from before launches recorded their directory names none.
    let dir = if launch.dir.as_os_str().is_empty() {
        std::env::current_dir().map_err(|why| format!("the working directory: {why}"))?
    } else {
        launch.dir
    };
    let command = crate::human_items::config::sealed_export_command(&dir)?;
    Ok((command, dir))
}

/// Why a branch is not prepared.
pub(crate) enum Stopped {
    /// The command held it.
    Held(HeldBy),
    /// The node was cancelled while the command ran.
    Cancelled,
}

/// One closeout's runs of the command: whose branch it is and where it stands.
pub(crate) struct BeforeExport<'a> {
    pub(crate) paths: &'a RunPaths,
    pub(crate) node: &'a str,
    pub(crate) live: &'a Live,
    pub(crate) worktree: &'a Path,
    pub(crate) cancel: &'a CancellationToken,
}

impl BeforeExport<'_> {
    /// Run the command the host names now, if it names one, and add to `history_ids` each
    /// sealed session it wrote: the branch's content may come from those too.
    ///
    /// The configuration is read at every call, so a run already launched, or one a new
    /// driver adopts, runs the command its host names at that moment.
    ///
    /// # Errors
    ///
    /// Why the branch must not be prepared.
    pub(crate) fn run(&self, history_ids: &mut Vec<String>) -> Result<(), Stopped> {
        let held = |ending, why: String| {
            // The command's own output is never repeated: it may hold protected content.
            eprintln!(
                "onepipeline: node '{}': its branch is held, because {why}",
                self.node
            );
            Err(Stopped::Held(HeldBy::SealedExportCommand { ending }))
        };
        let (configured, dir) = match configured(self.paths) {
            Ok((Some(configured), dir)) => (configured, dir),
            Ok((None, _)) => return Ok(()),
            // Which command to run is unknown, so exporting could skip one the host names.
            Err(why) => {
                return held(
                    ExportCommandEnding::Misconfigured,
                    format!("the host's configuration could not be read for its {KEY}: {why}"),
                )
            }
        };
        let program = configured.command.program_from(&dir);
        let _span = crate::spans::child(program.as_os_str());
        let spawned = std::process::Command::new(&program)
            .args(configured.command.arguments())
            .current_dir(self.worktree)
            // No relay serves the spool once the dispatch has ended, so a send made through
            // it would wait for an answer nobody writes.
            .env_remove(super::RELAY_SPOOL_ENV)
            .envs(
                self.live
                    .unsandboxed_env(Some(&self.paths.run), Some(self.node)),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(why) => {
                return held(
                    ExportCommandEnding::NotStarted,
                    format!("the {KEY} {} could not start: {why}", program.display()),
                )
            }
        };
        let deadline = crate::hooks::deadline_after(configured.timeout_seconds);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(status)) => {
                    return held(
                        ExportCommandEnding::Failed,
                        format!("the {KEY} {} ended with {status}", program.display()),
                    )
                }
                Ok(None) if self.cancel.is_cancelled() => {
                    self.stop(&mut child);
                    return Err(Stopped::Cancelled);
                }
                Ok(None) if deadline.is_some_and(|deadline| Instant::now() >= deadline) => {
                    self.stop(&mut child);
                    return held(
                        ExportCommandEnding::TimedOut,
                        format!(
                            "the {KEY} {} was still running after {} seconds",
                            program.display(),
                            configured.timeout_seconds
                        ),
                    );
                }
                Ok(None) => std::thread::sleep(crate::hooks::POLL),
                // llmlint: ignore[changed_behavior_has_e2e] a host that cannot answer a wait on a process this one started is a fault no journey can stage; it takes the arms above's stop and hold, which `tests/e2e/sealed_command.rs` drives.
                Err(why) => {
                    self.stop(&mut child);
                    return held(
                        ExportCommandEnding::Failed,
                        format!(
                            "the {KEY} {} could not be waited for: {why}",
                            program.display()
                        ),
                    );
                }
            }
        }
        for id in self.live.history_ids() {
            if !history_ids.contains(&id) {
                history_ids.push(id);
            }
        }
        Ok(())
    }

    /// Stop the command's process tree, and clear the index lock a `git` ended with it left:
    /// the session could not commit the work it holds over one, and closing would lose it.
    fn stop(&self, child: &mut std::process::Child) {
        let _ = crate::sys::stop_and_confirm(&[child.id()], crate::sys::Stop::Now, STOPPED_WITHIN);
        let _ = child.kill();
        let _ = child.wait();
        let lock = std::process::Command::new("git")
            .arg("-C")
            .arg(self.worktree)
            .args([
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "index.lock",
            ])
            .output();
        if let Ok(lock) = lock {
            let _ = std::fs::remove_file(String::from_utf8_lossy(&lock.stdout).trim_end());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_setting_naming_no_program_or_no_time_or_an_unknown_key_is_refused() {
        for (setting, said) in [
            (json!({"command": []}), "names no program"),
            (json!({"command": [" "]}), "names no program"),
            (json!({"timeout_seconds": 5}), "command"),
            (
                json!({"command": ["true"], "timeout_seconds": 0}),
                "nonzero",
            ),
            (json!({"command": ["true"], "timeout": 5}), "timeout"),
        ] {
            let refused = serde_json::from_value::<ExportCommand>(setting).unwrap_err();
            assert!(refused.to_string().contains(said), "{refused}");
        }
    }

    /// The contract's block states the command and the timeout one naming none is given.
    #[test]
    fn a_command_naming_no_timeout_is_given_the_one_the_contract_states() {
        let contract = include_str!("../docs/contract.md");
        let block = contract
            .split("```yaml sealed-export-command\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("the contract states the setting");
        let read = |text: &str| -> ExportCommand {
            let file: serde_json::Value = crate::yaml::from_str(text).expect("the block is YAML");
            serde_json::from_value(file[KEY].clone()).expect("the setting reads")
        };
        let stated = read(block);
        let unstated: String = block
            .lines()
            .filter(|line| !line.contains("timeout_seconds"))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_ne!(unstated, block);
        assert_eq!(read(&unstated), stated);
    }
}
