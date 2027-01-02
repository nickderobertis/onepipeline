//! The last review comments this host knows of each change request a run holds open.
//!
//! One `review-comments.json` in each run's own directory, so a view can print what review
//! said without waiting for GitHub: see [`crate::review::Asked`]. The run's driver writes
//! it on a clock ([`crate::review_refresh`]), and so does any view whose own read came
//! back. An engine that does not know the file never opens it, and a missing or unreadable
//! one means nothing is known yet.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ledger::{self, RunPaths};
use crate::review::Comment;

/// The schema version of `review-comments.json`. A document of any other is no document.
pub(crate) const REVIEW_COMMENTS_SCHEMA_VERSION: u32 = 1;

/// One run's `review-comments.json`.
// llmlint: ignore-block[invalid_states_unrepresentable] a change request's address and the moment GitHub answered are the plain strings the views' own documents carry both as (`src/review.rs`), and a moment that does not read as one is a comment of unknown age, which `Known::age` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Known {
    schema: u32,
    /// What was last read of each change request, by its address.
    changes: BTreeMap<String, Read>,
}

/// One answered read of a change request's comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Read {
    /// When GitHub answered, RFC 3339.
    pub(crate) read_at: String,
    /// What the views print of each comment.
    pub(crate) comments: Vec<Comment>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl Default for Known {
    fn default() -> Self {
        Self {
            schema: REVIEW_COMMENTS_SCHEMA_VERSION,
            changes: BTreeMap::new(),
        }
    }
}

impl Read {
    /// What GitHub answered just now.
    pub(crate) fn now(comments: Vec<Comment>) -> Self {
        Self {
            read_at: crate::sys::rfc3339_from_millis(crate::timescale::wall_millis()),
            comments,
        }
    }

    /// How many milliseconds ago GitHub answered, where `read_at` is a moment.
    pub(crate) fn age(&self) -> Option<u64> {
        crate::projection::millis_of(&self.read_at)
            .map(|at| crate::timescale::wall_millis().saturating_sub(at))
    }

    /// The age as a view prints it: `as of 6 minutes ago`.
    pub(crate) fn as_of(&self) -> String {
        let Some(age) = self.age() else {
            return "as of an unrecorded time".to_owned();
        };
        let (count, unit) = match age / 1_000 {
            seconds @ 0..60 => (seconds, "second"),
            seconds @ 60..3_600 => (seconds / 60, "minute"),
            seconds @ 3_600..86_400 => (seconds / 3_600, "hour"),
            seconds => (seconds / 86_400, "day"),
        };
        let plural = if count == 1 { "" } else { "s" };
        format!("as of {count} {unit}{plural} ago")
    }
}

impl Known {
    /// What the run at `paths` knows, or nothing.
    pub(crate) fn of(paths: &RunPaths) -> Self {
        ledger::read_json_opt::<Self>(&paths.review_comments())
            .filter(|known| known.schema == REVIEW_COMMENTS_SCHEMA_VERSION)
            .unwrap_or_default()
    }

    /// The last read of the change request at `url`.
    pub(crate) fn of_change(&self, url: &str) -> Option<&Read> {
        self.changes.get(url)
    }

    /// Add `answered` to what the run at `paths` knows, keeping a read already held that is
    /// the later of the two. Two writers at the same moment are not ordered: the file is
    /// whole either way, and an answer one of them leaves out is asked for again.
    ///
    /// Best effort, as every derived file here is: one that could not be written is asked
    /// for again at the driver's next refresh.
    pub(crate) fn record(paths: &RunPaths, answered: BTreeMap<String, Read>) {
        if answered.is_empty() {
            return;
        }
        let mut known = Self::of(paths);
        for (url, read) in answered {
            let held = known
                .of_change(&url)
                .and_then(|held| crate::projection::millis_of(&held.read_at));
            if held <= crate::projection::millis_of(&read.read_at) {
                known.changes.insert(url, read);
            }
        }
        let _ = ledger::write_json_derived(&paths.review_comments(), &known);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::State;

    /// An answer that arrives after a later one does not replace it.
    #[test]
    fn an_older_answer_does_not_replace_a_later_one() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-review-known-{}", std::process::id()));
        let paths = RunPaths::under(&root, "a-run");
        std::fs::create_dir_all(&paths.dir).expect("a run's directory");
        let url = "https://example.test/pull/1";
        let read = |at: &str| Read {
            read_at: at.to_owned(),
            comments: Vec::new(),
        };
        let heard = |at: &str| {
            Known::record(&paths, BTreeMap::from([(url.to_owned(), read(at))]));
            Known::of(&paths).of_change(url).cloned()
        };
        let (earlier, later) = ("2026-01-02T03:04:05Z", "2026-01-02T03:10:05Z");
        assert_eq!(heard(earlier), Some(read(earlier)));
        assert_eq!(heard(later), Some(read(later)));
        assert_eq!(heard(earlier), Some(read(later)));
        std::fs::remove_dir_all(&root).expect("removed");
    }

    /// Every state a comment prints in comes back out of the document as it went in, so a
    /// view prints a known comment as the read that found it printed it.
    #[test]
    fn what_a_view_prints_of_a_comment_round_trips() {
        let comment = |id: &str, state| Comment {
            id: onevcs::CommentId(id.to_owned()),
            author: "reviewer".to_owned(),
            url: format!("https://example.test/c/{id}"),
            updated_at: "2026-01-02T03:04:05Z".to_owned(),
            state,
        };
        let known = Known {
            schema: REVIEW_COMMENTS_SCHEMA_VERSION,
            changes: BTreeMap::from([(
                "https://example.test/pull/1".to_owned(),
                Read {
                    read_at: "2026-01-02T03:10:05Z".to_owned(),
                    comments: vec![
                        comment("1", State::Pending),
                        comment(
                            "2",
                            State::BeingReworked {
                                rework: "a-rework-1".to_owned(),
                            },
                        ),
                        comment(
                            "3",
                            State::Answered {
                                reply_url: "https://example.test/r/3".to_owned(),
                                rework: None,
                                commits: vec!["abc1234".to_owned()],
                            },
                        ),
                        comment(
                            "4",
                            State::Declined {
                                reply_url: "https://example.test/r/4".to_owned(),
                            },
                        ),
                    ],
                },
            )]),
        };
        let text = serde_json::to_string(&known).expect("it serializes");
        assert_eq!(
            serde_json::from_str::<Known>(&text).expect("it reads back"),
            known,
            "{text}"
        );
    }
}
