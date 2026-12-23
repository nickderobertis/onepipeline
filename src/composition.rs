//! The task a node's dispatch is given, composed in one place.
//!
//! A dispatch composes a node's task from the node and five things the run knows at the
//! moment it dispatches: the out-of-repository dependencies its branch builds against (the
//! reference block), the stack it is drafted on, the manager's notes a resumed attempt
//! carries, the `## Rework` section a rework's replacement is dispatched with — read off the
//! run's `rework-requested` record, never off the node's stored task — and, in a mixed plan,
//! its side of the repository boundary. The direct dispatch, the lifecycle step dispatch and
//! the plan-edit hook all compose through [`direct`] and [`step`], and the hook gathers those
//! five through [`Inputs::now`] from the same state the
//! dispatching loop holds — so what the hook is shown is what the next dispatch is given.
//!
//! Where the node's task or amendment carries a merge-path-verified group, each group heading
//! and amendment label of that block is followed by the engine's instruction to the judge
//! ([`crate::criteria_groups::instructed`]); a task stating none composes as it always did.
//!
//! What only the session itself can know — a provisioning failure, a merge left in progress —
//! is added to the first turn after the session opens, and is no part of this composition.

use std::collections::BTreeMap;

use crate::graph::NodeStatus;
use crate::ledger::RunPaths;
use crate::plan::{CrossRepoReference, Node, NodeKind, Step};
use crate::projection::RunState;

/// The task a direct node's dispatch is given.
pub(crate) fn direct(
    node: &Node,
    references: &[CrossRepoReference],
    boundary: Option<&str>,
) -> String {
    let task = crate::criteria_groups::instructed(&node.rendered_task_with(references));
    crate::boundary::with_section(task, boundary)
}

/// The task one step of a lifecycle node is given: the step's own prose with the node's
/// amendment, note and references, the notes a resumed attempt carries, the `## Rework`
/// section where the node is a rework's replacement, the Stack section where the node is
/// drafted on stack parents, and the boundary section last.
pub(crate) fn step(
    step: &Step,
    node: &Node,
    references: &[CrossRepoReference],
    notes: &[crate::note::RecordedNote],
    rework: Option<&str>,
    stack: Option<&crate::stack::Stack>,
    boundary: Option<&str>,
) -> String {
    let task = with_rework(
        crate::criteria_groups::instructed(&step.rendered_task_carrying(node, references, notes)),
        rework,
    );
    let task = match stack {
        Some(stack) => format!("{task}\n\n{}", stack.task_section()),
        None => task,
    };
    crate::boundary::with_section(task, boundary)
}

/// `task` followed by a rework's `## Rework` section, where there is one.
pub(crate) fn with_rework(task: String, rework: Option<&str>) -> String {
    match rework {
        Some(section) => format!("{}\n\n{}", task.trim_end(), section),
        None => task,
    }
}

/// The `## Rework` section `node`'s dispatch is composed with, where the run's record holds a
/// `rework-requested` whose replacement it is: the reason, the instruction and the comments
/// that record kept. Composed here rather than stored on the node, so the task the plan store
/// is written from stays the approved one.
pub(crate) fn rework_of(state: &RunState, node: &str) -> Option<String> {
    state
        .reworks
        .values()
        .find(|rework| rework.replacement == node)
        .map(|rework| {
            crate::edits::rework_section(&rework.reason, &rework.instruction, &rework.comments)
        })
}

/// Everything beside the node a dispatch composes its task from, as the run stands now.
pub(crate) struct Inputs {
    /// The node as the dispatch composes it: a resumed attempt's own, where one is pending.
    pub(crate) node: Node,
    pub(crate) references: Vec<CrossRepoReference>,
    pub(crate) notes: Vec<crate::note::RecordedNote>,
    /// The `## Rework` section, where the node is a rework's replacement.
    pub(crate) rework: Option<String>,
    pub(crate) stack: Option<crate::stack::Stack>,
    pub(crate) boundary: Option<String>,
    /// The steps a resumed attempt has already finished, which its dispatch skips.
    pub(crate) completed: Vec<String>,
}

impl Inputs {
    /// What `node`'s next dispatch would be composed from, read exactly as the dispatching
    /// loop reads it: the reference block from `references` — the release watch's rows — the
    /// stack from [`crate::stack::placement`], the boundary section from
    /// [`crate::boundary::section`] over the plan as it stands, and, where an attempt of the
    /// node is waiting to resume,
    /// that attempt's node and the notes the record now says it carries.
    ///
    /// # Errors
    ///
    /// A note record this build cannot read, as the dispatch itself would meet it.
    pub(crate) fn now(
        paths: &RunPaths,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
        node: &Node,
        references: Vec<CrossRepoReference>,
        resuming: Option<&crate::lifecycle::Continuation>,
        same_identity: &dyn Fn(&str, &str) -> bool,
    ) -> crate::error::Result<Self> {
        let plan_name = state
            .plan
            .as_ref()
            .and_then(|plan| plan.name.clone())
            .unwrap_or_else(|| paths.run.clone());
        let stack = crate::stack::placement(state, statuses, node, &plan_name, same_identity)
            .ok()
            .flatten();
        let plan = crate::boundary::plan_now(state);
        let boundary = crate::boundary::section(&crate::boundary::of_run(&plan), &plan, node);
        let rework = rework_of(state, &node.id);
        let (node, notes, completed) = match resuming {
            Some(continuation) => (
                continuation.node.clone(),
                crate::note::standing_for(paths, &node.id)?.notes(),
                continuation
                    .node
                    .resume
                    .as_ref()
                    .map(|resume| resume.completed_steps.clone())
                    .unwrap_or_default(),
            ),
            None => (
                node.clone(),
                Vec::new(),
                node.resume
                    .as_ref()
                    .map(|resume| resume.completed_steps.clone())
                    .unwrap_or_default(),
            ),
        };
        Ok(Self {
            node,
            references,
            notes,
            rework,
            stack,
            boundary,
            completed,
        })
    }

    /// The task the node's next dispatch is given: a direct node's own, or the first agent
    /// step of a lifecycle node its attempt has not finished — the step that dispatch is.
    pub(crate) fn next_task(&self) -> String {
        let node = &self.node;
        if node.repo.is_none() {
            return direct(node, &self.references, self.boundary.as_deref());
        }
        let steps = crate::lifecycle::ordered_steps(node).unwrap_or_default();
        let declared = node.steps.is_some();
        let next = steps.iter().find(|candidate| {
            candidate.kind == NodeKind::Agent
                && !(declared && self.completed.iter().any(|done| done == &candidate.id))
        });
        match next {
            Some(next) => step(
                next,
                node,
                &self.references,
                &self.notes,
                self.rework.as_deref(),
                self.stack.as_ref(),
                self.boundary.as_deref(),
            ),
            // Nothing left to dispatch: a node of human steps alone is shown its own prose.
            None => node.rendered_task(),
        }
    }
}

/// The task a fresh dispatch of `node` — or of its step `step` — would be composed with from
/// the plan at rest: no reference block, notes or stack, which exist only inside a run, and
/// the boundary section where the plan is a mixed one. What `onepipeline plan task` prints.
///
/// Without `step` it is the node's first dispatch: a direct node's own task, or the first
/// agent step of a lifecycle node, as [`Inputs::next_task`] picks it.
///
/// # Errors
///
/// A `step` the node does not hold, one that is not an agent's, a `step` on a node that
/// dispatches no steps, or steps that cannot be ordered.
pub(crate) fn at_rest(
    node: &Node,
    step_id: Option<&str>,
    boundary: Option<&str>,
) -> std::result::Result<String, String> {
    let Some(step_id) = step_id else {
        return Ok(Inputs {
            node: node.clone(),
            references: Vec::new(),
            notes: Vec::new(),
            rework: None,
            stack: None,
            boundary: boundary.map(str::to_owned),
            completed: Vec::new(),
        }
        .next_task());
    };
    if node.repo.is_none() {
        return Err(format!(
            "node '{}' is a direct node, which dispatches its own task and no step",
            node.id
        ));
    }
    let steps = crate::lifecycle::ordered_steps(node)?;
    let found = steps
        .iter()
        .find(|candidate| candidate.id == step_id)
        .ok_or_else(|| format!("node '{}' has no step '{step_id}'", node.id))?;
    if found.kind != NodeKind::Agent {
        return Err(format!(
            "node '{}': step '{step_id}' is not an agent's, so nothing is dispatched for it",
            node.id
        ));
    }
    Ok(step(found, node, &[], &[], None, None, boundary))
}

/// The task `node`'s next dispatch would be given by a driver starting on the run now: its
/// release watch freshly started from the run's record and asked about this node, and no
/// attempt of it pending a resume — a resumed attempt lives in the driver that held it, and
/// that driver is gone. What the process applying an edit with nothing driving the run shows
/// the plan-edit hook.
///
/// # Errors
///
/// A note record this build cannot read, as the dispatch itself would meet it.
pub(crate) fn of_a_fresh_driver(
    paths: &RunPaths,
    state: &RunState,
    node: &Node,
) -> crate::error::Result<String> {
    let mut releases = crate::release::Watch::of_run(paths);
    releases.refresh(paths, state, std::slice::from_ref(node));
    let references = releases.references(node);
    let statuses = state.statuses();
    Ok(Inputs::now(
        paths,
        state,
        &statuses,
        node,
        references,
        None,
        &crate::engine::same_identity,
    )?
    .next_task())
}
