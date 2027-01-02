//! The process that hears GitHub out after the view that asked it has gone.
//!
//! A view waits [`VIEW_WAIT`](crate::review::VIEW_WAIT) for what review says on a run's
//! drafts and GitHub often takes longer, so the question is put by a process of its own:
//! this same binary, asked for [`FETCH_VERB`]. The view that started it takes its answer if
//! that comes in time and goes if it does not; the process goes on, puts what GitHub said in
//! the run's `review-comments.json`, and the next view prints it. A run whose driver has
//! ended, which is when its drafts are usually read, so has its comments shown all the same.
//!
//! - **One a run.** It holds [`asking`] for its whole life, and a view that finds it held
//!   starts none: views read in a loop never pile up processes, nor questions to GitHub.
//! - **Nothing waits on it.** It leads a session of its own, its standard error is nothing,
//!   and its standard output is a pipe to the view alone, so a command whose own output is
//!   captured or piped ends when the view does.
//! - **It ends by itself**: after [`LIFE`] at most, whatever GitHub does, and as soon as the
//!   run's directory is gone.
//! - **It writes one file**, replacing it whole. A failure leaves the older answer, whose
//!   age the views print.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead as _, Write as _};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::ledger::RunPaths;
use crate::projection::RunState;
use crate::review_known::{Known, Read};

/// The hidden verb this process is asked by, with the run's id.
pub(crate) const FETCH_VERB: &str = "fetch-review-comments";

/// The longest the process lives.
pub(crate) const LIFE: Duration = Duration::from_secs(60);

/// How often it looks whether it should end.
const LOOKS: Duration = Duration::from_millis(200);

/// The exclusion between a run's questions, held until it is dropped; `None` while another
/// process is asking.
///
/// Taken on the run's `plan.json`, which is there from the launch and never written again,
/// so asking leaves no file of its own in the run's directory and waits for nobody.
pub(crate) fn asking(paths: &RunPaths) -> std::io::Result<Option<File>> {
    if !paths.plan().is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    crate::sys::try_open_locked_append(&paths.plan())
}

/// What the process tells the view that started it, as one JSON line.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Heard {
    /// What GitHub refused first, in the graph's order, if it refused anything.
    pub(crate) refused: Option<String>,
}

/// Start the process for the run at `paths`, which takes `asking` over, and hand back where
/// its answer arrives. A receiver that hangs up is a process that ended without one.
pub(crate) fn start(
    program: &std::path::Path,
    paths: &RunPaths,
    asking: File,
) -> std::io::Result<Receiver<Heard>> {
    let root = std::path::absolute(paths.dir.parent().unwrap_or(&paths.dir))?;
    let mut command = Command::new(program);
    command
        .args([FETCH_VERB, &paths.run])
        .env(crate::ledger::RUNS_DIR_ENV, root)
        // Its time is not the view's, and a record of its own would stand beside the view's.
        .env_remove(crate::spans::PROFILE_SPANS_ENV)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hand_over(&mut command, asking);
    crate::sys::in_own_session(&mut command);
    let mut child = {
        let _span = crate::spans::child(program.as_os_str());
        command.spawn()?
    };
    let (send, heard) = mpsc::channel();
    let output = child.stdout.take();
    // Never joined: it ends with the view, or with the line.
    std::thread::Builder::new()
        .name("review-comments".to_owned())
        .spawn(move || {
            let mut line = String::new();
            let read = output.map(|output| std::io::BufReader::new(output).read_line(&mut line));
            if read.is_some_and(|read| read.is_ok()) {
                if let Ok(said) = serde_json::from_str(&line) {
                    let _ = send.send(said);
                }
            }
            let _ = child.wait();
        })?;
    Ok(heard)
}

/// Give the child the exclusion itself, so there is no moment between the view's hold and
/// the child's in which another view could take it: an open file's `flock` is every
/// process's that holds the description.
#[cfg(unix)]
fn hand_over(command: &mut Command, asking: File) {
    command.stdin(Stdio::from(asking));
}

/// A lock here is its process's own, so the child takes it again.
#[cfg(not(unix))]
fn hand_over(command: &mut Command, asking: File) {
    drop(asking);
    command.stdin(Stdio::null());
}

/// The exclusion [`start`] handed over, off standard input so that no program this process
/// starts holds it too.
#[cfg(unix)]
fn taken_over(_paths: &RunPaths) -> std::io::Result<Option<File>> {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let held = std::io::stdin().as_fd().try_clone_to_owned()?;
    let nothing = File::open("/dev/null")?;
    // SAFETY: `dup2` onto this process's own standard input, from a descriptor open here.
    if unsafe { libc::dup2(nothing.as_raw_fd(), 0) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Some(File::from(held)))
}

#[cfg(not(unix))]
fn taken_over(paths: &RunPaths) -> std::io::Result<Option<File>> {
    asking(paths)
}

/// The process's own body: hear GitHub out, and tell the view if it is still there.
pub(crate) fn fetch(paths: &RunPaths) -> crate::Result<()> {
    crate::sys::disown_standard_handles();
    let held = taken_over(paths).map_err(|source| crate::Error::Ledger {
        path: paths.plan(),
        source,
    })?;
    let Some(_asking) = held else {
        return Ok(());
    };
    end_in_time(paths);
    let projected = crate::checkpoint::Projected::open_with(paths, crate::checkpoint::Persist::No);
    let mut state: RunState = (*projected).clone();
    crate::views::landings_the_run_re_read(&mut state, paths);
    let heard = hear(paths, &state);
    let heard = serde_json::to_string(&heard).unwrap_or_default();
    // A view that has gone is the usual reader of this, and no failure.
    let _ = writeln!(std::io::stdout(), "{heard}");
    Ok(())
}

/// Ask about every draft of `state` at once, and put what was answered on the run's record.
fn hear(paths: &RunPaths, state: &RunState) -> Heard {
    let drafts: Vec<(&str, String)> = crate::review::drafts(state).collect();
    let answers = crate::vcs::side_by_side(&drafts, drafts.len().saturating_sub(1), |(_, url)| {
        crate::vcs::review_comments(url)
    });
    let mut read = BTreeMap::new();
    let mut refused = None;
    for ((node, url), answer) in drafts.into_iter().zip(answers) {
        match answer {
            Ok(answer) => {
                let comments = crate::review::printed(state, node, &answer);
                read.insert(url, Read::now(comments));
            }
            Err(error) => refused = refused.or(Some(error.to_string())),
        }
    }
    Known::record(paths, read);
    Heard { refused }
}

/// Do what the process does on a thread of this one, for a program this crate is linked into
/// that answers no command line of this crate's: it will see the thread out.
pub(crate) fn start_here(
    paths: &RunPaths,
    state: &RunState,
    asking: Option<File>,
) -> Receiver<Heard> {
    let (send, heard) = mpsc::channel();
    let (paths, state) = (paths.clone(), state.clone());
    // A thread the host would not start hangs up, as a process that ended unheard does.
    let _ = std::thread::Builder::new()
        .name("review-comments".to_owned())
        .spawn(move || {
            let _asking = asking;
            let _ = send.send(hear(&paths, &state));
        });
    heard
}

/// End this process, and whatever it started, after [`LIFE`] or once the run's directory is
/// gone, whichever is first.
fn end_in_time(paths: &RunPaths) {
    let dir = paths.dir.clone();
    let began = crate::timescale::now();
    let watching = std::thread::Builder::new().spawn(move || loop {
        if crate::timescale::since(began) >= LIFE || !dir.is_dir() {
            crate::sys::end_own_session();
        }
        std::thread::sleep(LOOKS);
    });
    if watching.is_err() {
        // With nothing to end it, it may not go on.
        crate::sys::end_own_session();
    }
}
