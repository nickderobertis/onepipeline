//! `onepipeline hook migrate`: moving a run's launch-recorded hook onto a
//! replacement, for good, without touching the launch record.
//!
//! A run replays the hooks its launch recorded for as long as it lives, so once a
//! host retires one of those executables every later reply review, adoption,
//! dispatch and run-end hook of the run fails. This is the recovery: a validated,
//! journalled `hook-migrated` record naming the replacement, which the fold keeps
//! ([`crate::projection::RunState::migrated_hooks`]) and every reader of a hook
//! overlays on the launch record it read ([`in_force`]). `launch.json` is never
//! rewritten — it stays what the run was launched with, and the journal says why
//! the run now runs something else.
//!
//! **One writer.** A run something drives is reached through its driver's own
//! command queue, as `review` and `readjust` are: the driver appends the record
//! ([`apply`], from `engine::reconcile_envelope`). A run nothing drives is written
//! by the verb itself, under the run's ownership lock. Both re-check what the verb
//! checked, because the writer is what makes the record true.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::channel::{Author, ChannelState, Command};
use crate::cli::LaunchHook;
use crate::journal::{self, Journal, PipelineKind};
use crate::ledger::{self, LaunchRecord, RunPaths};
use crate::provenance::Provenance;
use crate::{Error, Result};

/// The verb word the ownership lock and the command queue record this under.
pub(crate) const VERB: &str = "hook migrate";

/// The latest migration of one hook, as the fold keeps it: the command in force,
/// and the record that put it there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InForce {
    /// The command every later invocation of the hook runs.
    pub(crate) command: String,
    /// Why it moved there.
    pub(crate) reason: String,
    /// When, RFC 3339.
    pub(crate) at: String,
}

/// Every migrated hook of a run, by hook: the latest migration of each.
pub(crate) type Migrated = BTreeMap<LaunchHook, InForce>;

/// The command the launch recorded for `hook`, when it recorded one.
pub(crate) fn recorded(launch: &LaunchRecord, hook: LaunchHook) -> Option<String> {
    match hook {
        LaunchHook::NodeValidator => launch.node_validator().map(str::to_owned),
        LaunchHook::EnvelopeReviewer => launch.envelope_reviewer().map(str::to_owned),
        LaunchHook::SuccessHook => launch.success_hook().map(str::to_owned),
        LaunchHook::FailureHook => launch.failure_hook().map(str::to_owned),
        LaunchHook::DispatchEnvHook => launch.dispatch_env_hook().map(str::to_owned),
        LaunchHook::PlanEditHook => launch
            .plan_edit_hook
            .as_ref()
            .map(|hook| hook.command().spelled()),
    }
}

/// `launch` with each migrated hook's command replaced by the one in force.
///
/// What a reader of a hook reads, in place of the record alone: the fields of
/// the record are left as they are, apart from the commands, so a timeout the
/// launch named still bounds the replacement. A migration of a hook the record
/// does not name changes nothing — no writer records one, and a record another
/// build wrote cannot add a hook the launch never ran.
pub(crate) fn in_force(mut launch: LaunchRecord, migrated: &Migrated) -> LaunchRecord {
    for (hook, now) in migrated {
        if recorded(&launch, *hook).is_none() {
            continue;
        }
        let command = now.command.clone();
        match hook {
            LaunchHook::NodeValidator => launch.node_validator = command,
            LaunchHook::EnvelopeReviewer => launch.envelope_reviewer = command,
            LaunchHook::SuccessHook => launch.success_hook = command,
            LaunchHook::FailureHook => launch.failure_hook = command,
            LaunchHook::DispatchEnvHook => launch.dispatch_env_hook = command,
            LaunchHook::PlanEditHook => {
                if let Some(timeout) = launch
                    .plan_edit_hook
                    .as_ref()
                    .map(crate::filter::PlanEditHook::timeout_seconds)
                {
                    if let Ok(replaced) = crate::filter::PlanEditHook::new(vec![command], timeout) {
                        launch.plan_edit_hook = Some(replaced);
                    }
                }
            }
        }
    }
    launch
}

/// The record a migration appended, as the verb reports it.
pub(crate) type Recorded = crate::payload::HookMigrated;

/// Refuse a migration this run cannot take, naming the problem: a hook the launch
/// did not record, a blank reason, or a replacement that is not an executable.
///
/// # Errors
///
/// [`Error::Refused`] naming the problem, before anything is written.
pub(crate) fn validate(
    run: &str,
    launch: &LaunchRecord,
    hook: LaunchHook,
    to: &str,
    reason: &str,
) -> Result<()> {
    if recorded(launch, hook).is_none() {
        let named: Vec<&str> = LaunchHook::ALL
            .into_iter()
            .filter(|candidate| recorded(launch, *candidate).is_some())
            .map(LaunchHook::as_str)
            .collect();
        return Err(Error::Refused(format!(
            "run '{run}' was not launched with a {hook}, so there is no {hook} to migrate; \
             the hooks its launch recorded are: {}. Nothing was recorded",
            if named.is_empty() {
                "none".to_owned()
            } else {
                named.join(", ")
            }
        )));
    }
    if reason.trim().is_empty() {
        return Err(Error::Refused(format!(
            "--reason is blank: a migration of run '{run}'s {hook} records why the hook moved, \
             so one with no reason is refused. Nothing was recorded"
        )));
    }
    executable(to, &launch.dir).map_err(|why| {
        Error::Refused(format!(
            "the replacement `{to}` for run '{run}'s {hook} is not an executable: {why}. \
             Nothing was recorded"
        ))
    })?;
    Ok(())
}

/// Where `command` resolves to as a hook is spawned — the command itself, with no
/// shell, in the launch directory `dir` — when that is an executable file.
///
/// A command naming a directory component is a path, read against `dir` (an
/// absolute one stays as it is); a bare name is looked up on `PATH`, as the spawn
/// looks it up.
///
/// # Errors
///
/// What is wrong with it, in words a refusal carries.
pub(crate) fn executable(command: &str, dir: &Path) -> std::result::Result<PathBuf, String> {
    if command.trim().is_empty() {
        return Err("it is blank".to_owned());
    }
    let path = Path::new(command);
    if path.is_absolute() || path.components().count() > 1 {
        let candidate = if dir.as_os_str().is_empty() {
            path.to_path_buf()
        } else {
            dir.join(path)
        };
        return runnable(&candidate).map(|()| candidate);
    }
    let searched = std::env::var_os("PATH").unwrap_or_default();
    for entry in std::env::split_paths(&searched) {
        for candidate in spellings(&entry.join(command)) {
            if runnable(&candidate).is_ok() {
                return Ok(candidate);
            }
        }
    }
    Err(format!("no executable named `{command}` is on PATH"))
}

/// The files a bare name may be on this platform: itself, and on Windows each
/// `PATHEXT` extension after it.
fn spellings(base: &Path) -> Vec<PathBuf> {
    let mut spelled = vec![base.to_path_buf()];
    if cfg!(windows) && base.extension().is_none() {
        let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.BAT;.CMD".to_owned());
        spelled.extend(
            extensions
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(|extension| {
                    let mut name = base.as_os_str().to_owned();
                    name.push(extension);
                    PathBuf::from(name)
                }),
        );
    }
    spelled
}

/// Whether `path` is a file this process could start.
fn runnable(path: &Path) -> std::result::Result<(), String> {
    let metadata = std::fs::metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("{} does not exist", path.display()),
        _ => format!("{} cannot be read: {error}", path.display()),
    })?;
    if !metadata.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{} is not executable", path.display()));
        }
    }
    Ok(())
}

/// Append the `hook-migrated` record, as the run's single writer.
///
/// Checks again what the verb checked — the run's writer is what makes the record
/// true, and a command can reach a driver's queue by another route than the verb —
/// and reads the command in force before off `migrated`, the fold this writer
/// holds, so two migrations of one hook name each other in order.
///
/// # Errors
///
/// The refusal [`validate`] gives, or a journal that cannot be appended to.
#[allow(
    clippy::too_many_arguments,
    reason = "the record's own fields — the hook, its replacement and reason, who asked \
              and through which envelope — beside the run, its journal, its launch and its fold"
)]
pub(crate) fn apply(
    paths: &RunPaths,
    journal: &mut Journal,
    launch: &LaunchRecord,
    migrated: &Migrated,
    hook: LaunchHook,
    to: &str,
    reason: &str,
    author: Author,
    provenance: Provenance,
    envelope: Option<u64>,
) -> Result<Recorded> {
    validate(&paths.run, launch, hook, to, reason)?;
    let from = migrated
        .get(&hook)
        .map(|now| now.command.clone())
        .or_else(|| recorded(launch, hook))
        .unwrap_or_default();
    let record = Recorded {
        hook,
        from,
        to: to.to_owned(),
        reason: reason.to_owned(),
        at: crate::sys::now_rfc3339(),
        author: author.into(),
        provenance,
        envelope,
    };
    let payload = match serde_json::to_value(&record) {
        Ok(serde_json::Value::Object(payload)) => payload,
        Ok(_) | Err(_) => {
            return Err(Error::Invalid(
                "a hook-migrated record does not serialize as an object".to_owned(),
            ))
        }
    };
    journal.emit(
        PipelineKind::HookMigrated,
        journal::labels(&paths.run, None),
        payload,
    )?;
    Ok(record)
}

/// What `onepipeline hook migrate` did.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// The record was appended — by the run's driver, or by this process as the
    /// run's writer.
    Recorded(Recorded),
    /// The request is on the driver's command queue and was not answered in time.
    Requested(u64),
}

/// The verb's body: validate, then reach the run's one writer.
///
/// # Errors
///
/// A refusal naming the problem, with nothing appended; the driver's own refusal
/// of a queued request; or a ledger, channel or journal failure.
pub(crate) fn migrate(
    paths: &RunPaths,
    hook: LaunchHook,
    to: &str,
    reason: &str,
    timeout: Duration,
) -> Result<Outcome> {
    if !paths.launch().is_file() {
        return Err(Error::NoSuchRun {
            run: paths.run.clone(),
            root: paths
                .dir
                .parent()
                .map_or_else(ledger::runs_root, Path::to_path_buf),
        });
    }
    let launch: LaunchRecord = ledger::read_json(&paths.launch())?;
    validate(&paths.run, &launch, hook, to, reason)?;
    let command = Command::MigrateHook {
        hook,
        to: to.to_owned(),
        reason: reason.to_owned(),
    };
    let channel = ChannelState::of_run(paths, &launch);
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| {
            Error::Invalid("the reply timeout is too large for this host's clock".to_owned())
        })?;
    match crate::engine::accept_as(paths, &channel, Author::planner(), &[command], VERB)? {
        crate::engine::Accepted::NothingIsDriving(lock) => {
            let state = crate::checkpoint::fold_and_checkpoint(paths);
            let mut journal = Journal::open(paths);
            let recorded = apply(
                paths,
                &mut journal,
                &launch,
                &state.migrated_hooks,
                hook,
                to,
                reason,
                Author::planner(),
                Provenance::Manager,
                None,
            );
            lock.release();
            recorded.map(Outcome::Recorded)
        }
        crate::engine::Accepted::Queued(id) => loop {
            if let Some(outcome) = channel.outcome_of(id) {
                if !outcome.applied {
                    return Err(Error::Refused(outcome.reason.unwrap_or_else(|| {
                        format!("the driver of run '{}' refused the migration", paths.run)
                    })));
                }
                return recorded_by_envelope(paths, id).map(Outcome::Recorded);
            }
            if std::time::Instant::now() >= deadline {
                return Ok(Outcome::Requested(id));
            }
            std::thread::sleep(Duration::from_millis(10));
        },
    }
}

/// The record the driver appended for the queued request `envelope`.
fn recorded_by_envelope(paths: &RunPaths, envelope: u64) -> Result<Recorded> {
    crate::journal_selected::pipeline_records(&paths.journal())
        .into_iter()
        .rev()
        .filter(|event| event.kind.0 == PipelineKind::HookMigrated.as_str())
        .filter_map(|event| {
            serde_json::from_value::<Recorded>(serde_json::Value::Object(event.payload)).ok()
        })
        .find(|record| record.envelope == Some(envelope))
        .ok_or_else(|| {
            Error::Invalid(format!(
                "the driver of run '{}' answered the migration applied, and its journal holds \
                 no hook-migrated record for envelope {envelope}",
                paths.run
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_name_is_looked_up_and_a_path_is_read_against_the_launch_directory() {
        let dir = std::env::temp_dir().join(format!("hookmigrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        assert!(executable("", &dir).unwrap_err().contains("blank"));
        let missing = executable("./not-here", &dir).unwrap_err();
        assert!(missing.contains("does not exist"), "{missing}");
        assert!(executable("no-such-program-anywhere-1656", &dir)
            .unwrap_err()
            .contains("on PATH"));
        std::fs::create_dir_all(dir.join("sub")).expect("a subdirectory");
        assert!(executable("./sub", &dir)
            .unwrap_err()
            .contains("not a file"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let plain = dir.join("plain");
            std::fs::write(&plain, "x").expect("a file");
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644))
                .expect("modes");
            assert!(executable("./plain", &dir)
                .unwrap_err()
                .contains("not executable"));
            std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755))
                .expect("modes");
            assert_eq!(
                executable("./plain", &dir).expect("runnable"),
                dir.join("./plain")
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
