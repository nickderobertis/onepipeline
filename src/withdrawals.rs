//! A continuing launch closes the open change request of each node its plan withdrew.
//!
//! A node leaves a plan by its task being withdrawn — closed on the store as cancelled — and a
//! launch makes no node of it. Its draft would otherwise stay open on the host, and its branch
//! stay counted as unpublished work, for a piece of work the plan no longer wants. So before
//! its first dispatch, a launch continuing the project closes each such change request that is
//! open and unlanded, through `onevcs::close_change`, which posts the reason on it and deletes
//! its head branch from the origin and from this host. The work stays recoverable from the
//! closed change request, and putting the task back runs it as new work.
//!
//! What the close found is recorded three times: on the launch record's `withdrawn`, on
//! stderr, and on the task itself as [`WITHDRAWAL_KEY`](crate::taskgraph::WITHDRAWAL_KEY),
//! which a later launch reads to close nothing again. A withdrawn node whose change landed is
//! left alone. A close the sibling or its host refuses fails that node's close only: it is
//! said on stderr and raised as a `check-in`, the launch goes on, and — no record having been
//! written — the next launch tries again.

use serde_json::{json, Value};

use crate::continuation::Withdrawing;
use crate::ledger::{BranchRemoved, WithdrawnClose, WithdrawnNode};

/// How long the record of a close on its task may take to be answered.
pub(crate) const RECORD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// What closing one withdrawn node's change request came to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Closing {
    /// The launch closed it, found it closed, or left it because its change landed: what the
    /// launch record keeps, and the record written on the task where anything was closed.
    Settled {
        /// The launch record's entry.
        entry: WithdrawnNode,
        /// What is written on the task as its withdrawal, absent for a landed change.
        record: Option<Value>,
    },
    /// The close was refused or not answered, and why.
    Refused {
        /// The withdrawn node.
        node: String,
        /// The change request that stays open.
        change_url: String,
        /// The refusal, in the sibling's words.
        why: String,
    },
}

/// The words a closed change request is told why it was closed in: the plan, and that the
/// node's task was withdrawn.
pub(crate) fn reason(project: &str, node: &str) -> String {
    format!(
        "Closed by onepipeline: the plan {project} withdrew the task of node '{node}', so this \
         change request is closed and its branch deleted. Its work stays recoverable from this \
         closed change request, and putting the task back in the plan runs it as new work on \
         a new draft."
    )
}

/// Close `withdrawing`'s change request through `close`, as run `run` of `project` does.
pub(crate) fn close_one(
    project: &str,
    run: &str,
    withdrawing: &Withdrawing,
    close: &dyn Fn(&onevcs::CloseRequest) -> onevcs::Result<onevcs::Closed>,
) -> Closing {
    if withdrawing.landed {
        return Closing::Settled {
            entry: WithdrawnNode {
                node: withdrawing.node.clone(),
                change_url: withdrawing.change_url.clone(),
                landing_commit: withdrawing.landing_commit.clone(),
                closed: WithdrawnClose::Landed,
                branch: None,
            },
            record: None,
        };
    }
    let Some(change_url) = &withdrawing.change_url else {
        // llmlint: ignore[changed_behavior_has_e2e] `withdrawing_of` names no unlanded node without a change request, so this arm is the type's and not a state a launch reaches.
        return Closing::Refused {
            node: withdrawing.node.clone(),
            change_url: String::new(),
            why: "its settlement records no change request to close".to_owned(),
        };
    };
    let refused = |why: String| Closing::Refused {
        node: withdrawing.node.clone(),
        change_url: change_url.clone(),
        why,
    };
    let Some(repo) = &withdrawing.repo else {
        return refused("its task names no repository to close its change request in".to_owned());
    };
    let change = match onevcs::Url::parse(change_url) {
        Ok(change) => change,
        Err(why) => return refused(format!("its change request is not a URL: {why}")),
    };
    let request = onevcs::CloseRequest {
        repo: repo.clone(),
        change,
        reason: reason(project, &withdrawing.node),
    };
    let closed = match close(&request) {
        Ok(closed) => closed,
        Err(why) => return refused(why.to_string()),
    };
    let outcome = match closed.outcome {
        onevcs::CloseOutcome::Closed => WithdrawnClose::Closed,
        onevcs::CloseOutcome::AlreadyClosed => WithdrawnClose::AlreadyClosed,
        // llmlint: ignore[changed_behavior_has_e2e] `CloseOutcome` is the sibling's non-exhaustive enum, and 0.70.0 answers only the two arms above; a newer word is refused rather than recorded as one of them.
        other => return refused(format!("onevcs answered the close as {other:?}")),
    };
    let branch = match closed.branch_removal {
        onevcs::BranchRemoval::Deleted => BranchRemoved::Deleted,
        onevcs::BranchRemoval::AlreadyGone => BranchRemoved::AlreadyGone,
        // llmlint: ignore[changed_behavior_has_e2e] the sibling's non-exhaustive enum, as above.
        other => return refused(format!("onevcs answered the branch removal as {other:?}")),
    };
    let entry = WithdrawnNode {
        node: withdrawing.node.clone(),
        change_url: Some(closed.change.to_string()),
        landing_commit: None,
        closed: outcome,
        branch: Some(branch),
    };
    let record = json!({
        "run": run,
        "change_url": entry.change_url,
        "closed": outcome,
        "branch": branch,
    });
    Closing::Settled {
        entry,
        record: Some(record),
    }
}

/// The line a launch says a settled close on.
pub(crate) fn said(run: &str, entry: &WithdrawnNode) -> String {
    match entry.closed {
        WithdrawnClose::Landed => format!(
            "onepipeline: launch '{run}' leaves withdrawn node '{}', whose change landed",
            entry.node
        ),
        WithdrawnClose::Closed | WithdrawnClose::AlreadyClosed => format!(
            "onepipeline: launch '{run}' closes the change request of withdrawn node '{}' and \
             deletes its branch",
            entry.node
        ),
    }
}

/// The `check-in` a refused close raises: the node, the change request left open, the
/// refusal, and that the next launch tries again.
pub(crate) fn refused_surface(node: &str, change_url: &str, why: &str) -> crate::channel::Surface {
    crate::channel::Surface {
        id: 0,
        kind: crate::channel::SurfaceKind::CHECK_IN.into(),
        message: format!(
            "node '{node}' was withdrawn from the plan, and closing its change request \
             {change_url} was refused: {why}. The change request and its branch stay open; the \
             next launch of the project tries the close again."
        ),
        source: crate::channel::source::RECONCILER.into(),
        blocking: false,
        queued_at: crate::sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: None,
        correlation: None,
        declined_ruling: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn withdrawing(landed: bool) -> Withdrawing {
        Withdrawing {
            node: "spike".to_owned(),
            repo: Some("github.com/owner/service".to_owned()),
            change_url: Some("https://github.com/owner/service/pull/3".to_owned()),
            landing_commit: None,
            task: "plans:t-spike".to_owned(),
            landed,
        }
    }

    #[test]
    fn a_landed_withdrawal_closes_nothing_and_records_nothing_on_the_task() {
        let closing = close_one("plans:p", "run-1", &withdrawing(true), &|_| {
            panic!("a landed change is never closed")
        });
        let Closing::Settled { entry, record } = closing else {
            panic!("a landed withdrawal settles");
        };
        assert_eq!(entry.closed, WithdrawnClose::Landed);
        assert_eq!(entry.branch, None);
        assert_eq!(record, None);
        assert_eq!(
            serde_json::to_value(&entry).expect("an entry"),
            json!({"node": "spike", "change_url": "https://github.com/owner/service/pull/3", "closed": "landed"})
        );
    }

    #[test]
    fn a_refused_close_names_the_node_the_change_and_the_refusal() {
        let closing = close_one("plans:p", "run-1", &withdrawing(false), &|_| {
            Err(onevcs::Error::Invalid {
                reason: "the host refused".to_owned(),
            })
        });
        let Closing::Refused { node, why, .. } = closing else {
            panic!("a refused close is refused");
        };
        assert_eq!(node, "spike");
        assert!(why.contains("the host refused"), "{why}");
    }
}
