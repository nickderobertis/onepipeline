//! What a run is for and where it works: what `goals` prints that
//! [`summary.json`](crate::summary) does not hold.
//!
//! One `aim.json` in each run's own directory, beside that summary and written by whoever
//! writes it, so a listing of every run's goal opens no journal. It is a file of its own
//! because `summary.json`'s readers refuse a field they do not know: a goal added there
//! would have every older engine on the host fold the run again at each listing. An
//! engine that does not know this file never opens it.
//!
//! **It also says whose summary stands beside it.** A build before this one counted the
//! landing of a node a rework replaced, and nothing on the document tells such a count from
//! a right one. This file states the journal it was folded from as the summary does, so a
//! summary with no `aim.json` of the same journal is folded once more and both are written:
//! see [`RunSummary::of`](crate::summary::RunSummary::of).

use serde::{Deserialize, Serialize};

use crate::ledger::{self, RunPaths};
use crate::projection::RunState;

/// The schema version of `aim.json`. A document of any other is no document.
pub(crate) const AIM_SCHEMA_VERSION: u32 = 1;

/// One run's `aim.json`.
// llmlint: ignore[invalid_states_unrepresentable] a goal is a planner's prose and a repository is the identity the plan's node names it by, the plain strings `src/plan.rs` and `src/summary.rs` already carry both as; this document is those values read back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Aim {
    schema: u32,
    /// The journal this was folded from, as the summary beside it states it: where either
    /// half differs from the summary's, this is stale.
    journal_len: u64,
    journal_mtime_ms: u64,
    /// The run's goal, as `goals` prints it.
    pub(crate) goal: String,
    /// The repository identities the run's nodes name, sorted, each once.
    pub(crate) repositories: Vec<String>,
}

impl Aim {
    /// What a run at `state` is for, folded from the journal `stamp` describes.
    pub(crate) fn of_state(state: &RunState, stamp: (u64, u64)) -> Self {
        Self::of(
            state.plan.as_ref(),
            state.graph.iter().filter_map(|node| node.repo.as_deref()),
            stamp,
        )
    }

    /// What a run was launched for, by its own `plan.json`: all there is to say of one whose
    /// journal cannot be read.
    pub(crate) fn of_plan(paths: &RunPaths, stamp: (u64, u64)) -> Self {
        let plan = crate::views::plan_of(paths).ok();
        let nodes = plan.iter().flat_map(|plan| &plan.tasks);
        Self::of(
            plan.as_ref(),
            nodes.filter_map(|node| node.repo.as_deref()),
            stamp,
        )
    }

    fn of<'a>(
        plan: Option<&crate::plan::Plan>,
        repositories: impl Iterator<Item = &'a str>,
        (journal_len, journal_mtime_ms): (u64, u64),
    ) -> Self {
        let goal = plan.and_then(|plan| plan.goal.as_ref()).map_or_else(
            || crate::plan::NO_GOAL.to_string(),
            |goal| goal.text.clone(),
        );
        let repositories: std::collections::BTreeSet<&str> = repositories.collect();
        Self {
            schema: AIM_SCHEMA_VERSION,
            journal_len,
            journal_mtime_ms,
            goal,
            repositories: repositories.into_iter().map(str::to_owned).collect(),
        }
    }

    /// The run's `aim.json`, where it is there, readable, and folded from the journal
    /// `stamp` describes.
    pub(crate) fn current(paths: &RunPaths, stamp: (u64, u64)) -> Option<Self> {
        ledger::read_json_opt::<Self>(&paths.aim()).filter(|aim| {
            aim.schema == AIM_SCHEMA_VERSION && (aim.journal_len, aim.journal_mtime_ms) == stamp
        })
    }

    /// Write it, best effort as the summary's own write is: one that could not be written
    /// costs the next reader a fold.
    pub(crate) fn write(&self, paths: &RunPaths) {
        let _ = ledger::write_json_derived(&paths.aim(), self);
    }

    /// One run's lines of `goals`, given the two that are read from the host as it is asked.
    pub(crate) fn lines(&self, run: &str, word: &str, tally: &str) -> String {
        let mut out = format!("{run}  {word}\n  {}\n  {tally}\n", self.goal);
        // The repository identities this run holds, so two planners can see whether they
        // would share a checkout.
        if !self.repositories.is_empty() {
            out.push_str(&format!("  identities: {}\n", self.repositories.join(", ")));
        }
        out
    }
}
