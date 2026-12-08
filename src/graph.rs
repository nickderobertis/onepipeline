//! The task DAG: what a plan must be, and what its nodes may do next.
//!
//! Two questions live here and nowhere else. **Is this graph legal?** — the node
//! shape rules, the reference rules, and acyclicity, checked at the trust
//! boundary so a typo fails loudly before any provider time is spent. And
//! **what may run now?** — each node's derived status against the nodes that
//! have already settled.
//!
//! `blocked` and `skipped` are *derived*, never stored: every committed edit
//! discards them and re-derives them against the new graph, so a node the
//! planner just made eligible is schedulable on the same pass.

use std::collections::{BTreeMap, BTreeSet};

use onevcs::provenance::SUBJECT_LIMIT;
use serde::{Deserialize, Serialize};

use crate::controls::NodeControls;
use crate::controls::WORKER_MEMBER;
use crate::error::{Error, Result};
use crate::plan::{Node, NodeKind, Plan, Step};
use crate::refusal::Refusal;

/// The separator reserved for addressing a step within its node.
pub const STEP_SEPARATOR: char = '/';

/// The identity of a node this graph carries.
///
/// A newtype and never a bare `String`, because a node identity is not free text
/// and the place that says so is here: [`validate`] refuses a plan whose node has
/// a blank id, and this is the type that carries what that refusal established
/// past it. [`NodeRef::of`] is the only constructor and it takes a
/// [`Node`] — so an identity crossing a boundary as a value of this type came
/// from a node in a graph, rather than from a field anybody could put anything
/// in.
///
/// Used where a node identity leaves the reconcile loop's own scope and has to
/// be carried rather than borrowed: a message from a dispatch thread, which is
/// exactly where an unvalidated string would arrive at the single writer with
/// nothing left to check it.
///
/// Ordered, so a map this crate keys by node identity can be keyed by the type
/// that *is* one rather than by the string it spells.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NodeRef(String);

impl NodeRef {
    /// The identity of `node`, or `None` where it has none.
    ///
    /// Fallible rather than assumed, even though [`validate`] has already
    /// refused a blank id on every path a plan reaches execution by: a
    /// constructor that took the id on trust would leave the empty identity
    /// representable again, one indirection later.
    pub(crate) fn of(node: &Node) -> Option<Self> {
        let id = node.id.trim();
        (!id.is_empty()).then(|| Self(id.to_string()))
    }

    /// The identity as a graph, a journal label, and a surface spell it.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Borrowed as the id it spells, so a map keyed by this type is *looked up* with
/// the id a graph node or a dependency edge already holds.
///
/// Without it a lookup would have to spell a `&str` back into a `NodeRef`, and
/// the only honest way to do that is a constructor taking a bare string — which
/// is the thing this type exists to keep out. Borrowing keeps construction on
/// [`NodeRef::of`] alone while leaving reads cheap.
impl std::borrow::Borrow<str> for NodeRef {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// Where a node has got to.
///
/// The settled statuses are recorded in the journal; [`Blocked`](Self::Blocked)
/// and [`Skipped`](Self::Skipped) are derived on every read and never written as
/// a node's own settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeStatus {
    /// Not yet eligible, and nothing prevents it becoming so.
    Pending,
    /// Eligible now: every dependency is `done`.
    Ready,
    /// A dispatch is in flight.
    Running,
    /// A ready human action needs a person.
    Waiting,
    /// Transitively gated by a waiting human or a parked dependency.
    Blocked,
    /// A planner `cancel` idled it. No later pass dispatches it until a
    /// `requeue`.
    Parked,
    /// A `drop` or `retry` stopped its dispatch cooperatively. Deliberately not
    /// [`Parked`](Self::Parked): the engine took this stop, so the harness
    /// finishes what it started, while a park is the planner's own idle.
    Cancelled,
    /// It executed and completed.
    Done,
    /// It executed and completed, and the change it published is a **draft**
    /// because a release it adopted early has not happened yet.
    ///
    /// Neither settled nor running: merging now would make the node's temporary
    /// git pin permanent in a base branch, so no dependent may start on it and no
    /// run holding one has settled. What clears it is the release arriving, which
    /// puts a new worker on the branch this node already has.
    ///
    /// Its twin is [`CompleteHeld`](Self::CompleteHeld), for a publication that
    /// opens no change request to be a draft; [`awaits_release`](Self::awaits_release)
    /// is the one predicate both answer, and everything that reads either reads it.
    CompleteDraft,
    /// It executed and completed, and its publication opens no change request
    /// (`local-direct`), so its finished branch is **held unlanded** on its
    /// identity's origin because a release it adopted early has not happened yet.
    ///
    /// Exactly [`CompleteDraft`](Self::CompleteDraft) in every way the run reads
    /// it — not settled, no dependent starts on it, and the release arriving puts a
    /// new worker on the branch it holds — with nothing on the host to be a draft:
    /// landing it now would squash the temporary pin onto the base, so it waits on
    /// its origin and lands when the release exists.
    CompleteHeld,
    /// It executed and failed.
    Failed,
    /// A failed dependency made execution unsafe.
    Skipped,
}

impl NodeStatus {
    /// The word this status is written and rendered as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::Parked => "parked",
            Self::Cancelled => "cancelled",
            Self::Done => "done",
            Self::CompleteDraft => "complete-but-draft",
            Self::CompleteHeld => "complete-but-held",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    /// Read a status back from a journal record.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "pending" => Self::Pending,
            "ready" => Self::Ready,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "blocked" => Self::Blocked,
            "parked" => Self::Parked,
            "cancelled" => Self::Cancelled,
            "done" => Self::Done,
            "complete-but-draft" => Self::CompleteDraft,
            "complete-but-held" => Self::CompleteHeld,
            "failed" => Self::Failed,
            "skipped" => Self::Skipped,
            _ => return None,
        })
    }

    /// Whether the loop is finished with the node.
    ///
    /// Neither status [`awaits_release`](Self::awaits_release) answers for is one:
    /// the node has finished its work and the run has not finished with it, because
    /// the release it is waiting on dispatches it once more to land. A run whose
    /// nodes are all draft- or held-complete is **waiting**, not settled.
    pub fn is_settled(self) -> bool {
        matches!(
            self,
            Self::Done
                | Self::Failed
                | Self::Skipped
                | Self::Waiting
                | Self::Blocked
                | Self::Parked
                | Self::Cancelled
        )
    }

    /// Whether the node finished its work and is waiting on a release it adopted
    /// early before it may land: held as a draft change request, or held unlanded
    /// on its origin where its publication opens none.
    ///
    /// The one question every reader of either status asks, so the two cannot be
    /// read two ways: neither is settled, no dependent starts on one, a run holding
    /// only these is waiting, and the release arriving re-dispatches it on its own
    /// branch.
    pub fn awaits_release(self) -> bool {
        matches!(self, Self::CompleteDraft | Self::CompleteHeld)
    }

    /// Whether a later pass may still dispatch the node.
    ///
    /// A `done` node is never rescheduled; a parked one waits for a `requeue`. A
    /// draft- or held-complete one is dispatched again by the release it awaits
    /// arriving.
    pub fn is_dispatchable(self) -> bool {
        !matches!(self, Self::Done | Self::Parked)
    }
}

/// Whether a settled node's change reached the branch it was published onto.
///
/// **A qualifier on the terminal status, not a status of its own**, and the
/// choice is the point. A node *settles* when it publishes, and for a `team`
/// identity publishing opens a change request — so a node reports `done` while
/// its work sits in a pull request nobody has merged. "Settled" and "landed" are
/// different facts, and reporting only the first lets a planner close work on a
/// change that never reached anyone.
///
/// A tenth [`NodeStatus`] would have said the same thing in a place where it
/// changes what the run *does*: `done` is what makes a dependent eligible, what
/// stops a node being re-dispatched, what `state_of` reads for `complete`, and
/// what `docs/contract.md` fixes as the only settlement a cross-DAG reference
/// accepts. None of that should move — a node whose change is open really has
/// finished its work — so what is added is the second fact beside the status
/// rather than a new value inside it.
///
/// Recorded **only where a publication answered**, which is what keeps it an
/// observation. `None` is "no change of this node's to land": a direct agent
/// node, a human action, a workstream whose branch its base already carried,
/// a publication that failed and settled `failed` under its own name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Landing {
    /// The change reached its base branch, and this run **saw** it get there:
    /// `onevcs` answered the publication with the commit it landed at.
    Landed,
    /// The node published a change that has not reached its base branch — a
    /// change request open for review, or one the host has queued behind checks.
    ///
    /// A statement about the moment the node settled, and never re-derived
    /// afterwards: a person merging the change later is not something this run
    /// waits for, polls for, or claims to know about. See
    /// [`crate::vcs::landing_of`].
    Unlanded,
}

impl Landing {
    /// The word this landing is written and rendered as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Landed => "landed",
            Self::Unlanded => "unlanded",
        }
    }

    /// Read a landing back from a journal record.
    ///
    /// `None` for a word this build does not know, which is the same reading a
    /// record written before the field existed gets: a build that cannot
    /// interpret a landing has not observed one, and inventing either answer
    /// from an unreadable value is the false report this whole distinction
    /// exists to remove.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "landed" => Some(Self::Landed),
            "unlanded" => Some(Self::Unlanded),
            _ => None,
        }
    }
}

/// How a whole graph settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphState {
    /// Every node is `done`.
    Complete,
    /// Something waits, is blocked, or is parked, and nothing failed.
    Waiting,
    /// A node failed or was skipped.
    Failed,
}

impl GraphState {
    /// The word this state is written and rendered as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
        }
    }

    /// The process exit status a settled graph carries: 0 complete, 1 otherwise.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Complete => crate::error::EXIT_SUCCESS,
            _ => crate::error::EXIT_QUEUED,
        }
    }
}

/// The desired graph: the nodes the loop is converging toward.
///
/// Insertion-ordered so a plan, a run's launch record, and the graph a
/// reconcile pass folds all render their nodes in the order the planner wrote
/// them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Graph {
    order: Vec<String>,
    nodes: BTreeMap<String, Node>,
    /// How many nodes may be dispatched at once.
    pub concurrency: u32,
}

/// A graph as a checkpoint of the fold carries it: the concurrency, and the
/// nodes in the order the plan wrote them.
///
/// The two private fields are **not** written side by side, because they are one
/// fact held twice — `order` is the keys of `nodes` — and a document carrying
/// both is a document an editor can make disagree. Written through
/// [`Graph::iter`] and read back through [`Graph::insert`], which is the one
/// constructor that keeps them agreeing.
///
/// **What this round-trips is whatever the fold produces**, which is not the same
/// set a plan may state. [`check`] refuses a *plan* whose `concurrency` is zero,
/// and [`Graph::default`] carries exactly that: it is the graph of a run whose
/// store does not yet hold its `run-started`, and every fold starts there.
// llmlint: ignore-block[invalid_states_unrepresentable] a `NonZeroU32` here, or a check
// for one, would make the state of a run that has recorded no plan unrepresentable and its
// checkpoint unreadable — that state is `Graph::default()`, which this crate mints itself
// and which `projection::fold` starts from, so refusing it would refuse the checkpoint of
// every run mid-launch. The rule the value does cross is `check`'s, at the boundary a plan
// crosses, and it is asked there of every plan this engine executes.
// llmlint: ignore-block[boundary_inputs_validated] the same reason: the only rule to
// validate against is the plan's, this value is not one, and refusing it here refuses a
// state the fold itself produces.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AsWritten {
    concurrency: u32,
    nodes: Vec<Node>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]
// llmlint: ignore-end[boundary_inputs_validated]

impl Serialize for Graph {
    fn serialize<S: serde::Serializer>(&self, writer: S) -> std::result::Result<S::Ok, S::Error> {
        AsWritten {
            concurrency: self.concurrency,
            nodes: self.iter().cloned().collect(),
        }
        .serialize(writer)
    }
}

impl<'de> Deserialize<'de> for Graph {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> std::result::Result<Self, D::Error> {
        let written = AsWritten::deserialize(reader)?;
        let mut graph = Self::with_concurrency(written.concurrency);
        for node in written.nodes {
            graph.insert(node);
        }
        Ok(graph)
    }
}

impl Graph {
    /// An empty graph that will dispatch at most `concurrency` nodes at once.
    pub fn with_concurrency(concurrency: u32) -> Self {
        Self {
            concurrency,
            ..Self::default()
        }
    }

    /// The graph a plan describes.
    pub fn from_plan(plan: &Plan) -> Self {
        let mut graph = Self::with_concurrency(plan.concurrency);
        for node in &plan.tasks {
            graph.insert(node.clone());
        }
        graph
    }

    /// The plan this graph would be written as.
    pub fn to_plan(&self, source: &Plan) -> Plan {
        Plan {
            schema_version: source.schema_version,
            goal: source.goal.clone(),
            name: source.name.clone(),
            concurrency: self.concurrency,
            tasks: self.iter().cloned().collect(),
            export_edges: source.export_edges.clone(),
        }
    }

    /// Add a node, or replace one with the same id in place.
    pub fn insert(&mut self, node: Node) {
        if !self.nodes.contains_key(&node.id) {
            self.order.push(node.id.clone());
        }
        self.nodes.insert(node.id.clone(), node);
    }

    /// Remove a node, keeping the order of the rest.
    pub fn remove(&mut self, id: &str) -> Option<Node> {
        self.order.retain(|existing| existing != id);
        self.nodes.remove(id)
    }

    /// One node, by id.
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.nodes.get(id)
    }

    /// One node, by id, to change.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.get_mut(id)
    }

    /// Whether the graph holds a node with this id.
    pub fn contains(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    /// The nodes, in the order the plan wrote them.
    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.order.iter().filter_map(|id| self.nodes.get(id))
    }

    /// The node ids, in the order the plan wrote them.
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.order.iter()
    }

    /// How many nodes the graph holds.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether the graph holds no nodes.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The nodes that name `id` as a dependency.
    pub fn dependents_of(&self, id: &str) -> Vec<String> {
        self.iter()
            .filter(|node| node.deps.iter().any(|dep| dep == id))
            .map(|node| node.id.clone())
            .collect()
    }
}

/// Whether a dependency reference names another run's node rather than this
/// graph's.
///
/// A cross-DAG reference names no node of this graph, so nothing here can
/// satisfy it: it is never removed as a satisfied dependency, and it is
/// re-resolved against the referenced run's ledger on every reconcile pass.
pub fn is_cross_dag(reference: &str) -> bool {
    crate::crossdag::is_reference(reference)
}

/// Check that a plan is one this engine may execute.
///
/// External input is validated here, at its trust boundary, so an unsatisfiable
/// graph is refused before any provider time is spent on it.
pub fn validate(plan: &Plan) -> Result<()> {
    check(plan).map_err(Error::from)
}

/// The same rules, answering with what each refusal is **about**.
///
/// `validate` is the launch path and prints one sentence; this is the one
/// `onepipeline plan check` reports to a program, which needs the node and the
/// field beside that sentence. One implementation, so the two cannot disagree
/// about what a plan is.
pub(crate) fn check(plan: &Plan) -> std::result::Result<(), Refusal> {
    if plan.tasks.is_empty() {
        return Err(Refusal::plain("a plan needs at least one node").field("tasks"));
    }
    check_edited(plan)?;
    check_declared_version(plan)?;
    plan.tasks.iter().try_for_each(check_criteria)
}

/// C6b over one node: the task of an agent node, and the task of every agent
/// step it carries, each passes [`check_criteria`](crate::plan::check_criteria), and then
/// the criteria-group rules ([`check_task_groups`](crate::plan::check_task_groups)) — and
/// the node's stored amendment those rules as
/// [`check_amendment_groups`](crate::plan::check_amendment_groups) reads it.
///
/// A `kind: human` node or step is exempt: nothing is dispatched for it and no
/// judge reads a bar off it. An `expects_no_diff` node or step is an agent one
/// and is held to it.
///
/// Here, and not in [`check_node`], because that is also the shape check every
/// **edited** graph is held to: a graph folded from a run launched before C6b
/// carries the tasks it was launched with, and refusing them there would refuse
/// every later edit to it. What an edit states is held to C6b where the edit is
/// compiled, and a run's whole graph where it is loaded or adopted.
pub(crate) fn check_criteria(node: &Node) -> std::result::Result<(), Refusal> {
    // Neither a human action nor a command is judged: nothing is dispatched for either.
    if matches!(node.kind, NodeKind::Human | NodeKind::Command) {
        return Ok(());
    }
    if let Some(task) = &node.task {
        crate::plan::check_criteria(task)
            .map_err(|rule| Refusal::node(&node.id, rule.as_str()).field("task"))?;
        crate::plan::check_task_groups(task)
            .map_err(|rule| Refusal::node(&node.id, rule.as_str()).field("task"))?;
    }
    for step in node.steps.iter().flatten() {
        if step.kind == NodeKind::Human {
            continue;
        }
        if let Some(task) = &step.task {
            let step_refusal = |rule: &dyn std::fmt::Display| {
                Refusal::node(&node.id, format!("step '{}': {rule}", step.id)).field("steps")
            };
            crate::plan::check_criteria(task).map_err(|rule| step_refusal(&rule))?;
            crate::plan::check_task_groups(task).map_err(|rule| step_refusal(&rule))?;
        }
    }
    // The node's stored amendment is part of the bar every one of its dispatches reads, so it
    // is held to the same structural rules as the task it amends.
    if let Some(amendment) = &node.amendment {
        crate::plan::check_amendment_groups(amendment)
            .map_err(|rule| Refusal::node(&node.id, rule.as_str()).field("amendment"))?;
    }
    Ok(())
}

/// The two rules a plan's **own declared version** decides.
///
/// A plan is a document written at a version and read by a build, so what
/// it may say is the version it declares rather than the one this build writes.
/// Version 3 states the change request a lifecycle node publishes: a `title` is
/// required on one, and a `body` may be carried beside it. A plan declaring an
/// earlier version in
/// [`PLAN_SCHEMA_VERSIONS_READ`](crate::plan::PLAN_SCHEMA_VERSIONS_READ) is read
/// as that version — its untitled lifecycle nodes publish under the subject
/// `onevcs` derives from the branch's own conventional commits — and naming a
/// field that version never had is refused **by the field's name**, exactly as
/// an unknown field is.
///
/// Here rather than in [`validate_node`], which is the shape check every
/// *edited* graph is also held to: an edit is compiled against the version this
/// build writes, and a graph folded from a version-2 run carries the untitled
/// lifecycle nodes that run was launched with. Requiring a title there would
/// refuse every later edit to those runs — a `retry` of a node clones it — which
/// is the whole graph held hostage to a field the plan was never written with.
fn check_declared_version(plan: &Plan) -> std::result::Result<(), Refusal> {
    for node in &plan.tasks {
        let named = |what: String| Refusal::node(&node.id, what);
        // The version is the whole of what `body` is checked for here, and
        // deliberately. It is one of eight publication-only optional fields the
        // common node shape carries — `title`, `branch`, `merge_policy`,
        // `base_branch`, `repo_type`, `workflow` and `draft` are the others — and
        // what makes a node a lifecycle node is `repo`. None of the other seven is
        // refused on a node kind that never publishes, so refusing this one alone
        // would answer a planner differently for the same mistake depending on
        // which field they made it in. (`draft` is also held to its repository's
        // publication, in `destination`, because a draft is a state of a change
        // request — that is a rule about the repository and not about the kind.)
        // llmlint: ignore[boundary_inputs_validated] the paragraph above is the decision:
        // the schema struct's `deny_unknown_fields` is this document's boundary, and what a
        // node kind does with a field it does not use is the plan shape's own convention
        // rather than a validation this field is missing.
        if node.body.is_some() && plan.schema_version < crate::plan::PLAN_SCHEMA_VERSION {
            return Err(named(crate::plan::body_is_newer(plan.schema_version)).field("body"));
        }
        // llmlint: ignore[boundary_inputs_validated] the value and not the key, deliberately:
        // what a version refusal protects is a planner who asked for a draft and had the
        // ask dropped, and `draft: false` at an older version asks for nothing — it is the
        // default that version already had, exactly as `body: null` is above. A `bool`
        // cannot say whether the document spelled the default out, and refusing the
        // spelling would refuse a plan that means what it meant.
        if node.draft && plan.schema_version < crate::plan::PLAN_SCHEMA_VERSION {
            return Err(named(crate::plan::draft_is_newer(plan.schema_version)).field("draft"));
        }
        // The value rather than the key, for the reason `draft` is checked that way:
        // `land` is the closeout every older version already has. The store's reader
        // refuses the key itself, whatever it carries, before this is reached.
        if !node.publish.is_land() && plan.schema_version < crate::plan::PLAN_SCHEMA_VERSION {
            return Err(named(crate::plan::node_field_is_newer(
                "publish",
                plan.schema_version,
            ))
            .field("publish"));
        }
        // These node fields arrived with schema 3. Older plans that named one
        // must be refused rather than silently losing the request.
        for (field, named_it) in [
            ("pool", node.pool.is_some()),
            ("overflow", node.overflow.is_some()),
            ("sets", !node.sets.is_empty()),
            ("skills", !node.skills.is_empty()),
        ] {
            if named_it && plan.schema_version < crate::plan::PLAN_SCHEMA_VERSION {
                return Err(
                    named(crate::plan::node_field_is_newer(field, plan.schema_version))
                        .field(field),
                );
            }
        }
        if plan.schema_version >= crate::plan::PLAN_SCHEMA_VERSION
            && node.repo.is_some()
            && node.title.is_none()
        {
            return Err(named(crate::plan::TITLE_IS_REQUIRED.to_owned()).field("title"));
        }
    }
    Ok(())
}

/// Check a graph an edit produced.
///
/// Every rule [`validate`] applies except one: an edit may legally empty the
/// graph. A `drop` that removes the last node leaves a run with nothing left to
/// do, which is a settled run rather than a malformed plan — refusing it would
/// make the planner unable to abandon a graph it started.
pub fn validate_edited(plan: &Plan) -> Result<()> {
    check_edited(plan).map_err(Error::from)
}

/// Compose the overrides for one agent dispatch in precedence order.
pub(crate) fn dispatch_sets(
    run_sets: &[String],
    persona: Option<&str>,
    controls: &NodeControls,
    node_sets: &[String],
) -> Result<Vec<String>> {
    let mut sets = run_sets.to_vec();
    if let Some(persona) = persona {
        sets.push(format!("members.{WORKER_MEMBER}.persona={persona}"));
    }
    sets.extend(controls.overrides().map_err(Error::Invalid)?);
    sets.extend_from_slice(node_sets);
    Ok(sets)
}

/// Apply a complete ordered list through oneagentgraph's loader and schema, answering with the
/// graph it validated.
pub(crate) fn validate_graph_sets(
    reference: &str,
    sets: &[String],
    context: &str,
) -> Result<oneagentgraph::config::GraphConfig> {
    let mut resolver = oneagentgraph::resolve::Resolver::new();
    let content = resolver
        .resolve(
            &oneagentgraph::config::ConfigRef(reference.to_owned()),
            None,
        )
        .map_err(|why| Error::Invalid(format!("{context} graph '{reference}': {why}")))?
        .content
        .clone();
    let mut document: serde_json::Value = crate::yaml::from_str(&content)
        .map_err(|why| Error::Invalid(format!("{context} graph '{reference}': {why}")))?;
    for entry in sets {
        let override_ = oneagentgraph::run::parse_set(entry).map_err(|why| {
            Error::Invalid(format!(
                "{context} graph '{reference}' set {entry:?}: {why}"
            ))
        })?;
        oneagentgraph::run::apply_overrides(&mut document, &[override_]).map_err(|why| {
            Error::Invalid(format!(
                "{context} graph '{reference}' set {entry:?}: {why}"
            ))
        })?;
    }
    let graph: oneagentgraph::config::GraphConfig =
        crate::taskgraph::read(document).map_err(|why| {
            Error::Invalid(format!(
                "{context} graph '{reference}' sets {sets:?}: {why}"
            ))
        })?;
    crate::spans::within("oneagentgraph:config::validate", || {
        oneagentgraph::config::validate(&graph)
    })
    .map_err(|why| {
        Error::Invalid(format!(
            "{context} graph '{reference}' sets {sets:?}: {why}"
        ))
    })?;
    oneagentgraph::run::ready_order(&graph).map_err(|why| {
        Error::Invalid(format!(
            "{context} graph '{reference}' sets {sets:?}: {why}"
        ))
    })?;
    Ok(graph)
}

/// Check each affected dispatch with the graph loader and schema oneagentgraph runs.
pub(crate) fn validate_dispatch_sets(
    node: &Node,
    default_graph: &str,
    run_sets: &[String],
) -> Result<()> {
    // A dispatch no override list touches is the graph's as shipped, and what is
    // wrong with that is oneagentgraph's to say, in its own words, when it runs.
    if matches!(node.kind, NodeKind::Human | NodeKind::Command)
        || node.expects_no_diff
        || (run_sets.is_empty() && node.sets.is_empty() && node.skills.is_empty())
    {
        return Ok(());
    }
    let check = |step: Option<&Step>| -> Result<()> {
        let (step_name, graph, persona, controls) = match step {
            Some(step) => (
                Some(step.id.as_str()),
                step.agent_graph
                    .as_ref()
                    .or(node.agent_graph.as_ref())
                    .map_or(default_graph, |r| r.0.as_str()),
                step.persona.as_deref(),
                NodeControls::of_step_in(node, step).map_err(Error::Invalid)?,
            ),
            None => (
                None,
                node.agent_graph
                    .as_ref()
                    .map_or(default_graph, |r| r.0.as_str()),
                node.persona.as_deref(),
                NodeControls::of_node(node).map_err(Error::Invalid)?,
            ),
        };
        let sets = dispatch_sets(run_sets, persona, &controls, &node.sets)?;
        let context = match step_name {
            Some(step) => format!("node '{}' step '{step}'", node.id),
            None => format!("node '{}'", node.id),
        };
        validate_graph_sets(graph, &sets, &context).map(drop)
    };
    if let Some(steps) = &node.steps {
        let agents: Vec<_> = steps
            .iter()
            .filter(|s| s.kind == NodeKind::Agent && !s.expects_no_diff)
            .collect();
        if agents.is_empty() && !node.sets.is_empty() {
            return Err(Error::Invalid(format!(
                "node '{}' has sets but no agent step to dispatch",
                node.id
            )));
        }
        for step in agents {
            check(Some(step))?;
        }
    } else {
        check(None)?;
    }
    Ok(())
}

/// [`validate_edited`], answering with what each refusal is about.
pub(crate) fn check_edited(plan: &Plan) -> std::result::Result<(), Refusal> {
    // Every version this build reads, because what each newer one added is keyed
    // to the version a document declares: a plan written at an earlier one
    // describes a graph this engine executes exactly as it always did, and its
    // author has nothing to migrate. A number outside the set is one this crate
    // has never written and there is no document to read it as, so it is refused
    // by its number and the ones that are read are named.
    let read = crate::plan::PLAN_SCHEMA_VERSIONS_READ;
    if !read.contains(&plan.schema_version) {
        let known = read
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Refusal::plain(format!(
            "plan schema_version {} is not one this build reads ({known})",
            plan.schema_version
        ))
        .field("schema_version"));
    }
    if plan.concurrency == 0 {
        return Err(Refusal::plain("concurrency must be at least 1").field("concurrency"));
    }
    if let Some(goal) = &plan.goal {
        if goal.text.trim().is_empty() {
            return Err(Refusal::plain("a goal needs non-empty text").field("goal"));
        }
    }

    let mut seen = BTreeSet::new();
    // One ticket, one node: two deliverers in one plan would each claim and release the
    // same ticket on the store, and which of them it followed would be whichever wrote last.
    let mut delivered: BTreeMap<&str, &str> = BTreeMap::new();
    for node in &plan.tasks {
        if node.id.trim().is_empty() {
            return Err(Refusal::plain("every node needs a non-empty id").field("id"));
        }
        if !seen.insert(node.id.clone()) {
            return Err(
                Refusal::about(&node.id, format!("duplicate node id '{}'", node.id)).field("id"),
            );
        }
        check_node(node)?;
        for ticket in &node.delivers {
            match delivered.insert(ticket, &node.id) {
                Some(first) if first != node.id => {
                    return Err(Refusal::about(
                        &node.id,
                        format!(
                            "nodes '{first}' and '{}' both deliver the ticket '{ticket}'; a \
                             ticket is delivered by one node of a plan",
                            node.id
                        ),
                    )
                    .field("delivers"));
                }
                _ => {}
            }
        }
    }

    // The export edges' own shape, before any dependency rule reads them: a refusal
    // about an edge that names nothing is about the edge.
    crate::boundary::check_edges(plan)?;

    // Landing work cannot depend on kept work. Every plan and live edit crosses
    // this boundary; preserve dependents are checked for unambiguous placement below.
    let preserved: BTreeSet<&str> = plan
        .tasks
        .iter()
        .filter(|node| node.publish == crate::plan::Publish::Preserve)
        .map(|node| node.id.as_str())
        .collect();
    for node in &plan.tasks {
        for dep in &node.deps {
            if dep == &node.id {
                return Err(Refusal::about(
                    &node.id,
                    format!("node '{}' depends on itself", node.id),
                )
                .field("deps"));
            }
            if is_cross_dag(dep) {
                continue;
            }
            // Anything meant as a cross-DAG reference names no node of this
            // graph, so reporting it as a missing dependency would send a
            // planner looking for a node they never wrote.
            if crate::crossdag::is_malformed(dep) {
                return Err(Refusal::about(
                    &node.id,
                    format!(
                        "node '{}' depends on '{dep}', which is a malformed cross-DAG \
                         reference; expected '{}'",
                        node.id,
                        crate::crossdag::SYNTAX
                    ),
                )
                .field("deps"));
            }
            if !seen.contains(dep) {
                return Err(Refusal::about(
                    &node.id,
                    format!(
                        "node '{}' depends on '{dep}', which is not in the plan",
                        node.id
                    ),
                )
                .field("deps"));
            }
            // An export edge is the one way a landing node builds on a preserved one: what
            // it consumes is the export, never the preserved branch. A node that lands
            // nothing builds on nothing either, so its edge only orders it after the kept work.
            if preserved.contains(dep.as_str())
                && node.publish != crate::plan::Publish::Preserve
                && lands_nothing(node).is_none()
                && !crate::boundary::is_export(plan, dep, &node.id)
            {
                return Err(Refusal::about(
                    &node.id,
                    crate::plan::depends_on_preserved(&node.id, dep),
                )
                .field("deps"));
            }
        }
    }

    if let Some(cycle) = find_cycle(&plan.tasks) {
        return Err(Refusal::plain(format!("dependency cycle: {cycle}")).field("deps"));
    }
    let nodes = plan
        .tasks
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    stacking_bases(&nodes)?;
    Ok(())
}

/// Resolve placement along kept-branch chains, after ordinary graph validation.
/// Repository identity comes from the same sibling read as release references.
pub(crate) fn stacking_bases<'a>(
    nodes: &BTreeMap<&'a str, &'a Node>,
) -> std::result::Result<BTreeMap<&'a str, &'a str>, Refusal> {
    let mut identities = BTreeMap::new();
    for node in nodes
        .values()
        .filter(|node| node.publish == crate::plan::Publish::Preserve)
    {
        if let Some(repo) = &node.repo {
            identities.entry(repo.as_str()).or_insert_with(|| {
                crate::spans::within("onevcs:release_targets", || onevcs::release_targets(repo))
                    .map(|repository| repository.identity)
                    .map_err(|failure| failure.to_string())
            });
        }
    }
    fn resolve<'a>(
        node: &'a Node,
        nodes: &BTreeMap<&'a str, &'a Node>,
        identities: &BTreeMap<&str, std::result::Result<String, String>>,
        bases: &mut BTreeMap<&'a str, &'a str>,
        visited: &mut BTreeSet<&'a str>,
    ) -> std::result::Result<(), Refusal> {
        if !visited.insert(&node.id) || node.publish != crate::plan::Publish::Preserve {
            return Ok(());
        }
        let mut candidates = Vec::new();
        for dep in node
            .deps
            .iter()
            .filter_map(|dep| nodes.get(dep.as_str()).copied())
        {
            if dep.publish != crate::plan::Publish::Preserve {
                continue;
            }
            let (Some(mine), Some(other)) = (&node.repo, &dep.repo) else {
                continue;
            };
            let same = if mine == other {
                true
            } else {
                match (&identities[mine.as_str()], &identities[other.as_str()]) {
                    (Ok(mine), Ok(other)) => mine == other,
                    _ => return Err(Refusal::about(&node.id, format!(
                        "node '{}' depends on preserve node '{}', but repository identities for '{mine}' and '{other}' cannot both be read; resolve both repository spellings before selecting a kept base",
                        node.id, dep.id
                    )).field("repo")),
                }
            };
            if same {
                candidates.push(dep);
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        if node.base_branch.is_some() {
            return Err(
                Refusal::about(&node.id, crate::plan::preserved_base_conflict(&node.id))
                    .field("base_branch"),
            );
        }
        for candidate in &candidates {
            resolve(candidate, nodes, identities, bases, visited)?;
        }
        let base = candidates.iter().find(|candidate| {
            candidates.iter().all(|other| {
                let mut ancestor = Some(candidate.id.as_str());
                while let Some(id) = ancestor {
                    if id == other.id {
                        return true;
                    }
                    ancestor = bases.get(id).copied();
                }
                false
            })
        });
        match base {
            Some(base) => {
                bases.insert(&node.id, &base.id);
            }
            None => {
                return Err(Refusal::about(
                    &node.id,
                    crate::plan::preserved_fan_in(
                        &node.id,
                        &candidates
                            .iter()
                            .map(|node| node.id.as_str())
                            .collect::<Vec<_>>(),
                    ),
                )
                .field("deps"))
            }
        }
        Ok(())
    }
    let mut bases = BTreeMap::new();
    let mut visited = BTreeSet::new();
    for node in nodes.values() {
        resolve(node, nodes, &identities, &mut bases, &mut visited)?;
    }
    Ok(bases)
}

/// What a plan naming the reserved drafting persona is told.
///
/// The persona a dispatch runs under is what tells the change request's drafting
/// apart from a node's own work — it is the one fact the executor has when it
/// composes a launch, and the two are composed differently: a node's dispatch
/// carries the run's node-scope overrides and its own persona, and the drafting
/// dispatch carries the graph the operator named and nothing else. A node
/// claiming this name would be composed as the drafting dispatch and lose the
/// overrides it declared, silently, which is the one direction this crate
/// refuses to fail in. So the name is refused where a plan is read.
pub(crate) const RESERVED_PERSONA: &str = "`pr-author` is the persona this crate dispatches a      change request's drafting under, so a node's own worker cannot run as it";

/// What a plan naming the reserved reply-drafting persona is told, on
/// [`RESERVED_PERSONA`]'s terms: a node claiming it would be composed as a reply
/// drafting and lose the overrides it declared.
pub(crate) const RESERVED_REPLY_PERSONA: &str = "`review-reply` is the persona this crate \
     dispatches a review comment's reply drafting under, so a node's own worker cannot run as it";

/// A `kind: command` node's own rules: an argv naming a program, and none of the fields
/// that only a dispatch, a session or a person reads.
///
/// A command runs in the launch directory and settles on its exit status, so a field that
/// steers an agent (`persona`, `max_turns`, `sets`, `agent_graph`, `executor`, `context`),
/// opens a session (`repo` and everything a lifecycle node publishes with) or settles
/// without running (`expects_no_diff`) would be read by nothing — refused by name rather
/// than quietly ignored. Its `task`, where it has one, is a description nobody is judged
/// against.
fn check_command(node: &Node) -> std::result::Result<(), Refusal> {
    let named = |what: &str| Refusal::node(&node.id, what);
    if node.id.contains(STEP_SEPARATOR) {
        return Err(named("a command id cannot contain '/', which addresses a step").field("id"));
    }
    // The id names the command's log, `<run>/commands/<id>.log`, so it is one file name on
    // every host: nothing a path could read as a separator, a drive or a parent.
    if !names_a_log_file(&node.id) {
        return Err(named(
            "a command id names its log file, so it is ASCII letters, digits, '.', '_' and \
             '-' alone, and never '.' or '..'",
        )
        .field("id"));
    }
    let Some(command) = node
        .command
        .as_deref()
        .filter(|command| !command.is_empty())
    else {
        return Err(named("a `kind: command` node needs a `command` to run").field("command"));
    };
    if command[0].trim().is_empty() {
        return Err(named("a `kind: command` node's `command` names no program").field("command"));
    }
    let unread = [
        ("persona", node.persona.is_some()),
        ("max_turns", node.max_turns.is_some()),
        ("context", node.context.is_some()),
        ("executor", node.executor.is_some()),
        ("agent_graph", node.agent_graph.is_some()),
        ("repo", node.repo.is_some()),
        ("steps", node.steps.is_some()),
        ("resume", node.resume.is_some()),
        ("expects_no_diff", node.expects_no_diff),
        ("draft", node.draft),
        ("branch", node.branch.is_some()),
        ("base_branch", node.base_branch.is_some()),
    ];
    if let Some((field, _)) = unread.iter().find(|(_, carried)| *carried) {
        return Err(named(&format!(
            "a `kind: command` node runs its command and dispatches nothing, so `{field}` would \
             be read by nothing"
        ))
        .field(field));
    }
    Ok(())
}

/// Whether `id` is one file name on every host — nothing a path could read as a separator,
/// a drive or a parent — as the id of a node whose output the run keeps in a log named after
/// it must be.
fn names_a_log_file(id: &str) -> bool {
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && id != "."
        && id != ".."
}

/// A node's [`guard`](Node::guard) and its deadline: a program to run, never beside a
/// declaration that settles the node without running anything, and a deadline only where
/// there is a guard to bound.
///
/// Its kind is no rule of the guard's: an agent node, direct or lifecycle, a command node
/// and a human node each run one before what they would otherwise start. A step has no
/// `guard` field at all, so a guard written on one is refused where the step is read.
fn check_guard(node: &Node) -> std::result::Result<(), Refusal> {
    let named = |what: &str| Refusal::node(&node.id, what);
    let Some(guard) = &node.guard else {
        if node.guard_timeout_seconds.is_some() {
            return Err(named(
                "`guard_timeout_seconds` bounds a guard, and this node has no `guard`",
            )
            .field("guard_timeout_seconds"));
        }
        return Ok(());
    };
    if guard.is_empty() {
        return Err(named("`guard` is empty: it needs a program to run").field("guard"));
    }
    if guard[0].trim().is_empty() {
        return Err(named("`guard` names no program").field("guard"));
    }
    if node.expects_no_diff {
        return Err(named(
            "`guard` decides whether a node runs, and an `expects_no_diff` node runs nothing: \
             it settles `done` without a dispatch",
        )
        .field("guard"));
    }
    // The id names the guard's log, `<run>/guards/<id>.log`, as a command's names its own.
    if !names_a_log_file(&node.id) {
        return Err(named(
            "a guarded node's id names its guard's log file, so it is ASCII letters, digits, \
             '.', '_' and '-' alone, and never '.' or '..'",
        )
        .field("id"));
    }
    Ok(())
}

/// Check one node's shape.
pub fn validate_node(node: &Node) -> Result<()> {
    check_node(node).map_err(Error::from)
}

/// What a node is, when it is one that cuts no branch and so lands nothing: the kinds
/// `publish: "preserve"` is refused on, and the ones that may depend on a preserve node
/// as an ordering edge alone.
fn lands_nothing(node: &Node) -> Option<&'static str> {
    if node.kind == NodeKind::Human {
        Some("a `kind: human` node")
    } else if node.kind == NodeKind::Command {
        Some("a `kind: command` node")
    } else if node.expects_no_diff {
        Some("an `expects_no_diff` node")
    } else if node.repo.is_none() {
        Some("a direct node")
    } else {
        None
    }
}

/// [`validate_node`], answering with what the refusal is about.
pub(crate) fn check_node(node: &Node) -> std::result::Result<(), Refusal> {
    let named = |what: &str| Refusal::node(&node.id, what);
    for entry in &node.sets {
        oneagentgraph::run::parse_set(entry).map_err(|why| {
            named(&format!("invalid `sets` entry {entry:?}: {why}")).field("sets")
        })?;
    }
    if !node.sets.is_empty()
        && (matches!(node.kind, NodeKind::Human | NodeKind::Command) || node.expects_no_diff)
    {
        return Err(named("`sets` needs an agent dispatch; this node has none").field("sets"));
    }
    crate::skills::check_node(node)?;
    check_guard(node)?;
    if node.persona.as_deref() == Some(crate::lifecycle::PR_AUTHOR_PERSONA) {
        return Err(named(RESERVED_PERSONA).field("persona"));
    }
    if node.persona.as_deref() == Some(crate::reply::PERSONA) {
        return Err(named(RESERVED_REPLY_PERSONA).field("persona"));
    }
    // A kept branch is a lifecycle node's, so a node that cuts none has nothing
    // for `preserve` to keep — and a draft is a state of a change request, which a
    // kept branch never opens. Ahead of the kind's own rules, so the refusal names
    // this field rather than whichever other one the node also got wrong.
    if node.publish == crate::plan::Publish::Preserve {
        if let Some(what) = lands_nothing(node) {
            return Err(named(&crate::plan::preserve_needs_a_branch(what)).field("publish"));
        }
        if node.draft {
            return Err(named(crate::plan::PRESERVE_BESIDE_DRAFT).field("publish"));
        }
    }

    // What a node delivers is written onto the board as the store's own relation, and the
    // store resolves each entry by its source: an entry naming none would be resolved
    // against whichever source the shadow copy happened to read it from.
    for entry in &node.delivers {
        if let Err(why) = crate::taskgraph::QualifiedId::try_from(entry.clone()) {
            return Err(named(&format!(
                "`delivers` names '{entry}', which is not a qualified task id: {why}"
            ))
            .field("delivers"));
        }
    }

    // A title is only ever the subject of a publication, and only a node that
    // names a repo publishes — so this holds exactly the nodes whose title
    // `onevcs` will read, and holds them here rather than there: it checks the
    // title after a whole dispatch and its gate, by which point a retry can only
    // recompute the same title from the same plan and be refused identically.
    if let (Some(_), Some(title)) = (&node.repo, &node.title) {
        validate_title(title).map_err(|why| named(&why).field("title"))?;
    }

    // A blank amendment is a bar nobody can clear. The `amend` op refuses one
    // rather than recording it, and a plan file is the same input by another
    // route — so it is refused here too, at the boundary every plan and every
    // edited graph crosses, rather than accepted and then silently left out of
    // the task it was written to change.
    if node
        .amendment
        .as_ref()
        .is_some_and(|text| text.trim().is_empty())
    {
        return Err(named(
            "`amendment` is present and says nothing — give it the ruling it carries, or leave \
             it out",
        )
        .field("amendment"));
    }

    // `consumes` is keyed by **dependency node id**, so a key that names nothing
    // this node depends on is a plan whose author expected a target to apply and
    // will not find out from the run that it did not. Refused here, at the
    // boundary every plan and every edited graph crosses, rather than silently
    // dropped where the dependency is resolved.
    for consumed in node.consumes.keys() {
        if !node.deps.iter().any(|dep| dep == consumed) {
            return Err(named(&format!(
                "`consumes` names '{consumed}', which is not one of this node's deps"
            ))
            .field("consumes"));
        }
    }

    if node.kind == NodeKind::Command {
        return check_command(node);
    }
    if node.command.is_some() || node.timeout_seconds.is_some() {
        return Err(named(
            "`command` and `timeout_seconds` are a `kind: command` node's, and this node is \
             not one",
        )
        .field(if node.command.is_some() {
            "command"
        } else {
            "timeout_seconds"
        }));
    }

    if node.kind == NodeKind::Human {
        if node.id.contains(STEP_SEPARATOR) {
            return Err(named("a human id cannot contain '/', which addresses a step").field("id"));
        }
        if node.task.as_ref().is_none_or(|t| t.trim().is_empty()) {
            return Err(named("a human node needs task prose").field("task"));
        }
        if node.persona.is_some() || node.max_turns.is_some() {
            return Err(
                named("a human node has no dispatch, so no persona or turn budget").field(
                    if node.persona.is_some() {
                        "persona"
                    } else {
                        "max_turns"
                    },
                ),
            );
        }
        if node.repo.is_some() || node.steps.is_some() || node.expects_no_diff {
            return Err(named("a human node has no execution fields").field(
                if node.repo.is_some() {
                    "repo"
                } else if node.steps.is_some() {
                    "steps"
                } else {
                    "expects_no_diff"
                },
            ));
        }
        if node.context.is_some() {
            return Err(named(
                "a planner note is addressed to a dispatch, and a human node has none",
            )
            .field("context"));
        }
        if let Some(item) = &node.human_item {
            item.check(&node.deps)
                .map_err(|why| named(&format!("`human_item`: {why}")).field("human_item"))?;
        }
        return Ok(());
    }

    if node.expects_no_diff {
        if node.task.as_ref().is_none_or(|t| t.trim().is_empty()) {
            return Err(named("an expects_no_diff node needs task prose").field("task"));
        }
        if node.persona.is_some() || node.max_turns.is_some() {
            return Err(named(
                "expects_no_diff settles without a dispatch, so it takes no persona or turn budget",
            )
            .field(if node.persona.is_some() {
                "persona"
            } else {
                "max_turns"
            }));
        }
        if node.steps.is_some() {
            return Err(named("expects_no_diff and steps cannot both be set").field("steps"));
        }
        return Ok(());
    }

    // Every control this node declares has to have somewhere to land. One that
    // does not is refused here — at the validation a launch runs, and the one a
    // live edit is checked against — rather than at a dispatch that would have
    // spent its budget under a default nobody asked for.
    NodeControls::of_node(node)
        .and_then(|controls| controls.overrides())
        .map_err(|why| named(&why).field("max_turns"))?;

    match (&node.repo, &node.steps) {
        (None, Some(_)) => Err(named("steps run on one branch, so they need a repo").field("repo")),
        (None, None) => {
            if node.persona.is_none() {
                return Err(named("a direct agent node needs a persona").field("persona"));
            }
            if node.task.as_ref().is_none_or(|t| t.trim().is_empty()) {
                return Err(named("a direct agent node needs task prose").field("task"));
            }
            Ok(())
        }
        (Some(_), Some(steps)) => {
            // The turn budget belongs with the persona and the task: a node with
            // steps dispatches none of its own, so one written here would reach
            // no dispatch at all. Refused rather than quietly ignored.
            if node.persona.is_some() || node.task.is_some() || node.max_turns.is_some() {
                // The field named is the one this node actually carried, so a
                // consumer's check acts on the key in front of it rather than on
                // the three the sentence lists.
                return Err(named(
                    "a node with steps takes its persona, task, and turn budget from them",
                )
                .field(if node.persona.is_some() {
                    "persona"
                } else if node.task.is_some() {
                    "task"
                } else {
                    "max_turns"
                }));
            }
            check_steps(node, steps)
        }
        (Some(_), None) => {
            if node.persona.is_none() {
                return Err(named("a lifecycle node needs a persona or steps").field("persona"));
            }
            if node.task.as_ref().is_none_or(|t| t.trim().is_empty()) {
                return Err(named("a lifecycle node needs task prose").field("task"));
            }
            Ok(())
        }
    }
}

/// Check one explicit change-request title against the rule its publication is
/// held to.
///
/// The bound is [`onevcs::provenance::SUBJECT_LIMIT`] itself, and the length is
/// measured on the trimmed title as the sibling measures it, so nothing is
/// refused here that would have published. Blank is its own refusal because a
/// title that is only spacing publishes a commit with no subject at all, which
/// is the one shape a length check reads as fine.
// llmlint: ignore[invalid_states_unrepresentable] the validated title is `onevcs::Subject`, which the sibling owns and builds at the publication request; this reads the plain `String` a plan document wrote, which serde parses before any type could constrain it.
fn validate_title(title: &str) -> std::result::Result<(), String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("the title is blank, and a publication needs a subject".to_owned());
    }
    if title.len() > SUBJECT_LIMIT {
        return Err(format!(
            "the title is {} characters, over the {SUBJECT_LIMIT}-character limit onevcs \
             holds a publication subject to",
            title.len()
        ));
    }
    Ok(())
}

/// The rule a title a rework or a retitle states, or one a body drafter proposes,
/// is held to: [`validate_title`]'s, and a Conventional Commit subject —
/// `type(scope)!: description`, the scope and the `!` optional.
///
/// Stricter than a plan's own title, which the loader holds to the length alone
/// and leaves its form to the destination's `commit-msg` hook: a title written
/// onto a change request already in review is the squash subject it lands under,
/// and nothing between this op and the host would refuse a prose one.
// llmlint: ignore[invalid_states_unrepresentable] the validated title is `onevcs::Subject`, which the sibling owns and builds at the description request; this reads the plain `String` an op or a drafter's answer carried, which serde parses before any type could constrain it.
pub(crate) fn validate_subject(title: &str) -> std::result::Result<(), String> {
    validate_title(title)?;
    let title = title.trim();
    if title.chars().any(char::is_control) {
        return Err(
            "it is not one subject line: it carries a line break or another control character"
                .to_owned(),
        );
    }
    let Some((head, description)) = title.split_once(": ") else {
        return Err(
            "it is not a Conventional Commit subject: it has no `type: description` separator"
                .to_owned(),
        );
    };
    let head = head.strip_suffix('!').unwrap_or(head);
    let (kind, scope) = match head.split_once('(') {
        Some((kind, rest)) => match rest.strip_suffix(')') {
            Some(scope) => (kind, Some(scope)),
            None => return Err("its scope is not closed by `)`".to_owned()),
        },
        None => (head, None),
    };
    let word = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    if !word(kind) {
        return Err(format!(
            "it is not a Conventional Commit subject: its type {kind:?} is not a lowercase word"
        ));
    }
    if scope.is_some_and(|scope| scope.trim().is_empty() || scope.contains(['(', ')'])) {
        return Err("it is not a Conventional Commit subject: its scope is empty".to_owned());
    }
    // A description is never empty here: the title was trimmed, so text follows
    // the `: ` it was split on.
    debug_assert!(!description.is_empty());
    Ok(())
}

fn check_steps(node: &Node, steps: &[Step]) -> std::result::Result<(), Refusal> {
    let named = |what: String| Refusal::node(&node.id, what).field("steps");
    if steps.is_empty() {
        return Err(named("a steps list cannot be empty".into()));
    }
    let mut seen = BTreeSet::new();
    for step in steps {
        if step.id.trim().is_empty() {
            return Err(named("every step needs a non-empty id".into()));
        }
        if !seen.insert(step.id.clone()) {
            return Err(named(format!("duplicate step id '{}'", step.id)));
        }
        if step.kind == NodeKind::Command {
            return Err(named(format!(
                "step '{}' is `kind: command`, which is a node's kind and never a step's: a \
                 command runs in the launch directory, not on the node's branch",
                step.id
            )));
        }
        if step.kind == NodeKind::Human {
            if step.id.contains(STEP_SEPARATOR) {
                return Err(named(format!(
                    "human step '{}' cannot contain '/', which addresses it",
                    step.id
                )));
            }
            if step.persona.is_some() || step.max_turns.is_some() || step.expects_no_diff {
                return Err(named(format!(
                    "human step '{}' has no dispatch, so no persona, turn budget, or \
                     expects_no_diff",
                    step.id
                )));
            }
        } else if step.expects_no_diff {
            if step.persona.is_some() || step.max_turns.is_some() {
                return Err(named(format!(
                    "step '{}': expects_no_diff settles without a dispatch",
                    step.id
                )));
            }
        } else {
            if step.persona.is_none() {
                return Err(named(format!("agent step '{}' needs a persona", step.id)));
            }
            if step.persona.as_deref() == Some(crate::lifecycle::PR_AUTHOR_PERSONA) {
                return Err(named(format!("step '{}': {RESERVED_PERSONA}", step.id)));
            }
            if step.persona.as_deref() == Some(crate::reply::PERSONA) {
                return Err(named(format!(
                    "step '{}': {RESERVED_REPLY_PERSONA}",
                    step.id
                )));
            }
            // The same rule the node above is held to: a control this build
            // cannot apply stops the plan here rather than at the step's launch.
            NodeControls::of_step(step)
                .and_then(|controls| controls.overrides())
                .map_err(|why| named(format!("step '{}': {why}", step.id)))?;
        }
        if step.task.as_ref().is_none_or(|t| t.trim().is_empty()) {
            return Err(named(format!("step '{}' needs task prose", step.id)));
        }
    }
    for step in steps {
        for dep in &step.deps {
            if dep == &step.id {
                return Err(named(format!("step '{}' depends on itself", step.id)));
            }
            if !seen.contains(dep) {
                return Err(named(format!(
                    "step '{}' depends on '{dep}', which is not a step of this node",
                    step.id
                )));
            }
        }
    }
    Ok(())
}

/// The first dependency cycle, rendered as the path around it.
fn find_cycle(nodes: &[Node]) -> Option<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Open,
        Closed,
    }
    let deps: BTreeMap<&str, Vec<&str>> = nodes
        .iter()
        .map(|node| {
            (
                node.id.as_str(),
                node.deps
                    .iter()
                    .filter(|dep| !is_cross_dag(dep))
                    .map(String::as_str)
                    .collect(),
            )
        })
        .collect();
    let mut marks: BTreeMap<&str, Mark> = BTreeMap::new();
    let mut path: Vec<&str> = Vec::new();

    // Iterative depth-first search: a graph deep enough to overflow a recursive
    // walk is a graph a planner can legally write.
    for root in nodes.iter().map(|n| n.id.as_str()) {
        if marks.contains_key(root) {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(root, 0)];
        marks.insert(root, Mark::Open);
        path.push(root);
        while let Some((node, index)) = stack.pop() {
            let children = deps.get(node).map(Vec::as_slice).unwrap_or_default();
            if index < children.len() {
                stack.push((node, index + 1));
                let child = children[index];
                match marks.get(child) {
                    Some(Mark::Open) => {
                        let start = path.iter().position(|n| *n == child).unwrap_or(0);
                        let mut cycle: Vec<&str> = path[start..].to_vec();
                        cycle.push(child);
                        return Some(cycle.join(" -> "));
                    }
                    Some(Mark::Closed) => {}
                    None => {
                        marks.insert(child, Mark::Open);
                        path.push(child);
                        stack.push((child, 0));
                    }
                }
            } else {
                marks.insert(node, Mark::Closed);
                path.pop();
            }
        }
    }
    None
}

/// What a node's settlement said, as far as scheduling has to know it.
///
/// [`NodeStatus`] alone is what the derivation used to read, and it is a
/// projection that discards where the work got to — which is right for eight of
/// the nine settlements and wrong for one: read as a bare `failed`,
/// [`ReachedTheOrigin`](Self::ReachedTheOrigin) skipped every dependent of a
/// change that had in fact merged.
///
/// Cases and not fields, because these facts are correlated and fields beside
/// each other would make a `ready` node whose failed publication landed a value
/// somebody could construct.
// llmlint: ignore-block[invalid_states_unrepresentable] `At` takes every `NodeStatus`
// because every one of them is an inhabitant here: this is what scheduling knows about a
// node, not what a journal recorded for one. `crate::crossdag` answers an upstream
// reference with `Done` **or `Blocked`** — a derived status, by construction, since the
// consumer's run never settles the other run's node — and `Settled::at` is the constructor
// that carries it in. Narrowing the payload would make that legitimate value
// unrepresentable rather than an illegitimate one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// Where the node got to, and nothing else this decision turns on.
    At(NodeStatus),
    /// It settled `failed` because its publishing push **reached the origin** and
    /// the merge path behind it could not be read —
    /// [`Failure::UNREAD`](crate::vcs::Failure::UNREAD) — and the verdict on it is
    /// still outstanding.
    ///
    /// Not the branch being turned down: the work is on the origin and only the
    /// verdict about it is outstanding.
    ReachedTheOrigin,
    /// The same settlement, after `onevcs` has been asked again and has **shown
    /// the change reaching its base**.
    ///
    /// Its own case rather than a qualifier on the one above, because the two
    /// differ in the one thing every reader of this acts on: a dependent waits on
    /// the first and starts on the second.
    ReachedItsBase,
}

impl Settled {
    /// One settlement, reading the word it settled under **once**, here, so no
    /// caller carries that word any further than the boundary it arrives at.
    pub fn of(status: NodeStatus, outcome: Option<&str>, landing: Option<Landing>) -> Self {
        if status == NodeStatus::Failed && outcome == Some(crate::vcs::Failure::UNREAD) {
            return if landing == Some(Landing::Landed) {
                Self::ReachedItsBase
            } else {
                Self::ReachedTheOrigin
            };
        }
        Self::At(status)
    }

    /// A settlement known only by its status, which is every node whose word
    /// nothing here has — a cross-DAG upstream, and every caller that asks about
    /// a status alone.
    pub fn at(status: NodeStatus) -> Self {
        Self::At(status)
    }
    // llmlint: ignore-end[invalid_states_unrepresentable]

    /// Where the node got to.
    pub fn status(self) -> NodeStatus {
        match self {
            Self::At(status) => status,
            // The one status these two can be, which is what makes them cases.
            Self::ReachedTheOrigin | Self::ReachedItsBase => NodeStatus::Failed,
        }
    }
}

/// Derive every node's status from the graph and what has already settled.
///
/// `settled` holds only what the journal wrote. Everything else — `ready`,
/// `pending`, and the two derived gates `blocked` and `skipped` — is computed
/// here against the current graph, so an edit that changes eligibility takes
/// effect on the same pass.
pub fn derive(
    graph: &Graph,
    settled: &BTreeMap<NodeRef, Settled>,
    resolved_cross_dag: &dyn Fn(&str) -> Option<NodeStatus>,
) -> BTreeMap<String, NodeStatus> {
    let mut statuses: BTreeMap<String, NodeStatus> = BTreeMap::new();
    for node in graph.iter() {
        if node.parked {
            // A park is the planner's own idle, and it outranks whatever the
            // dispatch it stopped went on to record: `cancel` parks a node *and*
            // stops its work, so a node parked while it was running settles
            // `cancelled` a moment later. Read the settlement instead and the
            // node reports as something a `requeue` is not obviously the way
            // back from — while the flag that actually holds it out of every
            // later dispatch sits unmentioned on its definition. A node that
            // went on to settle `done` or `failed` no longer carries the flag:
            // the fold takes it off at the settlement, whichever path recorded
            // it — see `projection::settlement_ends_the_park`.
            statuses.insert(node.id.clone(), NodeStatus::Parked);
            continue;
        }
        if let Some(recorded) = settled.get(node.id.as_str()) {
            // A recorded settlement stands, except for the two derived gates:
            // they are re-derived against the graph as it is now.
            if !matches!(recorded.status(), NodeStatus::Blocked | NodeStatus::Skipped) {
                statuses.insert(node.id.clone(), recorded.status());
            }
        }
    }

    // Repeat until nothing changes: a gate propagates along dependency edges,
    // and the plan does not promise a topological node order.
    loop {
        let mut changed = false;
        for node in graph.iter() {
            if statuses.contains_key(&node.id) {
                continue;
            }
            let Some(status) = eligibility(graph, node, &statuses, settled, resolved_cross_dag)
            else {
                continue;
            };
            statuses.insert(node.id.clone(), status);
            changed = true;
        }
        if !changed {
            break;
        }
    }

    // Anything still unresolved has a dependency that has not settled.
    for node in graph.iter() {
        statuses
            .entry(node.id.clone())
            .or_insert(NodeStatus::Pending);
    }
    statuses
}

/// Whether [`derive`] answers this node's status without reading any dependency of
/// it: a parked node, and one whose recorded settlement stands, which is every
/// settlement but the two gates derivation works out again against the graph.
pub(crate) fn status_stands_without_its_dependencies(
    graph: &Graph,
    id: &str,
    settled: &BTreeMap<NodeRef, Settled>,
) -> bool {
    graph.iter().any(|node| node.id == id && node.parked)
        || settled.get(id).is_some_and(|recorded| {
            !matches!(recorded.status(), NodeStatus::Blocked | NodeStatus::Skipped)
        })
}

fn eligibility(
    graph: &Graph,
    node: &Node,
    statuses: &BTreeMap<String, NodeStatus>,
    settled: &BTreeMap<NodeRef, Settled>,
    resolved_cross_dag: &dyn Fn(&str) -> Option<NodeStatus>,
) -> Option<NodeStatus> {
    let mut all_done = true;
    let mut failed = false;
    let mut gated = false;

    for dep in &node.deps {
        let reached = if is_cross_dag(dep) {
            // An unknown or unfinished upstream leaves the consumer blocked
            // rather than failing it: the upstream may still arrive.
            match resolved_cross_dag(dep) {
                // The status alone, because the status is the whole of what a
                // cross-DAG edge is answered with: `docs/contract.md` fixes
                // `done` as the only settlement one accepts, so no word beside
                // it changes anything here.
                Some(status) => Settled::at(status),
                None => {
                    all_done = false;
                    gated = true;
                    continue;
                }
            }
        } else if graph.contains(dep) {
            match statuses.get(dep) {
                // The status as this pass derived it is authoritative — `blocked`
                // and `skipped` are re-derived every pass — so the settlement's
                // own case stands only where that derivation still agrees.
                Some(status) => match settled.get(dep.as_str()) {
                    Some(reached @ (Settled::ReachedTheOrigin | Settled::ReachedItsBase))
                        if *status == NodeStatus::Failed =>
                    {
                        *reached
                    }
                    _ => Settled::At(*status),
                },
                None => {
                    all_done = false;
                    continue;
                }
            }
        } else {
            // A dependency the graph no longer holds was detached by a `drop`.
            continue;
        };

        if reached_its_base(&reached) {
            // Its work is on the base, which is the whole of what a dependent
            // waits on a dependency for. The node itself still reads `failed` —
            // its publication really did end without a verdict — and that is a
            // fact about the node rather than about what may run next.
            continue;
        }
        match reached.status() {
            NodeStatus::Done => {}
            _ if holds_dependents(&reached) => {
                gated = true;
                all_done = false;
            }
            _ if skips_dependents(&reached) => {
                failed = true;
                all_done = false;
            }
            NodeStatus::Waiting
            | NodeStatus::Blocked
            | NodeStatus::Parked
            | NodeStatus::Cancelled => {
                gated = true;
                all_done = false;
            }
            _ => all_done = false,
        }
    }

    // Failure takes precedence over a simultaneous waiting path: such a
    // descendant is skipped, not blocked.
    if failed {
        return Some(NodeStatus::Skipped);
    }
    if gated {
        return Some(NodeStatus::Blocked);
    }
    if !all_done {
        return None;
    }
    if node.parked {
        return Some(NodeStatus::Parked);
    }
    if node.kind == NodeKind::Human {
        return Some(NodeStatus::Waiting);
    }
    Some(NodeStatus::Ready)
}

/// Whether a dependency in this state makes executing its dependents unsafe.
///
/// One predicate for both halves of a skip — [`eligibility`] derives it,
/// [`skipped_by`] names what answered it — so a run cannot report a skip whose
/// cause it disagrees with.
///
/// A publication that left its work **on the origin** is deliberately not one,
/// whichever way its verdict has since gone.
fn skips_dependents(settled: &Settled) -> bool {
    matches!(
        settled,
        Settled::At(NodeStatus::Failed | NodeStatus::Skipped)
    )
}

/// Whether a dependency's publication reached the origin and the verdict on it is
/// still outstanding, so its dependents **wait** rather than being skipped.
///
/// The dependent is waiting on a merge already in flight, which is a hold and not
/// a skip: a skip is permanent and this is not, because the same run goes on
/// asking whether the verdict has become decidable.
fn holds_dependents(settled: &Settled) -> bool {
    matches!(settled, Settled::ReachedTheOrigin)
}

/// Whether that verdict has since been decided, and decided in the work's favour.
///
/// The only thing that lifts the hold. For everything a dependent does next this
/// is what `done` means — the work it consumes is on the branch it will be cut
/// from — so it starts, while the node keeps the word its publication earned.
fn reached_its_base(settled: &Settled) -> bool {
    matches!(settled, Settled::ReachedItsBase)
}

/// The dependencies whose own failure or skip is why `id` derived
/// [`Skipped`](NodeStatus::Skipped), in the order the node declared them.
///
/// `statuses` must be a [`derive`] fixpoint: the cause is re-derived out of the
/// map the skip itself came from. Empty unless `id` is skipped — a park outranks
/// the gates, so a parked node with a failed dependency is not being held by it.
/// A detached edge and a cross-DAG upstream have no status here and cannot cause
/// a skip either.
pub fn skipped_by(
    graph: &Graph,
    statuses: &BTreeMap<String, NodeStatus>,
    settled: &BTreeMap<NodeRef, Settled>,
    id: &str,
) -> Vec<(String, NodeStatus)> {
    if statuses.get(id) != Some(&NodeStatus::Skipped) {
        return Vec::new();
    }
    let Some(node) = graph.get(id) else {
        return Vec::new();
    };
    node.deps
        .iter()
        .filter_map(|dep| {
            let status = *statuses.get(dep)?;
            let reached = match settled.get(dep.as_str()) {
                Some(reached @ (Settled::ReachedTheOrigin | Settled::ReachedItsBase))
                    if status == NodeStatus::Failed =>
                {
                    *reached
                }
                _ => Settled::At(status),
            };
            skips_dependents(&reached).then(|| (dep.clone(), status))
        })
        .collect()
}

/// How a graph with these statuses settled.
pub fn state_of(statuses: &BTreeMap<String, NodeStatus>) -> GraphState {
    if statuses
        .values()
        .any(|s| matches!(s, NodeStatus::Failed | NodeStatus::Skipped))
    {
        GraphState::Failed
    } else if statuses.values().any(|s| {
        matches!(
            s,
            NodeStatus::Waiting | NodeStatus::Blocked | NodeStatus::Parked | NodeStatus::Cancelled
        )
    }) {
        GraphState::Waiting
    } else if statuses.values().all(|s| *s == NodeStatus::Done) {
        GraphState::Complete
    } else {
        GraphState::Waiting
    }
}

/// Whether every node has settled, so the loop has nothing left to converge.
pub fn is_terminal(statuses: &BTreeMap<String, NodeStatus>) -> bool {
    statuses.values().all(|s| s.is_settled())
}

/// What each ready human action unblocks, for the view that reports it.
pub fn unblocks(graph: &Graph, id: &str) -> Vec<String> {
    graph.dependents_of(id)
}

#[cfg(test)]
mod tests {
    /// Every status a node can settle or wait at, for the gate below.
    ///
    /// **Walked rather than written out.** A list written out is one a new variant
    /// never has to join: [`NodeStatus::as_str`] and [`NodeStatus::parse`] fail to
    /// compile until the variant is spelled in each, and neither of those edits
    /// touches a list beside them — so a status this build carried could reach the
    /// divergence gate below unnamed, which is the one thing that gate exists to
    /// catch. The walk is an exhaustive `match` over the enum itself, so the
    /// variant has to be named *here* too, and the only answer its arm can give is
    /// which status comes after it.
    ///
    /// One thing exhaustiveness cannot make somebody do is point an *existing* arm
    /// at the new variant, so an arm written `=> None` would end the walk a second
    /// time and leave its own status unreached. Nothing in stable Rust counts an
    /// enum's variants, so that end is closed by the arms reading as an order —
    /// each names the one after it and exactly one names none — and by the
    /// assertion below, which refuses a walk that comes back to a status it has
    /// already reached. A second list written out beside this one would close
    /// nothing: it would be one more thing a new variant does not have to join.
    fn every_status() -> Vec<NodeStatus> {
        fn after(status: NodeStatus) -> Option<NodeStatus> {
            match status {
                NodeStatus::Pending => Some(NodeStatus::Ready),
                NodeStatus::Ready => Some(NodeStatus::Running),
                NodeStatus::Running => Some(NodeStatus::Waiting),
                NodeStatus::Waiting => Some(NodeStatus::Blocked),
                NodeStatus::Blocked => Some(NodeStatus::Parked),
                NodeStatus::Parked => Some(NodeStatus::Cancelled),
                NodeStatus::Cancelled => Some(NodeStatus::Done),
                NodeStatus::Done => Some(NodeStatus::CompleteDraft),
                NodeStatus::CompleteDraft => Some(NodeStatus::CompleteHeld),
                NodeStatus::CompleteHeld => Some(NodeStatus::Failed),
                NodeStatus::Failed => Some(NodeStatus::Skipped),
                NodeStatus::Skipped => None,
            }
        }
        let mut every = vec![NodeStatus::Pending];
        while let Some(next) = after(*every.last().expect("the walk starts at one status")) {
            assert!(
                !every.contains(&next),
                "the walk over NodeStatus reaches {next:?} twice, so it names no order and \
                 whatever follows it is never reached"
            );
            every.push(next);
        }
        every
    }

    /// The run reading's schema names, for a node an ended run lists, every status
    /// this build carries but `done` — the walk above's statuses, in its order.
    ///
    /// The schema is generated from `views::RunReading`, and the words it allows a
    /// listed node are written on that type for the generator to read; this is
    /// what holds them to the enum they restate, so a status this build grows is
    /// one the published document allows.
    #[test]
    fn the_run_readings_schema_names_every_status_but_done() {
        let schema = schemars::generate::SchemaSettings::draft2020_12()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<crate::views::RunReading>()
            .to_value();
        let named: Vec<String> = serde_json::from_value(
            schema["$defs"]["EndedNode"]["properties"]["status"]["enum"].clone(),
        )
        .expect("the schema names the statuses a listed node may have");
        let every: Vec<String> = every_status()
            .into_iter()
            .filter(|status| *status != NodeStatus::Done)
            .map(|status| status.as_str().to_string())
            .collect();
        assert_eq!(named, every);

        // And every node the reading lists, `done` among them, by the same walk.
        let listed: Vec<String> = serde_json::from_value(
            schema["$defs"]["ReadingNode"]["properties"]["status"]["enum"].clone(),
        )
        .expect("the schema names the statuses a reading's node may have");
        let all: Vec<String> = every_status()
            .into_iter()
            .map(|status| status.as_str().to_string())
            .collect();
        assert_eq!(listed, all);
    }

    /// The draft settlement vocabulary this build carries is exactly what the
    /// divergence record proposes, and `docs/contract.md` names all of it.
    ///
    /// A node status and a publication outcome, and both are private vocabulary —
    /// `graph` and `vcs` are engine modules, so `tests/contract.rs`, which drives
    /// the published surface, cannot reach either. The approved run-end hooks
    /// addition took both words up as contract vocabulary, and entry 51 records
    /// that ruling while the draft-publication semantics it proposes stay open.
    /// Held against both documents: a status this build grows that the contract
    /// has never heard of fails here, a word the entry names that this build no
    /// longer spells fails here, and one the contract stops naming fails here too.
    #[test]
    fn the_draft_settlement_vocabulary_is_what_the_divergence_record_names() {
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
        let record = std::fs::read_to_string(docs.join("contract-divergences.md"))
            .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("51."))
            .expect("the record still carries entry 51");
        let block: serde_json::Value = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .expect("entry 51 carries the json block this test drives");
        let contract =
            std::fs::read_to_string(docs.join("contract.md")).expect("the contract ships");

        let statuses: Vec<String> = serde_json::from_value(block["node_statuses"].clone())
            .expect("entry 51 names the node statuses it adds");
        // Every status this build spells that the contract does not mention **at
        // all** — read off the enum through the same `parse`/`as_str` pair the
        // journal is written and read back with, so a word only one of the two
        // knows fails here. The contract writes most of these in prose rather
        // than in backticks (`a ready human action`, `blocked, never failed`), so
        // the search is for the word and not for a rendering of it: what is being
        // asked is whether the document has ever heard of it.
        let undocumented: Vec<String> = every_status()
            .iter()
            .map(|status| status.as_str().to_string())
            .filter(|word| !contract.contains(word.as_str()))
            .collect();
        assert_eq!(
            undocumented,
            Vec::<String>::new(),
            "docs/contract.md does not name every status this build carries"
        );
        assert!(
            !statuses.is_empty(),
            "entry 51 names no node status to hold"
        );
        for word in &statuses {
            assert_eq!(
                NodeStatus::parse(word).map(NodeStatus::as_str),
                Some(word.as_str()),
                "`{word}` does not round-trip through the status this build writes"
            );
        }

        let outcomes: Vec<String> = serde_json::from_value(block["outcomes"].clone())
            .expect("entry 51 names the outcome it adds");
        assert_eq!(
            outcomes,
            vec![crate::vcs::DRAFTED.to_string()],
            "entry 51 names a different outcome than a drafted publication settles on"
        );
        for word in &outcomes {
            assert!(
                contract.contains(word.as_str()),
                "the contract does not name `{word}`, which the run-end hooks took up"
            );
        }
    }
    use super::*;
    use crate::plan::{Goal, PLAN_SCHEMA_VERSION};

    /// An override that makes the graph one its schema refuses is refused naming the key path
    /// of the field at fault, as the overridden document carries no line to name instead.
    #[test]
    fn an_override_the_graph_schema_refuses_is_named_by_its_key_path() {
        let graph = concat!(env!("CARGO_MANIFEST_DIR"), "/graphs/dag-scope.yaml");
        let sets = ["members.check-in.kind=nonsense".to_owned()];
        let said = validate_graph_sets(graph, &sets, "dag-scope")
            .expect_err("a member kind the schema does not have is refused")
            .to_string();
        assert!(said.contains(graph), "{said}");
        assert!(
            said.contains("members.check-in.kind: unknown variant `nonsense`"),
            "{said}"
        );
    }

    /// A node identity is what a node has, and nothing else can be made into
    /// one.
    ///
    /// Both directions, because the type is only worth having if the second one
    /// holds: a node the graph would carry yields its identity, and one whose id
    /// `validate` would refuse yields nothing to carry.
    #[test]
    fn a_node_identity_comes_from_a_node_and_a_blank_id_is_not_one() {
        let named = Node {
            id: "  service  ".into(),
            ..Node::default()
        };
        assert_eq!(
            NodeRef::of(&named).as_ref().map(NodeRef::as_str),
            Some("service"),
            "an identity is the node's own id, trimmed"
        );
        for blank in ["", "   ", "\t\n"] {
            let unnamed = Node {
                id: blank.into(),
                ..Node::default()
            };
            assert_eq!(
                NodeRef::of(&unnamed),
                None,
                "a node with no id yielded an identity: {blank:?}"
            );
        }
        // And the same refusal, from the check this type carries past:
        // `validate` is where a blank id is turned away in the first place.
        let plan = Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            name: Some("blank".into()),
            concurrency: 1,
            goal: None,
            tasks: vec![Node {
                id: " ".into(),
                task: Some("## What\nwork\n\n## Acceptance criteria\n- it is done.".into()),
                persona: Some("engineer".into()),
                ..Node::default()
            }],
            export_edges: Vec::new(),
        };
        assert!(validate(&plan).is_err(), "a blank node id was accepted");
    }

    /// The journal writes these words through `as_str` and the run's ledger
    /// writes them through serde. Two spellings of one vocabulary is exactly how
    /// a projection quietly stops recognising what the ledger recorded, so the
    /// two are held equal here rather than by eye.
    #[test]
    fn a_status_serialises_as_the_word_it_is_written_and_read_as() {
        for status in [
            NodeStatus::Pending,
            NodeStatus::Ready,
            NodeStatus::Running,
            NodeStatus::Waiting,
            NodeStatus::Blocked,
            NodeStatus::Parked,
            NodeStatus::Cancelled,
            NodeStatus::Done,
            NodeStatus::Failed,
            NodeStatus::Skipped,
        ] {
            let json = serde_json::to_string(&status).expect("a status serialises");
            assert_eq!(json, format!("\"{}\"", status.as_str()));
            assert_eq!(NodeStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                serde_json::from_str::<NodeStatus>(&json).expect("it reads back"),
                status
            );
        }
    }

    #[test]
    fn a_graph_state_serialises_as_the_word_it_is_rendered_as() {
        for state in [
            GraphState::Complete,
            GraphState::Waiting,
            GraphState::Failed,
        ] {
            let json = serde_json::to_string(&state).expect("a state serialises");
            assert_eq!(json, format!("\"{}\"", state.as_str()));
            assert_eq!(
                serde_json::from_str::<GraphState>(&json).expect("it reads back"),
                state
            );
        }
    }

    fn agent(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it\n\n## Acceptance criteria\n- it is done.".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    fn human(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            kind: NodeKind::Human,
            task: Some("approve it".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    fn plan_of(tasks: Vec<Node>) -> Plan {
        Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: None,
            name: Some("test".into()),
            concurrency: 4,
            tasks,
            export_edges: Vec::new(),
        }
    }

    fn no_cross_dag(_: &str) -> Option<NodeStatus> {
        None
    }

    /// The identity `graph` carries for `id`, which is what a settlement map is
    /// keyed by.
    ///
    /// Through [`NodeRef::of`] and never around it, so these tests key the map
    /// the way a run does — off a node the graph holds.
    fn whose(graph: &Graph, id: &str) -> NodeRef {
        NodeRef::of(graph.get(id).expect("the graph carries the node")).expect("a node identity")
    }

    #[test]
    fn a_legal_mixed_plan_validates() {
        let plan = plan_of(vec![
            agent("build", &[]),
            human("approve", &["build"]),
            Node {
                id: "publish".into(),
                repo: Some("owner/repo".into()),
                persona: Some("engineer".into()),
                task: Some("## What\nship\n\n## Acceptance criteria\n- it is done.".into()),
                title: Some("feat: ship it".into()),
                deps: vec!["approve".into()],
                ..Node::default()
            },
        ]);
        validate(&plan).expect("the plan is legal");
    }

    fn delivering(id: &str, tickets: &[&str]) -> Node {
        Node {
            delivers: tickets.iter().map(|ticket| (*ticket).to_owned()).collect(),
            ..agent(id, &[])
        }
    }

    #[test]
    fn a_delivered_ticket_is_a_qualified_task_id_and_one_nodes_alone() {
        validate(&plan_of(vec![
            delivering("a", &["tickets:t-1", "plans:t-2"]),
            delivering("b", &["tickets:t-3"]),
            agent("c", &[]),
        ]))
        .expect("distinct qualified tickets are legal");

        for entry in ["t-1", "Tickets:t-1", "tickets:", ""] {
            let message = validate(&plan_of(vec![delivering("a", &[entry])]))
                .unwrap_err()
                .to_string();
            assert!(
                message.contains("'a'")
                    && message.contains(&format!("'{entry}'"))
                    && message.contains("not a qualified task id"),
                "{message}"
            );
        }

        let message = validate(&plan_of(vec![
            delivering("a", &["tickets:t-1"]),
            agent("between", &[]),
            delivering("b", &["tickets:t-2", "tickets:t-1"]),
        ]))
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("'a'") && message.contains("'b'") && message.contains("tickets:t-1"),
            "{message}"
        );

        // A node naming one ticket twice is still one node delivering it.
        validate(&plan_of(vec![delivering(
            "a",
            &["tickets:t-1", "tickets:t-1"],
        )]))
        .expect("one node naming its ticket twice is not two deliverers");
    }

    #[test]
    fn a_self_edge_and_a_cycle_are_both_refused() {
        let mut plan = plan_of(vec![agent("a", &["a"])]);
        let message = validate(&plan).unwrap_err().to_string();
        assert!(message.contains("depends on itself"), "{message}");

        plan = plan_of(vec![agent("a", &["b"]), agent("b", &["a"])]);
        let message = validate(&plan).unwrap_err().to_string();
        assert!(message.contains("cycle"), "{message}");
    }

    #[test]
    fn a_deep_chain_does_not_overflow_the_cycle_walk() {
        let mut tasks: Vec<Node> = Vec::new();
        for index in 0..20_000u32 {
            let deps: Vec<&str> = Vec::new();
            let mut node = agent(&format!("n{index}"), &deps);
            if index > 0 {
                node.deps = vec![format!("n{}", index - 1)];
            }
            tasks.push(node);
        }
        validate(&plan_of(tasks)).expect("a 20k-node chain is legal");
    }

    #[test]
    fn a_dangling_dependency_is_refused_but_a_cross_dag_one_is_not() {
        let plan = plan_of(vec![agent("a", &["nowhere"])]);
        let message = validate(&plan).unwrap_err().to_string();
        assert!(message.contains("not in the plan"), "{message}");

        let plan = plan_of(vec![agent("a", &["run:other#build"])]);
        validate(&plan).expect("a cross-DAG reference is not a missing node");
    }

    #[test]
    fn every_node_shape_rule_the_contract_states_is_enforced() {
        let cases: &[(Node, &str)] = &[
            (
                Node {
                    id: "no-persona".into(),
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    ..Node::default()
                },
                "needs a persona",
            ),
            (
                Node {
                    id: "with/slash".into(),
                    kind: NodeKind::Human,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    ..Node::default()
                },
                "cannot contain '/'",
            ),
            (
                Node {
                    id: "human-persona".into(),
                    kind: NodeKind::Human,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    persona: Some("engineer".into()),
                    ..Node::default()
                },
                "no persona or turn budget",
            ),
            (
                Node {
                    id: "human-context".into(),
                    kind: NodeKind::Human,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    context: Some("a note".into()),
                    ..Node::default()
                },
                "has none",
            ),
            (
                Node {
                    id: "nodiff-persona".into(),
                    expects_no_diff: true,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    persona: Some("engineer".into()),
                    ..Node::default()
                },
                "takes no persona or turn budget",
            ),
            (
                Node {
                    id: "steps-no-repo".into(),
                    steps: Some(vec![Step {
                        id: "one".into(),
                        persona: Some("engineer".into()),
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "need a repo",
            ),
            (
                Node {
                    id: "steps-and-task".into(),
                    repo: Some("o/r".into()),
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    steps: Some(vec![Step {
                        id: "one".into(),
                        persona: Some("engineer".into()),
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "takes its persona, task, and turn budget from them",
            ),
            (
                Node {
                    id: "step-no-persona".into(),
                    repo: Some("o/r".into()),
                    steps: Some(vec![Step {
                        id: "one".into(),
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "needs a persona",
            ),
            (
                Node {
                    id: "human-budget".into(),
                    kind: NodeKind::Human,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    max_turns: Some(45),
                    ..Node::default()
                },
                "no persona or turn budget",
            ),
            (
                Node {
                    id: "nodiff-budget".into(),
                    expects_no_diff: true,
                    task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                    max_turns: Some(45),
                    ..Node::default()
                },
                "takes no persona or turn budget",
            ),
            (
                Node {
                    id: "steps-and-budget".into(),
                    repo: Some("o/r".into()),
                    max_turns: Some(45),
                    steps: Some(vec![Step {
                        id: "one".into(),
                        persona: Some("engineer".into()),
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "takes its persona, task, and turn budget from them",
            ),
            (
                Node {
                    id: "human-step-budget".into(),
                    repo: Some("o/r".into()),
                    steps: Some(vec![Step {
                        id: "sign-off".into(),
                        kind: NodeKind::Human,
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        max_turns: Some(45),
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "no persona, turn budget, or expects_no_diff",
            ),
            (
                Node {
                    id: "step-cycle".into(),
                    repo: Some("o/r".into()),
                    steps: Some(vec![Step {
                        id: "one".into(),
                        persona: Some("engineer".into()),
                        task: Some("t\n\n## Acceptance criteria\n- it is done.".into()),
                        deps: vec!["one".into()],
                        ..Step::default()
                    }]),
                    ..Node::default()
                },
                "depends on itself",
            ),
        ];
        for (node, expected) in cases {
            let message = validate_node(node).unwrap_err().to_string();
            assert!(
                message.contains(expected),
                "node '{}': expected {expected:?} in {message:?}",
                node.id
            );
        }
    }

    /// A title `onevcs` will refuse at publication is refused at the plan's own
    /// boundary.
    ///
    /// The lengths are built from [`SUBJECT_LIMIT`], never written out: a number
    /// spelled here would be a second copy of a bound this crate does not own.
    #[test]
    fn a_title_the_publication_would_refuse_is_refused_before_anything_is_dispatched() {
        let titled = |title: &str| Node {
            title: Some(title.to_owned()),
            repo: Some("owner/repo".into()),
            ..agent("publish", &[])
        };

        let over = "t".repeat(SUBJECT_LIMIT + 1);
        let message = validate(&plan_of(vec![titled(&over)]))
            .unwrap_err()
            .to_string();
        assert!(message.contains("node 'publish'"), "{message}");
        assert!(
            message.contains(&format!("{} characters", SUBJECT_LIMIT + 1)),
            "the refusal does not say how long the title is: {message}"
        );
        assert!(
            message.contains(&format!("{SUBJECT_LIMIT}-character limit")),
            "the refusal does not name the limit: {message}"
        );

        validate(&plan_of(vec![titled(&"t".repeat(SUBJECT_LIMIT))]))
            .expect("a title at the limit is publishable, so the plan is legal");

        validate(&plan_of(vec![titled(&format!(
            "  {}  ",
            "t".repeat(SUBJECT_LIMIT)
        ))]))
        .expect("the surrounding spacing was counted against the limit");

        let message = validate(&plan_of(vec![titled("   ")]))
            .unwrap_err()
            .to_string();
        assert!(message.contains("node 'publish'"), "{message}");
        assert!(message.contains("blank"), "{message}");

        // A node that names no repository publishes nothing, so its title is
        // read by no one and is held to no publication's rule.
        validate(&plan_of(vec![Node {
            title: Some(over),
            ..agent("direct", &[])
        }]))
        .expect("a title on a node that never publishes was held to the publication's limit");
    }

    /// An ordinary title takes the path where this check does nothing at all.
    ///
    /// Every length above is built from [`SUBJECT_LIMIT`] and moves with it,
    /// which proves the arithmetic at the edge and only there. This one is
    /// deliberately *not* derived from the bound: it is the length a planner
    /// actually writes, well inside the limit, and the case that would catch a
    /// check that refused far more than the publication does.
    #[test]
    fn a_title_a_planner_would_actually_write_is_left_alone() {
        // 100 characters — a real subject, not a fixture built out of the bound.
        let title = "feat(plan): refuse a node title that the publication would not commit under, \
                     before it is dispatched";
        assert!(
            title.len() < SUBJECT_LIMIT,
            "this is only an ordinary title while it is inside the bound: {} characters",
            title.len()
        );

        validate(&plan_of(vec![Node {
            title: Some(title.to_owned()),
            repo: Some("owner/repo".into()),
            ..agent("publish", &[])
        }]))
        .expect("an ordinary title was refused");
    }

    /// Every version this build reads validates, and a number outside that set
    /// is refused by it.
    ///
    /// A plan written at an earlier version has nothing to migrate: what each
    /// later version added is keyed to the version the document declares, so the
    /// graph it describes is one this engine executes. A number this crate has
    /// never written is the only version refusal there is, and it names the ones
    /// that are read rather than leaving its author to guess.
    #[test]
    fn every_version_this_build_reads_validates_and_no_other_does() {
        for version in crate::plan::PLAN_SCHEMA_VERSIONS_READ {
            let mut plan = plan_of(vec![agent("a", &[])]);
            plan.schema_version = version;
            validate(&plan)
                .unwrap_or_else(|why| panic!("a version {version} plan is a document: {why}"));
        }

        let mut unknown = plan_of(vec![agent("a", &[])]);
        unknown.schema_version = 99;
        let message = validate(&unknown).unwrap_err().to_string();
        assert!(message.contains("schema_version 99"), "{message}");
        for version in crate::plan::PLAN_SCHEMA_VERSIONS_READ {
            assert!(
                message.contains(&version.to_string()),
                "the refusal does not name version {version}, which this build reads: {message}"
            );
        }
    }

    #[test]
    fn the_plan_envelope_itself_is_validated() {
        let mut plan = plan_of(vec![agent("a", &[])]);
        plan.schema_version = 99;
        assert!(validate(&plan)
            .unwrap_err()
            .to_string()
            .contains("schema_version"));

        let mut plan = plan_of(vec![agent("a", &[])]);
        plan.concurrency = 0;
        assert!(validate(&plan)
            .unwrap_err()
            .to_string()
            .contains("concurrency"));

        let mut plan = plan_of(vec![]);
        plan.tasks = vec![];
        assert!(validate(&plan)
            .unwrap_err()
            .to_string()
            .contains("at least one node"));

        let mut plan = plan_of(vec![agent("a", &[]), agent("a", &[])]);
        plan.tasks[1].id = "a".into();
        assert!(validate(&plan)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));

        let mut plan = plan_of(vec![agent("a", &[])]);
        plan.goal = Some(Goal { text: "  ".into() });
        assert!(validate(&plan)
            .unwrap_err()
            .to_string()
            .contains("non-empty text"));
    }

    #[test]
    fn a_ready_frontier_is_everything_whose_dependencies_are_done() {
        let graph = Graph::from_plan(&plan_of(vec![
            agent("a", &[]),
            agent("b", &[]),
            agent("c", &["a", "b"]),
        ]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "a"), Settled::at(NodeStatus::Done));

        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(statuses["a"], NodeStatus::Done);
        assert_eq!(statuses["b"], NodeStatus::Ready);
        assert_eq!(statuses["c"], NodeStatus::Pending);
    }

    #[test]
    fn a_waiting_human_blocks_and_a_failure_skips_the_same_descendant() {
        let graph = Graph::from_plan(&plan_of(vec![
            agent("build", &[]),
            human("approve", &["build"]),
            agent("ship", &["approve"]),
        ]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "build"), Settled::at(NodeStatus::Done));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(statuses["approve"], NodeStatus::Waiting);
        assert_eq!(statuses["ship"], NodeStatus::Blocked);
        assert_eq!(state_of(&statuses), GraphState::Waiting);

        // Failure takes precedence over a simultaneous waiting path.
        let graph = Graph::from_plan(&plan_of(vec![
            agent("build", &[]),
            human("approve", &[]),
            agent("ship", &["approve", "build"]),
        ]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "build"), Settled::at(NodeStatus::Failed));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(statuses["approve"], NodeStatus::Waiting);
        assert_eq!(statuses["ship"], NodeStatus::Skipped);
        assert_eq!(state_of(&statuses), GraphState::Failed);
    }

    #[test]
    fn a_parked_node_blocks_its_dependents_rather_than_skipping_them() {
        let mut parked = agent("sweep", &[]);
        parked.parked = true;
        let graph = Graph::from_plan(&plan_of(vec![parked, agent("after", &["sweep"])]));
        let statuses = derive(&graph, &BTreeMap::new(), &no_cross_dag);
        assert_eq!(statuses["sweep"], NodeStatus::Parked);
        assert_eq!(statuses["after"], NodeStatus::Blocked);
        assert_eq!(state_of(&statuses), GraphState::Waiting);
        assert!(is_terminal(&statuses));
    }

    #[test]
    fn a_recorded_gate_is_discarded_and_re_derived() {
        // The journal recorded `blocked` while a human waited. The human has
        // since been attested, so the same node must re-derive to ready.
        let graph = Graph::from_plan(&plan_of(vec![
            human("approve", &[]),
            agent("ship", &["approve"]),
        ]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "ship"), Settled::at(NodeStatus::Blocked));
        recorded.insert(whose(&graph, "approve"), Settled::at(NodeStatus::Done));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(statuses["ship"], NodeStatus::Ready);
    }

    #[test]
    fn an_unresolved_cross_dag_reference_blocks_its_consumer() {
        let graph = Graph::from_plan(&plan_of(vec![agent("consume", &["run:other#build"])]));
        let statuses = derive(&graph, &BTreeMap::new(), &no_cross_dag);
        assert_eq!(statuses["consume"], NodeStatus::Blocked);

        let done = |_: &str| Some(NodeStatus::Done);
        let statuses = derive(&graph, &BTreeMap::new(), &done);
        assert_eq!(statuses["consume"], NodeStatus::Ready);

        let failed = |_: &str| Some(NodeStatus::Failed);
        let statuses = derive(&graph, &BTreeMap::new(), &failed);
        assert_eq!(statuses["consume"], NodeStatus::Skipped);
    }

    /// The one settlement whose dependents wait rather than being skipped, and
    /// what lifts the wait.
    ///
    /// Held here as well as end to end because it is a *derivation* rule and this
    /// is where derivation is decided: the same graph, the same status, and only
    /// the word and the landing beside it different, which is the whole of what
    /// the decision was missing.
    #[test]
    fn a_publication_whose_work_reached_the_origin_holds_its_dependents_rather_than_skipping_them()
    {
        let graph = Graph::from_plan(&plan_of(vec![
            agent("publish", &[]),
            agent("announce", &["publish"]),
        ]));
        let unread = |landing| {
            BTreeMap::from([(
                whose(&graph, "publish"),
                Settled::of(
                    NodeStatus::Failed,
                    Some(crate::vcs::Failure::UNREAD),
                    landing,
                ),
            )])
        };

        // The verdict is outstanding: the work is on the origin, so the
        // dependent waits on it.
        let held = derive(&graph, &unread(None), &no_cross_dag);
        assert_eq!(held["publish"], NodeStatus::Failed);
        assert_eq!(held["announce"], NodeStatus::Blocked);
        assert!(skipped_by(&graph, &held, &unread(None), "announce").is_empty());

        // The verdict arrived, and it says the change reached its base. The node
        // keeps the word its own publication earned; the dependent starts.
        let lifted = derive(&graph, &unread(Some(Landing::Landed)), &no_cross_dag);
        assert_eq!(lifted["publish"], NodeStatus::Failed);
        assert_eq!(lifted["announce"], NodeStatus::Ready);

        // And nothing about skipping in general moved: the same status under any
        // other word skips its dependents exactly as it always did.
        let task_failed = BTreeMap::from([(
            whose(&graph, "publish"),
            Settled::of(NodeStatus::Failed, Some(crate::engine::TASK_FAILED), None),
        )]);
        let skipped = derive(&graph, &task_failed, &no_cross_dag);
        assert_eq!(skipped["announce"], NodeStatus::Skipped);
        assert_eq!(
            skipped_by(&graph, &skipped, &task_failed, "announce"),
            vec![("publish".to_string(), NodeStatus::Failed)]
        );
    }

    /// A derived skip and its named cause are one answer, so they are held to
    /// the same map here: whatever `derive` settled on, `skipped_by` names the
    /// dependencies that made it say so.
    #[test]
    fn every_skipped_node_names_the_dependencies_that_skipped_it() {
        let graph = Graph::from_plan(&plan_of(vec![
            agent("build", &[]),
            agent("lint", &[]),
            agent("ship", &["build", "lint"]),
            agent("announce", &["ship"]),
        ]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "build"), Settled::at(NodeStatus::Failed));
        let statuses = derive(&graph, &recorded, &no_cross_dag);

        assert_eq!(statuses["ship"], NodeStatus::Skipped);
        assert_eq!(statuses["announce"], NodeStatus::Skipped);
        assert_eq!(
            skipped_by(&graph, &statuses, &recorded, "ship"),
            vec![("build".to_string(), NodeStatus::Failed)]
        );
        assert_eq!(
            skipped_by(&graph, &statuses, &recorded, "announce"),
            vec![("ship".to_string(), NodeStatus::Skipped)]
        );
        assert!(skipped_by(&graph, &statuses, &recorded, "lint").is_empty());
        assert!(skipped_by(&graph, &statuses, &recorded, "nowhere").is_empty());

        // A park outranks the derived gates, so this node is not skipped — and
        // is handed no reason for a skip it is not being held by.
        let mut parked = agent("sweep", &["build"]);
        parked.parked = true;
        let graph = Graph::from_plan(&plan_of(vec![agent("build", &[]), parked]));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(statuses["sweep"], NodeStatus::Parked);
        assert!(skipped_by(&graph, &statuses, &recorded, "sweep").is_empty());
    }

    #[test]
    fn a_dropped_dependency_detaches_rather_than_blocking() {
        let mut graph = Graph::from_plan(&plan_of(vec![agent("a", &[]), agent("b", &["a"])]));
        graph.remove("a");
        let statuses = derive(&graph, &BTreeMap::new(), &no_cross_dag);
        assert_eq!(statuses["b"], NodeStatus::Ready);
    }

    #[test]
    fn a_complete_graph_is_complete_and_exits_zero() {
        let graph = Graph::from_plan(&plan_of(vec![agent("a", &[])]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "a"), Settled::at(NodeStatus::Done));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert_eq!(state_of(&statuses), GraphState::Complete);
        assert_eq!(GraphState::Complete.exit_code(), 0);
        assert_eq!(GraphState::Waiting.exit_code(), 1);
        assert_eq!(GraphState::Failed.exit_code(), 1);
    }

    #[test]
    fn a_graph_still_running_has_not_settled() {
        let graph = Graph::from_plan(&plan_of(vec![agent("a", &[])]));
        let mut recorded = BTreeMap::new();
        recorded.insert(whose(&graph, "a"), Settled::at(NodeStatus::Running));
        let statuses = derive(&graph, &recorded, &no_cross_dag);
        assert!(!is_terminal(&statuses));
        assert_eq!(state_of(&statuses), GraphState::Waiting);
    }

    #[test]
    fn statuses_round_trip_through_their_written_word() {
        for status in [
            NodeStatus::Pending,
            NodeStatus::Ready,
            NodeStatus::Running,
            NodeStatus::Waiting,
            NodeStatus::Blocked,
            NodeStatus::Parked,
            NodeStatus::Cancelled,
            NodeStatus::Done,
            NodeStatus::Failed,
            NodeStatus::Skipped,
        ] {
            assert_eq!(NodeStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(NodeStatus::parse("invented"), None);
    }

    /// A landing round-trips through its word, spells it the same way on both
    /// wires, and reads an unknown one as no observation rather than a guess.
    ///
    /// Three halves, and the middle one is a drift gate. A landing reaches a
    /// reader by two routes that are written independently: `serde` puts it in
    /// the run's `result.json`, and [`Landing::as_str`] puts it in the journal
    /// payload the views fold. Nothing but this makes the two spellings agree, and
    /// a run whose result file and whose ledger disagree about a word is a run
    /// nobody can reconcile.
    ///
    /// The third is compatibility: a build meeting a landing it does not know has
    /// to answer "this run observed nothing about where that change got to",
    /// because the other two answers are the two false reports this qualifier was
    /// added to stop.
    #[test]
    fn a_landing_round_trips_through_its_word_and_an_unknown_one_is_no_landing() {
        for landing in [Landing::Landed, Landing::Unlanded] {
            assert_eq!(Landing::parse(landing.as_str()), Some(landing));
            // The serialized spelling *is* the rendered one, both ways.
            assert_eq!(
                serde_json::to_value(landing).expect("a landing serialises"),
                serde_json::Value::String(landing.as_str().to_string()),
                "`serde` and `as_str` disagree about how to spell {landing:?}"
            );
            assert_eq!(
                serde_json::from_value::<Landing>(serde_json::json!(landing.as_str()))
                    .expect("the rendered word reads back"),
                landing
            );
        }
        for unreadable in ["", "invented", "done", "merged", "Landed"] {
            assert_eq!(
                Landing::parse(unreadable),
                None,
                "{unreadable:?} was read as a landing this build understands"
            );
        }
        // And it is not a status: a reader handed one of these words where the
        // other belongs gets nothing, rather than the neighbouring meaning.
        assert_eq!(NodeStatus::parse(Landing::Landed.as_str()), None);
        assert_eq!(Landing::parse(NodeStatus::Done.as_str()), None);
    }

    #[test]
    fn a_graph_keeps_the_order_the_plan_wrote_and_reports_dependents() {
        let mut graph = Graph::from_plan(&plan_of(vec![
            agent("first", &[]),
            agent("second", &["first"]),
        ]));
        graph.insert(agent("third", &["first"]));
        assert_eq!(
            graph.ids().cloned().collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
        assert_eq!(unblocks(&graph, "first"), vec!["second", "third"]);
        assert_eq!(graph.len(), 3);
        assert!(!graph.is_empty());

        // Replacing a node in place keeps its position.
        graph.insert(agent("second", &[]));
        assert_eq!(
            graph.ids().cloned().collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
        assert!(graph.get_mut("second").is_some());
        assert_eq!(graph.remove("second").map(|n| n.id), Some("second".into()));
        assert!(!graph.contains("second"));
        assert!(Graph::default().is_empty());
    }

    /// `consumes` is keyed by **dependency node id**, so a key naming nothing this
    /// node depends on is refused where the plan is read.
    ///
    /// Silently dropping it is the failure this exists to remove: a planner who
    /// wrote a release target and had it ignored would find out from a node that
    /// launched against the wrong artifact, long after the plan loaded.
    #[test]
    fn consumes_naming_something_this_node_does_not_depend_on_is_refused() {
        let named = |on: &str| {
            let mut node = agent("consumer", &["engine"]);
            node.consumes.insert(
                on.to_string(),
                "crate".parse().expect("a release target name"),
            );
            plan_of(vec![agent("engine", &[]), node])
        };
        let refusal = validate(&named("packager")).unwrap_err().to_string();
        assert!(
            refusal.contains("node 'consumer'")
                && refusal.contains("`consumes` names 'packager'")
                && refusal.contains("not one of this node's deps"),
            "{refusal}"
        );
        // The dependency it does name is legal, and so is a cross-DAG one.
        validate(&named("engine")).expect("a target for a dependency it has");
        let mut across = agent("consumer", &["run:other#upstream"]);
        across.consumes.insert(
            "run:other#upstream".to_string(),
            "crate".parse().expect("a release target name"),
        );
        validate(&plan_of(vec![across])).expect("a target for a cross-DAG dependency");
    }

    #[test]
    fn a_graph_renders_back_as_the_plan_it_came_from() {
        let source = plan_of(vec![agent("a", &[])]);
        let graph = Graph::from_plan(&source);
        let round_trip = graph.to_plan(&source);
        assert_eq!(round_trip, source);
    }
}
