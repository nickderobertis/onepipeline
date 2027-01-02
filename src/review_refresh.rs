//! Keeping the last known review comments fresh while a driver holds a run with a draft
//! open, whether or not anybody runs a view.
//!
//! Every ten minutes ([`REFRESH_ENV`]) the driver asks one batched question of each repository the run has an
//! open draft in — [`onevcs::review_standings`], the read `onepipeline review` makes — and
//! puts what came back in the run's `review-comments.json`. Nothing here decides anything:
//! no comment is surfaced, journalled or answered, which stay `onepipeline review`'s.
//!
//! The interval is what the host's quota allows rather than how fresh a view would like to
//! be: three repositories over a four-hour run are 72 questions, and the budget
//! `check-visibility-github-quota` counts them beside everything else a run asks.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::ledger::RunPaths;
use crate::projection::RunState;
use crate::review_known::{Known, Read};

/// The environment variable bounding how often one repository is asked what review says on
/// its open drafts, in seconds (fractions allowed).
pub(crate) const REFRESH_ENV: &str = "ONEPIPELINE_REVIEW_REFRESH_SECONDS";

/// How often a repository is asked when nothing overrides it: ten minutes.
pub(crate) const DEFAULT_REFRESH_SECONDS: f64 = 600.0;

/// How often a driver asks, in this environment.
pub(crate) fn every() -> Duration {
    crate::checkwatch::seconds_env(REFRESH_ENV, DEFAULT_REFRESH_SECONDS)
}

/// One repository's drafts: each change request and the nodes it is the change of.
// llmlint: ignore[invalid_states_unrepresentable] a repository, a root branch, a node id and a change request's address are the plain strings `RunState` holds and `onevcs`'s request types take, for the reason `src/readjust.rs`'s `Draft` records.
#[derive(Debug, Clone)]
struct Asked {
    repo: String,
    root: String,
    drafts: Vec<(String, String)>,
}

/// One question's answer.
type Answered = (Asked, Result<Vec<onevcs::ReviewRead>, String>);

/// The driver's own schedule of these questions.
pub(crate) struct Refresh {
    /// When the last round of questions was answered, or a draft was first seen open;
    /// `None` while none is.
    since: Option<Instant>,
    /// How many questions of the last round have not been answered.
    unanswered: usize,
    send: Sender<Answered>,
    answers: Receiver<Answered>,
    taken: Vec<Answered>,
    every: Duration,
}

impl Refresh {
    pub(crate) fn new() -> Self {
        let (send, answers) = mpsc::channel();
        Self {
            since: None,
            unanswered: 0,
            send,
            answers,
            taken: Vec::new(),
            every: every(),
        }
    }

    /// Take up whatever has answered, and say whether anything did: what the loop's wait
    /// is woken by. Never blocks.
    pub(crate) fn take_up_answers(&mut self) -> bool {
        let before = self.taken.len();
        self.taken.extend(self.answers.try_iter());
        self.taken.len() > before
    }

    /// How long the loop may go before the next question: never while no draft is open or
    /// the last round is still out.
    pub(crate) fn next_due(&self) -> Duration {
        match self.since {
            Some(since) if self.unanswered == 0 => {
                self.every.saturating_sub(crate::timescale::since(since))
            }
            _ => Duration::MAX,
        }
    }

    /// One pass: put what answered on the run's record, and ask again where it is due.
    pub(crate) fn pass(&mut self, paths: &RunPaths, state: &RunState) {
        self.take_up_answers();
        for (asked, answer) in std::mem::take(&mut self.taken) {
            self.unanswered = self.unanswered.saturating_sub(1);
            // The interval runs from the answer: a question the host was slow to receive
            // would otherwise sit closer to the next than the interval.
            self.since = Some(crate::timescale::now());
            match answer {
                Ok(reads) => Known::record(
                    paths,
                    asked
                        .drafts
                        .iter()
                        .zip(reads)
                        .map(|((node, url), read)| {
                            let comments = crate::review::printed(state, node, &read);
                            (url.clone(), Read::now(comments))
                        })
                        .collect(),
                ),
                // What was known stays known, with its age; the next round asks again.
                Err(why) => eprintln!(
                    "onepipeline: could not refresh the review comments of {}: {why}",
                    asked.repo
                ),
            }
        }
        let open = by_repository(state);
        if open.is_empty() {
            self.since = None;
            return;
        }
        let every = self.every;
        let since = *self
            .since
            .get_or_insert_with(|| counted_from(paths, &open, every));
        if self.unanswered > 0 || crate::timescale::since(since) < every {
            return;
        }
        self.since = Some(crate::timescale::now());
        for asked in open {
            self.ask(asked);
        }
    }

    /// Ask one repository about every draft open in it, off the loop's thread for the
    /// release probe's reason: a slow host asked inline would stall every node.
    fn ask(&mut self, asked: Asked) {
        let send = self.send.clone();
        let spawned = std::thread::Builder::new()
            .name("review-comments".to_owned())
            .spawn(move || {
                let answer = read(&asked);
                let _ = send.send((asked, answer));
            });
        match spawned {
            Ok(_) => self.unanswered += 1,
            // llmlint: ignore[changed_behavior_has_e2e] a host that will not start a thread is one no invocation decides, the reason `checkwatch`'s own read gives; the repository is due again at the next round, as a refused read leaves it.
            Err(error) => eprintln!("onepipeline: cannot start a review comments read: {error}"),
        }
    }
}

/// The open drafts by repository, each repository with the root its first draft stands on.
fn by_repository(state: &RunState) -> Vec<Asked> {
    let mut by_repository: BTreeMap<String, Asked> = BTreeMap::new();
    for (node, url) in crate::review::drafts(state) {
        let Some(repo) = state.graph.get(node).and_then(|node| node.repo.clone()) else {
            continue;
        };
        by_repository
            .entry(repo.clone())
            .or_insert_with(|| Asked {
                repo,
                root: crate::readjust::root_of(state, node).unwrap_or_else(|| "main".to_owned()),
                drafts: Vec::new(),
            })
            .drafts
            .push((node.to_owned(), url));
    }
    by_repository.into_values().collect()
}

/// The moment a driver that has just seen `open` counts its first interval from: now, or as
/// long ago as the oldest of them was last read, so a driver adopting the run asks when its
/// predecessor would have.
fn counted_from(paths: &RunPaths, open: &[Asked], every: Duration) -> Instant {
    let known = Known::of(paths);
    let oldest = open
        .iter()
        .flat_map(|asked| &asked.drafts)
        .filter_map(|(_, url)| known.of_change(url)?.age())
        .max()
        .map_or(Duration::ZERO, Duration::from_millis);
    let now = crate::timescale::now();
    now.checked_sub(oldest.min(every)).unwrap_or(now)
}

/// One batched question: the review feedback of each of `asked`'s drafts, in order.
fn read(asked: &Asked) -> Result<Vec<onevcs::ReviewRead>, String> {
    let changes = asked
        .drafts
        .iter()
        .map(|(_, url)| {
            url.parse()
                .map(|change| onevcs::ReviewTarget {
                    change,
                    since: None,
                })
                .map_err(|error| format!("change URL {url}: {error}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let repo = crate::vcs::repository_identity(&asked.repo).map_err(|error| error.to_string())?;
    crate::vcs::review_standings(&onevcs::ReviewStandingsRequest {
        repo,
        root: asked.root.clone(),
        changes,
    })
    .map(|answer| answer.reads)
    .map_err(|error| error.to_string())
}
