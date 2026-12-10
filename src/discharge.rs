//! What becomes of a decision surface whose node a committed edit took out of
//! the graph. The rule, and the rulings it rests on, are entry 96 of
//! `docs/contract-divergences.md`.

use std::collections::BTreeMap;

use onemessagebus::Correlation;

use crate::channel::{Author, ChannelState, Command, Reply};
use crate::edits;
use crate::ledger::RunPaths;
use crate::Result;

/// Answer every decision surface about a node `operations` took out of the
/// graph.
///
/// Called beside [`findings::answer_requested`](crate::findings::answer_requested)
/// by both writers of the graph, for the reason that one gives: which writer
/// committed an edit is an accident of timing.
///
/// Only a surface that is standing — waiting to be read, or read and held
/// pending — blocking, and still being waited on is discharged. One raised
/// under a correlation no reply has answered yet is answered under it; one
/// raised under none is marked abandoned by its id. A surface about a node still
/// in the graph is never one `operations` removed, so it is left exactly where
/// it was.
///
/// # Errors
///
/// The reason the run's channel could not be written.
pub(crate) fn answer_removed(paths: &RunPaths, operations: &[edits::Operation]) -> Result<()> {
    let removed = removed_by(operations);
    if removed.is_empty() {
        return Ok(());
    }
    let channel = ChannelState::new(paths);
    let queue = channel.queue();
    let mut answered = channel.answered();
    let mut unkeyed = Vec::new();
    for surface in queue.waiting.iter().chain(queue.pending.iter()) {
        if !surface.blocking || surface.abandoned {
            continue;
        }
        let Some(node) = &surface.workstream else {
            continue;
        };
        let Some(edit) = removed.get(node.as_str()) else {
            continue;
        };
        match &surface.correlation {
            // Inserted as it is answered, so a surface the queue reports twice —
            // the same question waiting and held — is answered once.
            Some(correlation) => {
                if answered.insert(correlation.clone()) {
                    channel.answer_bound(&answer(node, edit), Some(correlation))?;
                }
            }
            // A surface raised under no correlation has nothing a reply could be
            // bound to — a reply carrying none is a verdict for whichever listener
            // reads next — so it is marked by its own id as one nobody is waiting
            // on, which is the mark every reader of what is standing already
            // consults. Nobody is: the node that would act on its answer is gone.
            None => unkeyed.push(surface.id),
        }
    }
    if !unkeyed.is_empty() {
        channel.abandon(&unkeyed)?;
    }
    Ok(())
}

/// Whether the question `correlation` names was answered by the removal of its
/// node, by the edit `commands` carry.
///
/// The discharge's half of the exception
/// [`findings::answered_alongside`](crate::findings::answered_alongside) states:
/// an envelope's commands are committed before its verdict half is delivered, so
/// a `reply --correlation C` carrying the `retry` or `drop` of C's node finds C
/// answered by its own edit by the time it is bound, and refusing it would report
/// a failure for a reply whose edit has landed. Asked of the envelope **and** of
/// the answer: C's only answer has to be the one this envelope's own edit
/// produced, so a question an earlier reply answered is refused as it always
/// was, whatever the later reply carries.
pub(crate) fn answered_alongside(
    paths: &RunPaths,
    correlation: &Correlation,
    commands: &[Command],
) -> bool {
    let channel = ChannelState::new(paths);
    let Some(node) = channel
        .raised_under(correlation)
        .and_then(|surface| surface.workstream)
    else {
        return false;
    };
    let produced: Vec<Reply> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Retry { id, node: by } if *id == node => Some(Removal::Superseded {
                replacement: by.id.clone(),
            }),
            Command::Drop { id, .. } if *id == node => Some(Removal::Dropped),
            _ => None,
        })
        .map(|removal| answer(&node, &removal))
        .collect();
    let answers: Vec<Reply> = channel
        .replies()
        .into_iter()
        .filter(|queued| queued.correlation.as_ref() == Some(correlation))
        .map(|queued| queued.reply)
        .collect();
    matches!(answers.as_slice(), [only] if produced.contains(only))
}

/// The edit that took a node out of the graph, as the answer names it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Removal {
    /// A `retry` superseded it with the named replacement.
    Superseded { replacement: String },
    /// A `rework` superseded it with the named replacement, on its own branch.
    Reworked { replacement: String },
    /// A `drop` removed it, or removed a node it depended on and took it along.
    Dropped,
}

/// Every node `operations` took out of the graph, and by which edit.
///
/// A `retry` and a `rework` each record the node they supersede as dropped in the
/// same edit, so a dropped node the same list also retried or reworked was
/// superseded rather than dropped.
fn removed_by(operations: &[edits::Operation]) -> BTreeMap<&str, Removal> {
    let superseded: BTreeMap<&str, Removal> = operations
        .iter()
        .filter_map(|operation| match operation {
            edits::Operation::RetryRequested {
                node, replacement, ..
            } => Some((
                node.as_str(),
                Removal::Superseded {
                    replacement: replacement.clone(),
                },
            )),
            edits::Operation::ReworkRequested {
                node, replacement, ..
            } => Some((
                node.as_str(),
                Removal::Reworked {
                    replacement: replacement.clone(),
                },
            )),
            _ => None,
        })
        .collect();
    operations
        .iter()
        .filter_map(|operation| match operation {
            edits::Operation::NodeDropped { node, .. } => Some(node.as_str()),
            _ => None,
        })
        .map(|node| {
            let removal = superseded.get(node).cloned().unwrap_or(Removal::Dropped);
            (node, removal)
        })
        .collect()
}

/// The answer a committed edit appends for a surface about the node it removed.
///
/// Authored by the **planner**, as [`findings`](crate::findings)' answer is: the
/// channel's own writer, asking for nothing, recording what the graph now says.
fn answer(node: &str, removal: &Removal) -> Reply {
    let edit = match removal {
        Removal::Superseded { replacement } => {
            format!("a committed `retry` of '{node}' superseded it with '{replacement}'")
        }
        // llmlint: ignore[changed_behavior_has_e2e] the discharge itself — a standing blocking
        // decision answered when its node leaves the graph — is driven end to end for a `retry`
        // and a `drop`; this arm only names the edit, and a node a rework takes is one settled
        // `done`, which no blocking decision this build raises is still standing about.
        // `a_rework_is_named_as_a_rework` holds the words.
        Removal::Reworked { replacement } => {
            format!("a committed `rework` of '{node}' superseded it with '{replacement}'")
        }
        Removal::Dropped => format!("a committed `drop` removed '{node}' from the graph"),
    };
    Reply {
        author: Author::default(),
        message: Some(format!(
            "discharged: the node this decision is about, '{node}', has left the graph."
        )),
        reason: Some(edit),
        ..Reply::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    use crate::channel::{source, Surface, SurfaceKind};

    /// A run directory of its own, removed when the test ends.
    struct Scratch {
        root: PathBuf,
        paths: RunPaths,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "onepipeline-discharge-{name}-{}",
                crate::sys::pid()
            ));
            let _ = std::fs::remove_dir_all(&root);
            let paths = RunPaths::under(&root, "demo");
            paths.create().expect("the run directory");
            Self { root, paths }
        }

        /// Queue a surface about `node` under `correlation`.
        fn raised(&self, node: &str, correlation: Option<&str>, blocking: bool) {
            ChannelState::new(&self.paths)
                .push(Surface {
                    domain: None,
                    id: 0,
                    kind: SurfaceKind::FINDING.into(),
                    message: format!("what should become of '{node}'?"),
                    source: source::PROPOSAL.into(),
                    blocking,
                    queued_at: crate::sys::now_millis(),
                    workstream: Some(node.to_owned()),
                    abandoned: false,
                    asker: None,
                    correlation: correlation.map(|key| key.parse().expect("a correlation")),
                    declined_ruling: None,
                })
                .expect("the surface queues");
        }

        fn answers(&self) -> Vec<crate::channel::QueuedReply> {
            ChannelState::new(&self.paths).replies()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn retried(node: &str) -> Vec<edits::Operation> {
        vec![
            edits::Operation::RetryRequested {
                node: node.to_owned(),
                replacement: format!("{node}-again"),
                reset: Vec::new(),
            },
            edits::Operation::NodeDropped {
                node: node.to_owned(),
                dependents: crate::channel::Dependents::Detach,
            },
        ]
    }

    fn dropped(node: &str) -> Vec<edits::Operation> {
        vec![edits::Operation::NodeDropped {
            node: node.to_owned(),
            dependents: crate::channel::Dependents::Detach,
        }]
    }

    /// Every shape a surface about a removed node can take, in one queue: the
    /// question it answers — once, however often the removal is recorded — the
    /// decision raised under no correlation it marks abandoned instead, and the
    /// report that holds nothing back and the question about a node still in the
    /// graph, both of which it leaves alone.
    #[test]
    fn only_a_standing_decision_about_the_removed_node_is_discharged() {
        let scratch = Scratch::new("scope");
        scratch.raised("gone", Some("c-gone"), true);
        scratch.raised("gone", None, true);
        scratch.raised("gone", Some("c-report"), false);
        scratch.raised("kept", Some("c-kept"), true);

        answer_removed(&scratch.paths, &retried("gone")).expect("the commit is recorded");
        answer_removed(&scratch.paths, &dropped("gone")).expect("and recorded again");

        let answers = scratch.answers();
        assert_eq!(answers.len(), 1, "{answers:#?}");
        assert_eq!(
            answers[0].correlation.as_ref().map(Correlation::as_str),
            Some("c-gone")
        );
        assert_eq!(
            answers[0].reply.reason.as_deref(),
            Some("a committed `retry` of 'gone' superseded it with 'gone-again'")
        );

        // The one under no correlation is marked by its id, and the report and
        // the question about the node still in the graph are left as they were —
        // which is what keeps the run held on that one question.
        let queue = ChannelState::new(&scratch.paths).queue();
        let marked = |correlation: Option<&str>, blocking: bool| {
            queue
                .waiting
                .iter()
                .find(|surface| {
                    surface.correlation.as_ref().map(Correlation::as_str) == correlation
                        && surface.blocking == blocking
                })
                .expect("the surface is still on the queue")
                .abandoned
        };
        assert!(marked(None, true), "the unkeyed decision was left standing");
        assert!(!marked(Some("c-report"), false));
        assert!(!marked(Some("c-kept"), true));
        assert!(crate::views::blocking_surface(&scratch.paths));
    }

    /// A `drop` is named as the drop it was, and an edit removing nothing
    /// answers nothing.
    #[test]
    fn a_drop_is_named_as_a_drop_and_an_edit_removing_nothing_answers_nothing() {
        let scratch = Scratch::new("drop");
        scratch.raised("gone", Some("c-gone"), true);

        answer_removed(&scratch.paths, &[]).expect("nothing to answer");
        assert!(scratch.answers().is_empty());

        answer_removed(&scratch.paths, &dropped("gone")).expect("the commit is recorded");
        let answers = scratch.answers();
        assert_eq!(
            answers[0].reply.reason.as_deref(),
            Some("a committed `drop` removed 'gone' from the graph")
        );
    }

    /// A `rework` is named as the rework it was, with the replacement carrying the
    /// node's work.
    #[test]
    fn a_rework_is_named_as_a_rework() {
        let scratch = Scratch::new("rework");
        scratch.raised("gone", Some("c-gone"), true);
        answer_removed(
            &scratch.paths,
            &[
                edits::Operation::ReworkRequested {
                    node: "gone".to_owned(),
                    replacement: "gone-rework-1".to_owned(),
                    reason: "review asked".to_owned(),
                    instruction: "do it".to_owned(),
                    comments: Vec::new(),
                    title: None,
                },
                edits::Operation::NodeDropped {
                    node: "gone".to_owned(),
                    dependents: crate::channel::Dependents::Detach,
                },
            ],
        )
        .expect("the commit is recorded");
        assert_eq!(
            scratch.answers()[0].reply.reason.as_deref(),
            Some("a committed `rework` of 'gone' superseded it with 'gone-rework-1'")
        );
    }

    /// The exception a bound verdict takes is its own envelope's removal of the
    /// question's node, and nothing else.
    #[test]
    fn the_exception_is_this_envelopes_own_removal_and_nothing_else() {
        let scratch = Scratch::new("alongside");
        scratch.raised("gone", Some("c-gone"), true);
        let key: Correlation = "c-gone".parse().expect("a correlation");
        let command = |op: &str, id: &str| {
            serde_json::from_value::<Command>(match op {
                "retry" => serde_json::json!({"op": "retry", "id": id, "node": {"id": format!("{id}-again")}}),
                _ => serde_json::json!({"op": op, "id": id, "dependents": "detach"}),
            })
            .expect("the command parses")
        };

        // Not answered yet: nothing to append beside.
        assert!(!answered_alongside(
            &scratch.paths,
            &key,
            &[command("retry", "gone")]
        ));
        answer_removed(&scratch.paths, &retried("gone")).expect("the commit is recorded");
        assert!(answered_alongside(
            &scratch.paths,
            &key,
            &[command("retry", "gone")]
        ));
        // A `drop` of the same node is not the edit whose answer is on the log.
        assert!(!answered_alongside(
            &scratch.paths,
            &key,
            &[command("drop", "gone")]
        ));
        assert!(!answered_alongside(
            &scratch.paths,
            &key,
            &[command("retry", "other")]
        ));
        assert!(!answered_alongside(&scratch.paths, &key, &[]));

        // A question an earlier verdict answered took no answer from any
        // removal, so the same edit arriving later does not reach the exception.
        scratch.raised("answered", Some("c-answered"), true);
        let answered: Correlation = "c-answered".parse().expect("a correlation");
        ChannelState::new(&scratch.paths)
            .answer_bound(
                &Reply {
                    message: Some("keep it".into()),
                    ..Reply::default()
                },
                Some(&answered),
            )
            .expect("the question is answered");
        answer_removed(&scratch.paths, &retried("answered")).expect("the commit is recorded");
        assert!(!answered_alongside(
            &scratch.paths,
            &answered,
            &[command("retry", "answered")]
        ));
        let stranger: Correlation = "c-never".parse().expect("a correlation");
        assert!(!answered_alongside(
            &scratch.paths,
            &stranger,
            &[command("retry", "gone")]
        ));
    }
}
