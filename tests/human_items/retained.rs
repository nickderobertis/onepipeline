//! The host the timed reads are made on: this one's size, over the reused fixture.
//!
//! The fixture holds the items, their managers and the runs their conditions name. What a
//! read also walks is everything a host keeps beside those: its other ended runs, and
//! `onevcs`'s own history. Both are written here, each time, because they are quick to
//! write and would triple the archive a pull request restores.

use std::path::{Path, PathBuf};

use onevcs_testing::history::{self, HistoryShape};

use crate::harness::World;

/// The runs the host holds, and the bytes of their journals together.
pub const RUNS: usize = 1_000;
pub const JOURNAL_BYTES: u64 = 500_000_000;
/// The sessions of `onevcs`'s history, and the bytes of each one's stream.
pub const SESSIONS: usize = 6_000;
const SESSION_BYTES: usize = 17_000;

/// Keep ended runs beside the fixture's until the host holds [`RUNS`] and [`JOURNAL_BYTES`],
/// and write `onevcs`'s history. Answers that history's home, and the journals' bytes.
///
/// Each is a run of the fixture that its planner ended, under a name of its own and with its
/// journal cut to an even share of what is left: the relayed activity the fixture grew it by
/// comes last, so what is kept is a whole run.
pub fn keep(world: &World) -> (PathBuf, u64) {
    let held = runs(&world.runs);
    let size = |run: &str| {
        let journal = world.runs.join(run).join("events.jsonl");
        std::fs::metadata(journal).expect("a journal").len()
    };
    let fixture: u64 = held.iter().map(|run| size(run)).sum();
    let wanted = RUNS - held.len();
    let share = JOURNAL_BYTES
        .checked_sub(fixture)
        .expect("the fixture's own journals are under the host's")
        / wanted as u64;
    let ended = held
        .iter()
        .find(|run| {
            let journal = std::fs::read_to_string(world.runs.join(run).join("events.jsonl"));
            journal.expect("a journal").contains("\"op\":\"drop\"")
        })
        .expect("the fixture holds a run its planner ended");
    let journal =
        std::fs::read_to_string(world.runs.join(ended).join("events.jsonl")).expect("a journal");
    let mut kept = 0;
    let cut: String = journal
        .split_inclusive('\n')
        .take_while(|line| {
            kept += line.len() as u64;
            kept <= share
        })
        .collect();
    for at in 0..wanted {
        let run = format!("{ended}-kept-{at:04}");
        let to = world.runs.join(&run);
        copy(&world.runs.join(ended), &to, ended, &run);
        std::fs::write(to.join("events.jsonl"), cut.replace(ended.as_str(), &run))
            .expect("a journal");
    }
    let made = history::write(
        &world.root.join("vcs-history"),
        &HistoryShape {
            repositories: 20,
            sessions: SESSIONS,
            bytes_per_session: SESSION_BYTES,
            undecided_branches: 45,
            seed: 20_261_231,
        },
    )
    .expect("onevcs's history");
    let bytes = runs(&world.runs).iter().map(|run| size(run)).sum();
    (made.home, bytes)
}

fn runs(root: &Path) -> Vec<String> {
    let mut runs: Vec<String> = std::fs::read_dir(root)
        .expect("the runs root")
        .flatten()
        .filter(|entry| entry.path().join("launch.json").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    runs.sort();
    runs
}

/// Copy the run `from` is the directory of to `to`, its files naming `run` where they named
/// `was`; its journal is the caller's to write.
fn copy(from: &Path, to: &Path, was: &str, run: &str) {
    std::fs::create_dir_all(to).expect("a run's directory");
    for entry in std::fs::read_dir(from)
        .expect("a run's directory")
        .flatten()
    {
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy(&path, &to, was, run);
        } else if entry.file_name() != "events.jsonl" {
            let bytes = std::fs::read(&path).expect("a run's file");
            let bytes = match String::from_utf8(bytes) {
                Ok(text) => text.replace(was, run).into_bytes(),
                Err(other) => other.into_bytes(),
            };
            std::fs::write(to, bytes).expect("a run's file");
        }
    }
}
