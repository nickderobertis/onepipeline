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
//!
//! A withdrawn change a remaining node still continues is **kept** rather than closed, by the
//! launch and by an explicit drop alike ([`retention_of`]): replacing a failed node while
//! keeping its branch must not close the draft, close any draft stacked on it, or delete the
//! branch the replacement is about to publish. While a remaining node whose effective pin
//! names the same repository and head branch is unfinished — never settled, or settled
//! `failed`, `cancelled` or `parked`, whose branch is kept for its retry — the change, its
//! branch and every draft stacked on it stay. A remaining node that settled `done` recording
//! the change as its own took it over, and it is never closed on the withdrawn node's
//! account. Each keep is said on stderr and raised as a non-blocking `check-in`, which the
//! journal records, naming the change, the branch and the node; nothing is written on the
//! task, so the next launch decides again, and once the last continuing node is withdrawn
//! itself, or settles `done` with another change, the change is handled by the rules above.

use crate::continuation::{Withdrawing, WithdrawnState};
use crate::ledger::{BranchRemoved, WithdrawnClose, WithdrawnNode};

/// How long the record of a close on its task may take to be answered.
pub(crate) const RECORD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// A validated explicit withdrawal. Delivery failures retain the graph anchors so the same
/// edit can finish a partial close without losing the task that records it.
pub(crate) struct DropWithdrawal {
    pub(crate) operations: Vec<crate::edits::Operation>,
    launch: crate::ledger::LaunchRecord,
    withdrawing: Vec<Withdrawing>,
    store: crate::taskgraph::Store,
    references: Vec<(crate::taskgraph::QualifiedId, onevcs::Url)>,
    scope: Vec<String>,
    keeping: Vec<Keeping>,
    paths: crate::views::RunPaths,
}

/// A remaining node of the plan, as [`retention_of`] reads whether it continues a withdrawn
/// change's branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Continuer {
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id, a repository and a branch are the plain `String`s the plan's own `Node` carries them as, compared with the withdrawn task's as written.
    /// The node's id.
    pub(crate) node: String,
    /// The repository it names.
    pub(crate) repo: Option<String>,
    /// Its effective branch pin: the plan's, else the one the run pins it to or records.
    pub(crate) branch: Option<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Whether it has finished with the branch.
    pub(crate) finished: Finished,
}

/// Whether a remaining node has finished with the branch it continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Finished {
    /// Not settled, or settled short of `done`: its branch is kept for its next dispatch.
    Unfinished,
    /// Settled `done`, at the change request its settlement records, where it records one.
    Done {
        /// The change request its settlement records.
        change_url: Option<onevcs::Url>,
    },
}

/// Why a withdrawn node's open change request is kept rather than closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Retention {
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id is the plain `String` the plan's own `Node::id` is, which every map of the run keys by; `Continuer::node` carries the same reason.
    /// These remaining nodes, in plan order, still continue its branch unfinished.
    Continued(Vec<String>),
    /// This remaining node settled `done` with the change as its own: it was handed over.
    HandedOver(String),
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// A withdrawn node's open change request that is kept, on the branch it is kept with, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keeping {
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` the plan's own `Node::id` is; `Withdrawing::node` carries the same reason.
    /// The withdrawn node.
    pub(crate) node: String,
    /// The open change request kept.
    pub(crate) change_url: onevcs::Url,
    /// Its head branch, kept with it.
    pub(crate) branch: crate::vcs::BranchName,
    /// Why its change stays.
    pub(crate) retention: Retention,
}

/// Split `withdrawing` into the changes to close by the rules above and the ones a node of
/// `remaining` keeps: an open change whose repository and head branch a remaining node's
/// effective pin names is handed over to the first such node settled `done` with that change
/// as its own, else kept while any such node is unfinished. A landed change, one recording no
/// branch, and one whose every continuing node settled `done` with another change are closed
/// or left alone as before. Both the launch and an explicit drop decide it here.
pub(crate) fn retention_of(
    withdrawing: Vec<Withdrawing>,
    remaining: &[Continuer],
) -> (Vec<Withdrawing>, Vec<Keeping>) {
    let mut closing = Vec::new();
    let mut keeping = Vec::new();
    for withdrawn in withdrawing {
        match retention(&withdrawn, remaining) {
            Some(kept) => keeping.push(kept),
            None => closing.push(withdrawn),
        }
    }
    (closing, keeping)
}

// llmlint: ignore[changed_behavior_has_e2e] a pure decision over the continuers it is handed, each arm driven by `tests::a_withdrawn_change_is_kept_while_a_continuing_node_is_unfinished_and_handed_to_its_taker`; `tests/e2e/withdrawn.rs` drives its keep and handover arms through the launch and the drop that build those continuers, and a journey per further arm would repeat a two-launch repository lifecycle to reach the same branch of this function.
fn retention(withdrawn: &Withdrawing, remaining: &[Continuer]) -> Option<Keeping> {
    let WithdrawnState::Open { change_url } = &withdrawn.state else {
        return None;
    };
    let branch = withdrawn.branch.as_ref()?;
    let continuing: Vec<&Continuer> = remaining
        .iter()
        .filter(|node| {
            node.node != withdrawn.node
                && node.repo.is_some()
                && node.repo == withdrawn.repo
                && node.branch.as_deref() == Some(branch.as_str())
        })
        .collect();
    let taker = continuing.iter().find(|node| {
        matches!(&node.finished, Finished::Done { change_url: Some(recorded) } if recorded == change_url)
    });
    let unfinished: Vec<String> = continuing
        .iter()
        .filter(|node| node.finished == Finished::Unfinished)
        .map(|node| node.node.clone())
        .collect();
    let retention = match taker {
        Some(taker) => Retention::HandedOver(taker.node.clone()),
        None if !unfinished.is_empty() => Retention::Continued(unfinished),
        None => return None,
    };
    Some(Keeping {
        node: withdrawn.node.clone(),
        change_url: change_url.clone(),
        branch: branch.clone(),
        retention,
    })
}

impl Keeping {
    /// The line `actor` — `launch '<run>'` or `drop` — says the keep on.
    pub(crate) fn said(&self, actor: &str) -> String {
        let (node, url, branch) = (&self.node, self.change_url.as_str(), self.branch.as_str());
        match &self.retention {
            Retention::Continued(by) => format!(
                "onepipeline: {actor} keeps the change request {url} and branch '{branch}' of \
                 withdrawn node '{node}' open, because {} still {} that branch; it is \
                 closed once the last of them is withdrawn or settles done with another change",
                quoted(by),
                continue_verb(by)
            ),
            Retention::HandedOver(to) => format!(
                "onepipeline: {actor} leaves the change request {url} and branch '{branch}' of \
                 withdrawn node '{node}' to node '{to}', which settled done with it as its own \
                 change"
            ),
        }
    }

    /// The non-blocking `check-in` the keep raises, naming the change, the branch and the node.
    pub(crate) fn surface(&self) -> crate::channel::Surface {
        let (node, url, branch) = (&self.node, self.change_url.as_str(), self.branch.as_str());
        let message = match &self.retention {
            Retention::Continued(by) => format!(
                "node '{node}' was withdrawn from the plan, and its change request {url} is kept \
                 open with its branch '{branch}' and any draft stacked on it, because {} still \
                 {} that branch. It is closed once the last of them is withdrawn, or \
                 settles done with another change.",
                quoted(by),
                continue_verb(by)
            ),
            Retention::HandedOver(to) => format!(
                "node '{node}' was withdrawn from the plan, and its change request {url} on \
                 branch '{branch}' is handed over to node '{to}', which settled done with it as \
                 its own change: it is never closed, nor its branch deleted, on '{node}''s \
                 account."
            ),
        };
        crate::channel::Surface {
            message,
            ..refused_surface(node, url, "")
        }
    }
}

/// The verb `nodes` continue a branch by, agreeing with how many they are.
fn continue_verb(nodes: &[String]) -> &'static str {
    if nodes.len() == 1 {
        "continues"
    } else {
        "continue"
    }
}

/// `node 'a'`, `node 'a', node 'b'`: the node ids, quoted, joined.
fn quoted(nodes: &[String]) -> String {
    let named: Vec<String> = nodes.iter().map(|node| format!("node '{node}'")).collect();
    named.join(", ")
}

/// Stage opt-in closure using the continuation reader's stored withdrawal validation.
pub(crate) fn stage_drop(
    paths: &crate::views::RunPaths,
    state: &crate::projection::RunState,
    frontier: &crate::edits::Frontier,
    candidate: &crate::graph::Graph,
    operations: Vec<crate::edits::Operation>,
) -> crate::error::Result<crate::engine::Staged> {
    use crate::error::Error;
    let launch: crate::ledger::LaunchRecord = crate::ledger::read_json(&paths.launch())?;
    let removed: std::collections::BTreeSet<_> = operations
        .iter()
        .filter_map(|op| match op {
            crate::edits::Operation::NodeDropped { node, .. } => Some(node.as_str()),
            _ => None,
        })
        .collect();
    let in_flight: Vec<_> = removed
        .iter()
        .filter(|id| {
            state.graph.get(id).is_some_and(|node| {
                node.kind == crate::plan::NodeKind::Agent && node.repo.is_some()
            }) && (frontier.in_flight.contains_key(**id)
                || state.recorded.get(**id).is_some_and(|recorded| {
                    recorded.status() == crate::graph::NodeStatus::Running
                        || recorded.cancelling_since().is_some()
                }))
        })
        .copied()
        .collect();
    if !in_flight.is_empty() {
        return Err(Error::Refused(format!(
            "drop: lifecycle nodes {} are still in flight; cancel them and wait for them to settle or park, then send the same drop; no selected node was withdrawn",
            in_flight.iter().map(|id| format!("'{id}'")).collect::<Vec<_>>().join(", ")
        )));
    }
    let store = crate::taskgraph::Store::at(if launch.dir.as_os_str().is_empty() {
        std::path::PathBuf::from(".")
    } else {
        launch.dir.clone()
    });
    let mut tasks = Vec::new();
    let mut references = Vec::new();
    if removed.iter().any(|id| {
        state
            .graph
            .get(id)
            .is_some_and(|node| node.kind == crate::plan::NodeKind::Agent && node.repo.is_some())
    }) {
        let project = launch.project.parse()?;
        let read = store.read_plan(&project).map_err(Error::from)?;
        for id in removed.iter().copied() {
            let Some(node) = state
                .graph
                .get(id)
                .filter(|node| node.kind == crate::plan::NodeKind::Agent && node.repo.is_some())
            else {
                continue;
            };
            if node.task_record.is_none()
                && !state.sessions.contains_key(id)
                && !state.board_settlements.contains_key(id)
                && !state.branches.contains_key(id)
            {
                continue;
            }
            let task = match node.task_record.as_ref() {
                Some(record) => {
                    let source = record
                        .source
                        .as_ref()
                        .map(|source| source.as_str())
                        .unwrap_or(project.source());
                    read.tasks.values().find(|task| {
                        task.id.source.as_str() == source && task.id.native.as_str() == record.id
                    })
                }
                None => read.tasks.get(id).or_else(|| {
                    read.tasks.values().find(|task| {
                        task.item
                            .metadata
                            .get(crate::taskgraph::NODE_KEY)
                            .and_then(serde_json::Value::as_str)
                            == Some(id)
                    })
                }),
            }
            .ok_or_else(|| {
                Error::Refused(format!(
                    "drop: node '{id}' has no stored task to record its withdrawal"
                ))
            })?;
            let mut metadata: serde_json::Map<String, serde_json::Value> =
                task.item.metadata.clone().into_iter().collect();
            crate::continuation::validate_withdrawal_metadata(id, &metadata)?;
            if let Some(settlement) = state.board_settlements.get(id) {
                metadata.insert(
                    crate::taskgraph::SETTLEMENT_KEY.into(),
                    serde_json::Value::Object(settlement.clone()),
                );
            }
            let mut settlement = metadata
                .get(crate::taskgraph::SETTLEMENT_KEY)
                .and_then(serde_json::Value::as_object)
                .cloned();
            let landed = state.landings.get(id) == Some(&crate::graph::Landing::Landed)
                || settlement.as_ref().is_some_and(|settled| {
                    settled.get("landing").and_then(serde_json::Value::as_str) == Some("landed")
                });
            let recorded_url = state
                .known_change_url(id)
                .or_else(|| {
                    state
                        .sessions
                        .get(id)
                        .and_then(|session| crate::vcs::change_opened_in(session.token()))
                })
                .or_else(|| {
                    settlement
                        .as_ref()
                        .and_then(|settled| settled.get("change_url"))
                        .and_then(serde_json::Value::as_str)
                        .and_then(crate::vcs::usable)
                })
                .or_else(|| {
                    metadata
                        .get(crate::taskgraph::CHANGE_URL_KEY)
                        .and_then(serde_json::Value::as_str)
                        .and_then(crate::vcs::usable)
                });
            let change_url = if landed || recorded_url.is_some() {
                recorded_url
            } else if node
                .repo
                .as_deref()
                .map(|repo| {
                    onevcs::resolve_repository(&onevcs::Providers::real(), repo)
                        .map(|resolved| {
                            resolved.policy.publication == onevcs::MergePolicy::LocalDirect
                        })
                        .map_err(|why| Error::Refused(why.to_string()))
                })
                .transpose()?
                .unwrap_or(false)
            {
                None
            } else if let Some(session) = state.sessions.get(id) {
                let discovered = crate::vcs::session_change(session.token()).map_err(|why| Error::Refused(format!(
                    "drop: node '{id}': its change request cannot be established: {why}; no anchor was removed; retry when the host answers"
                )))?;
                discovered.map(|change| {
                    references.push((
                        crate::taskgraph::QualifiedId::from(&task.id),
                        change.url.clone(),
                    ));
                    change.url.to_string()
                })
            // llmlint: ignore[changed_behavior_has_e2e] only a legacy or manually edited journal can carry a settled branch without the dispatch session every current lifecycle records. A synthetic end-to-end run deleting that session would duplicate DispatchSession's checkpoint validation at the cost of another repository lifecycle; the branch is conservatively refused, and the real cancelled-publication journey proves the current session-based recovery.
            } else if state.branches.contains_key(id) {
                return Err(Error::Refused(format!(
                    "drop: node '{id}': its recorded branch has no session or change request reference; its change request cannot be established; restore the session reference before retrying; no anchor was removed"
                )));
            } else {
                None
            };
            if let Some(change_url) = change_url {
                let settled = settlement.get_or_insert_with(|| {
                    serde_json::Map::from_iter([("status".into(), serde_json::json!("cancelled"))])
                });
                settled.insert("change_url".into(), serde_json::json!(change_url));
                if landed {
                    settled.insert(
                        "landing".into(),
                        serde_json::json!(crate::graph::Landing::Landed.as_str()),
                    );
                }
                metadata.insert(
                    crate::taskgraph::SETTLEMENT_KEY.into(),
                    serde_json::Value::Object(settled.clone()),
                );
            }
            tasks.push(crate::taskgraph::WithdrawnTask {
                id: crate::taskgraph::QualifiedId::from(&task.id),
                node: Some(id.to_owned()),
                repo: node.repo.clone(),
                metadata,
                position: tasks.len(),
            });
        }
    }
    // A dropped change a remaining node still continues is kept, as a launch keeps it, and a
    // draft stacked on a parent whose branch is kept stays where it is.
    let continuers: Vec<Continuer> = candidate
        .iter()
        .filter(|node| !removed.contains(node.id.as_str()))
        .map(|node| {
            let done = state
                .recorded
                .get(&node.id)
                .is_some_and(|recorded| recorded.status() == crate::graph::NodeStatus::Done);
            Continuer {
                node: node.id.clone(),
                repo: node.repo.clone(),
                // llmlint: ignore[changed_behavior_has_e2e] a remaining node with no plan pin is on the dropped change's branch only as a retry of the dropped lineage, whose branch the run records; the drop journey drives the plan-pinned continuer through the same `retention_of`, and staging a retry beside it would add a lifecycle to reach that one decision again.
                branch: node
                    .branch
                    .clone()
                    .or_else(|| state.branches.get(&node.id).cloned()),
                finished: if done {
                    Finished::Done {
                        change_url: state
                            .known_change_url(&node.id)
                            .and_then(|url| onevcs::Url::parse(&url).ok()),
                    }
                } else {
                    Finished::Unfinished
                },
            }
        })
        .collect();
    let (withdrawing, keeping) =
        retention_of(crate::continuation::withdrawing_tasks(&tasks)?, &continuers);
    let unkept: std::collections::BTreeSet<&str> = removed
        .iter()
        .copied()
        .filter(|id| !keeping.iter().any(|kept| kept.node == *id))
        .collect();
    crate::continuation::validate_withdrawn_stack(candidate, &state.board_settlements, &unkept)?;
    Ok(crate::engine::Staged::DropWithdrawal(Box::new(
        DropWithdrawal {
            operations,
            launch,
            withdrawing,
            store,
            references,
            scope: crate::boundary::of_run(&crate::boundary::plan_now(state)).scope,
            keeping,
            paths: paths.clone(),
        },
    )))
}

impl DropWithdrawal {
    pub(crate) fn apply(self) -> crate::error::Result<Vec<crate::edits::Operation>> {
        use crate::error::Error;
        let run = crate::publicid::on_store(&self.launch);
        // Save a discovery before closing: after a timeout the host may no longer list the
        // draft, and retry still needs its URL to clean the branch and record withdrawal.
        for (task, change) in &self.references {
            crate::review::failpoint("withdrawal-reference")?;
            self.store.set_task_metadata_within(
                task,
                crate::taskgraph::CHANGE_URL_KEY,
                &serde_json::json!(change),
                crate::timescale::scaled(RECORD_DEADLINE),
                &self.scope,
            )?;
        }
        for kept in &self.keeping {
            eprintln!("{}", kept.said("drop"));
            crate::engine::raise(
                &self.paths,
                &mut crate::journal::Journal::open(&self.paths),
                kept.surface(),
            )?;
        }
        for task in &self.withdrawing {
            match close_one(&self.launch.project, &run, task, &|request| {
                onevcs::close_change(&onevcs::Providers::real(), request)
            }) {
                Closing::Landed(_) => {},
                Closing::Closed { record, .. } => {
                    record_on_task(&self.store, &task.task, &record, &self.scope)
                        .map_err(|why| Error::Refused(format!(
                            "drop: draft of '{}' closed but withdrawal recording failed: {why}; \
                             graph anchors retained; retry the drop", task.node
                        )))?;
                }
                Closing::Refused { node, change_url, why } => return Err(Error::Refused(format!(
                    "drop: cannot withdraw '{node}' ({change_url}) in run '{}': {why}; graph anchors retained; retry the same drop to finish closing and recording the selection", self.launch.run_id
                ))),
            }
        }
        Ok(self.operations)
    }
}

/// Record a successful close using the same stored shape and deadline for launches and edits.
pub(crate) fn record_on_task(
    store: &crate::taskgraph::Store,
    task: &crate::taskgraph::QualifiedId,
    record: &WithdrawalRecord,
    scope: &[String],
) -> crate::error::Result<()> {
    crate::review::failpoint("withdrawal-record")?;
    let value = serde_json::to_value(record)
        .map_err(|why| crate::error::Error::Invalid(why.to_string()))?;
    store.set_task_metadata_within(
        task,
        crate::taskgraph::WITHDRAWAL_KEY,
        &value,
        crate::timescale::scaled(RECORD_DEADLINE),
        scope,
    )
}

/// What closing one withdrawn node's change request came to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Closing {
    /// Its change landed, so nothing was closed and nothing is recorded on the task: the launch
    /// record's entry.
    Landed(WithdrawnNode),
    /// The launch closed it or found it closed: the launch record's entry, and the record
    /// written on the task.
    Closed {
        /// The launch record's entry.
        entry: WithdrawnNode,
        /// What is written on the task as its withdrawal.
        record: WithdrawalRecord,
    },
    /// The close was refused or not answered, and why.
    Refused {
        // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` the plan's own `Node::id` is, which every map of the run keys by; `Withdrawing::node` carries the same reason.
        /// The withdrawn node.
        node: String,
        /// The change request that stays open.
        change_url: onevcs::Url,
        /// The refusal, in the sibling's words.
        why: String,
    },
}

/// The record of a close written on a withdrawn task as its
/// [`WITHDRAWAL_KEY`](crate::taskgraph::WITHDRAWAL_KEY): what `continuation::StoredWithdrawal`
/// reads back.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WithdrawalRecord {
    // llmlint: ignore[invalid_states_unrepresentable] a run id is the `String` every record of this crate carries it as — `src/error.rs` records why there is no `RunId` newtype — and the one written here is the run's own, held to `ledger::is_valid_run_id` where it was minted and again where it is read back.
    /// The run that closed it.
    run: String,
    /// The change request.
    change_url: onevcs::Url,
    /// What the close found to do.
    closed: crate::continuation::StoredClose,
    /// What deleting its head branch found to do.
    branch: BranchRemoved,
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
    let change_url = match &withdrawing.state {
        WithdrawnState::Landed(references) => {
            return Closing::Landed(WithdrawnNode {
                node: withdrawing.node.clone(),
                change_url: references.change_url().map(ToString::to_string),
                landing_commit: references.commit().map(|commit| commit.0.clone()),
                closed: WithdrawnClose::Landed,
                branch: None,
            });
        }
        WithdrawnState::Open { change_url } => change_url,
    };
    let refused = |why: String| Closing::Refused {
        node: withdrawing.node.clone(),
        change_url: change_url.clone(),
        why,
    };
    let Some(repo) = &withdrawing.repo else {
        return refused("its task names no repository to close its change request in".to_owned());
    };
    let request = onevcs::CloseRequest {
        repo: repo.clone(),
        change: change_url.clone(),
        reason: reason(project, &withdrawing.node),
    };
    let closed = match close(&request) {
        Ok(closed) => closed,
        Err(why) => return refused(why.to_string()),
    };
    let outcome = match closed.outcome {
        onevcs::CloseOutcome::Closed => crate::continuation::StoredClose::Closed,
        onevcs::CloseOutcome::AlreadyClosed => crate::continuation::StoredClose::AlreadyClosed,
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
        closed: match outcome {
            crate::continuation::StoredClose::Closed => WithdrawnClose::Closed,
            crate::continuation::StoredClose::AlreadyClosed => WithdrawnClose::AlreadyClosed,
        },
        branch: Some(branch),
    };
    Closing::Closed {
        entry,
        record: WithdrawalRecord {
            run: run.to_owned(),
            change_url: closed.change,
            closed: outcome,
            branch,
        },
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
        domain: None,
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
    use serde_json::json;

    fn withdrawing(landed: bool) -> Withdrawing {
        let change_url =
            onevcs::Url::parse("https://github.com/owner/service/pull/3").expect("a URL");
        Withdrawing {
            node: "spike".to_owned(),
            repo: Some("github.com/owner/service".to_owned()),
            task: "plans:t-spike".parse().expect("a qualified id"),
            branch: crate::vcs::BranchName::checked("work/spike"),
            state: if landed {
                WithdrawnState::Landed(crate::continuation::LandingReferences::Change(change_url))
            } else {
                WithdrawnState::Open { change_url }
            },
        }
    }

    fn continuer(node: &str, branch: &str, finished: Finished) -> Continuer {
        Continuer {
            node: node.to_owned(),
            repo: Some("github.com/owner/service".to_owned()),
            branch: Some(branch.to_owned()),
            finished,
        }
    }

    fn done(change_url: &str) -> Finished {
        Finished::Done {
            change_url: Some(onevcs::Url::parse(change_url).expect("a URL")),
        }
    }

    #[test]
    fn a_withdrawn_change_is_kept_while_a_continuing_node_is_unfinished_and_handed_to_its_taker() {
        let decide = |remaining: &[Continuer]| {
            let (closing, keeping) = retention_of(vec![withdrawing(false)], remaining);
            (
                closing.len(),
                keeping.into_iter().map(|kept| kept.retention).next(),
            )
        };
        let own = "https://github.com/owner/service/pull/3";
        let other = "https://github.com/owner/service/pull/4";
        // Nothing continues it, or only another branch or repository: closed as before.
        assert_eq!(decide(&[]), (1, None));
        assert_eq!(
            decide(&[continuer("fix", "work/other", Finished::Unfinished)]),
            (1, None)
        );
        let mut elsewhere = continuer("fix", "work/spike", Finished::Unfinished);
        elsewhere.repo = Some("github.com/owner/other".to_owned());
        assert_eq!(decide(&[elsewhere]), (1, None));
        // Unfinished continuers keep it, named in plan order.
        assert_eq!(
            decide(&[
                continuer("fix", "work/spike", Finished::Unfinished),
                continuer("fix-2", "work/spike", Finished::Unfinished),
            ]),
            (
                0,
                Some(Retention::Continued(vec![
                    "fix".to_owned(),
                    "fix-2".to_owned()
                ]))
            )
        );
        // A continuer done with the change as its own took it over, before any unfinished one.
        assert_eq!(
            decide(&[
                continuer("fix-2", "work/spike", Finished::Unfinished),
                continuer("fix", "work/spike", done(own)),
            ]),
            (0, Some(Retention::HandedOver("fix".to_owned())))
        );
        // Done with another change, or with none: the usual rules close it.
        assert_eq!(
            decide(&[continuer("fix", "work/spike", done(other))]),
            (1, None)
        );
        assert_eq!(
            decide(&[continuer(
                "fix",
                "work/spike",
                Finished::Done { change_url: None }
            )]),
            (1, None)
        );
        // A landed change is left alone by the usual rules, whatever continues it.
        let (closing, keeping) = retention_of(
            vec![withdrawing(true)],
            &[continuer("fix", "work/spike", Finished::Unfinished)],
        );
        assert_eq!((closing.len(), keeping.len()), (1, 0));
    }

    #[test]
    fn a_landed_withdrawal_closes_nothing_and_records_nothing_on_the_task() {
        let closing = close_one("plans:p", "run-1", &withdrawing(true), &|_| {
            panic!("a landed change is never closed")
        });
        let Closing::Landed(entry) = closing else {
            panic!("a landed withdrawal is left alone");
        };
        assert_eq!(entry.closed, WithdrawnClose::Landed);
        assert_eq!(entry.branch, None);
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
