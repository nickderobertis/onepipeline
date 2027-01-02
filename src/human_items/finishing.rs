//! What a command leaves running so that it need not wait: the board's copy of what it
//! wrote, this host's recovery pass, and the expiry checks that are due.
//!
//! Each is work nobody at the keyboard waits for. The item is on disk before any of it
//! starts, so a process that dies, or a machine that stops, loses none of it: a task the
//! board does not hold is owed a recovery pass ([`super::projection`]), and a check whose
//! claimant died is claimed again ([`super::expiry`]). `report` names the first until then.
//!
//! The process is this executable at [`VERB`], in a group of its own. Only a process whose
//! executable answers this command line can start one: a program that embeds this crate does
//! the work itself instead. What it says goes to [`LOG`] beside the journal, after the line
//! that says which process was started for what.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::live::HumanItems;

/// The hidden verb the process is started at.
pub(crate) const VERB: &str = "finish-human-items";

/// Where those processes say what they did and what failed, beside the journal.
pub(crate) const LOG: &str = "finish.log";

/// The size past which [`LOG`] is started again: it is read by a person after a failure,
/// and what it says of a task is kept with the task's own wait.
const LOG_LIMIT: u64 = 1024 * 1024;

/// What one process is left to finish.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Left {
    /// The ids of the tasks a write wrote, whose board copies are owed.
    // llmlint: ignore[invalid_states_unrepresentable] item ids are the plain strings the store's own maps are keyed by; one naming no item is an item with nothing owed.
    pub(super) written: BTreeSet<String>,
    /// This host's recovery pass.
    pub(super) recover: bool,
    /// The expiry checks that are due.
    pub(super) checks: bool,
}

/// What the human-items command this process runs has written, until the command is over
/// and one process is left all of it. `None` in every other process.
static WRITTEN: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);

/// Whether this process is the one left running, which does its own work.
static FINISHING: AtomicBool = AtomicBool::new(false);

fn written() -> MutexGuard<'static, Option<BTreeSet<String>>> {
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hold what this process writes until [`take`] is asked for it.
pub(super) fn hold() {
    *written() = Some(BTreeSet::new());
}

/// What was written since [`hold`].
pub(super) fn take() -> BTreeSet<String> {
    written().take().unwrap_or_default()
}

/// Keep `ids` for the end of this command, where it holds what it writes.
pub(super) fn held(ids: &BTreeSet<String>) -> bool {
    match written().as_mut() {
        Some(held) => {
            held.extend(ids.iter().cloned());
            true
        }
        None => false,
    }
}

/// Leave a process running that finishes `left` of `store`. `false` where none could be
/// started, and the caller then does it itself.
pub(super) fn leave(store: &HumanItems, left: &Left) -> bool {
    if FINISHING.load(Ordering::Relaxed) {
        return false;
    }
    let Some(program) = crate::agentgraph::this_cli() else {
        return false;
    };
    let mut command = Command::new(program);
    command.arg(VERB);
    for id in &left.written {
        command.arg("--written").arg(id);
    }
    if left.recover {
        command.arg("--recover");
    }
    if left.checks {
        command.arg("--checks");
    }
    let path = store.store_dir().join(LOG);
    let Ok(log) = opened(&path) else {
        return false;
    };
    let Ok(said) = log.try_clone() else {
        return false;
    };
    crate::sys::in_own_process_group(&mut command);
    // Nothing this command answers on is held open behind it by the process it leaves.
    crate::sys::disown_standard_handles();
    let started = command
        .current_dir(store.working_dir())
        .env(crate::ledger::RUNS_DIR_ENV, absolute(store.root()))
        // A read's telemetry is what that read cost, and this is not one.
        .env_remove(super::live::TELEMETRY_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said)
        .spawn();
    let mut child = match started {
        Ok(child) => child,
        // llmlint: ignore[changed_behavior_has_e2e] this executable started a moment ago, so only a host out of processes refuses it, which no journey can stage for one spawn; the caller then does the work itself, the path every embedding program takes.
        Err(why) => {
            eprintln!(
                "onepipeline: no process could be left to finish this, so it is done now: {why}"
            );
            return false;
        }
    };
    let _ = writeln!(
        &log,
        "{} process {} is left to finish: {}",
        crate::sys::now_rfc3339(),
        child.id(),
        left.described()
    );
    // A driver outlives what it starts, and collects it; a command ends first.
    let _ = std::thread::Builder::new()
        .name("finishing".to_owned())
        .spawn(move || child.wait());
    true
}

impl Left {
    fn described(&self) -> String {
        let mut parts = Vec::new();
        if !self.written.is_empty() {
            let ids: Vec<&str> = self.written.iter().map(String::as_str).collect();
            parts.push(format!("the board's copy of {}", ids.join(", ")));
        }
        if self.recover {
            parts.push("a recovery pass".to_owned());
        }
        if self.checks {
            parts.push("the expiry checks that are due".to_owned());
        }
        parts.join("; ")
    }
}

fn absolute(root: &std::path::Path) -> PathBuf {
    std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf())
}

fn opened(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if std::fs::metadata(path).is_ok_and(|log| log.len() > LOG_LIMIT) {
        // Two processes starting it again at once each start it empty.
        std::fs::File::create(path)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// `onepipeline finish-human-items`: do what the process that started this one left.
pub(crate) fn run(args: &crate::cli::FinishHumanItemsArgs) -> crate::error::Result<i32> {
    FINISHING.store(true, Ordering::Relaxed);
    let dir = std::env::current_dir().map_err(|e| crate::error::Error::Invalid(e.to_string()))?;
    let store = HumanItems::open(crate::ledger::runs_root(), &dir)
        .map_err(|e| crate::error::Error::Refused(e.to_string()))?;
    store.project_now(&args.written.iter().cloned().collect());
    if args.recover {
        store.recover();
    }
    if args.checks {
        store
            .expire_due()
            .map_err(|e| crate::error::Error::Refused(e.to_string()))?;
    }
    Ok(crate::error::EXIT_SUCCESS)
}
