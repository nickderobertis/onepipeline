//! The continuous engine: the single writer that drives a run's whole graph.
//!
//! Execution is one long-lived reconcile loop and nothing else. It compares the
//! live desired graph with the node state projected from the journal, dispatches
//! every node the moment its dependencies settle `done`, and reacts to each
//! completion until the graph is terminal — draining the planner's durable
//! command queue on every pass, so a live edit takes effect immediately.
//!
//! There are no rounds. A finished dependency starts its dependents on the pass
//! that observed the settlement; the only thing that pauses anything is a
//! **decision point**, and it pauses only the subtree that depends on it.
//!
//! Everything here runs under the run's ownership lock. The driving process is
//! the only writer of the graph and the journal's graph records; a second writer
//! would interleave with this loop and corrupt the ledger.

use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agentgraph::{self, Interrupted, TurnAddress};
use crate::channel::layout::RequiredChecksRead;
use crate::channel::{ChannelState, Claimed, Command, CommandOutcome, Surface, Undecodable};
use crate::checkpoint::Projected;
use crate::edits::{self, Frontier};
use crate::error::{Error, Result};
use crate::event::{Envelope, Labels};
use crate::executor::{
    CancelMode, CancellationToken, DispatchHandle, DispatchOutcome, DispatchRequest, Executor,
    WorkspaceSpec,
};
use crate::graph::{self, Graph, GraphState, Landing, NodeStatus};
use crate::journal::{self, Journal};
use crate::ledger::{self, LaunchRecord, OwnershipLock, RunPaths};
use crate::plan::{Node, NodeKind};
use crate::projection::{self, RunState};
use crate::rules::ExecutorRules;
use crate::sys;

/// The environment variable naming the node-scope agent graph a node dispatches
/// under when it names none.
pub const NODE_GRAPH_ENV: &str = "ONEPIPELINE_NODE_GRAPH";

/// The node-scope agent graph shipped with this crate.
pub const DEFAULT_NODE_GRAPH: &str = "graphs/node-scope.yaml";

/// The environment variable naming the executor-rules file.
pub const EXECUTOR_RULES_ENV: &str = "ONEPIPELINE_EXECUTOR_RULES";

/// The environment variable naming the command a live-edited node is checked by.
///
/// The middle rung of three: `--node-validator` beats it, it beats the launch
/// config's own `node_validator`, and beneath all three is the shipped default
/// of no validator at all. Read once, at the launch, and the answer is retained
/// in the launch record — so an `adopt` replays what its launch resolved rather
/// than whatever this variable happens to say later.
pub const NODE_VALIDATOR_ENV: &str = "ONEPIPELINE_NODE_VALIDATOR";

/// The environment variable naming the command a whole reply envelope is
/// reviewed by.
///
/// The middle rung of three, exactly as [`NODE_VALIDATOR_ENV`] is for the
/// per-node hook: `--envelope-reviewer` beats it, it beats the launch config's
/// own `envelope_reviewer`, and beneath all three is the shipped default of no
/// reviewer at all. Read once, at the launch, and retained in the launch record.
pub const ENVELOPE_REVIEWER_ENV: &str = "ONEPIPELINE_ENVELOPE_REVIEWER";

/// The environment variable naming the command whose output fingerprints the
/// bar an envelope reviewer judges against.
///
/// The middle rung of three, as [`ENVELOPE_REVIEWER_ENV`] is for the reviewer it
/// keys. Read once, at the launch, and retained in the launch record.
pub const ENVELOPE_REVIEWER_BAR_ENV: &str = "ONEPIPELINE_ENVELOPE_REVIEWER_BAR";

/// The environment variable naming the directory a direct agent node runs in.
pub const PROJECT_DIR_ENV: &str = "ONEPIPELINE_PROJECT_DIR";

/// The verb the retained driver of a detached launch is spelled with.
///
/// Hidden from `--help` and not part of the documented surface: it is how a
/// launcher that is about to exit hands the engine loop to a process that will
/// outlive it. Nothing but this crate's own launcher spells it.
pub const DRIVE_VERB: &str = "drive-run";

/// The environment variable overriding how long a dispatch may record nothing
/// before the loop surfaces a quiet-worker proposal.
pub const STALL_AFTER_ENV: &str = "ONEPIPELINE_STALL_AFTER_SECONDS";

/// How long a dispatch may record nothing before it is reported quiet.
///
/// Comfortably past the first turns this host runs, so an agent thinking is not
/// reported as an agent that stopped.
pub const DEFAULT_STALL_AFTER_SECONDS: u64 = 2_400;

/// The environment variable setting how many times a dispatch that produced
/// nothing is asked again.
pub const BOUNDARY_ATTEMPTS_ENV: &str = "ONEPIPELINE_BOUNDARY_ATTEMPTS";

/// The environment variable setting the first backoff between those attempts.
pub const BOUNDARY_BACKOFF_ENV: &str = "ONEPIPELINE_BOUNDARY_BACKOFF_SECONDS";

/// How many times a dispatch that produced nothing is asked again.
pub const DEFAULT_BOUNDARY_ATTEMPTS: u32 = 3;

/// The first backoff between those attempts, in seconds. It doubles, to a
/// two-minute ceiling.
pub const DEFAULT_BOUNDARY_BACKOFF_SECONDS: u64 = 5;

/// The ceiling that backoff doubles up to.
const BOUNDARY_BACKOFF_CEILING: Duration = Duration::from_secs(120);

/// The environment variable setting how many times a lifecycle node whose
/// publication keeps failing is dispatched.
pub const PUBLICATION_ATTEMPTS_ENV: &str = "ONEPIPELINE_PUBLICATION_ATTEMPTS";

/// How many times a lifecycle node whose publication keeps failing is dispatched.
///
/// The **whole** budget and not the retries beside it: `1` is the behaviour before
/// there was a loop at all — publish once, and settle on whatever that said.
///
/// Three, because each attempt is a node's entire workstream and the failures it
/// answers are ones a worker fixes by changing the tree: a red check usually goes
/// green on the second look at it, and a check that is still red on the third is
/// one a person has to decide about. A larger budget spends whole dispatches
/// reproducing the same refusal, which is the loop this bound exists to stop.
///
/// A [`NonZeroU32`], because a budget of zero is not a smaller budget — it is a
/// node settled having never been dispatched, which is not a state this loop has.
/// The same reason a turn budget is one, and the same place the check belongs:
/// at the boundary the value is read in from, not at the arithmetic downstream.
pub const DEFAULT_PUBLICATION_ATTEMPTS: NonZeroU32 = NonZeroU32::new(3).unwrap();

/// The environment variable setting how many times the merge path behind a push
/// that reached the remote is read before the node settles unverified.
pub const MERGE_PATH_READS_ENV: &str = "ONEPIPELINE_MERGE_PATH_READS";

/// The environment variable setting the first backoff between those reads.
pub const MERGE_PATH_BACKOFF_ENV: &str = "ONEPIPELINE_MERGE_PATH_BACKOFF_SECONDS";

/// How many times the merge path behind a push that reached the remote is read.
///
/// The **whole** budget and not the re-reads beside it: `1` is reading it once
/// and settling on whatever that said, which is the behaviour before there was a
/// re-read at all.
///
/// Three, because what this answers is a host that was briefly unreachable — an
/// API outage, a 503 — and the cost of another go is one call rather than a fresh
/// clone and a fresh gate. It is deliberately not the publication budget beside
/// it: that one spends whole dispatches, so it is small for a different reason.
///
/// A [`NonZeroU32`] for the reason [`DEFAULT_PUBLICATION_ATTEMPTS`] is: a budget
/// of zero is not a smaller budget, it is a node settled having never read the
/// path it is reporting on.
pub const DEFAULT_MERGE_PATH_READS: NonZeroU32 = NonZeroU32::new(3).unwrap();

/// The first backoff between those reads, in seconds. It doubles, to the same
/// two-minute ceiling every backoff in this crate doubles up to.
pub const DEFAULT_MERGE_PATH_BACKOFF_SECONDS: u64 = 5;

/// The environment variable setting how long a cancelled dispatch has to stop
/// itself before it is torn down.
pub const CANCEL_GRACE_ENV: &str = "ONEPIPELINE_CANCEL_GRACE_SECONDS";

/// How long a cancelled dispatch has to stop itself before the teardown reaps
/// it.
///
/// Long enough for a turn that took the redirection to finish the file it is
/// writing and commit it — which is the whole reason for asking rather than
/// killing — and short enough that a supervisor who cancelled a runaway is not
/// still watching it commit.
pub const DEFAULT_CANCEL_GRACE_SECONDS: u64 = 300;

/// What a cancelled dispatch's live turn is asked to do instead.
///
/// Three things, in the order they have to happen: stop taking on work, put what
/// is already done somewhere it survives, and end. A redirection that said only
/// "stop" would lose whatever the turn had not committed, which is the work a
/// cooperative cancel exists to keep.
pub const CANCEL_INPUT: &str = "Stop this task now. Do not start any new work, and do not begin \
     another file, command, or tool call. Commit anything you have not \
     committed yet, then end your turn.";

/// How long the loop keeps taking messages that are already queued, once
/// something has woken it.
///
/// A window, not a rate. Narration and settlement share one channel, so taking a
/// single message per pass made a settlement wait a whole pass for every envelope
/// queued ahead of it; this is how long the loop spends emptying the queue before
/// it decides what the batch means. Nothing about it says how often a pass
/// happens — [`CHANNEL_POLL`] and the paced intervals below say that.
const DRAIN_WINDOW: Duration = Duration::from_millis(25);

/// How long a teardown waits for the next envelope before looking at its
/// deadline again.
///
/// A dispatch that was asked to stop is read until it stops or its grace runs
/// out, and this is the granularity that grace is measured at.
const TEARDOWN_TICK: Duration = Duration::from_millis(25);

/// How long the loop waits before looking at the planner's channel again.
///
/// **Not a pass rate.** A look is two `stat` calls, and a pass runs only when one
/// of them moved, so a converged run costs the host two syscalls a fifth of a
/// second rather than a whole-state reconciliation.
///
/// What the interval bounds is how long an edit another process wrote waits to
/// be read. The contract states that as a second, and a fifth of it leaves the
/// pass it triggers the rest of the budget.
const CHANNEL_POLL: Duration = Duration::from_millis(200);

/// The logs of the channel [`ChannelState::fingerprint`] answers for, whose change ends a
/// wait before its [`CHANNEL_POLL`] does.
const CHANNEL_FILES: [&str; 2] = ["commands.jsonl", "surfaces.jsonl"];

/// The one of them a driver waiting on a decision is woken by. Resolving an item tells the
/// run's surfaces first and then sends the command that releases its step: woken by the
/// first, the driver would queue the same release beside its resolver's.
const DECISION_FILES: [&str; 1] = ["commands.jsonl"];

/// How often another run's ledger is re-read to answer a cross-DAG edge.
///
/// That ledger is written by a process this one does not control, which fixes how
/// **fresh** the answer must be rather than how often to fetch it. Half a second
/// sits inside the second the contract promises a consumer whose upstream settles
/// elsewhere. A graph naming no cross-DAG edge reads nothing at all.
pub(crate) const UPSTREAM_EVERY: Duration = Duration::from_millis(500);

/// The schema version a run result is written as.
///
/// `result.json` is a machine-read artifact this crate writes and **never reads
/// back**, so the number is a statement to its consumers rather than to a reader
/// here.
///
/// `6` is this document: `5` plus a kept branch's [`remote`](NodeResult::remote),
/// what putting it on its identity's origin found to do, on a node settled
/// `preserved` — whose branch and head it names under the two keys every node
/// already carries. `5` was `4` plus the nodes a `retry` superseded, each carrying
/// the replacement that took its place as
/// [`superseded_by`](NodeResult::superseded_by). Those nodes were in no earlier
/// version at all — a supersession takes the node out of the graph and the
/// document was built from the graph — so the number moves for what the document
/// now *holds* as much as for the key it added. `4` was `3` plus every node's
/// [`cause`](NodeResult::cause) and [`head`](NodeResult::head), the two a
/// settlement carries when a dispatch ended for a reason that is not the agent's
/// verdict on its task. `3` was one result per run, carrying no round and every
/// node's [`landing`](NodeResult::landing). `2` and `1` were the per-round
/// `round-NN/result.json` — `1` unversioned and saying only that a node had
/// settled, `2` where a landing was first recorded — and both named a round that
/// continuous execution does not have.
pub const RUN_RESULT_SCHEMA_VERSION: u32 = 6;

/// Read the version, refusing every number this build did not write.
///
/// One number rather than the range the landing's additive bump left, because
/// this shape is not additive over that one: a `2` names a round there is no
/// field for here, and read leniently it would be normalised into a run's result
/// that looks like every other — which is the shape of every defect this version
/// exists to make visible. A number *above* is refused for the reason it always
/// was: the document may state something this build has no field for. A document
/// carrying no key at all is a `1`, refused as the missing field it is. Every
/// refusal names the version found and the one this build reads.
fn readable_run_result_version<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<u32, D::Error> {
    let found = u32::deserialize(reader)?;
    if found != RUN_RESULT_SCHEMA_VERSION {
        return Err(serde::de::Error::custom(format!(
            "run result schema_version {found}, and this build reads \
             {RUN_RESULT_SCHEMA_VERSION}"
        )));
    }
    Ok(found)
}

/// The run's recorded result, rewritten whenever the loop closes out.
///
/// One document per run rather than one per round: there are no rounds, and the
/// frontier the ledger records is the continuous one. `ok` is on the wire but
/// not on the type — it is `state == complete` and nothing else, so storing it
/// would let a result claim a failed run succeeded. It is derived on the way out
/// and re-derived on the way in, which is also what makes a hand-edited result
/// file impossible to disagree with itself. `schema_version` is on the wire and
/// not on the type for the same reason and one more: this crate writes exactly
/// one version, so a result it produces states that one rather than whichever it
/// happened to read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "RunResultWire", from = "RunResultWire")]
pub struct RunResult {
    /// The run.
    pub run_id: String,
    /// How the graph settled.
    pub state: GraphState,
    /// Every node's status, in the order the plan wrote them.
    pub nodes: Vec<NodeResult>,
}

impl RunResult {
    /// True only for `complete`, as the recorded result renders it.
    pub fn ok(&self) -> bool {
        self.state == GraphState::Complete
    }
}

/// The shape a run result is written and read as.
// llmlint: ignore-block[invalid_states_unrepresentable] `ok` and `schema_version` beside
// `state` are the wire's shape, not states this crate can hold. The type is private, its
// only constructor is the `From<RunResult>` below — which computes both — and the `From`
// back drops them, so a file claiming `state: failed, ok: true` is normalised rather than
// believed. Removing `ok` from the wire is a different change: consumers filter on it, so
// it would be its own breaking bump. Raise that with the planner who owns the contract.
// llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type reads a
// run result back: this crate writes the document and every consumer of it is outside this
// repo, so the version rules below have no product path to be driven through. Held by this
// module's golden and version tests, against the same bytes a consumer parses.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunResultWire {
    /// Required, and never defaulted: a document with no key is a `1`, which
    /// named a round this shape has no field for.
    #[serde(deserialize_with = "readable_run_result_version")]
    schema_version: u32,
    run_id: String,
    state: GraphState,
    ok: bool,
    nodes: Vec<NodeResult>,
} // llmlint: ignore-end[changed_behavior_has_e2e]

// llmlint: ignore-end[invalid_states_unrepresentable]

impl From<RunResult> for RunResultWire {
    fn from(result: RunResult) -> Self {
        Self {
            schema_version: RUN_RESULT_SCHEMA_VERSION,
            ok: result.ok(),
            run_id: result.run_id,
            state: result.state,
            nodes: result.nodes,
        }
    }
}

impl From<RunResultWire> for RunResult {
    fn from(wire: RunResultWire) -> Self {
        Self {
            run_id: wire.run_id,
            state: wire.state,
            nodes: wire.nodes,
        }
    }
}

/// One node's settlement, with its own evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeResult {
    /// The node.
    pub id: String,
    /// How it settled.
    pub status: NodeStatus,
    /// The named outcome, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Whether the change this node published reached its base branch.
    ///
    /// The one field on this record that a `done` node's *status* does not
    /// already imply: a change request open for review settles the node exactly
    /// as a merge does, and a reader closing work on the status alone would
    /// close it on a change that reached nobody. Absent where there was no
    /// change of this node's to land — see [`Landing`].
    ///
    /// Omitted when absent rather than written as `null`, so a node with no
    /// change of its own reads as one making no claim — and a consumer branches
    /// on the key's presence instead of on a field that is there for every node
    /// and meaningless for most. This field is what
    /// [`RUN_RESULT_SCHEMA_VERSION`] `2` first recorded, and `3` carried into
    /// the run's own document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    /// What a ready human action asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// What that action unblocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unblocks: Vec<String>,
    /// The ready human references gating a blocked node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    /// The branch a lifecycle node left behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Where a human reads the change it published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_url: Option<String>,
    // llmlint: ignore-block[invalid_states_unrepresentable] all three are the *wire* shape of
    // this document, which builds other than this one parse: `cause` is an open vocabulary
    // the harness below this crate owns and grows, so a newtype validating it here would
    // refuse a classification that layer added and report it as none at all — the value is
    // checked for what this crate does with it, at the boundary it enters, by
    // `is_a_classification`. `head` is the plain string every identifier in this crate is,
    // for the reason `crate::projection`'s `landing_commits` records, and is checked the
    // same way by `vcs::branch_head_in`. The sibling's `Sha` would put that library's type
    // on a document consumers parse without it, and `remote` is a word rather than the
    // sibling's `Preservation` for the same reason: the fold holds it as that closed type,
    // and this is only where it is written out.
    /// Why a dispatch that ended for a reason other than the agent's verdict
    /// ended, in the words its producer classified it with.
    ///
    /// Absent on every settlement that carries no classification, which is most
    /// of them: an agent that failed its own task was classified by nobody.
    /// [`RUN_RESULT_SCHEMA_VERSION`] `4` is what first recorded it, beside
    /// [`head`](Self::head).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The commit the node's branch was left at, when `onevcs` recorded one.
    ///
    /// Beside [`branch`](Self::branch) rather than folded into it, because the
    /// two answer different questions: the branch is where the work is, and this
    /// is what is on it. Absent where nothing recorded a commit — a node that
    /// produced no branch at all, and one whose branch nothing committed to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// What putting a kept branch on its identity's origin found to do —
    /// `pushed`, `already-on-origin` or `no-remote`, in `onevcs`'s own words —
    /// on a node settled `preserved`, beside the [`branch`](Self::branch) it kept
    /// and the [`head`](Self::head) that branch stands at.
    ///
    /// A word rather than the sibling's type, for the reason `head` is not the
    /// sibling's `Sha`. Absent on every other node, and omitted when absent.
    /// This field is what [`RUN_RESULT_SCHEMA_VERSION`] `6` records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id is the plain string
    // every identifier on this record already is — `id` above all — for the reason the
    // block above states of `cause` and `head`: this is the *wire* shape of a document
    // builds other than this one parse. The value is not unchecked either: it is a
    // replacement id the reconciler validated against the live graph — non-blank, and not
    // already taken — before it committed the retry that produced it.
    /// The node that was retried in this one's place, when a `retry` superseded
    /// it.
    ///
    /// The one field on this record that says a node is **not** the run's to act
    /// on — see [`crate::projection::RunState::superseded`] for what it reads as
    /// without one. [`status`](Self::status) is `cancelled` beside it, which is
    /// what happened to the *dispatch*, while this is what happened to the
    /// *node*. Absent on every node nothing superseded, and omitted when absent
    /// so a consumer branches on the key rather than on a field that is there for
    /// every node and meaningless for most. This field is what
    /// [`RUN_RESULT_SCHEMA_VERSION`] `5` records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// How one node settled, as its dispatch reports it.
///
// llmlint: ignore-block[invalid_states_unrepresentable] `outcome`, `branch`, `change_url`,
// `cause`, and `head` are optional strings because they are exactly what goes into the
// journal payload, and the journal is read by builds other than this one. An outcome enum
// here would make a record written by a newer build unreadable by an older one, which is
// the failure the schema-skipping rule elsewhere in this crate exists to prevent. `cause`
// is a string for one more reason: the word is the *harness's*, and a set declared here
// would refuse a classification that layer added and report it as none at all. `status` is
// the part that *is* narrowed, because scheduling depends on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Settlement {
    /// The node.
    pub node: String,
    /// Its terminal status.
    pub status: NodeStatus,
    /// The named outcome, when it had one.
    pub outcome: Option<String>,
    /// Whether the change this node published reached its base branch.
    ///
    /// Narrowed like `status` and unlike the three strings above, because this
    /// one is a claim rather than a label: an unrecognised word here would have
    /// to be read as *some* landing, and both readings are a false report. The
    /// journal writes it as a word and [`Landing::parse`] reads an unknown one
    /// back as no observation at all.
    pub landing: Option<Landing>,
    /// The failure's own words.
    pub detail: Option<String>,
    /// The branch a lifecycle node left behind.
    pub branch: Option<String>,
    /// Where a human reads the change it published.
    pub change_url: Option<String>,
    /// Why a dispatch that ended for a reason other than the agent's verdict
    /// ended, as its producer classified it.
    ///
    /// The producer's own word, carried rather than re-vocabularised here: which
    /// classifications a harness draws is that layer's business, and a mapping in
    /// this one would rename a cause an operator has to look up in the harness's
    /// own documentation. Taken from the death the producer published where it
    /// published one — see [`MemberDeath`] — and read out of the failure's own
    /// sentence where it did not: see [`dispatch_death_cause`].
    pub cause: Option<String>,
    /// The commit the node's branch was left at, when `onevcs` recorded one.
    pub head: Option<String>,
    /// What putting a kept branch on its identity's origin found to do, on a
    /// node settled [`PRESERVED`] and on no other.
    pub remote: Option<onevcs::Preservation>,
    /// The declared steps this attempt finished, for a continuation to skip.
    pub completed_steps: Vec<String>,
    /// The branch a lifecycle node's change request is based on, once its
    /// session resolved one.
    pub base: Option<String>,
    /// The stack a lifecycle node was drafted on, where it had stack parents.
    /// Boxed, because only a stacked node's settlement carries one.
    pub(crate) stack: Option<Box<crate::payload::SettledStack>>,
    /// What a restack of the node did, on the settlement that ends one: the
    /// `node-restacked` the loop records ahead of it.
    pub(crate) restacked: Option<Restacked>,
    /// What a readjusted draft's retarget after its push answered, on the settlement
    /// that ends one: the word its `node-readjusted` records, or why it was not moved.
    pub(crate) readjusted: Option<std::result::Result<crate::payload::RetargetWord, String>>,
    /// The releases a node held for them still awaits, on a `complete-but-held`
    /// settlement and an awaiting-release `complete-but-draft` one, and empty on
    /// every other — which is what keeps `node-settled`'s `awaiting` off them.
    pub(crate) awaiting: Vec<crate::payload::Awaited>,
    /// The export checks that held a sealed node's branch, and empty on every settlement
    /// no check held.
    pub(crate) held_by: Vec<crate::sealed::hold_reason::HeldBy>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What one restack did beyond its publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Restacked {
    /// Whether an agent was dispatched to conclude a conflict — the node's own
    /// merge, or its stack base's.
    pub(crate) agent_dispatched: bool,
}

impl Settlement {
    /// A node that settled without a dispatch.
    pub fn plain(node: &str, status: NodeStatus, outcome: Option<&str>) -> Self {
        Self {
            node: node.to_string(),
            status,
            outcome: outcome.map(str::to_string),
            // A settlement nothing published has nothing to say about landing.
            landing: None,
            detail: None,
            branch: None,
            change_url: None,
            cause: None,
            head: None,
            remote: None,
            completed_steps: Vec::new(),
            base: None,
            stack: None,
            restacked: None,
            readjusted: None,
            awaiting: Vec::new(),
            held_by: Vec::new(),
        }
    }
}

/// What a dispatch thread sends back to the single writer.
pub(crate) enum Message {
    /// One envelope, relayed from wherever the dispatch ran.
    Event(Box<Envelope>),
    /// One envelope the relay has already put in the run's journal — or, for a
    /// member's heartbeat, in its liveness file — before the loop saw it. See
    /// [`journalling_relay`].
    Journalled(Box<Envelope>),
    /// A dispatch that produced nothing is being started again.
    ///
    /// Recorded as another `node-dispatched`, because that is what it is: the
    /// executor is being asked for the node a second time. The attempt number
    /// rides the payload, so a reader can tell a first try from a recovery.
    Redispatched(Box<Redispatch>),
    /// A cancellation reached a dispatch, or ran out of patience with one.
    Cancelling(Box<Cancelling>),
    /// A node's dispatches were handed its branch's conflict with the base and
    /// did not conclude it before its publication budget was spent.
    SessionConflicted(Box<SessionConflict>),
    /// A node's session would not open because its identity admits no more
    /// sessions now: the node is handed back to the queue without a settlement.
    WorkspaceExhausted(Box<WorkspaceRefusal>),
    /// A configured drafting dispatch produced no change request body.
    BodyNotDrafted(Box<UndraftedBody>),
    /// A draft reworked in place starts its worker in a new conversation, and why.
    ConversationFresh(Box<crate::payload::ConversationFresh>),
    /// One acceptance criterion was compared against the branch its node is
    /// settling on.
    CriterionChecked(Box<CriterionChecked>),
    /// A dispatch's identity chain stopped at a candidate that ran and produced
    /// no usable result.
    ChainStopped(Box<ChainStopped>),
    /// The dispatch settled.
    Settled(Box<Settled>),
    /// A `kind: command` node's command ended, ahead of its settlement: the node, and
    /// what `command-exited` records.
    CommandExited(Box<(crate::graph::NodeRef, crate::payload::CommandExited)>),
    /// A guarded node's guard ended and the answer that has to be kept before its verdict
    /// is journalled could not be: the node, and why. Nothing of the verdict follows.
    GuardAnswerUnkept(Box<(String, Error)>),
    /// A guarded node's guard ended: the node, what `guard-evaluated` records, and whether
    /// the node proceeds or its settlement follows this.
    GuardEvaluated(
        Box<(
            crate::graph::NodeRef,
            crate::payload::GuardEvaluated,
            crate::guard::Then,
        )>,
    ),
    /// The pool-maintenance sweep this driver started has maintained every
    /// identity, and this is what it did.
    Maintained(Box<crate::maintenance::PoolsMaintained>),
    /// A file of the planner's channel changed: the wait between passes looks at it now
    /// rather than at the end of its poll. It says nothing of what changed.
    ChannelMoved,
    /// That sweep's retirement pass has finished, which ends the sweep, and
    /// this is what it retired.
    Retired(Box<crate::maintenance::Retirements>),
    /// That sweep's retirement pass has reached an identity, and asks what the run
    /// names now, to leave alone there. Answered on the loop's thread, from the
    /// state it applies every edit to before it answers the edit's envelope.
    Naming(Sender<Vec<crate::maintenance::Named>>),
    /// One receiver's delivery thread's answer: what that receiver's
    /// conversation said of each note the envelope offered it. See
    /// [`NoteDeliveries`].
    NoteAnswered(Box<LaneAnswer>),
    /// A lifecycle dispatch is ready to publish, and waits for a pass to say whether the
    /// driver's claim lease lets it. See [`publication_cleared`].
    PublicationDue(Box<PublicationDue>),
    /// A rework's republication is ready, and waits for the pass that reads its change
    /// request's standing to say whether it is still open. See [`merged_during_rework`].
    ReworkDue(Box<ReworkDue>),
    /// A rework's publication wrote a new title onto its change request.
    ChangeRetitled(Box<crate::payload::ChangeRetitled>),
    /// A dispatch has something to tell the planner that its settlement does not say.
    Raise(Box<Surface>),
    /// A rework's publication left its change request's title unverified.
    TitleUnverified(Box<UnverifiedTitle>),
}

/// A rework's title nothing verified, on its way to the record and the planner:
/// the record's own payload, and the change request a person reads it on.
pub(crate) struct UnverifiedTitle {
    /// What `title-unverified` records.
    pub unverified: crate::payload::TitleUnverified,
    /// Where a person reads the change request it is the title of, as the host
    /// answered it.
    pub change_url: onevcs::Url,
}

/// The non-blocking surface a title nothing verified raises: the node, the
/// title, the change request, and the `retitle` that sets one.
///
/// A report rather than a question: nothing waits on it, and a `retitle` of the
/// node — or a later publication that retitles it — is what clears the title's
/// unverified state on the run's record.
fn title_unverified_surface(title: &UnverifiedTitle) -> Surface {
    let node = &title.unverified.node;
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::TITLE_UNVERIFIED.into(),
        message: format!(
            "node '{node}' was reworked and its change request {url} still carries the title \
             {current:?}, which nothing verified still describes the change: {reason}.\n\
             Read the change and answer with a `retitle` of '{node}' naming a Conventional \
             Commit subject — or one restating this title, if it still says what the change \
             does.",
            url = title.change_url,
            current = title.unverified.title,
            reason = title.unverified.reason,
        ),
        source: crate::channel::source::RECONCILER.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(node.clone()),
        correlation: None,
        declined_ruling: None,
    }
}

/// One publication waiting on a pass to say whether it may start.
pub(crate) struct PublicationDue {
    /// The node publishing, which the lease's watchdog stops holding to its lapse once it
    /// is cleared: a publication under way is finished, not cut off.
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` the loop's `in_flight` map keys by, from the graph-validated node the dispatch was started for.
    pub(crate) node: String,
    pub(crate) answer: Sender<PublicationVerdict>,
}

/// What a pass answers a publication waiting on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicationVerdict {
    /// The project is still this run's: publish.
    Publish,
    /// Another run has taken the project over: keep the work, publish nothing.
    Withhold,
}

/// One rework republication waiting on the next pass's standings read.
pub(crate) struct ReworkDue {
    // llmlint: ignore-block[invalid_states_unrepresentable] the node and the change request
    // are the run's own strings — a graph-validated id and the URL `known_change_url` parsed
    // — and are only compared against the record the read folds.
    pub(crate) node: String,
    pub(crate) change: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    pub(crate) answer: Sender<ReworkVerdict>,
}

/// What the read continuing a rework's trigger answers its republication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReworkVerdict {
    /// The change request is still open: publish onto it.
    Republish,
    /// A person merged it after the rework was dispatched: publish nothing.
    MergedDuringRework,
}

/// Ask the loop whether the change request a rework's replacement is about to republish
/// onto was merged since the rework was dispatched, and wait for its answer.
///
/// The read is the continuation of the rework's own trigger: the pass that receives this
/// reads once for every republication ready in it, readjusts on what that read reports,
/// and answers each. A loop that has gone answers nothing that could refuse, so the
/// republication goes ahead.
pub(crate) fn merged_during_rework(tx: &Sender<Message>, node: &str, change: &str) -> bool {
    let (answer, answered) = mpsc::channel();
    // llmlint: ignore-block[changed_behavior_has_e2e] a send the loop refuses and an answer it
    // drops are each a loop that has already gone, which no journey can arrange while a dispatch
    // is waiting on it — `publication_cleared` beside this says why.
    if tx
        .send(Message::ReworkDue(Box::new(ReworkDue {
            node: node.to_owned(),
            change: change.to_owned(),
            answer,
        })))
        .is_err()
    {
        return false;
    }
    answered.recv().unwrap_or(ReworkVerdict::Republish) == ReworkVerdict::MergedDuringRework
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// Ask the loop whether a lifecycle node may publish now, and wait for its answer.
///
/// The pass that receives this names the publication on the project's fence and, once that
/// has landed, reads the claim: it answers on a read that found the project still this
/// driver's, withholds on one naming another run, and holds the publication to a later
/// read where the read was not answered. A loop that has gone without
/// answering answers nothing that could refuse, so the publication goes ahead as it did
/// before a claim existed.
pub(crate) fn publication_cleared(tx: &Sender<Message>, node: &str) -> bool {
    let (answer, answered) = mpsc::channel();
    // llmlint: ignore-block[changed_behavior_has_e2e] neither failure has an invocation behind
    // it: the loop owns its receiver for as long as any dispatch it started is in flight — it
    // holds a node's settlement until the thread reports it — so a send it refuses and an answer
    // it drops are each a loop that has already gone, which no journey can arrange while a
    // dispatch is waiting on it. What a publication does then is what it did before a claim
    // existed; `continuation::a_driver_taken_over_mid_dispatch_withholds_its_publication_and_hands_over`
    // and `continuation::a_claim_read_finding_no_claim_ends_no_dispatch_and_publishes` drive both
    // answers the loop does give.
    if tx
        .send(Message::PublicationDue(Box::new(PublicationDue {
            node: node.to_owned(),
            answer,
        })))
        .is_err()
    {
        return true;
    }
    let verdict = answered.recv().unwrap_or(PublicationVerdict::Publish);
    // llmlint: ignore-end[changed_behavior_has_e2e]
    if verdict == PublicationVerdict::Withhold {
        eprintln!(
            "onepipeline: node '{node}': its publication is withheld, the project having been \
             taken over"
        );
    }
    verdict == PublicationVerdict::Publish
}

/// Record that another run's claim superseded this driver: the record first, then a
/// non-blocking surface saying what it means, and the board left to that run once what
/// this driver settles is on it.
///
/// Nothing more is started. A dispatch in progress settles unpublished, and a publication
/// already under way finishes.
///
/// `drove` says whether this driver owes the run that took over an acknowledgement: it does
/// wherever it started anything, so that run may be waiting on it — an adoption whose first
/// read found the takeover started nothing, and owes none. A driver that owes one goes on
/// projecting what it settles until it acknowledges; one that does not hands the board over
/// at once, since that run may be writing to it already.
fn supersede(
    paths: &RunPaths,
    journal: &mut Journal,
    writeback: Option<&crate::writeback::Writeback>,
    by: &crate::payload::DriverClaim,
    drove: Drove,
    fenced: bool,
) -> Result<()> {
    if let Some(writeback) = writeback {
        writeback.retire(by);
    }
    crate::sys::ownership_checked();
    let _ = (drove, fenced);
    let message = format!(
        "driver-superseded: run '{}' on host '{}' claimed this project at {}, so this driver \
         dispatches and publishes nothing more; a dispatch in flight settles unpublished with \
         its branch kept, for that run to continue, and once nothing is in progress this \
         driver acknowledges that run's claim",
        by.run, by.host, by.claimed_at
    );
    journal.emit(
        journal::PipelineKind::DriverSuperseded,
        journal::labels(&paths.run, None),
        journal::object(&crate::payload::DriverSuperseded { by: by.clone() })?,
    )?;
    eprintln!("onepipeline: run '{}': {message}", paths.run);
    raise(
        paths,
        journal,
        Surface {
            domain: None,
            id: 0,
            kind: DRIVER_SUPERSEDED.into(),
            message,
            source: crate::channel::source::PROPOSAL.into(),
            blocking: false,
            queued_at: sys::now_millis(),
            abandoned: false,
            asker: None,
            workstream: None,
            correlation: None,
            declined_ruling: None,
        },
    )?;
    Ok(())
}

/// The claim that took a project over from this driver, and whether this driver still owes
/// it the acknowledgement it gives once nothing of its own is in progress.
struct Superseded {
    by: crate::payload::DriverClaim,
    owed: bool,
}

/// Whether a driver has started anything, and so owes a run that takes its project over an
/// acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drove {
    /// It has started something: a launch has, and an adoption once it dispatches.
    Started,
    /// An adoption that has started nothing yet.
    Nothing,
}

/// The kind of the non-blocking surface a superseded driver raises.
pub(crate) const DRIVER_SUPERSEDED: &str = "driver-superseded";

/// A node's settlement, and the thread that is waiting to hear it was recorded.
///
/// The dispatch thread sends this while it still holds every dispatch its node
/// ended — see [`EndedDispatches`] — and lets go of them only once `recorded`
/// has been signalled, which the loop does after `node-settled` is on the
/// journal. Nothing else is asked of the loop: a thread whose loop has gone
/// finds the sender dropped and lets go then.
pub(crate) struct Settled {
    pub settlement: Settlement,
    /// Signalled once the settlement is on the record; dropped unsignalled where
    /// the loop ended before it could be.
    pub recorded: Sender<()>,
}

/// The dispatches of one node that have ended and whose node has not settled.
///
/// A dispatch's handle owns its entry in the run's registry — dropping the
/// handle removes the entry — and the node it ran for settles later, on the
/// loop's thread, once `Message::Settled` has crossed the channel and been
/// journaled. Dropping the handle the moment its stream drained put the
/// registry ahead of the record: between the two, the run said the node was
/// running and no process claimed it, and a reader in that window — `host`,
/// or a `stop` whose `taskkill /T` ends a dispatch before the driver holding
/// it — met a running node with nothing behind it and could prove nothing.
///
/// So every handle a dispatch thread ends is kept here, by the thread that
/// ended it, until the loop says the settlement is written. The entries it keeps
/// are for processes that have exited, which is exactly what the registry's
/// readers already know how to read: a `host` row proves such an entry stale
/// and counts it, and a `stop` finds nothing live behind it. The handle cannot
/// cross to the loop instead — the seam's `DispatchHandle` is not `Send` — so
/// the thread that owns it waits for the loop's word.
pub(crate) struct EndedDispatches(std::cell::RefCell<Vec<Box<dyn DispatchHandle>>>);

impl EndedDispatches {
    /// One per dispatch thread, made before its first dispatch: the holder
    /// belongs to the thread that will end the dispatches, not to any of them.
    pub(crate) fn none() -> Self {
        Self(std::cell::RefCell::new(Vec::new()))
    }

    /// Keep one ended dispatch, and its registry entry, until the node settles.
    pub(crate) fn keep(&self, handle: Box<dyn DispatchHandle>) {
        self.0.borrow_mut().push(handle);
    }
}

/// One acceptance criterion, read against the branch the node settled on.
///
/// Handed over rather than written where it is measured, for [`UndraftedBody`]'s
/// reason.
///
/// It carries no verdict, because it **is** no verdict: the node's settlement is
/// decided by its dispatches and its publication exactly as it was before this
/// check existed, and what a mismatch buys a reader is a finding beside that
/// settlement rather than a different one.
pub(crate) struct CriterionChecked {
    /// The node whose branch was read.
    ///
    /// A [`NodeRef`](crate::graph::NodeRef) and not a `String`, because this
    /// crosses a thread boundary: what arrives at the single writer is a value
    /// nothing here can check any more, so it arrives already being the identity
    /// of a node the graph carries rather than a field with a name in it.
    pub node: crate::graph::NodeRef,
    /// The criterion, and what it said the branch holds.
    pub check: crate::criteria::Checkable,
    /// What reading the branch answered.
    pub answer: crate::criteria::Answer,
}

/// A change request whose body a configured drafting dispatch did not produce.
///
/// The loop owns the pipeline stream and the sequence it is numbered in, so a
/// dispatch thread with something of its own to record hands over *what
/// happened* rather than composing an envelope beside that series — which is
/// what a relayed envelope is, and what a `seq` this side did not issue would
/// make a reader read as loss.
///
/// The fields and not a kind with a payload map beside it: this is the one of
/// this crate's own kinds a dispatch thread emits, and a kind selected
/// independently of the payload it is paired with is a mismatch nothing would
/// catch. The ending travels as the drafting side's own type for the same
/// reason — the wire name and the sentence are read off it here, so an ending
/// this build does not have is not a value this message can carry.
pub(crate) struct UndraftedBody {
    /// The node whose change request opened without one.
    pub node: String,
    /// Which ending it was.
    pub ending: crate::lifecycle::Undrafted,
}

/// One transition of a cancellation, on its way to the planner.
///
/// Sent rather than written, because the thread that cancels a dispatch is not
/// the run's single writer: the loop is, and it is what turns this into a
/// surface the planner reads.
pub(crate) struct Cancelling {
    /// The node whose dispatch it is.
    pub node: String,
    /// Which transition this is.
    pub phase: CancelPhase,
    /// What happened, in the words of whatever answered.
    pub detail: String,
}

/// The two transitions of a cancellation a supervisor has to be able to tell
/// apart.
///
/// The follow-up differs. A turn that stopped when it was asked ended on its own
/// terms and committed what it had; one the deadline reaped stopped wherever it
/// was, and whatever it had not committed is gone. A run that reported only "the
/// node was cancelled" left a supervisor unable to tell which had happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelPhase {
    /// The interrupt was asked for, and this is what the delivery said.
    Interrupted,
    /// The grace period expired and the teardown reaped the dispatch.
    Killed,
}

impl CancelPhase {
    /// The surface kind this transition is raised under.
    fn kind(self) -> &'static str {
        match self {
            Self::Interrupted => "dispatch-interrupted",
            Self::Killed => "dispatch-killed",
        }
    }
}

/// One re-asked dispatch, as the journal records it.
pub(crate) struct Redispatch {
    /// The node being asked again.
    pub node: String,
    /// Which attempt this is, counting from one — so never zero, which is an
    /// attempt nobody made.
    pub attempt: NonZeroU32,
    /// How many the budget allows, which is never zero either: a budget of zero
    /// would settle the node having never dispatched it.
    pub attempts: NonZeroU32,
    /// A bounded reason, as the failing attempt reported it.
    pub reason: String,
    /// The manager's notes the new attempt was composed with: what the attempt
    /// it replaces was shown, carried into the task it recomposes. Empty for an
    /// attempt composed with none, and omitted from the record then.
    pub carried: Vec<crate::note::RecordedNote>,
    /// When the dispatch thread composed this attempt, in epoch milliseconds:
    /// before its conversation was launched, so no turn of that conversation
    /// opened ahead of it. Stamped there rather than where the loop applies the
    /// message, which can be after the attempt's opening turn has started.
    pub composed_at: u64,
}

/// Watch for the presentations a re-asked dispatch's carried notes are owed,
/// from the moment the attempt was composed.
///
/// The composition's own instant and not this loop's: a loop busy with a pass
/// applies the message after the new conversation's opening turn has started,
/// and a watch opened then would read that turn as one from before the note and
/// record the note the attempt was composed with as never shown.
fn watch_carried(presentations: &mut crate::note::Presentations, again: &Redispatch) {
    for note in &again.carried {
        presentations.composed_into_the_task(note.clone(), again.composed_at);
    }
}

/// The `node-dispatched` a re-asked dispatch is recorded as.
///
/// The notes are named on the record only where there is something to name, so
/// a re-dispatch composed with no note reads exactly as it did before the field
/// existed.
fn redispatch_payload(again: &Redispatch) -> serde_json::Map<String, Value> {
    let mut payload = journal::payload(&[
        ("attempt", json!(again.attempt)),
        ("attempts", json!(again.attempts)),
        ("reason", json!(bounded(&again.reason))),
    ]);
    if !again.carried.is_empty() {
        payload.insert(
            crate::note::CARRIED_KEY.to_string(),
            crate::note::payload_of(&again.carried),
        );
    }
    payload
}

/// Everything a dispatch needs, resolved before it leaves the writer's thread.
struct Dispatch {
    node: Node,
    cancel: CancellationToken,
    /// Read off [`crate::timescale::now`], as `last_progress` is, so the stall threshold
    /// is a wait a journey's clock can carry a dispatch past.
    started: Instant,
    /// When this dispatch last recorded anything evidencing progress, for the
    /// quiet-worker watch. Named for progress rather than for activity because
    /// a heartbeat is activity and does not move it: see
    /// [`projection::evidences_progress`].
    last_progress: Instant,
    /// Whether it has already been reported quiet in this quiet stretch. A
    /// worker that wakes up, works, and goes quiet again is reported again; one
    /// that simply stays quiet is not repeated.
    reported_quiet: bool,
    /// Where this dispatch's in-flight turn is addressed, once its stream has
    /// said. `None` until then, which is the same answer as a turn there is no
    /// lever for: a `context` note has nothing to be delivered into.
    control: Option<TurnAddress>,
    /// The manager's notes this dispatch's conversation has been told to present
    /// and has not yet been seen presenting — see [`crate::note::Presentations`].
    /// Dropped with the dispatch, so a conversation that ends first leaves the
    /// presentations it never made unrecorded rather than assumed.
    presentations: crate::note::Presentations,
    /// The subject a lifecycle node's publication lands under, which a `retitle`
    /// of the node moves while the dispatch runs. Unused by every other dispatch.
    subject: crate::lifecycle::Subject,
}

impl Dispatch {
    /// This dispatch as an edit judging the node has to see it.
    fn live(&self) -> edits::LiveDispatch {
        edits::LiveDispatch {
            graph_run: self.control.as_ref().map(|at| at.run().to_string()),
            running_for_seconds: crate::timescale::since(self.started).as_secs(),
        }
    }
}

/// Take the run's ownership lock, or report who holds it.
///
/// Taken by the caller rather than by the loop, because a caller that is about
/// to *claim* the run — in the launch record, or by launching an observer for
/// it — has to lose the race first: writing its own pid there and then failing
/// on the lock would leave the record naming a process that is gone, and every
/// reader afterwards would call the run undriven while the driver that won was
/// still working on it.
pub fn claim(paths: &RunPaths) -> Result<OwnershipLock> {
    OwnershipLock::acquire(paths, ledger::DRIVE_VERB)
}

/// Drive one run's graph to settlement, in this process, under a lock the
/// caller already holds.
///
/// Returns the state the graph settled in, whose exit code the binary carries:
/// 0 for `complete`, 1 for `waiting` or `failed`. The loop returns when the
/// graph is terminal or when nothing can move without something arriving over
/// the channel — a decision point cleared while the loop is still running
/// resumes the subtree it held, without any external driver action.
///
/// `letting_go` is called once, the moment this driver starts letting go of the
/// run and while it still holds it: before the record that says it let go, and
/// before the release. A driver that leaves its claim standing instead — the
/// handover it could not take — is not letting go, and is never told it is. Whatever else this process writes to the run on the
/// driver's behalf stops there, so nothing it writes lands after a reader was
/// told the run is free — over the next holder's claim, or over a record an
/// operator corrected for the adoption they are about to make.
pub fn drive_holding(
    paths: &RunPaths,
    lock: OwnershipLock,
    letting_go: &dyn Fn(),
    on_decision: OnDecision,
) -> Result<Driven> {
    exiting_from(paths, lock, letting_go, |paths, held, answered_from| {
        driving(paths, held, answered_from, None, letting_go, on_decision)
    })
}

/// What a driver does once its run waits on a decision with nothing else able to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDecision {
    /// Let go of the run, settling `awaiting-planner`: an attached launch or adoption, whose
    /// process returns to its caller there, and an explicit trigger driving in-process.
    LetGo,
    /// Wait on the decision, running no pass, and drive on once a reply or an attestation
    /// reaches the run's channel: a retained driver, which nothing waits for to return.
    Wait,
}

/// [`drive_holding`], for an explicit trigger that already made its readjustment's read
/// under the lock: the loop starts from what that read kept rather than reading again.
pub(crate) fn drive_after_readjust(
    paths: &RunPaths,
    lock: OwnershipLock,
    readjuster: crate::readjust::Readjuster,
) -> Result<Driven> {
    exiting_from(paths, lock, &|| {}, |paths, held, answered_from| {
        driving(
            paths,
            held,
            answered_from,
            Some(readjuster),
            &|| {},
            OnDecision::LetGo,
        )
    })
}

/// Run a driver's `body` over the lock, and journal how it ended when it
/// reports an error.
///
/// `body` lets go of the run itself — and writes its own `driver-exited` as it
/// does — by taking the lock out of the slot it is handed. An error it returns
/// with the lock still in that slot is a driver-side error reported while the
/// run is held: it is recorded, and only then is the lock released, so a reader
/// that finds the run free finds the reason with it. A panic unwinds past the
/// record and writes nothing, as a signal does, which is how a crash reads.
///
/// `letting_go` is [`drive_holding`]'s, called here before that record.
fn exiting_from(
    paths: &RunPaths,
    lock: OwnershipLock,
    letting_go: &dyn Fn(),
    body: impl FnOnce(&RunPaths, &mut Option<OwnershipLock>, usize) -> Result<Driven>,
) -> Result<Driven> {
    // Taken before anything is applied, so every outcome line after it is this
    // driver's: nothing else writes one while it holds the lock.
    let answered_from = ChannelState::new(paths).outcomes_mark();
    let mut held = Some(lock);
    let driven = body(paths, &mut held, answered_from);
    if let (Err(error), Some(_)) = (&driven, &held) {
        letting_go();
        record_exit(
            paths,
            crate::payload::ExitSettlementWord::Error,
            Some(error.to_string()),
            answered_from,
            Vec::new(),
        );
    }
    drop(held);
    driven
}

/// Journal this driver's ending: the one `driver-exited` it writes, while it
/// still holds the run.
///
/// A record this process could not write is said on stderr rather than failing
/// the ending it describes: the run is let go of either way, and refusing to let
/// go over a record about letting go would leave it claimed by a process that is
/// ending.
fn record_exit(
    paths: &RunPaths,
    settlement: crate::payload::ExitSettlementWord,
    reason: Option<String>,
    answered_from: usize,
    gave_up_on: Vec<crate::payload::GaveUpOn>,
) {
    // Whatever the store reported since the loop's last pass goes first — the home's status
    // write is the last store call a settled run makes, and nothing follows it but this.
    if let Err(why) = report_store_requests(paths, &mut Journal::open(paths)) {
        eprintln!(
            "onepipeline: run '{}' could not record a plan-store request that went unanswered: {why}",
            paths.run
        );
    }
    // What the run's checks stood at as this driver let go: read off the run's own
    // record, which is what the next driver would resume following from.
    let (checks_running, checks_unfollowed) = crate::checkwatch::ending(paths);
    let exited = crate::payload::DriverExited {
        pid: sys::pid(),
        settlement,
        reason,
        last_answered_command: ChannelState::new(paths).highest_answered_after(answered_from),
        checks_running,
        checks_unfollowed,
        gave_up_on,
    };
    let written = match serde_json::to_value(&exited) {
        Ok(Value::Object(payload)) => Journal::open(paths).emit(
            journal::PipelineKind::DriverExited,
            journal::labels(&paths.run, None),
            payload,
        ),
        _ => Err(Error::Invalid("the driver-exited payload".to_string())),
    };
    if let Err(why) = written {
        eprintln!(
            "onepipeline: run '{}' could not record how its driver ended: {why}",
            paths.run
        );
    }
}

/// [`drive_holding`]'s body, over a lock it takes back out of `held` only to
/// let go of it — so an error returned with the lock still in `held` is one this
/// driver reports while it holds the run.
fn driving(
    paths: &RunPaths,
    held: &mut Option<OwnershipLock>,
    answered_from: usize,
    readjuster: Option<crate::readjust::Readjuster>,
    letting_go: &dyn Fn(),
    on_decision: OnDecision,
) -> Result<Driven> {
    let launch: LaunchRecord = ledger::read_json(&paths.launch())?;
    // llmlint: ignore-block[boundary_inputs_validated] graph-reference syntax and
    // contents are oneagentgraph's validation boundary. Here the ledger boundary
    // validates the launch schema and the one invariant onepipeline owns: a launch must
    // carry the nonempty reference resolved before any workspace existed.
    if launch.node_graph.is_empty() {
        return Err(Error::Invalid(format!(
            "launch record for run '{}' has no resolved node graph",
            paths.run
        )));
    }
    // llmlint: ignore-end[boundary_inputs_validated]
    let mut journal = Journal::open(paths);
    // Folded from the run's checkpoint where there is a usable one, and re-folded
    // the same way after every change this loop records — so what knowing where
    // the run has got to costs is the records written since the last time it was
    // asked, rather than the run's whole history over and over. See
    // [`crate::checkpoint`].
    let mut state = Projected::open(paths);
    report_unreadable_records(paths, &state);
    // A driver's first pass readjusts — a continuing launch's and an adoption's trigger —
    // unless the explicit trigger it is driving for already read.
    match readjuster {
        Some(readjuster) => state.readjust = readjuster,
        None => state.readjust.due = Some(crate::payload::ReadjustTrigger::Continuation),
    }

    // A human step its item resolved and nothing released is queued for this
    // driver's first pass, before the loop starts.
    if let Some(mut gate) = crate::human_items::runtime::Gate::for_launch(paths, &launch) {
        let statuses = state.statuses();
        gate.queue_owed(&ChannelState::of_run(paths, &launch), &state, &statuses);
    }
    // Driven until nothing can move, then the human gate's last pass: a human action the
    // last pass readied is raised before the driver lets go, and a run that settled —
    // rather than one waiting on a person — retires the items holding its work.
    let drive = |journal: &mut Journal, state: &mut Projected| -> Result<GraphState> {
        let outcome = converge(paths, journal, state, &launch)?;
        record_result(paths, state, outcome)?;
        if let Some(mut gate) = crate::human_items::runtime::Gate::for_launch(paths, &launch) {
            let statuses = state.statuses();
            gate.pass(paths, journal, state, &statuses);
            if outcome != GraphState::Waiting {
                gate.run_ended();
            }
        }
        // Test failpoint only, and nothing at all where its variable is unset: a journey
        // holds this driver each time it has converged and before its claims on the queue
        // below, so an edit lands in exactly the window where one used to be applied and
        // its node never dispatched.
        if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_CONVERGED_GATE") {
            eprintln!("onepipeline: {error}");
        }
        Ok(outcome)
    };
    let mut outcome = drive(&mut journal, &mut state)?;
    // The **last** claim on the command queue, after everything this driver owed
    // the run is written. Claimed until the queue is empty, and the result
    // written again whenever a claim moved the graph — this is the run's last
    // word on what became of it. It cannot spin, because the queue's cursor only
    // advances, and the release itself is [`let_go_of_saying`]'s.
    let channel = ChannelState::of_run(paths, &launch);
    // The human items a retained driver waiting on a decision also watches: an item resolved
    // where its resolver could not release the step reaches the item store and not the channel,
    // and is a decision made all the same. One gate for the whole wait, so a release it queued
    // once is never queued again.
    let mut items = (on_decision == OnDecision::Wait)
        .then(|| crate::human_items::runtime::Gate::watching(paths, &launch))
        .flatten();
    let moves = (on_decision == OnDecision::Wait)
        .then(|| crate::filewatch::Watch::on(&paths.channel_dir(), &DECISION_FILES))
        .flatten();
    let (settlement, departure, gave_up_on) = loop {
        // The channel as it stood before the queue is read: a driver that goes on to wait on a
        // decision waits for the channel to move from *this*, so a reply or an attestation
        // arriving after the read below found the queue empty still wakes it.
        let seen = (on_decision == OnDecision::Wait).then(|| channel.fingerprint());
        // Everything the queue is holding, applied and then recorded — the run's
        // last word has to carry an edit applied after it was written.
        let mut moved = false;
        while reconcile_edits(
            paths,
            &mut journal,
            &mut state,
            &channel,
            &launch,
            &mut BTreeMap::new(),
            None,
            &mut fresh_composer(paths),
        )? {
            moved = true;
        }
        // A held sealed branch whose item a cleared person completed is work this driver
        // owes: the item store moved, not the channel, so it is driven again from here.
        if !moved && crate::sealed::release_owed(paths, &state) {
            outcome = drive(&mut journal, &mut state)?;
            continue;
        }
        if moved {
            // Whatever the edit did, this driver drives again before it looks at letting go.
            // One that readied a node — a `retry`, an `add` — is work it still owes, which
            // nothing would dispatch until an adoption. One that ended the run — the
            // attestation of its last human step, a `drop` of its last waiting one — is a run
            // whose decision clearing only a pass reports, and whose home and items only a
            // close-out settles: recording the outcome alone left both undone.
            outcome = drive(&mut journal, &mut state)?;
            continue;
        }
        let settlement = crate::driver::settled(&state, paths);
        // Every cross-run dependency a blocked node is left waiting on that can no longer
        // arrive, named on the driver's last word so a reader learns why without reading
        // the other run. Asked only where something is blocked, so a run with no
        // cross-run dependency reads nothing for it.
        let gave_up_on = if state
            .statuses()
            .values()
            .any(|status| *status == NodeStatus::Blocked)
        {
            crate::crossdag::waits_of(paths, &state).gone
        } else {
            Vec::new()
        };
        // A retained driver waits on the decision rather than letting go: the reply or
        // attestation that makes it moves the channel, and the next turn of this loop applies
        // it and drives on.
        if let Some(seen) =
            seen.filter(|_| settlement == crate::driver::Settlement::AwaitingPlanner)
        {
            // Test failpoint only, and nothing at all where its variable is unset: a journey
            // holds this driver after its read of the queue found nothing and before it waits,
            // so a decision lands in exactly the window a wait begun from a later look missed.
            if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_AWAIT_GATE") {
                eprintln!("onepipeline: {error}");
            }
            // What the item store holds as the wait begins is read now: a release it owes is
            // queued onto the channel, which then reads as moved and is applied by the next turn,
            // and anything recorded after this read wakes the wait. The gate's pass sweeps
            // first, so an expiry that holds now releases its step through that same channel,
            // and the earliest pending expiry moment is what wakes the wait to sweep again.
            if let Some(items) = items.as_mut() {
                let statuses = state.statuses();
                items.pass(paths, &mut journal, &state, &statuses);
                items.mark_read();
                items.queue_owed(&channel, &state, &statuses);
            }
            await_decision(&channel, &seen, items.as_ref(), moves.as_ref());
            continue;
        }
        // Always here: only a let-go takes the lock out, and one that hands it
        // back puts it back.
        let Some(lock) = held.take() else {
            return Err(Error::Invalid(format!(
                "the driver of run '{}' no longer holds it",
                paths.run
            )));
        };
        // And then the run itself, let go of under the handover: the empty check
        // and the release are one section, so an edit accepted after this driver
        // stopped claiming is an edit accepted from a run that is free. Its
        // scratch record and then its `driver-exited` are written inside that
        // section, after the last outcome line and before the release, so
        // `driver-exited` is this driver's last word. What it writes on its own
        // behalf stops first, since the scratch record is what tells a reader
        // the run is let go of.
        let exiting = || {
            letting_go();
            crate::scratch::at_writer_ending(paths, &state);
            say_given_up(paths, &gave_up_on);
            record_exit(
                paths,
                settlement.into(),
                None,
                answered_from,
                gave_up_on.clone(),
            );
            // Test failpoint only, and nothing at all where its variable is
            // unset: a journey holds this driver with its last word written and
            // the run's lock not yet released, to read the run in that window.
            if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_RELEASE_GATE") {
                eprintln!("onepipeline: {error}");
            }
        };
        match let_go_of_saying(paths, lock, exiting) {
            LettingGo::Released => break (settlement, Departure::Released, gave_up_on),
            LettingGo::QueueMoved(back) => *held = Some(back),
            // Nothing was looked at and nothing released, so this driver does not
            // release the run either: it leaves the claim standing over a process
            // that is ending, which the next writer reclaims, rather than opening
            // the window an accepted edit falls into.
            LettingGo::NotHandedOver(claim, why) => {
                eprintln!(
                    "onepipeline: run '{}' is being left claimed rather than released: {why}. \
                     Its next writer reclaims it — `onepipeline adopt {}` — and any edit on \
                     its queue is applied then",
                    paths.run, paths.run
                );
                say_given_up(paths, &gave_up_on);
                record_exit(
                    paths,
                    settlement.into(),
                    None,
                    answered_from,
                    gave_up_on.clone(),
                );
                claim.abandon();
                break (settlement, Departure::LeftClaimed, gave_up_on);
            }
        }
    };
    // The authoritative summary write on the detached path, whose only journal
    // appender is this loop; the attached path's observer relay seals again after
    // its own drain. See [`crate::summary::seal`].
    // llmlint: ignore[changed_behavior_has_e2e] held by
    // `summary::tests::the_seal_leaves_a_document_current_for_the_journal_as_it_stands`,
    // which fails without the seal; no offline closeout leaves a document for this call
    // to repair — `src/driver.rs` says why beside its own call.
    crate::summary::seal(paths);
    Ok(Driven {
        state: outcome,
        settlement,
        departure,
        gave_up_on,
    })
}

/// Say on stderr each cross-run dependency a driver is letting go without, and why —
/// the same account its `driver-exited` carries, for the person reading the driver.
fn say_given_up(paths: &RunPaths, gave_up_on: &[crate::payload::GaveUpOn]) {
    for given_up in gave_up_on {
        let why = crate::crossdag::parse(&given_up.dependency).map_or_else(
            || given_up.dependency.clone(),
            |reference| given_up.cause.said(&reference.run, &reference.node),
        );
        eprintln!(
            "onepipeline: run '{}' stopped waiting on `{}` for node(s) {}: {why}",
            paths.run,
            given_up.dependency,
            given_up
                .consumers
                .iter()
                .map(|node| format!("'{node}'"))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
}

/// How a driver's loop ended: the state the graph settled in, and how the driver
/// left the run.
pub struct Driven {
    /// The state the graph settled in, whose exit code the binary carries.
    pub state: GraphState,
    /// The settlement the driver let go of the run at — the word its
    /// `driver-exited` record carries.
    pub settlement: crate::driver::Settlement,
    /// Whether the driver let go of the run on its way out.
    pub departure: Departure,
    /// Every cross-run dependency it let go without, and why: what its
    /// `driver-exited` names and an attached launch's settlement line carries.
    pub(crate) gave_up_on: Vec<crate::payload::GaveUpOn>,
}

/// How a driver left the run it drove.
///
/// A run-end hook is judged only at a let-go, so the two are kept apart by type
/// rather than by a flag a caller could read the wrong way round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    /// The ownership lock was released: the run is free, and this driver is the
    /// one that judges how it ended.
    Released,
    /// The handover could not be taken, so the lock was left claimed over a
    /// process that is ending. The next writer reclaims the run, and judges it.
    LeftClaimed,
}

/// What a writer that tried to let go of a run found on its way out.
pub(crate) enum LettingGo {
    /// The queue was empty under the handover, and the run is released.
    Released,
    /// The queue moved instead, so the run is **still held** — here it is back.
    QueueMoved(OwnershipLock),
    /// The handover could not be taken, so **nothing was looked at and nothing
    /// released**: the run is still held, and here it is back with the reason.
    ///
    /// The alternative is the race this gate exists to close, so there is no
    /// answer here that releases the run: what a caller does with it is report it
    /// and leave the claim standing, which the next writer reclaims.
    NotHandedOver(OwnershipLock, Error),
}

/// Let go of a run under the handover gate, or hand the lock back because the
/// queue moved.
///
/// **The final empty check and the release are one section.** Reading the queue
/// and then releasing as two is the race this exists to close: a submitter that
/// asked whether anything was driving the run between them is told yes by a
/// process that has already decided there is nothing to apply, and its edit is
/// accepted onto a queue nothing will claim. The window is a preemption rather
/// than a duration, so nothing about how little happens between the two closes
/// it — only holding the gate across both does.
///
/// So a submission is one of two things and never a third: it reached the queue
/// before this read, and this writer applies it before it lets go; or it comes
/// after this release, and the ask it begins with finds the run free.
///
/// Deliberately **not** where an edit is applied: what is under the gate is a
/// file read and a file remove, so a holder is never inside a subprocess or a
/// conversation. A queue that moved sends the caller back to apply it with the
/// gate already dropped.
/// `last` runs inside the section once the queue is found empty and before the
/// release — the one moment a writer knows it is letting go and still holds the run.
pub(crate) fn let_go_of_saying(
    paths: &RunPaths,
    lock: OwnershipLock,
    last: impl FnOnce(),
) -> LettingGo {
    let handover = match ledger::Handover::hold(paths) {
        Ok(handover) => handover,
        Err(why) => return LettingGo::NotHandedOver(lock, why),
    };
    let letting = letting_go_under_the_handover(paths, lock, last);
    drop(handover);
    letting
}

/// The section itself, for a caller already inside the handover — apart from its
/// gate so a test holding the gate can be the other party.
fn letting_go_under_the_handover(
    paths: &RunPaths,
    lock: OwnershipLock,
    last: impl FnOnce(),
) -> LettingGo {
    if ChannelState::new(paths).claimable_commands().is_empty() {
        last();
        lock.release();
        return LettingGo::Released;
    }
    LettingGo::QueueMoved(lock)
}

/// Where a submitter's commands went.
pub(crate) enum Accepted {
    /// Onto the run's durable queue, behind whatever is driving it, under this
    /// id.
    Queued(u64),
    /// Nowhere yet: nothing is driving the run, and here is the run — the caller
    /// is its writer and applies the commands itself.
    NothingIsDriving(OwnershipLock),
}

/// Take a place behind whatever is driving the run, or take the run.
///
/// **The ask and the submission are one section**, under the same gate
/// [`let_go_of_saying`] takes, which is what makes the answer still true when the
/// commands land: an owner cannot let go of the run between this ask and this
/// submission, and one that let go before the ask is one this ask does not find.
///
/// Whether a reconciler is running is asked by *taking the run's lock*, which is
/// the same question and the only answer that cannot be raced.
pub(crate) fn accept(
    paths: &RunPaths,
    channel: &ChannelState,
    offered: &crate::channel::OfferedReply,
) -> Result<Accepted> {
    let handover = ledger::Handover::hold(paths)?;
    let accepted = accepting_under_the_handover(paths, ledger::REPLY_VERB, || {
        channel.submit_offered(offered)
    });
    drop(handover);
    accepted
}

/// Coordinate a submission with driver closeout under the handover gate.
pub(crate) fn accept_as(
    paths: &RunPaths,
    channel: &ChannelState,
    author: crate::channel::Author,
    commands: &[Command],
    verb: &str,
) -> Result<Accepted> {
    // A gate this process could not take refuses the submission rather than
    // making it: nothing reaches the queue, so nothing is reported accepted that
    // no writer is going to see.
    let handover = ledger::Handover::hold(paths)?;
    let accepted = accepting_under_the_handover(paths, verb, || channel.submit(author, commands));
    drop(handover);
    accepted
}

/// Take the run when nothing is driving it, or answer that something is.
///
/// [`accept`]'s own question with nothing to submit: asked under the same gate,
/// by taking the same lock, so a caller writing to a run nothing drives is that
/// run's single writer for as long as it holds what this returns.
pub(crate) fn take_if_undriven(paths: &RunPaths) -> Result<Option<OwnershipLock>> {
    let handover = ledger::Handover::hold(paths)?;
    let taken = match OwnershipLock::acquire(paths, ledger::REPLY_VERB) {
        Ok(lock) => Ok(Some(lock)),
        Err(Error::Locked { .. }) => Ok(None),
        // A lock nobody can be named as holding is still a claim on the run.
        Err(unreadable) if ledger::is_unnamed_claim(&unreadable) => Ok(None),
        Err(other) => Err(other),
    };
    drop(handover);
    taken
}

/// [`ChannelState::record_applying`], for a writer that took the run through
/// [`accept`], under the same handover gate a submission takes.
pub(crate) fn record_applying(
    paths: &RunPaths,
    channel: &ChannelState,
    offered: &crate::channel::OfferedReply,
) -> Result<u64> {
    let handover = ledger::Handover::hold(paths)?;
    let recorded = channel.record_applying(offered);
    drop(handover);
    recorded
}

/// The answer an envelope the run's writer applied itself is given, once each of
/// its commands committed `applied[index]`: `applied`, as a reconciler answers an
/// envelope it applied, each note's result naming the live turn that took it.
pub(crate) fn applied_here(
    id: u64,
    commands: &[Command],
    applied: &[Vec<edits::Operation>],
) -> CommandOutcome {
    let turns: Vec<Option<crate::note::NoteTurn>> = applied
        .iter()
        .map(|operations| turn_of(operations))
        .collect();
    applied_envelope(id, commands, &turns)
}

/// The section itself, for a caller already inside the handover — apart from its
/// gate for the reason [`letting_go_under_the_handover`] is.
fn accepting_under_the_handover(
    paths: &RunPaths,
    verb: &str,
    submit: impl FnOnce() -> Result<u64>,
) -> Result<Accepted> {
    match OwnershipLock::acquire(paths, verb) {
        Ok(lock) => Ok(Accepted::NothingIsDriving(lock)),
        Err(Error::Locked { .. }) => submit().map(Accepted::Queued),
        // A lock nobody can be named as holding is still a claim on the run.
        Err(unreadable) if ledger::is_unnamed_claim(&unreadable) => submit().map(Accepted::Queued),
        Err(other) => Err(other),
    }
}

/// Reconcile whatever a run's command queue is holding, as the run's writer.
///
/// What `reply` runs when the wait for a reconciler ran out and the driver it
/// queued its envelope behind has gone: the same three phases the loop runs, the
/// same durable queue, behind the same cursor — so an envelope some other writer
/// already claimed is not claimed again here and nothing is applied twice. The
/// caller holds the run's ownership lock, which is what makes this process the
/// writer; nothing is in flight, because nothing is driving the run.
/// Answers nothing: **what** the queue held is read off the queue's own answers,
/// which is where the caller's envelope is named and where every other envelope
/// it reconciled is named too.
pub(crate) fn reconcile_queued(paths: &RunPaths) -> Result<()> {
    let launch: LaunchRecord = ledger::read_json(&paths.launch())?;
    let mut journal = Journal::open(paths);
    let mut state = Projected::open(paths);
    let channel = ChannelState::of_run(paths, &launch);
    // What the driver that went claimed and never answered comes first.
    let Recovered {
        envelopes,
        mut evidence,
    } = recover_claimed(paths, &mut journal, &channel)?;
    // And what a withdrawal its driver committed still owes the envelope it took
    // a note of.
    crate::withdrawal::answer_owed(paths)?;
    for envelope in envelopes {
        match evidence.remove(&envelope.id) {
            Some(effect) => {
                answer_recovered(paths, &mut journal, &mut state, &channel, &envelope, effect)?;
            }
            None => {
                reconcile_envelope(
                    paths,
                    &mut journal,
                    &mut state,
                    &channel,
                    &launch,
                    &mut BTreeMap::new(),
                    None,
                    envelope,
                    &mut fresh_composer(paths),
                )?;
            }
        }
    }
    reconcile_edits(
        paths,
        &mut journal,
        &mut state,
        &channel,
        &launch,
        &mut BTreeMap::new(),
        None,
        &mut fresh_composer(paths),
    )?;
    // The queue it reconciled may have settled a node at a landing, and no
    // driver is left to see it.
    crate::supersession::record_landed(paths, &mut journal)?;
    Ok(())
}

/// The reconcile loop: converge the actual frontier toward the desired graph.
fn converge(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    launch: &LaunchRecord,
) -> Result<GraphState> {
    sys::watch_resumption().map_err(Error::Invalid)?;
    // Starting write-back is deliberately best effort. A run launched by an older build
    // may name no project, and a store unavailable after launch cannot become a run
    // failure. The worker never feeds anything it reads back into this loop.
    // llmlint: ignore-block[changed_behavior_has_e2e] `start` fails only where the host
    // refuses this process a thread, which is resource exhaustion no real CLI journey can
    // arrange; the compatibility behaviour there is intentionally the absence of a writer.
    let writeback = crate::writeback::Writeback::start(paths, launch);
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // The landings whose closed issues the store is owed, read off this run's own journal and
    // sessions: entry 132 of `docs/contract-divergences.md`.
    let mut closures = crate::closures::Watch::new();
    // Who the project's store says drives it, read only on an adoption's first pass and once
    // immediately before each publication: never on a timer, and never for a dispatch.
    let mut claims = crate::continuation::ClaimWatch::of_run(
        paths,
        launch,
        crate::boundary::of_run(&crate::boundary::plan_now(state)).scope,
    );
    let claimed_at = sys::now_rfc3339();
    // The claim that took the project over from this driver, once one has: from then on it
    // dispatches and publishes nothing more, and ends once what it had in flight settles.
    let mut superseded_by: Option<Superseded> = None;
    let mut drove = if launch.adoptions == 0 {
        Drove::Started
    } else {
        Drove::Nothing
    };
    let mut publications: Vec<PublicationDue> = Vec::new();
    // The nodes whose publication this driver cleared and which have not settled: a
    // publication under way is finished, so a takeover does not end it.
    let mut publishing: BTreeSet<String> = BTreeSet::new();
    // The nodes whose publication has settled and whose settlement the store does not hold
    // yet: each stays named on the fence until a projection carrying it has landed, so a run
    // taking the project over that finds it gone from the fence finds its settlement, and
    // continues it rather than dispatching it again.
    let mut unlanded = crate::continuation::inherited_publications(paths)?;
    // Rework republications waiting on the standings read that continues their trigger.
    let mut reworks_due: Vec<ReworkDue> = Vec::new();
    let channel = ChannelState::of_run(paths, launch);
    let rules = executor_rules()?;
    let (to_loop, rx): (Sender<Message>, Receiver<Message>) = mpsc::channel();
    // Sweep reports are control messages, not agent envelopes. Send them
    // directly: close-out joins their producer before draining this receiver,
    // which must not race a relay that has yet to forward its last reports.
    let maintenance_tx = to_loop.clone();
    let channel_tx = to_loop.clone();
    // Every dispatch, delivery and probe sends through the relay, which journals a
    // dispatch's envelopes as they arrive rather than when this loop next waits.
    // A driver taking the run over has ended every dispatch the one before it
    // left in flight, so the liveness that driver kept is dropped with them.
    crate::heartbeat::clear(paths);
    let tx = journalling_relay(paths, to_loop)?;
    // Where a note waits for its conversation, so this loop does not: see
    // [`NoteDeliveries`]. What it holds outstanding is shared with every
    // dispatch this loop starts, which is what lets a re-dispatch wait for it.
    let notes_in_flight = DeliveriesInFlight::default();
    let mut deliveries = NoteDeliveries::new(&tx, &notes_in_flight, paths);
    // What answers a queued envelope while a pass runs, rather than at its end:
    // see [`InPass`]. Stopped when this loop returns, however it returns.
    let in_pass = InPass::start(paths, launch)?;
    let _in_pass_stops = InPassStops(std::sync::Arc::clone(&in_pass));
    deliveries.in_pass = Some(std::sync::Arc::clone(&in_pass));
    // What a reply's command waits on: this driver looks as the command queues its envelope
    // rather than at its next poll, which stays underneath. Ended as this loop returns.
    let _channel_moves = {
        let in_pass = std::sync::Arc::clone(&in_pass);
        crate::filewatch::Watch::on(&paths.channel_dir(), &CHANNEL_FILES).and_then(|watch| {
            watch.telling(move || {
                in_pass.look();
                channel_tx.send(Message::ChannelMoved).is_ok()
            })
        })
    };
    // What a driver before this one claimed and never answered, ahead of
    // anything this one claims: held envelopes are judged first on every pass.
    let recovered = recover_claimed(paths, journal, &channel)?;
    crate::withdrawal::answer_owed(paths)?;
    deliveries.behind = recovered.envelopes;
    deliveries.recovered = recovered.evidence;
    let mut in_flight: BTreeMap<String, Dispatch> = BTreeMap::new();
    let stall_after = Duration::from_secs(stall_after_seconds());
    let mut upstreams = crate::crossdag::Observer::of_run(paths, state);
    // What each node's dependencies have released, and what this run has already
    // said about it. It asks `onevcs` on a thread of its own: an automated
    // target's answer is a probe, and a slow one asked inline would stall the
    // loop every other node in the run depends on.
    let mut releases = crate::release::Watch::of_run(paths);
    // Every failing check on a change this run published, raised once, and the
    // checks still running after a publication returned, followed until they settle.
    // Seeded from the run's own record, so an adopting driver raises nothing twice.
    let mut checks = crate::checkwatch::CheckWatch::of_run(paths);
    // What review says on each draft left open, asked on a clock so a view finds it.
    let mut reviews = crate::review_refresh::Refresh::new();
    // What each lifecycle node's identity admits, read before the node comes
    // forward, and the nodes held on that reading. Nothing is seeded from the
    // journal: a workspace hold is decided by a read this driver makes, so a
    // fresh driver reads rather than inherits, and `report_holds` diffs the
    // answer against what the record already says.
    let mut workspaces = crate::pool::Workspaces::new();
    // The human items that concern this run, where its launch enables them: the
    // item each human node gets as it becomes eligible, and the nodes an open
    // block holds from starting.
    let mut human = crate::human_items::runtime::Gate::for_launch(paths, launch);
    // The nodes the launch's read could not ask a private source about, seeded from the
    // record because no driver repeats that read, and re-read on a paced timer until the
    // source answers.
    crate::storeops::attach(&paths.dir);
    let mut sources =
        crate::unanswered::SourceHolds::of_run(&state.holds, &launch.dir, &launch.project)
            .recorded_in(&paths.dir);
    let mut stacking = StackingPlacement::of(&state.graph);
    // The pool-maintenance schedule the launch named, if it named one: what
    // this driver sweeps on an idle pass, paced in memory and decided on disk by
    // the sibling's own stamps. A launch naming none starts nothing, ever.
    let mut maintenance =
        crate::maintenance::Maintenance::of_launch(launch.maintenance_config.clone(), paths);
    // What each landed lineage told `onevcs` it superseded, seeded from the
    // journal so a fresh driver records nothing twice.
    let mut supersessions = crate::supersession::Watch::of_run(paths);
    // What the loop has already said out loud, so each fact is announced once
    // and again only when it becomes true again.
    let mut announced_ready: BTreeSet<String> = BTreeSet::new();
    // Seeded from the journal, not started empty: a decision outlives the
    // driver that reported it, and a fresh loop that did not know what its
    // predecessor was holding would release it without saying so.
    let mut held: BTreeMap<DecisionRef, Decision> = state
        .decisions_pending
        .iter()
        .map(|(reference, pending)| {
            (
                DecisionRef::of_wire(reference),
                Decision {
                    reference: DecisionRef::of_wire(reference),
                    kind: pending.kind.clone(),
                    unblocks: pending.unblocks.clone(),
                },
            )
        })
        .collect();

    // What the loop is holding back, and why. Diffed pass to pass exactly as the
    // decisions above are, so a hold is written when it begins, again when what
    // it is held by changes, and once when it clears — and seeded from the
    // journal for the same reason they are: a hold outlives the driver that
    // reported it, so a fresh one that started empty would restate every span
    // already open and never close one that cleared while nothing was driving.
    let mut holding: BTreeMap<String, Vec<HoldReason>> = state
        .holds
        .iter()
        .filter_map(|(node, reasons)| {
            let read: Option<Vec<HoldReason>> =
                reasons.iter().map(HoldReason::of_payload).collect();
            read.map(|reasons| (node.clone(), reasons))
        })
        .collect();
    // The graph's derived statuses, cached so the fixpoint over every node and
    // edge is paid at most once per change to the folded state rather than once
    // per caller that wants it.
    let mut derived: Option<BTreeMap<String, NodeStatus>> = None;
    // What lifts the hold on a node whose work reached the origin: the question
    // its publication could not get an answer to, asked again.
    let mut unread = crate::vcs::UnreadMergePaths::default();
    let mut read_unread: Option<Instant> = None;
    // When each piece of paced work was last done. `None` is due now, which is
    // what makes the first pass do all of it.
    let mut read_upstreams: Option<Instant> = None;
    // Whether a blocked node waits only on runs that have not ended, as last asked:
    // asked again only once the upstreams were read again or the statuses moved, so
    // a driver kept driving by such a wait asks at the upstream pace and no faster.
    let mut awaiting_upstreams: Option<AwaitedUpstreams> = None;
    // Assigned by every pass before the wait reads it: taking the release watch
    // up is part of what a pass *is*, so there is no "not yet" for it to be in.
    let mut took_up_releases;
    // Whether the board has been told what the run looks like now. Publishing
    // folds the run's whole journal, so it is paid once per change to what the
    // snapshot is made of — the number of times the board can actually be
    // behind — rather than once per pass.
    let mut unpublished = true;
    // Whether the run was live when the last pass looked. What the host keeps for its project
    // is offered as it becomes so: on this driver's first pass, or on the one an edit gave an
    // ended run work again.
    let mut live = false;
    // Whether this driver has made its one bounded attempt at claiming the plan on the store,
    // which it does before it starts any of the work that plan names.
    let mut claimed = false;
    // What the channel looked like when this loop last read it.
    let mut channel_seen = channel.fingerprint();
    // And what every upstream ledger this graph's edges are answered by looked
    // like. Compared rather than re-read: see [`crossdag::Observer::marks`].
    let mut upstream_seen = upstreams.marks(&state.graph);
    let mut upstream_looked = crate::timescale::now();

    loop {
        crate::loopstats::pass();
        // Landing reads from here until the loop waits are this pass's, which the
        // close-out and an attach stream beside it may take up — see
        // `vcs::PASS_READS`.
        crate::vcs::pass_begins();
        // What the claimer applied while the last pass ran, folded before this one
        // decides anything off the state.
        // And a board the claimer's settle moved is owed the move.
        if in_pass.pass_begins(&in_flight, !deliveries.behind.is_empty()) {
            state.refresh(paths);
            derived = None;
            unpublished = true;
        }
        state.readjust.read_this_pass = false;
        // A node that landed since the last pass — a settlement, a `settle`, a
        // relayed `merge-completed` — tells `onevcs` which earlier attempts on
        // other branches it superseded. Nothing it answers moves the run.
        supersessions.pass(paths, journal, state)?;
        // Whether this pass moved the run's own state, which is the one change
        // the wait below cannot be woken by: what a pass settles or applies itself
        // has no dispatch left to report it and writes nothing to the channel, so
        // what it readies is the next pass's to start. Each of the three below
        // reports `true` only for work it *consumed*, which bounds this at one
        // extra pass per change and leaves a converged run running none.
        let mut moved = false;
        // Put back before anything derives from the state: the fold a settlement
        // triggers re-reads the journal, and this is not in it.
        if unread.apply(state) {
            derived = None;
            unpublished = true;
        }
        // What the hook on a live edit is shown is composed from what this loop dispatches
        // from: its release watch — a node it has yet to describe described as its next
        // refresh will — and the attempts it holds to resume.
        let mut compose = |staged: &RunState, node: &Node| -> Result<String> {
            let references = if releases.describes(&node.id) {
                releases.references(node)
            } else {
                let mut fresh = crate::release::Watch::of_run(paths);
                fresh.refresh(paths, staged, std::slice::from_ref(node));
                fresh.references(node)
            };
            let statuses = staged.statuses();
            Ok(crate::composition::Inputs::now(
                paths,
                staged,
                &statuses,
                node,
                references,
                workspaces.pending(&node.id),
                &same_identity,
            )?
            .next_task())
        };
        if reconcile_edits(
            paths,
            journal,
            state,
            &channel,
            launch,
            &mut in_flight,
            Some(&mut deliveries),
            &mut compose,
        )? {
            derived = None;
            unpublished = true;
            moved = true;
            crate::ordering::edits_taken()?;
        }
        // Where a journey holds the pass past its own claim, so the claimer is what
        // takes an envelope queued now.
        crate::review::failpoint("after-claim")?;
        deliveries.publish();
        // A trigger's readjustment owed on this pass — a continuing launch's or an
        // adoption's, before its first dispatch — reads where every draft stands now.
        if let Some(trigger) = state.readjust.due.take() {
            if superseded_by.is_none() && !state.readjust.read_this_pass {
                crate::readjust::run(paths, journal, state, trigger)?;
                derived = None;
                unpublished = true;
            }
        }

        // Another run's ledger is the only thing that can answer a cross-DAG
        // edge, and it is written by a process this one does not control — which
        // is a statement about how **fresh** the answer has to be and not about
        // how often to go and get it. So it is re-read on [`UPSTREAM_EVERY`]
        // rather than on every pass, and a graph naming no cross-DAG edge never
        // reads it at all. This is also where an upstream that moved past what a
        // consumer recorded is noticed.
        let has_upstreams = !crate::crossdag::edges(&state.graph).is_empty();
        if has_upstreams && due(read_upstreams, UPSTREAM_EVERY) {
            let resolved = upstreams.resolve(&state.graph, paths, journal)?;
            // The instant the reads began, so the next one is paced from the same
            // clock reading that counts it early or not.
            read_upstreams = upstreams.resolved_at();
            if resolved != state.cross_dag {
                state.cross_dag = resolved;
                derived = None;
                unpublished = true;
            }
        }

        let statuses = statuses_of(&mut derived, state);
        let was_live = live;
        live = !crate::human_items::delivery::run_has_ended(state, &statuses);
        if let Some(root) = paths.dir.parent().filter(|_| live && !was_live) {
            crate::human_items::delivery::offer_kept(root, &paths.run);
        }
        let readied = announce_ready(paths, journal, &statuses, &mut announced_ready)?;
        // The decision points holding subtrees back, and the nodes they hold.
        // Diffed against the last pass, so each one is reported when it begins
        // holding dependents back and again when it releases them.
        let decisions = decisions_now(state, &statuses, &channel);
        report_decisions(paths, journal, &decisions, &mut held)?;
        let mut paused = paused_by(&decisions);
        // The nodes held for a private source that did not answer, beside the decision
        // points as a release hold is: a node no longer waiting to start is forgotten, what a
        // finished re-read answered is taken up against the graph as it stands — so an edit
        // that gave a node the prerequisite a read found clears it — and the next re-read is
        // started where one is due. None of it asks the store on this thread.
        sources.retain(|node| {
            !in_flight.contains_key(node)
                && statuses.get(node).is_some_and(|status| {
                    matches!(
                        status,
                        NodeStatus::Pending
                            | NodeStatus::Ready
                            | NodeStatus::Blocked
                            | NodeStatus::CompleteDraft
                            | NodeStatus::CompleteHeld
                    )
                })
        });
        if sources.take_up(|node| state.graph.get(node).map(|node| node.deps.clone())) {
            moved = true;
        }
        sources.read_again(|| state.graph.iter().cloned().collect());
        paused.extend(sources.held().keys().cloned());
        if let Some(gate) = human.as_mut() {
            paused.extend(gate.pass(paths, journal, state, &statuses));
        }

        // The releases this pass cares about: every node ready to start, where a
        // `published` hold applies and where a `fast` node's reference block is
        // composed, and every node still running, where an arrival note is
        // delivered.
        //
        // Taken up on this pass either because something about the run changed —
        // a node became ready, a dispatch settled — or because the interval an
        // answer may sit unread for came due. A run with no out-of-repository
        // dependency and nothing landed in a repository that releases pays
        // neither: it asks nothing and takes nothing up, ever.
        let (watching, held_for_release) =
            watch_releases(paths, journal, state, &statuses, &in_flight, &mut releases)?;
        // What the sibling recorded about the releases carrying this run's own
        // landed work. Not part of the wait: a release is reported whether or
        // not anything is waiting on it, because the node whose work it carries
        // has settled and its own follow ended with the session it watched.
        closures.met_landings(releases.relay_releases(
            paths,
            journal,
            state,
            &statuses,
            launch.filters.vcs.as_ref(),
        )?);
        took_up_releases = Some(crate::timescale::now());
        // The checks a returned publication left running: read, relayed and reported,
        // and never a reason to move a node, a dependent or a publication.
        checks.pass(
            paths,
            journal,
            state,
            &statuses,
            launch.filters.vcs.as_ref(),
        )?;
        reviews.pass(paths, state);
        // Every landing the journal relayed, a readjustment found, or a catch-up reads off the
        // run's sessions, handed to the write-back's closure thread: none of it waits here.
        if let Some(writeback) = &writeback {
            closures.pass(paths, state, state.read_through(), writeback);
        }
        // One hold, beside the decision points rather than in place of them: a
        // node a person is holding and a node a release is holding are both nodes
        // this pass does not start, and neither shortens the other's wait. Read
        // twice: as what the pass may not start, and — with the dependency ids
        // each is waiting on — as what to say about why.
        let mut awaiting_release = awaited_by(&releases, &held_for_release);
        paused.extend(held_for_release);
        if adopt_releases(paths, journal, state, &statuses, &mut releases, &in_flight)? {
            derived = None;
            unpublished = true;
            moved = true;
        }

        // A verdict the publication could not read may have become readable.
        let statuses = statuses_of(&mut derived, state);
        let mut watching_merge_paths = unread.watching(state, &statuses);
        if !watching_merge_paths.is_empty() && due(read_unread, unread.every()) {
            read_unread = Some(crate::timescale::now());
            if unread.read_again(&paths.run, state, &watching_merge_paths) {
                derived = None;
                unpublished = true;
                moved = true;
            }
            watching_merge_paths = unread.watching(state, &statuses_of(&mut derived, state));
        }

        // Start what became actionable *before* asking whether the run is over.
        // A ready human action derives as `waiting`, which is a settled status —
        // so a check that ran first would call the graph terminal and leave that
        // settlement unrecorded, with nothing for a later `attest` to validate
        // against.
        let statuses = statuses_of(&mut derived, state);
        // A node this pass readied *after* the release watch looked — a re-read
        // above finding its dependency landed — is watched before it is started,
        // not started on the strength of a watch that never saw it ready: a
        // `published` one is held and asked about here, in this pass, exactly as
        // it would have been had it been ready at the top of it.
        let readied_since = crate::release::watching(state, &statuses, &running(&in_flight))
            .iter()
            .any(|node| !watching.iter().any(|watched| watched.id == node.id));
        if readied_since {
            let (_, held_for_release) =
                watch_releases(paths, journal, state, &statuses, &in_flight, &mut releases)?;
            awaiting_release.extend(awaited_by(&releases, &held_for_release));
            paused.extend(held_for_release);
        }
        // The run claims its whole plan before it starts any of it: every node not yet started
        // is written `queued`, and the store moves each ticket those tasks deliver. Waited on
        // once per driver — a launch's and an adoption's alike — and bounded by the store's
        // command deadline, so a store that fails or stalls reports it and delays nothing more.
        // Every later projection stays on the worker's own thread.
        // An adoption reads the claim on its first pass, before it claims anything itself.
        if superseded_by.is_none() {
            if let Some(by) = claims
                .as_mut()
                .and_then(crate::continuation::ClaimWatch::adoption_read)
                .or_else(|| {
                    writeback
                        .as_ref()
                        .and_then(crate::writeback::Writeback::replacement)
                })
            {
                let owed = drove == Drove::Started && !by.is_released();
                let fenced = !publishing.is_empty() || !unlanded.is_empty();
                supersede(paths, journal, writeback.as_ref(), &by, drove, fenced)?;
                superseded_by = Some(Superseded { by, owed });
            }
        }
        let mut waiting = Vec::new();
        let mut starting = Vec::new();
        for due in publications.drain(..) {
            if superseded_by.is_some() {
                let _ = due.answer.send(PublicationVerdict::Withhold);
            } else {
                starting.push(due);
            }
        }
        // Ownership is checked before any fence effect. The store offers no atomic
        // exclusion: an awake displaced driver stops at its next authorized check.
        unlanded.retain(|node| {
            settlement_unlanded(writeback.as_ref(), node)
                || state
                    .outcomes
                    .get(node)
                    .is_some_and(|outcome| outcome == "origin-unanswered")
        });
        // Exceptional checks belong to the next guarded write on the worker's retained
        // store; an already-due publication read can satisfy one without opening another.
        let before = match claims.as_mut() {
            Some(watch)
                if watch.fence_retry_due()
                    && (!starting.is_empty() || watch.fence_retry_needs_ownership()) =>
            {
                watch.before_publishing()
            }
            Some(_) if !starting.is_empty() => crate::continuation::BeforePublishing::Wait,
            _ => crate::continuation::BeforePublishing::Publish,
        };
        let fenced = before == crate::continuation::BeforePublishing::Publish
            && claims.as_mut().is_none_or(|watch| {
                let mut nodes = publishing.clone();
                nodes.extend(unlanded.iter().cloned());
                nodes.extend(starting.iter().map(|due| due.node.clone()));
                watch.fence_lingering(&nodes)
            });
        if let crate::continuation::BeforePublishing::Superseded(by) = &before {
            let by = by.clone();
            let fenced = !publishing.is_empty() || !unlanded.is_empty();
            supersede(paths, journal, writeback.as_ref(), &by, drove, fenced)?;
            let owed = drove == Drove::Started && !by.is_released();
            superseded_by = Some(Superseded { by, owed });
            for due in starting.drain(..) {
                let _ = due.answer.send(PublicationVerdict::Withhold);
            }
        }
        let publish = fenced && before == crate::continuation::BeforePublishing::Publish;
        for due in starting {
            if publish {
                publishing.insert(due.node.clone());
                let _ = due.answer.send(PublicationVerdict::Publish);
            } else {
                waiting.push(due);
            }
        }
        publications = waiting;
        // Every rework republication ready on this pass is answered by one read, which
        // readjusts first on what it reports.
        if !reworks_due.is_empty() {
            if !state.readjust.read_this_pass {
                crate::readjust::run(
                    paths,
                    journal,
                    state,
                    crate::payload::ReadjustTrigger::Rework,
                )?;
                derived = None;
                unpublished = true;
            }
            for due in reworks_due.drain(..) {
                // Merged anywhere: into the root, or into another node's branch.
                let landed = state
                    .landed_how
                    .values()
                    .any(|landed| landed.change_url == due.change);
                let absorbed_into = state
                    .absorbed
                    .iter()
                    .find(|(node, _)| {
                        crate::readjust::lineage_change(state, node).as_deref()
                            == Some(due.change.as_str())
                    })
                    .map(|(_, into)| into.clone());
                let elsewhere = state.readjust.merged_elsewhere.contains(&due.node);
                let merged = landed || absorbed_into.is_some() || elsewhere;
                if merged {
                    let next = match &absorbed_into {
                        None if elsewhere => "the question raised about that merge says how \
                                              the run goes on with it"
                            .to_owned(),
                        Some(into) => format!(
                            "its work now sits in '{into}''s draft; rework '{into}', or build on it \
                             with an `add` naming what is still to do"
                        ),
                        None => "build on the landed work with an `add` naming what is still to do"
                            .to_owned(),
                    };
                    crate::readjust::notify(
                        paths,
                        journal,
                        crate::readjust::MERGED_DURING_REWORK,
                        &due.node,
                        format!(
                            "node '{node}''s change request {change} was merged while its rework \
                             ran, so the rework published nothing and opened no change request; \
                             its work is kept on its branch, and {next}.",
                            node = due.node,
                            change = due.change
                        ),
                    )?;
                }
                let _ = due.answer.send(if merged {
                    ReworkVerdict::MergedDuringRework
                } else {
                    ReworkVerdict::Republish
                });
            }
        }
        if !claimed {
            claimed = true;
            if let Some(writeback) = writeback.as_ref().filter(|_| superseded_by.is_none()) {
                if let Some(watch) = claims.as_ref() {
                    writeback.hold(&watch.claim(&launch.session, &claimed_at));
                }
                writeback.publish(paths, launch, state, &statuses);
                writeback.wait_for_first_attempt();
                unpublished = false;
            }
        }
        workspaces.begin_pass(|node| in_flight.contains_key(node));
        // A dispatch reads no claim: a driver superseded stops starting them.
        let started_here = if superseded_by.is_some() {
            false
        } else {
            // The in-pass claimer may have applied an envelope naming a node since this
            // pass derived it ready: such a node waits for the loop to fold it.
            let mut admit = |node: &str| in_pass.admit(node);
            // A placement at dispatch, and a restack, read their stack parents' standings
            // first: once a pass, and once for each node however long it is held.
            if !state.readjust.read_this_pass
                && claim_placement_reads(state, &statuses, &in_flight, &paused)
            {
                crate::readjust::run(
                    paths,
                    journal,
                    state,
                    crate::payload::ReadjustTrigger::Placement,
                )?;
                derived = None;
            }
            // A held sealed branch whose item a cleared person completed goes back to
            // the queue, to be exported again under its domain's checks as they stand.
            let statuses = statuses_of(&mut derived, state);
            if crate::sealed::release_held(paths, journal, state, &statuses)? {
                derived = None;
            }
            let statuses = statuses_of(&mut derived, state);
            let started = start_ready(
                paths,
                journal,
                state,
                &statuses,
                &rules,
                launch,
                &tx,
                &mut in_flight,
                &paused,
                &releases,
                &mut workspaces,
                &mut stacking,
                &notes_in_flight,
                &mut admit,
            )?;
            if started {
                derived = None;
            }
            // Restacks open sessions too: the same admission holds both
            // scheduling paths, even when no ordinary dispatch became ready.
            let statuses = statuses_of(&mut derived, state);
            let restacked = start_restacks(
                paths,
                journal,
                state,
                &statuses,
                &rules,
                launch,
                &tx,
                &mut in_flight,
                &paused,
                &releases,
                &mut workspaces,
                &notes_in_flight,
                &mut admit,
            )?;
            let statuses = statuses_of(&mut derived, state);
            let readjusted = start_readjustments(
                paths,
                journal,
                state,
                &statuses,
                &rules,
                launch,
                &tx,
                &mut in_flight,
                &paused,
                &releases,
                &notes_in_flight,
                &mut admit,
            )?;
            started || restacked || readjusted
        };
        if started_here {
            drove = Drove::Started;
            derived = None;
            unpublished = true;
            moved = true;
        }

        // Why every node the loop is not running and has not settled is not
        // running, after the dispatches this pass started: a node the frontier
        // moved past is not held by what held it a moment ago.
        let statuses = statuses_of(&mut derived, state);
        if unpublished {
            if let Some(writeback) = &writeback {
                writeback.publish(paths, launch, state, &statuses);
            }
            unpublished = false;
        }
        report_holds(
            paths,
            journal,
            &holds_now(
                state,
                &statuses,
                &in_flight,
                &decisions,
                &awaiting_release,
                workspaces.held(),
                sources.held(),
            ),
            &mut holding,
        )?;
        // The record first and the surface second, so a reader holding the
        // surface finds the hold it reports already on the record.
        workspaces.surface_waits(paths, journal)?;
        sources.surface_waits(paths, journal)?;

        if let Some(writeback) = &writeback {
            report_unprojected(paths, journal, writeback)?;
            report_closures(paths, journal, writeback)?;
        }
        // Outside the write-back's arm: the loop's own store calls report as well. No journey
        // fails one of those — a live edit's asset read, a held node's re-read — because the
        // loopback board faults writes only, and a read fault there would buy a report that
        // reaches this line by the path every other one does: one sink, filled by the gate
        // `Store::engine` installs on every engine, whichever thread asks. The write-back
        // journeys of `tests/e2e/store_requests.rs` are journalled by this call while their
        // runs are still driven, which is this drain proven.
        report_store_requests(paths, journal)?;

        // The successor reconciles accepted origin effects. An old projection is forbidden
        // after supersession, so it cannot be a prerequisite of acknowledgement.
        if let Some(Superseded { by, owed }) = superseded_by
            .as_mut()
            .filter(|superseded| superseded.owed && in_flight.is_empty())
        {
            *owed = false;
            if let Some(watch) = claims.as_mut() {
                watch.acknowledge(by);
            }
        }
        let leaving = superseded_by.as_ref().map(|superseded| !superseded.owed);
        if in_flight.is_empty()
            && !releases.is_relaying()
            && !closures.is_reading()
            && !checks.is_looking()
            && leaving.unwrap_or_else(|| watching_merge_paths.is_empty() && deliveries.idle())
        {
            // Nothing is running and nothing became ready, so no further
            // message can arrive: the graph is as converged as it will get.
            // A merge path still being asked about is the exception the second
            // clause above carries, because `blocked` is a *settled* status —
            // and a note still with its conversation is the third, because its
            // answer is a message and the envelopes behind it are still owed. So are a
            // read of this run's releases, whose records go before the close-out's, one of
            // its landings, whose closures the close-out waits for, and one of its settled
            // nodes' checks, whose timed-out follows are recorded before the end.
            //
            // A node that is neither settled nor startable is gated by
            // something only an edit or an attestation can clear, and both
            // arrive through the channel — which is the other way this loop is
            // over, and it leaves the same way: not before this driver has taken
            // the queue's last claim.
            //
            // A human action this very pass readied — its last dependency settled inline,
            // without a dispatch — derives as `waiting`, which reads as settled, yet it is
            // recorded, and its decision raised, only by the next pass's start. Closing out
            // first would leave a decision nobody raised and nothing could answer, so that
            // pass runs before the close-out does.
            //
            // A node blocked only by cross-run dependencies whose runs have not ended is
            // the one exception among settled statuses: its upstream can still arrive, and
            // this loop's paced read of it is what starts the node when it does, so the
            // driver keeps driving rather than letting go of a run that is merely early.
            if (superseded_by.is_some()
                || ((graph::is_terminal(&statuses) || !any_node_can_still_move(&statuses))
                    && !awaits_an_upstream(
                        &mut awaiting_upstreams,
                        paths,
                        state,
                        read_upstreams,
                        &statuses,
                    )))
                && (superseded_by.is_some() || !human_action_unrecorded(state, &statuses, &paused))
            {
                // The claimer stands down before the run's last claim, and anything
                // it applied or handed back while this pass ran is folded and judged
                // by another pass rather than left behind the close-out.
                // llmlint: ignore[changed_behavior_has_e2e] the refusal needs an envelope claimed beside the very pass that finds the run converged, a scheduling race no journey can place; what the claimer applies and hands back is driven by the `journal_scaling` claim journeys, and the close-out every run takes passes this arm's other side.
                if !in_pass.stand_down() {
                    continue;
                }
                match close_out_and_drain(
                    paths,
                    journal,
                    state,
                    launch,
                    &writeback,
                    &mut in_flight,
                    &statuses,
                )? {
                    LastClaim::FoundNothing => break,
                    LastClaim::MovedTheRun => {
                        derived = None;
                        unpublished = true;
                        continue;
                    }
                }
            }
        }

        // The idle branch. A pass that dispatched nothing and readied nothing,
        // on a run below its own concurrency ceiling, on a host with a free
        // slot, is capacity nothing else is using — the cheapest time to pay for
        // the pool's upkeep. What starts is one thread, paced in memory; what it
        // does is decided by the slots' own stamps. Asked after the close-out
        // above, so a run that is over starts nothing it would only have to wait
        // for.
        let idle = !moved
            && !readied
            && in_flight.len() < state.graph.concurrency as usize
            && crate::maintenance::host_has_room();
        maintenance.consider(idle, paths, &maintenance_tx);

        // Nothing more to do until something happens — unless this pass is what
        // happened, in which case the next one is due now. The longest this loop
        // may go without a pass is otherwise stated here rather than inside the
        // wait: the two paced reads, and the earliest stall threshold. Each is
        // `Duration::MAX` where this run can never need it — a graph naming no
        // cross-DAG edge, a run with no release business, nothing in flight — so a
        // converged driver waits on the channel alone.
        // Each paired with the span its wait is recorded under, so the name a profile gives a
        // driver's waiting is written beside the deadline it names.
        let next = [
            (
                if has_upstreams {
                    until_due(read_upstreams, UPSTREAM_EVERY)
                } else {
                    Duration::MAX
                },
                "wait:upstream-read",
            ),
            (
                if releases.names_a_release_dependency() || releases.relays_anything(state) {
                    until_due(took_up_releases, releases.take_up_every())
                } else {
                    Duration::MAX
                },
                "wait:release-poll",
            ),
            (next_quiet(&in_flight, stall_after), "wait:stall"),
            // A followed change request's next read, or its timeout.
            (checks.next_due(), "wait:check-follow"),
            // And the next question about the review comments on the drafts left open.
            (reviews.next_due(), "wait:review-refresh"),
            (
                if watching_merge_paths.is_empty() {
                    Duration::MAX
                } else {
                    until_due(read_unread, unread.every())
                },
                "wait:merge-path-read",
            ),
            // A held identity is re-read on a clock as well as on every pass: a
            // session another run closes is not an event this run sees.
            (workspaces.next_read(), "wait:workspace-poll"),
            // And a node held for a source that did not answer, whose answering is
            // not an event this run sees either.
            (sources.next_read(), "wait:source-poll"),
            // The pace at which an idle driver next asks the schedule.
            (maintenance.next_due(), "wait:maintenance-pace"),
            // And when an adoption makes the read of its claim a wait the store asked for put
            // off.
            (
                claims.as_ref().filter(|_| superseded_by.is_none()).map_or(
                    Duration::MAX,
                    crate::continuation::ClaimWatch::until_adoption_read,
                ),
                "wait:claim-read",
            ),
            // And when it next writes the publications under way the store last refused, or
            // reads the claim again before a publication after a read that was not answered,
            // or clears a fence its linger has outlasted.
            (
                claims.as_ref().map_or(
                    Duration::MAX,
                    crate::continuation::ClaimWatch::until_fence_retry,
                ),
                "wait:fence",
            ),
        ];
        // The wait is recorded under the span of what bounds it — the earliest of the paced
        // reads above, or the run's own events where none of them can come due — so a
        // profile says what a driver's waiting was for. `profiling`'s
        // `a_profiled_journeys_waits_are_recorded_under_what_they_waited_on` holds the
        // choice end to end for the waits the time scale shortens; the names of the reads it
        // leaves unscaled — and the run's own events — come out of this same choice, and a
        // profiled journey per name would add a whole driver run apiece to prove a label.
        let (deadline, waiting_on) = if moved {
            (Duration::ZERO, "wait:events")
        } else {
            next.into_iter()
                .filter(|(due, _)| *due != Duration::MAX)
                .min_by_key(|(due, _)| *due)
                .unwrap_or((Duration::MAX, "wait:events"))
        };
        // Scoped, because the two things it reads are things the pass writes:
        // the closure's borrows end with the wait, before the messages it hands
        // back are applied.
        let arrived = {
            // What the loop can be woken by that nothing here writes: a release
            // probe that answered, a projection that failed, and an upstream
            // ledger that grew. Each is read the cheap way — two queues this
            // thread already owns the other end of, and a `stat` — so a wake that
            // finds none of them goes straight back to waiting.
            let mut outside = || {
                if superseded_by.is_none()
                    && writeback
                        .as_ref()
                        .is_some_and(|writer| writer.replacement().is_some())
                {
                    return true;
                }

                if releases.take_up_answers() {
                    return true;
                }
                if closures.take_up_answers() {
                    return true;
                }
                if reviews.take_up_answers() {
                    return true;
                }
                if checks.take_up_answers() {
                    return true;
                }
                // A human item recorded since the last pass may hold or release
                // what this run may start.
                if human
                    .as_ref()
                    .is_some_and(crate::human_items::runtime::Gate::moved)
                {
                    return true;
                }
                if writeback
                    .as_ref()
                    .is_some_and(|writeback| writeback.has_unprojected() || writeback.has_closed())
                {
                    return true;
                }
                if crate::storerequests::held() {
                    return true;
                }
                // A settlement the fence still names has landed, so the fence can let it go.
                if unlanded.iter().any(|node| {
                    !settlement_unlanded(writeback.as_ref(), node)
                        && !state
                            .outcomes
                            .get(node)
                            .is_some_and(|outcome| outcome == "origin-unanswered")
                }) {
                    return true;
                }
                if !has_upstreams || crate::timescale::since(upstream_looked) < UPSTREAM_EVERY {
                    return false;
                }
                upstream_looked = crate::timescale::now();
                let now = upstreams.marks(&state.graph);
                if now == upstream_seen {
                    return false;
                }
                upstream_seen = now;
                true
            };
            // Between passes the claimer stands down: this wait ends on the queue
            // moving, and the pass it starts claims.
            in_pass.waiting(true);
            crate::vcs::pass_waits();
            // What a journey on its own clock reads the schedule this pass chose from.
            if !deadline.is_zero() {
                crate::timescale::scheduled(waiting_on, deadline);
            }
            let waited = crate::spans::within(waiting_on, || {
                wait_for_work(
                    paths,
                    &rx,
                    &channel,
                    &mut channel_seen,
                    deadline,
                    &mut outside,
                )
            });
            in_pass.waiting(false);
            waited?
        };
        // llmlint: ignore-block[changed_behavior_has_e2e] no journey can drive this arm:
        // `wait_for_work` answers `None` only for its receiver's `Disconnected`, and this
        // loop owns a `Sender` for its whole lifetime, so no invocation reaches it. It
        // closes the run out and claims the queue because both exits must, and the
        // reachable one is driven by
        // `driver::an_edit_that_arrives_while_the_driver_is_leaving_is_applied_before_it_lets_go`.
        let Some(arrived) = arrived else {
            match close_out_and_drain(
                paths,
                journal,
                state,
                launch,
                &writeback,
                &mut in_flight,
                &statuses,
            )? {
                LastClaim::FoundNothing => break,
                LastClaim::MovedTheRun => {
                    derived = None;
                    unpublished = true;
                    continue;
                }
            }
        };
        // llmlint: ignore-end[changed_behavior_has_e2e]

        // Everything that had **already arrived**, applied in this one pass:
        // narration and settlement share the channel, so taking one message a
        // pass would make a settlement wait a whole pass for every envelope
        // queued ahead of it.
        //
        // llmlint: ignore-block[changed_behavior_has_e2e] the batch is applied in arrival
        // order, so no journal a journey can read differs by a record; what differs is how
        // long a settlement waits, which is proportional to what a pass costs on the host.
        // Every journey drives this code — it is the only path a message reaches the
        // journal by — and one written to prove the wait passed against both builds.
        let mut opened_a_session = false;
        for message in arrived {
            // llmlint: ignore-end[changed_behavior_has_e2e]
            // What the relay already wrote is applied as it is applied here, and only
            // the write is not made a second time. One it could not write reaches
            // here unwritten, so this loop's own write reports why.
            let journalled = matches!(message, Message::Journalled(_));
            match message {
                Message::Event(envelope) | Message::Journalled(envelope) => {
                    if envelope.kind == oneagentgraph::event::EventKind::MemberSettled {
                        if let Some(node) = envelope.labels.node.as_deref() {
                            crate::ordering::settlement_started(node)?;
                        }
                    }
                    if let Some(node) = envelope.labels.node.clone() {
                        if let Some(dispatch) = in_flight.get_mut(&node) {
                            // Only an envelope evidencing progress moves the stall
                            // clock. A heartbeat says the process is alive, which is
                            // a different question with its own deadline one layer
                            // down — and a stall watch it reset could never fire for
                            // the wedged-but-alive turn it exists to catch.
                            if projection::evidences_progress(&envelope) {
                                dispatch.last_progress = crate::timescale::now();
                                dispatch.reported_quiet = false;
                            }
                            // Addressing is not progress: a turn a heartbeat names
                            // is still the turn a `context` note is delivered into.
                            if let Some(address) = addressed_by(&envelope) {
                                dispatch.control = Some(address);
                            }
                        }
                        // The session this dispatch opened is on its identity's
                        // records from here, so a capacity reading counts it and
                        // the loop's own count of it ends — and the board is told
                        // which branch the node is working on, so a host holding
                        // none of this run's state can pin it there.
                        if crate::vcs::is_session_opened(&envelope.kind) {
                            workspaces.placed(
                                &node,
                                envelope
                                    .payload
                                    .get("worktree")
                                    .and_then(Value::as_str)
                                    .map(std::path::PathBuf::from),
                            );
                            opened_a_session = true;
                        }
                    }
                    let provisioning = envelope.labels.node.clone().zip(
                        crate::provisioning::Failure::of(&envelope).filter(|failure| {
                            !state.provisioning_surfaced.contains(&failure.session)
                        }),
                    );
                    if !journalled {
                        journal.relay(&envelope)?;
                    }
                    if let Some((node, failure)) = provisioning {
                        raise_provisioning_failed(paths, journal, &node, &failure)?;
                        state.refresh(paths);
                    }
                    // A failing check is told to the manager once, whatever it blocks.
                    checks.observe(paths, journal, state, &envelope)?;
                    // A branch a node of this run pushed is a branch every draft
                    // stacked on it may now owe a restack against, and that is
                    // decided from the record — so the record is read again here,
                    // on the push, rather than waiting for the publication that
                    // made it to settle.
                    if envelope.source == crate::event::Source::Vcs
                        && crate::vcs::is_push(&envelope.kind)
                    {
                        state.refresh(paths);
                        derived = None;
                    }
                    // Once the turn itself is in the store: a presentation the
                    // stream shows is recorded after the turn that made it, on
                    // the member the notes were addressed to.
                    if let Some(node) = envelope.labels.node.clone() {
                        if let Some(dispatch) = in_flight.get_mut(&node) {
                            let addressed = dispatch.control.as_ref().is_some_and(|address| {
                                member_of(&envelope) == Some(address.member())
                            });
                            if addressed {
                                deliveries.witnessed(&node, &envelope);
                                for shown in dispatch.presentations.observe(&envelope) {
                                    journal.emit(
                                        journal::PipelineKind::NoteShown,
                                        journal::labels(&paths.run, Some(&node)),
                                        shown.payload(),
                                    )?;
                                }
                            }
                        }
                    }
                }
                // A dispatch asked again is a dispatch started again, and it reaches
                // the run's own record as one rather than only a log.
                Message::Redispatched(again) => {
                    // The notes the new attempt's task carries are presented by
                    // its opening worker turn and by every supervisor turn after,
                    // and the stream says when each happens.
                    // llmlint: ignore-block[changed_behavior_has_e2e] what this closes is an ordering of two threads'
                    // scheduling, which no CLI journey can force. `tests/note`'s
                    // `a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node` drives this
                    // path end to end through the binary, and failed through it under CPU contention
                    // before this change;
                    // `a_note_carried_into_a_redispatch_is_shown_by_turns_that_opened_before_the_loop_applied_it`
                    // forces the late application by construction.
                    if let Some(dispatch) = in_flight.get_mut(&again.node) {
                        watch_carried(&mut dispatch.presentations, &again);
                    }
                    // llmlint: ignore-end[changed_behavior_has_e2e]
                    journal.emit(
                        journal::PipelineKind::NodeDispatched,
                        journal::labels(&paths.run, Some(&again.node)),
                        redispatch_payload(&again),
                    )?;
                }
                // A cancellation that reached a live turn, and one that ran out of
                // patience and reaped it. Surfaced rather than only journalled
                // because a planner reading its own updates is who decides what to
                // do next, and what to do next is not the same for the two.
                Message::Cancelling(step) => raise(paths, journal, cancelling_surface(&step))?,
                // A decision rather than a report, so it is raised blocking and
                // the subtree below the node waits on the person answering it.
                Message::SessionConflicted(conflict) => {
                    let surface = session_conflict_surface(&conflict);
                    // Recorded before it is raised, so no edit can commit
                    // between the question being askable and the run knowing
                    // which edit answers it.
                    if let Some(correlation) = &surface.correlation {
                        let kind = crate::findings::FindingKind::SessionConflict;
                        crate::findings::requests(
                            paths,
                            correlation,
                            kind.asks_for(),
                            conflict.node.as_str(),
                        )?;
                    }
                    raise(paths, journal, surface)?
                }
                // The node comes out of flight **without a settlement**: nothing
                // about it was refused, only the host's room for it, so it goes
                // back to the queue on the record and is held under `workspace`
                // until the paced re-read finds the identity admitting it.
                Message::WorkspaceExhausted(refusal) => {
                    let WorkspaceRefusal {
                        node,
                        because,
                        resume,
                    } = *refusal;
                    let node = node.as_str().to_owned();
                    in_flight.remove(&node);
                    // A re-dispatch keeps its pin through the queue, and the
                    // record says so: the branch the wait is against, and the
                    // attempt the refusal interrupted. A first attempt has none.
                    journal.emit(
                        journal::PipelineKind::NodeRequeued,
                        journal::labels(&paths.run, Some(&node)),
                        crate::pool::requeue_payload(
                            &because,
                            resume
                                .as_deref()
                                .map(|continuation| (continuation.branch(), continuation.attempt)),
                        ),
                    )?;
                    // The reading the hold carries is the identity's now, read
                    // after the refusal, with the request the open was refused
                    // — the continuation's where there is one, since that is
                    // the branch the resume opens on. A read that fails holds
                    // nothing, and the node is simply queued again, still
                    // resuming where it stood.
                    // llmlint: ignore-block[changed_behavior_has_e2e] the `Err` arm is
                    // unreachable from any interface: the read and the open resolve
                    // the identity through one path, so a read that fails after an
                    // open the same identity just answered is an identity that
                    // changed underneath between the two calls. The `Ok` arm is
                    // driven by `lifecycle.rs`'s exhausted-refusal journeys.
                    let request = match &resume {
                        Some(continuation) => crate::vcs::request_for(&continuation.node),
                        None => state.graph.get(&node).and_then(crate::vcs::request_for),
                    };
                    let hold = request
                        .and_then(|request| match crate::vcs::workspace_capacity(&request) {
                            Ok(capacity) => Some(capacity),
                            // The refusal is said rather than dropped: the node is
                            // queued again either way, but a hold that is absent
                            // because nothing could be read is not one that is
                            // absent because the identity had room.
                            Err(why) => {
                                eprintln!(
                                    "onepipeline: cannot read what the '{}' workspace admits \
                                     after its refusal of '{node}', so the node is queued again \
                                     with no reading held: {why}",
                                    request.repo
                                );
                                None
                            }
                        })
                        .map(|capacity| crate::pool::Reading::of(&capacity));
                    workspaces.refused(&node, hold, resume);
                    // llmlint: ignore-end[changed_behavior_has_e2e]
                    state.refresh(paths);
                    derived = None;
                    unpublished = true;
                }
                // Emitted rather than relayed: it is this crate's own kind, so it
                // belongs in this crate's own stream, numbered by the writer that
                // owns it.
                Message::ConversationFresh(fresh) => journal.emit(
                    journal::PipelineKind::ConversationFresh,
                    journal::labels(&paths.run, Some(&fresh.node)),
                    payload_of(&*fresh)?,
                )?,
                Message::BodyNotDrafted(undrafted) => journal.emit(
                    journal::PipelineKind::BodyNotDrafted,
                    journal::labels(&paths.run, Some(&undrafted.node)),
                    journal::payload(&[
                        ("ending", json!(undrafted.ending.ending())),
                        ("detail", json!(undrafted.ending.why())),
                    ]),
                )?,
                Message::CriterionChecked(checked) => {
                    journal.emit(
                        journal::PipelineKind::CriterionChecked,
                        journal::labels(&paths.run, Some(checked.node.as_str())),
                        criterion_payload(&checked),
                    )?;
                    // A mismatch is reported *beside* the settlement and never
                    // as part of it: the node settles on its dispatches and its
                    // publication exactly as it would have, and a manager reads
                    // this and decides. A match and an unread answer are on the
                    // run's record above and raise nothing — a tier that
                    // surfaced every comparison it made is one a reader learns
                    // to skim.
                    if let crate::criteria::Answer::Mismatch { holds } = &checked.answer {
                        raise(paths, journal, criterion_finding(&checked, holds))?;
                    }
                }
                // A decision a supervisor should see rather than a side effect of a
                // classifier that could not name a cause. Raised beside whatever the
                // dispatch goes on to settle as, and changing none of it.
                Message::ChainStopped(stopped) => {
                    raise(paths, journal, chain_stopped_finding(&stopped))?;
                    if let Some(gate) = human.as_ref() {
                        gate.chain_exhausted(&launch.dir, &stopped);
                    }
                }
                Message::Maintained(swept) => maintenance.record(paths, journal, &swept)?,
                // Its look is the claim every pass makes.
                Message::ChannelMoved => {}
                Message::Retired(retirements) => {
                    maintenance.retired(paths, journal, &retirements)?;
                }
                // A pass that has stopped waiting has nobody to answer.
                Message::Naming(answer) => {
                    let _ =
                        answer.send(crate::maintenance::live_branches(state, &state.statuses()));
                }
                // A receiver's conversation answered, so its notes are journalled
                // now — what they record is what an inline delivery would have —
                // its node stops holding anything, and the envelope is answered
                // once its last receiver has. What was held behind it is judged
                // on the next pass.
                Message::NoteAnswered(answer) => {
                    // llmlint: ignore-block[changed_behavior_has_e2e] what this closes is an ordering of two threads'
                    // scheduling, which no CLI journey can force. `tests/note`'s
                    // `a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node` drives this
                    // path end to end through the binary, and failed through it under CPU contention
                    // before this change;
                    // `a_delivery_stops_being_outstanding_once_recorded_or_abandoned` forces both
                    // endings of the hold by construction.
                    if deliveries.record_lane(paths, journal, state, &mut in_flight, *answer)? {
                        derived = None;
                        unpublished = true;
                    }
                    // llmlint: ignore-end[changed_behavior_has_e2e]
                    // Test failpoint only, and nothing at all where its variable is
                    // unset: a journey holds the first answered lane here, its
                    // records journalled and the sidecar not yet rewritten, to read
                    // the run in that window.
                    static NOTE_RECORDED_GATE_MET: std::sync::atomic::AtomicBool =
                        std::sync::atomic::AtomicBool::new(false);
                    if !NOTE_RECORDED_GATE_MET.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        if let Err(error) =
                            crate::ordering::meet("ONEPIPELINE_TEST_NOTE_RECORDED_GATE")
                        {
                            eprintln!("onepipeline: {error}");
                        }
                    }
                    deliveries.publish();
                }
                // Before the node's settlement, which the dispatch thread sends
                // after these: the title the settlement's publication left is on the
                // record when the settlement is.
                Message::ChangeRetitled(retitled) => {
                    journal.emit(
                        journal::PipelineKind::ChangeRetitled,
                        journal::labels(&paths.run, Some(&retitled.node)),
                        payload_of(&*retitled)?,
                    )?;
                    state.refresh(paths);
                    derived = None;
                    unpublished = true;
                }
                Message::TitleUnverified(title) => {
                    journal.emit(
                        journal::PipelineKind::TitleUnverified,
                        journal::labels(&paths.run, Some(&title.unverified.node)),
                        payload_of(&title.unverified)?,
                    )?;
                    raise(paths, journal, title_unverified_surface(&title))?;
                    state.refresh(paths);
                }
                // Answered by the next pass's claim check, which this arrival is what wakes.
                Message::PublicationDue(due) => publications.push(*due),
                Message::ReworkDue(due) => reworks_due.push(*due),
                Message::Raise(surface) => raise(paths, journal, *surface)?,
                Message::CommandExited(exited) => {
                    let (node, exited) = *exited;
                    journal.emit(
                        journal::PipelineKind::CommandExited,
                        journal::labels(&paths.run, Some(node.as_str())),
                        payload_of(&exited)?,
                    )?;
                }
                // Journalled before whatever the verdict leads to: a node that proceeds comes
                // out of flight to be started as an unguarded node would on the next pass, and
                // one the verdict settles is settled by the `Settled` that follows this.
                // A verdict whose answer could not be kept is not journalled: the driver stops
                // on the error, the node's guard stays started and unevaluated, and `adopt`
                // runs it again once the run's directory takes the answer.
                Message::GuardAnswerUnkept(unkept) => {
                    let (node, error) = *unkept;
                    return Err(Error::Invalid(format!(
                        "node '{node}': its guard's answer could not be kept, so its verdict was \
                         not journalled and this driver stops; `onepipeline adopt {}` runs the \
                         guard again once the run's directory takes it: {error}",
                        paths.run
                    )));
                }
                Message::GuardEvaluated(evaluated) => {
                    let (node, evaluated, then) = *evaluated;
                    journal.emit(
                        journal::PipelineKind::GuardEvaluated,
                        journal::labels(&paths.run, Some(node.as_str())),
                        payload_of(&evaluated)?,
                    )?;
                    // Where a journey stops the driver between a verdict and what it leads to.
                    crate::review::failpoint("after-guard-evaluated")?;
                    if then == crate::guard::Then::Proceeds {
                        in_flight.remove(node.as_str());
                        state.refresh(paths);
                        derived = None;
                        unpublished = true;
                    }
                }
                Message::Settled(settled) => {
                    let settlement = &settled.settlement;
                    in_flight.remove(&settlement.node);
                    if publishing.remove(&settlement.node) {
                        unlanded.insert(settlement.node.clone());
                    }
                    // A restack says what it did ahead of the node's ordinary
                    // settlement, which follows it as any settlement does.
                    let readjusting = state.readjust.plans.remove(&settlement.node);
                    // A readjustment's restack is recorded as the readjustment it is.
                    let restacked = settlement.restacked.filter(|_| readjusting.is_none());
                    if let Some(plan) = readjusting {
                        // A readjustment says what it did ahead of the settlement: only once
                        // its push and its retarget both answered, so a draft whose change
                        // request was not moved stays owed one.
                        let word = match &settlement.readjusted {
                            Some(Ok(word)) => Some(*word),
                            None => Some(crate::payload::RetargetWord::None),
                            Some(Err(_)) => None,
                        };
                        if let (NodeStatus::Done, Some(word)) = (settlement.status, word) {
                            journal.emit(
                                journal::PipelineKind::NodeReadjusted,
                                journal::labels(&paths.run, Some(&settlement.node)),
                                payload_of(&crate::payload::NodeReadjusted {
                                    node: settlement.node.clone(),
                                    from: plan.from,
                                    to: plan.to,
                                    cause: plan.cause,
                                    head: settlement
                                        .head
                                        .clone()
                                        .or_else(|| state.heads.get(&settlement.node).cloned())
                                        .unwrap_or_default(),
                                    agent_dispatched: settlement
                                        .restacked
                                        .is_some_and(|restacked| restacked.agent_dispatched),
                                    retarget: word,
                                    content: crate::payload::ReadjustContent::Merged,
                                })?,
                            )?;
                        }
                    }
                    // llmlint: ignore[names_match_behavior] `node-restacked` and its `outcome` are the plan's agreed record (entry 121): it ends every restack, a failed one included, and `outcome` says which; renaming it is a contract change, not this site's, and `a_restack_whose_worker_fails_its_merge_settles_the_draft_failed` holds the failed case.
                    if let Some(restacked) = restacked {
                        journal.emit(
                            journal::PipelineKind::NodeRestacked,
                            journal::labels(&paths.run, Some(&settlement.node)),
                            payload_of(&crate::payload::NodeRestacked {
                                node: settlement.node.clone(),
                                head: settlement
                                    .head
                                    .clone()
                                    .or_else(|| state.heads.get(&settlement.node).cloned())
                                    .unwrap_or_default(),
                                agent_dispatched: restacked.agent_dispatched,
                                outcome: settlement
                                    .outcome
                                    .clone()
                                    .unwrap_or_else(|| settlement.status.as_str().to_owned()),
                            })?,
                        )?;
                    }
                    settle(paths, journal, state, settlement)?;
                    // Its members heartbeat no more: their liveness goes with the
                    // dispatch.
                    crate::heartbeat::settled(paths, &settlement.node);
                    // Only now may the dispatch thread let go of the registry
                    // entries its node's dispatches held: the settlement is on
                    // the record, so no reader finds a running node no process
                    // claims. A thread that stopped waiting is not an error.
                    let _ = settled.recorded.send(());
                    state.refresh(paths);
                    // A node that settled may have readied its dependents, and a
                    // node that is ready again — a requeue, a retry — is announced
                    // again. `announce_ready` retains against the frontier at the
                    // top of the next pass, which is that same fact asked once
                    // rather than once per settlement in a batch.
                    derived = None;
                    unpublished = true;
                }
            }
        }

        // A session opened is a change to what the board says: its node's dispatch, which
        // the next pass projects.
        if opened_a_session {
            state.refresh(paths);
            derived = None;
            unpublished = true;
        }
        // A dispatch that has recorded nothing for long enough is reported, and
        // the wait above ends when the earliest of those thresholds comes due —
        // so this is asked when it can have an answer rather than forty times a
        // second when it cannot.
        watch_for_quiet(paths, journal, stall_after, &mut in_flight)?;
    }

    // The close-out projected every settlement this run made, or spent its window trying:
    // the fence lets go of each that has landed since the last pass, and goes on naming one
    // that has not — a run that took the project over without it would dispatch it again.
    if !unlanded.is_empty() {
        unlanded.retain(|node| {
            settlement_unlanded(writeback.as_ref(), node)
                || state
                    .outcomes
                    .get(node)
                    .is_some_and(|outcome| outcome == "origin-unanswered")
        });
        if let Some(watch) = claims.as_mut() {
            let mut nodes = publishing.clone();
            nodes.extend(unlanded.iter().cloned());
            watch.fence(&nodes);
        }
    }
    if let Some(watch) = claims.as_mut() {
        watch.clear_lingering();
    }
    // A landing the last pass settled is told to `onevcs` before the driver
    // lets go, since no pass follows it.
    supersessions.pass(paths, journal, state)?;
    // A sweep still running is stopped at its next identity boundary and the
    // identity in progress waited for: its commands are bounded by their
    // identities' own timeouts, a driver that left one behind would leave a slot
    // claimed by a process that had gone, and one that waited for every
    // remaining identity would hold the run's result behind all of them.
    maintenance.close(paths, journal, &rx)?;

    Ok(graph::state_of(&statuses_of(&mut derived, state)))
}

/// Whether `node`'s settlement has yet to reach the store: until a projection carrying it has
/// landed. A run with no write-back projects nothing, so has nothing to wait on.
fn settlement_unlanded(writeback: Option<&crate::writeback::Writeback>, node: &str) -> bool {
    writeback.is_some_and(|writeback| !writeback.has_landed_settlement(node))
}

/// What a close-out's last claim on the command queue found, and so what the
/// loop does next.
enum LastClaim {
    FoundNothing,
    MovedTheRun,
}

/// Close the run out and take the command queue's **last claim**.
///
/// The holder of the run's ownership lock is the only party that can apply a
/// queued edit, so the moment this driver stops claiming is the moment an
/// accepted edit stops being applied by anybody. That moment used to be the
/// middle of the pass the loop breaks out of, with the whole close-out still to
/// run behind it — and the verbs lost there are the ones that window selects
/// for, since `retry`, `requeue` and settling a wrong record are reached for on
/// a run that is not progressing.
///
/// [`LastClaim::MovedTheRun`] sends the loop round again rather than settling:
/// a `retry` this driver applied is a node this driver dispatches. It cannot
/// spin, because [`ChannelState::claim_commands`] advances its cursor as it
/// claims.
///
/// The close-out itself is what the loop used to do after breaking, unchanged
/// and in the same order. `final_statuses` is the caller's, which has just
/// derived it, and is every node's status as the teardown leaves it — not the
/// same as every node being settled.
fn close_out_and_drain(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    launch: &LaunchRecord,
    writeback: &Option<crate::writeback::Writeback>,
    in_flight: &mut BTreeMap<String, Dispatch>,
    final_statuses: &BTreeMap<String, NodeStatus>,
) -> Result<LastClaim> {
    // llmlint: ignore-block[changed_behavior_has_e2e] the real-store journey drives the
    // terminal projection failing and the surface reaching the planner before the run
    // settles. What it cannot drive is a projection *slow* enough to outlast this bounded
    // window without failing: that needs the real sibling suspended mid-command, which is
    // host-level process control rather than an input either CLI exposes, and the window
    // itself is the best-effort boundary the contract already fixes — a store that has not
    // answered has said nothing to report.
    crate::loopstats::flush(paths)?;
    if let Some(writeback) = writeback {
        // A node that never started is released at closeout, so another reader may take up
        // what this run claimed and did not begin. A driver that goes on driving after an
        // edit found here publishes it `queued` again on its next pass.
        writeback.close_out(paths, launch, state, final_statuses);
        // A store slower than the closeout's window leaves the claim standing while the
        // closeout is still being attempted; the run releases it itself rather than
        // refusing the next host's launch over a run that is over. A closeout the store
        // answered — landed, refused or failed — is not asked about again here.
        if !writeback.is_retired() && writeback.still_landing() {
            if let Some(by) = crate::continuation::release_left_standing(
                paths,
                launch,
                &crate::boundary::of_run(&crate::boundary::plan_now(state)).scope,
            ) {
                supersede(paths, journal, Some(writeback), &by, Drove::Started, false)?;
            }
        }
        if let Some(by) = writeback.unreported_replacement() {
            supersede(paths, journal, Some(writeback), &by, Drove::Started, false)?;
        }
        // The last thing this loop does, and the reason it is here rather than
        // only at the top: a run whose *terminal* projection failed is exactly
        // the run that settles and is read as the record of what happened, so
        // the failure has to reach the planner before this driver stops.
        report_unprojected(paths, journal, writeback)?;
        // And the closures the close-out's window saw finish: one still being asked about has
        // no record, so the next adoption asks it again.
        report_closures(paths, journal, writeback)?;
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    report_store_requests(paths, journal)?;

    static CLOSEOUT_GATE_MET: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if !CLOSEOUT_GATE_MET.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::ordering::meet("ONEPIPELINE_TEST_CLOSEOUT_GATE")?;
    }

    // The queue last, because the close-out is where the window is widest: a
    // bounded wait on a store is time an edit can arrive in. The channel is a
    // handle on the run's own paths, so this is the queue the loop has been
    // claiming from all along.
    if !reconcile_edits(
        paths,
        journal,
        state,
        &ChannelState::of_run(paths, launch),
        launch,
        in_flight,
        None,
        &mut fresh_composer(paths),
    )? {
        return Ok(LastClaim::FoundNothing);
    }
    if let Some(writeback) = writeback {
        // llmlint: ignore-block[changed_behavior_has_e2e] what this restores is the
        // *interval* between retries of a failing projection, which the close-out
        // suspends so a terminal snapshot is not left sitting out a minute's backoff
        // inside a two-second window. Its absence is a hot retry loop rather than a
        // record any journey could read, and nothing a run writes differs by it —
        // `writeback::the_close_out_phase_is_lifted_when_the_run_is_driven_again`
        // holds it at the layer that owns the schedule.
        writeback.driving_again();
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
    Ok(LastClaim::MovedTheRun)
}

/// `None` is due now, which is what makes the first pass do everything once.
/// Whether paced work last done at `last`, a reading of [`crate::timescale::now`], is due
/// again `every` on.
pub(crate) fn due(last: Option<Instant>, every: Duration) -> bool {
    last.is_none_or(|last| crate::timescale::since(last) >= every)
}

fn until_due(last: Option<Instant>, every: Duration) -> Duration {
    last.map_or(Duration::ZERO, |last| {
        every.saturating_sub(crate::timescale::since(last))
    })
}

/// How long until the earliest in-flight dispatch could be reported quiet.
///
/// [`Duration::MAX`] where nothing is in flight or every dispatch has already
/// been reported: there is then no deadline of the loop's own, so it waits on
/// the channel alone.
fn next_quiet(in_flight: &BTreeMap<String, Dispatch>, stall_after: Duration) -> Duration {
    in_flight
        .values()
        .filter(|dispatch| !dispatch.reported_quiet)
        .map(|dispatch| stall_after.saturating_sub(crate::timescale::since(dispatch.last_progress)))
        .min()
        .unwrap_or(Duration::MAX)
}

/// The graph's derived statuses, computed once per change to the folded state.
///
/// Deriving is a fixpoint over every node and every edge of the graph, and the
/// loop wanted the answer in four places a pass. Cached behind the one thing
/// that can change it — a fold — so what the run pays for is what it recorded
/// rather than how often the loop looked.
fn statuses_of(
    cache: &mut Option<BTreeMap<String, NodeStatus>>,
    state: &RunState,
) -> BTreeMap<String, NodeStatus> {
    cache.get_or_insert_with(|| state.statuses()).clone()
}

/// **The claimer**: what answers a queued reply envelope while the reconcile loop
/// is inside a pass, rather than when the pass ends.
///
/// The loop claims the run's command queue once a pass, so an envelope that
/// arrived as a pass began waited for that pass to end — and a pass held by a
/// slow host, a slow board or a long fold held every envelope behind it, an
/// unrelated `settle` included. This thread claims while a pass runs, judges
/// each envelope against a fold of its own resumed from the run's checkpoint, and
/// applies it through the same [`reconcile_envelope`] the loop and a `reply`
/// taking the run over use.
///
/// # What it takes, and what it leaves the loop
///
/// Only an envelope **no dispatch of this loop is part of**: every command a
/// `settle` naming no node in flight. The first claimed envelope that is anything else is handed back, with
/// everything claimed after it, and the loop judges them at its next claim in the
/// order they were claimed, ahead of anything it claims itself. So an envelope
/// answered here is one the loop's own claim would have answered the same way, a
/// pass sooner.
///
/// # How it and the loop stay out of each other's way
///
/// - **One claim at a time**: the loop's claim and this one take the same lock,
///   so envelopes are judged in claim order.
/// - **One node, one writer**: a node an envelope applied here named is one the
///   loop does not start until it has folded what was applied, and a node the loop
///   is starting is one this does not take an envelope naming — both decided under
///   one lock ([`admit`](Self::admit)).
/// - **The loop folds what was applied** before its next pass decides anything,
///   and does not close the run out while anything applied here is unfolded.
/// - **Between passes it stands down**: the loop is waiting then, and its wait
///   ends on the queue moving, so the loop claims itself.
#[derive(Debug, Default)]
pub(crate) struct InPass {
    shared: std::sync::Mutex<InPassState>,
    claiming: std::sync::Mutex<()>,
    /// Told where the channel moved, so the claimer looks before its poll ends.
    moved: std::sync::Condvar,
}

#[derive(Debug, Default)]
struct InPassState {
    /// Nodes the loop has in flight, or is starting.
    // llmlint: ignore[invalid_states_unrepresentable] the ids of nodes the loop itself dispatched off the validated graph; this crate has no node-id type, and every node-keyed set the loop holds is keyed this way.
    in_flight: BTreeSet<String>,
    /// Nodes an envelope applied here named, which the loop does not start until
    /// it has folded what was applied.
    // llmlint: ignore[invalid_states_unrepresentable] the names a claimed envelope's commands carry, held only so the loop does not start those nodes before it folds what was applied; a name the graph does not hold is refused when the envelope is applied, and holding it here starts or stops nothing.
    touched: BTreeSet<String>,
    /// Whether anything was applied here the loop has not folded yet.
    applied: bool,
    /// Whether the loop holds envelopes it claimed behind a note: nothing is taken
    /// past them.
    holding: bool,
    /// What the loop is doing, which decides whether this may claim.
    mode: InPassMode,
    /// What was claimed here and is the loop's to judge, in claim order.
    handed: Vec<crate::channel::Claimed>,
}

/// What the loop a claimer serves is doing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum InPassMode {
    /// Inside a pass: the claimer claims.
    #[default]
    InPass,
    /// Waiting between passes: the loop claims once the queue moves.
    Waiting,
    /// Done with the claimer, for good.
    Stopped,
}

impl InPass {
    fn state(&self) -> std::sync::MutexGuard<'_, InPassState> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn claiming(&self) -> std::sync::MutexGuard<'_, ()> {
        self.claiming
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Have the claimer look at the channel now.
    fn look(&self) {
        self.moved.notify_all();
    }

    fn take_handed(&self) -> Vec<crate::channel::Claimed> {
        std::mem::take(&mut self.state().handed)
    }

    /// Whether anything was applied here that the loop has not folded, answered
    /// once: the loop folds it on hearing so.
    fn take_applied(&self) -> bool {
        std::mem::take(&mut self.state().applied)
    }

    /// Whether nothing applied here is waiting for the loop to fold it, and
    /// nothing claimed here is waiting for the loop to judge it.
    fn settled(&self) -> bool {
        let state = self.state();
        !state.applied && state.handed.is_empty()
    }

    /// Whether the loop may start `node`: no envelope applied here named it since
    /// the loop last folded. A node admitted is one this claimer leaves alone.
    // llmlint: ignore[changed_behavior_has_e2e] the refusal arm needs an envelope applied beside a pass in the instant between that pass deriving a node ready and starting it, a scheduling race no journey can place; the claimer's applying and handing back are driven by `journal_scaling::a_settle_queued_while_the_pass_is_held_is_answered_before_the_pass_is_released` and `what_the_claimer_may_not_answer_waits_for_the_loop_in_order_and_a_failure_is_answered_refused`.
    fn admit(&self, node: &str) -> bool {
        let mut state = self.state();
        if state.touched.contains(node) {
            return false;
        }
        state.in_flight.insert(node.to_owned());
        true
    }

    /// The loop starts a pass: what it has in flight, whether it holds envelopes
    /// behind a note, and whether anything applied here needs folding first —
    /// answered once, so what was applied is folded by exactly one pass.
    fn pass_begins(&self, in_flight: &BTreeMap<String, Dispatch>, holding: bool) -> bool {
        let mut state = self.state();
        state.in_flight = in_flight.keys().cloned().collect();
        state.holding = holding;
        if state.mode != InPassMode::Stopped {
            state.mode = InPassMode::InPass;
        }
        state.touched.clear();
        std::mem::take(&mut state.applied)
    }

    fn waiting(&self, waiting: bool) {
        let mut state = self.state();
        if state.mode != InPassMode::Stopped {
            state.mode = if waiting {
                InPassMode::Waiting
            } else {
                InPassMode::InPass
            };
        }
    }

    /// Start the claimer for one run's loop.
    fn start(paths: &RunPaths, launch: &LaunchRecord) -> Result<std::sync::Arc<Self>> {
        let in_pass = std::sync::Arc::new(Self::default());
        let claimer = std::sync::Arc::clone(&in_pass);
        let paths = paths.clone();
        let launch = launch.clone();
        std::thread::Builder::new()
            .name("engine-claim".to_owned())
            .spawn(move || claimer.run(&paths, &launch))
            .map_err(|e| Error::Invalid(format!("cannot start the envelope claimer: {e}")))?;
        Ok(in_pass)
    }

    fn stop(&self) {
        self.state().mode = InPassMode::Stopped;
    }

    /// Stop claiming, wait out a claim in progress, and say whether nothing it
    /// applied or claimed is still the loop's to fold or judge.
    fn stand_down(&self) -> bool {
        self.stop();
        let _claiming = self.claiming();
        self.settled()
    }

    fn run(&self, paths: &RunPaths, launch: &LaunchRecord) {
        let channel = ChannelState::of_run(paths, launch);
        let mut seen = channel.fingerprint();
        let mut held: Option<(Journal, Projected)> = None;
        loop {
            {
                let (state, _) = self
                    .moved
                    .wait_timeout(self.state(), CHANNEL_POLL)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match state.mode {
                    InPassMode::Stopped => return,
                    InPassMode::Waiting => continue,
                    InPassMode::InPass => {}
                }
                if state.holding || !state.handed.is_empty() {
                    continue;
                }
            }
            let now = channel.fingerprint();
            if now == seen {
                continue;
            }
            seen = now;
            let (journal, projected) =
                held.get_or_insert_with(|| (Journal::open(paths), Projected::open(paths)));
            // llmlint: ignore[changed_behavior_has_e2e] a claim that fails needs the run's channel to refuse a read mid-pass, which is host sabotage; what is not claimed here stays queued for the loop's own claim, the path every envelope took before this thread.
            if let Err(error) = self.claim(paths, launch, &channel, journal, projected) {
                eprintln!(
                    "onepipeline: run '{}': claiming envelopes beside a pass failed, and the \
                     loop claims them instead: {error}",
                    paths.run
                );
            }
        }
    }

    /// Claim what is queued and answer what this may answer, handing the rest to
    /// the loop.
    fn claim(
        &self,
        paths: &RunPaths,
        launch: &LaunchRecord,
        channel: &ChannelState,
        journal: &mut Journal,
        projected: &mut Projected,
    ) -> Result<()> {
        let _claiming = self.claiming();
        {
            let state = self.state();
            if state.mode != InPassMode::InPass || state.holding || !state.handed.is_empty() {
                return Ok(());
            }
        }
        let claimed = channel.claim_commands_answering()?;
        if claimed.is_empty() {
            return Ok(());
        }
        projected.refresh(paths);
        let mut handing = false;
        for record in claimed {
            // llmlint: ignore[changed_behavior_has_e2e] an undecodable record is handed back exactly as an envelope naming a dispatch in flight is, which `what_the_claimer_may_not_answer_waits_for_the_loop_in_order_and_a_failure_is_answered_refused` drives; the loop refuses it as it always has.
            let envelope = match record {
                crate::channel::Claimed::Envelope(envelope) if !handing => envelope,
                other => {
                    handing = true;
                    self.state().handed.push(other);
                    continue;
                }
            };
            let Some(named) = answerable_beside_a_pass(&envelope.commands) else {
                handing = true;
                self.state()
                    .handed
                    .push(crate::channel::Claimed::Envelope(envelope));
                continue;
            };
            {
                let mut state = self.state();
                // llmlint: ignore[changed_behavior_has_e2e] a settle of a node in flight is refused by the loop's own validation however it is claimed; handing it back keeps it in claim order behind whatever the loop holds, the order `what_the_claimer_may_not_answer_waits_for_the_loop_in_order_and_a_failure_is_answered_refused` drives.
                if named.iter().any(|node| state.in_flight.contains(node)) {
                    handing = true;
                    state
                        .handed
                        .push(crate::channel::Claimed::Envelope(envelope));
                    continue;
                }
                state.touched.extend(named);
            }
            let id = envelope.id;
            // Where a journey holds this claim mid-apply while the loop begins its next pass.
            crate::review::failpoint("claimer-applying")?;
            // The same seam the loop's own processing of an envelope fails at.
            let applied = crate::review::failing(&format!("fail-envelope-{id}")).and_then(|()| {
                reconcile_envelope(
                    paths,
                    journal,
                    projected,
                    channel,
                    launch,
                    &mut BTreeMap::new(),
                    None,
                    envelope,
                    // Only a `settle` is answered here, and no hook is offered one.
                    &mut fresh_composer(paths),
                )
                .map(|_| ())
            });
            // Said only once the apply is over: a pass beginning while it runs would
            // otherwise fold a journal without it and, taking this as folded, never
            // fold it again. Unsaid, the loop's claim waits out this one and folds it.
            self.state().applied = true;
            if let Err(error) = applied {
                let mut owed =
                    std::collections::VecDeque::from([refused_for_failure(paths, id, &error)]);
                pay_owed(channel, &mut owed)?;
            }
            projected.refresh(paths);
        }
        Ok(())
    }
}

/// Stops a loop's claimer when the loop is done with it.
struct InPassStops(std::sync::Arc<InPass>);

impl Drop for InPassStops {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// The nodes an envelope's commands name, where every one of them is a command
/// [`InPass`] may answer beside a pass — or `None` where any is not.
fn answerable_beside_a_pass(commands: &[Command]) -> Option<BTreeSet<String>> {
    let mut named = BTreeSet::new();
    for command in commands {
        match command {
            // A settlement by hand is the envelope a held pass kept from its
            // answer longest, and the one this answers; anything else waits for
            // the loop's own claim.
            Command::Settle { id, .. } => {
                named.insert(id.clone());
            }
            _ => return None,
        }
    }
    (!named.is_empty()).then_some(named)
}

/// The relay between the run's dispatches and its reconcile loop: what a
/// dispatch's members emit is put in the run's journal **as it arrives**, and then
/// handed to the loop.
///
/// A pass of the loop can be long — a publication, a board, a slow host — and a
/// record that waited for the loop to finish one before it reached the journal was
/// a record every reader of the run was missing for as long. So this thread owns a
/// journal writer of its own and nothing else: it writes each envelope, keeps a
/// member's heartbeat in the run's liveness file instead ([`crate::heartbeat`]),
/// and forwards every message in the order it arrived, so a settlement still
/// reaches the loop after every record its dispatch sent before it.
///
/// It only ever relays — it never emits a record of this crate's own — so its
/// writer claims no sequence number the loop's might also claim. An envelope it
/// could not write goes on to the loop unwritten, whose own write then reports
/// why, which is where a failed write has always ended a run.
fn journalling_relay(paths: &RunPaths, to_loop: Sender<Message>) -> Result<Sender<Message>> {
    let (tx, rx) = mpsc::channel::<Message>();
    let paths = paths.clone();
    std::thread::Builder::new()
        .name("engine-journal".to_owned())
        .spawn(move || {
            let mut journal = Journal::open(&paths);
            for message in rx {
                let message = match message {
                    Message::Event(envelope) if crate::heartbeat::is_heartbeat(&envelope) => {
                        crate::heartbeat::beat(&paths, &envelope);
                        Message::Journalled(envelope)
                    }
                    // llmlint: ignore[changed_behavior_has_e2e] a relay that cannot write needs the run's journal to refuse an append mid-run, which is host sabotage; the arm hands the envelope on unwritten so the loop's own write — the one every relayed record took before this thread, and whose failure is reported as it always was — makes the attempt again.
                    Message::Event(envelope) => match journal.relay(&envelope) {
                        Ok(()) => Message::Journalled(envelope),
                        Err(_) => Message::Event(envelope),
                    },
                    other => other,
                };
                let settlement = matches!(message, Message::Settled(_));
                if to_loop.send(message).is_err() {
                    break;
                }
                if settlement {
                    if let Err(error) = crate::ordering::settlement_relayed() {
                        eprintln!("{error}");
                    }
                }
            }
        })
        .map_err(|e| Error::Invalid(format!("cannot start the journal relay: {e}")))?;
    Ok(tx)
}

/// Wait, running no pass, until the run's channel moves from `seen` or its human items move: a
/// driver waiting on a decision has nothing in flight and nothing ready, so the only thing that
/// can move it is a reply or an attestation, which arrives on the channel, a human item
/// resolved where its resolver could not release the step, which arrives in the item store, or
/// the moment an item's expiry can next hold, which the gate's last pass set as its due.
/// `seen` is the channel as it stood before the driver last read its queue, so nothing that
/// arrived since that read is waited past. Read as [`wait_for_work`] reads both, by the
/// channel's fingerprint and the item store's length at [`CHANNEL_POLL`]; a `stop` reaches the
/// driver as it reaches any.
fn await_decision(
    channel: &ChannelState,
    seen: &[onemessagebus::Fingerprint],
    items: Option<&crate::human_items::runtime::Gate>,
    moves: Option<&crate::filewatch::Watch>,
) {
    while channel.fingerprint() == seen
        && !items.is_some_and(crate::human_items::runtime::Gate::moved)
    {
        crate::filewatch::wait(moves, CHANNEL_POLL);
    }
}

/// Wait until there is a reason to reconcile, and hand back what arrived.
///
/// The four things that can be one: a dispatch thread said something, the
/// planner's channel moved, `outside` says state this run does not write has
/// moved — an upstream ledger, an answered release probe — or `deadline`, the
/// longest this loop may go without a pass, came due. A wake that finds none of
/// them **goes back to waiting**, which is what makes a converged run run no
/// passes at all rather than one per look.
///
/// `Ok(None)` when every dispatch thread has gone and no message can ever arrive
/// again, which is the loop's own `Disconnected`. `Err` when a driver that was
/// asked to report what its loop did could not write the report.
fn wait_for_work(
    paths: &RunPaths,
    rx: &Receiver<Message>,
    channel: &ChannelState,
    seen: &mut Vec<onemessagebus::Fingerprint>,
    deadline: Duration,
    outside: &mut dyn FnMut() -> bool,
) -> Result<Option<Vec<Message>>> {
    // Measured on the journey's clock where one is set (`crate::timescale::CLOCK_ENV`), so a
    // journey that moves it past `deadline` ends this wait within a tick.
    let waiting_since = crate::timescale::now();
    loop {
        // The one place a measured driver reports what its loop has done: every
        // wait rather than every pass, because the counts a wait is long enough
        // to change are the ones another thread keeps — a release probe answers
        // while this loop sits here. A write that fails is handed back: the only
        // way to reach it is a host that asked for the counts, and it is owed an
        // answer rather than a file that never appears.
        crate::loopstats::flush(paths)?;
        let left = deadline.saturating_sub(crate::timescale::since(waiting_since));
        match recv_polled(rx, CHANNEL_POLL.min(left), || {
            crate::timescale::since(waiting_since) >= deadline
        }) {
            // No reason of its own to run a pass: what the channel holds decides, below.
            Ok(Message::ChannelMoved) => {}
            Ok(message) => {
                // Everything else already queued, applied in the one pass this
                // message is about to cause. Narration and settlement share this
                // channel, so taking one message a pass made a settlement wait a
                // whole pass for every envelope queued ahead of it.
                let mut drain_started = Instant::now();
                if held_at_push(&message)? {
                    drain_started = Instant::now();
                }
                let mut batch = vec![message];
                while drain_started.elapsed() < DRAIN_WINDOW {
                    // One arm for both refusals: nothing is queued, or nothing
                    // ever will be again. The second is answered one pass later,
                    // which is where it has always been answered.
                    let Ok(message) = rx.try_recv() else {
                        break;
                    };
                    if held_at_push(&message)? {
                        drain_started = Instant::now();
                    }
                    batch.push(message);
                }
                return Ok(Some(batch));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !left.is_zero() {
                    crate::ordering::timer_wait()?;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
        let now = channel.fingerprint();
        if now != *seen {
            *seen = now;
            return Ok(Some(Vec::new()));
        }
        if outside() {
            return Ok(Some(Vec::new()));
        }
        if crate::timescale::since(waiting_since) >= deadline {
            return Ok(Some(Vec::new()));
        }
    }
}

/// `rx.recv_timeout(poll)`, ended early on a journey's clock once `due` holds.
///
/// The poll is what paces everything the loop looks at between messages — the answers other
/// threads queue, the channel's fingerprint — so on a journey's clock it is kept, on the host's
/// clock, exactly as long as it is off one: only a deadline the journey's clock has carried past
/// ends it sooner, within a tick, rather than at the end of the poll.
fn recv_polled<T>(
    rx: &Receiver<T>,
    poll: Duration,
    due: impl Fn() -> bool,
) -> std::result::Result<T, mpsc::RecvTimeoutError> {
    if !crate::timescale::on_journey_clock() {
        return rx.recv_timeout(poll);
    }
    let until = Instant::now() + poll;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match rx.recv_timeout(crate::timescale::slice(left)) {
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until && !due() => {}
            answered => return answered,
        }
    }
}

/// Whether `message` is a relayed push the private ordering gate held the loop on —
/// see [`crate::ordering::push_received`] — so the drain after it starts again from the
/// release rather than from before the hold.
fn held_at_push(message: &Message) -> Result<bool> {
    let (Message::Event(envelope) | Message::Journalled(envelope)) = message else {
        return Ok(false);
    };
    if envelope.source != crate::event::Source::Vcs || !crate::vcs::is_push(&envelope.kind) {
        return Ok(false);
    }
    envelope
        .labels
        .node
        .as_deref()
        .map_or(Ok(false), crate::ordering::push_received)
}

/// One reason the loop is not running a node it has not settled.
///
/// **They compose.** A node can be held by more than one at once, so a hold
/// carries one entry per reason in one record rather than one record per reason:
/// "behind three running nodes", "a dependency has not settled", and both at
/// once are three different answers, told apart from the `reasons` array alone.
///
/// **Two of the four are reported elsewhere, and this does not restate them.**
/// [`DecisionPending`](journal::PipelineKind::DecisionPending) and
/// [`ReleaseWait`](journal::PipelineKind::ReleaseWait) stay authoritative for
/// what that decision and that wait *are*; the entries here name only which one
/// holds the node. This record is authoritative for the hold itself.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HoldReason {
    /// Its dependencies have not all settled `done`.
    ///
    /// `blocking` is what it is waiting for, as the graph names it — a node id,
    /// or a whole `run:<run>#<node>` reference for a dependency in another run.
    /// This is the shrinking set a reader watches: a node behind three running
    /// dependencies is held first by all three, then by the two that are left,
    /// then by the last, and then it dispatches.
    Dependencies { blocking: Vec<String> },
    /// It could dispatch, and the run has reached its concurrency.
    Concurrency {
        /// The dispatches in flight ahead of it.
        ahead: Vec<String>,
        /// The run's concurrency.
        limit: usize,
    },
    /// A decision point is holding the subtree it is in.
    ///
    /// The reference alone, and the type that already models one: a decision is
    /// cleared by an `attest` or by a reply, and which of the two it is has to be
    /// readable off the reference rather than guessed from a string. What that
    /// decision *is* stays on `decision-pending`.
    Decision { reference: DecisionRef },
    /// It adopts published releases, and not all of them have happened.
    ///
    /// The dependencies awaited, by id. What each wait is stays on `release-wait`.
    Release { awaiting: Vec<String> },
    /// Its repository identity admits no more sessions now: every slot of its
    /// pool is held and its overflow is spent, on the reading the loop took.
    ///
    /// The whole reading rides the entry, because there is no other record of
    /// it: `workspace-wait` is the surface beside this, not a record this
    /// restates. Beside the executor's host-wide capacity, never inside it.
    Workspace(crate::pool::WorkspaceHold),
    /// A source declared private could not be asked what it records of its task, so it
    /// may have a prerequisite this run cannot see.
    ///
    /// The whole account rides the entry — the sources and why each did not answer, and
    /// any prerequisite a later read found that the graph does not give it — because
    /// `source-wait` is the surface beside this, not a record this restates.
    Source(crate::unanswered::SourceHold),
}

impl HoldReason {
    fn payload(&self) -> Value {
        match self {
            Self::Dependencies { blocking } => {
                json!({ "kind": "dependencies", "blocking": blocking })
            }
            Self::Concurrency { ahead, limit } => {
                json!({ "kind": "concurrency", "ahead": ahead, "limit": limit })
            }
            Self::Decision { reference } => {
                json!({ "kind": "decision", "reference": reference.as_wire() })
            }
            Self::Release { awaiting } => json!({ "kind": "release", "awaiting": awaiting }),
            Self::Workspace(hold) => hold.payload(),
            Self::Source(hold) => hold.payload(),
        }
    }

    /// One entry a `node-held` record carried, read back.
    ///
    /// `None` for an entry this build cannot read whole, which is what a reason a
    /// later build added looks like from here. The caller then treats the whole
    /// hold as one it does not know about and states its own, which is the safe
    /// direction: a hold restated is a duplicate span, and a hold silently taken
    /// as understood is one whose release is never reported.
    fn of_payload(entry: &Value) -> Option<Self> {
        let ids = |key: &str| -> Option<Vec<String>> {
            entry
                .get(key)?
                .as_array()?
                .iter()
                .map(|id| id.as_str().map(str::to_string))
                .collect()
        };
        match entry.get("kind")?.as_str()? {
            "dependencies" => Some(Self::Dependencies {
                blocking: ids("blocking")?,
            }),
            "concurrency" => Some(Self::Concurrency {
                ahead: ids("ahead")?,
                limit: usize::try_from(entry.get("limit")?.as_u64()?).ok()?,
            }),
            "decision" => Some(Self::Decision {
                reference: DecisionRef::of_wire(entry.get("reference")?.as_str()?),
            }),
            "release" => Some(Self::Release {
                awaiting: ids("awaiting")?,
            }),
            crate::pool::HOLD_KIND => {
                crate::pool::WorkspaceHold::of_payload(entry).map(Self::Workspace)
            }
            crate::unanswered::HOLD_KIND => {
                crate::unanswered::SourceHold::of_payload(entry).map(Self::Source)
            }
            _ => None,
        }
    }
}

/// What kind of hold one `node-held` entry is, read by the same reader a driver
/// restores its holds with: `None` for one this build cannot read whole.
pub(crate) fn hold_kind(entry: &Value) -> Option<crate::views::HoldKind> {
    use crate::views::HoldKind;
    Some(match HoldReason::of_payload(entry)? {
        HoldReason::Dependencies { .. } => HoldKind::Dependencies,
        HoldReason::Concurrency { .. } => HoldKind::Concurrency,
        HoldReason::Decision { .. } => HoldKind::Decision,
        HoldReason::Release { .. } => HoldKind::Release,
        HoldReason::Workspace(_) => HoldKind::Workspace,
        HoldReason::Source(_) => HoldKind::Source,
    })
}

/// The workspace hold one `node-held` entry carries, read by the same reader a
/// driver restores its holds with: `None` for an entry that is not one, and for
/// one this build cannot read whole.
pub(crate) fn workspace_held(entry: &Value) -> Option<crate::pool::WorkspaceHold> {
    match HoldReason::of_payload(entry)? {
        HoldReason::Workspace(hold) => Some(hold),
        _ => None,
    }
}

/// The source hold one `node-held` entry carries, read by the same reader a driver
/// restores its holds with: `None` for an entry that is not one, and for one this build
/// cannot read whole.
pub(crate) fn source_held(entry: &Value) -> Option<crate::unanswered::SourceHold> {
    match HoldReason::of_payload(entry)? {
        HoldReason::Source(hold) => Some(hold),
        _ => None,
    }
}

/// The dependencies one `node-held` entry awaits the releases of, read by the
/// same reader a driver restores its holds with: `None` for an entry that is not
/// a release hold, and for one this build cannot read whole.
pub(crate) fn release_awaited(entry: &Value) -> Option<Vec<String>> {
    match HoldReason::of_payload(entry)? {
        HoldReason::Release { awaiting } => Some(awaiting),
        _ => None,
    }
}

/// Every node the loop is not running and has not settled, and what is holding
/// it.
///
/// **Not narrowed to what the graph calls ready.** A node whose dependencies have
/// not settled is as much a queued span as one the run's concurrency is holding,
/// and a reader opening a timeline to find out why their run has not started
/// wants both — so the subject is any node that is neither in flight nor at an
/// outcome, whatever status the graph derives for it.
///
/// A node **no** stated reason is holding is absent, not present with an empty
/// array: a node that is dispatchable and merely waiting for this pass to reach
/// it is held by nothing, and so is a human action waiting on the person who has
/// to take it — that node is waiting on the world rather than on this loop.
///
/// Called after the pass's dispatches, so `ahead` is what is really in flight and
/// a node that just started is not reported as held by the run it just joined.
fn holds_now(
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    in_flight: &BTreeMap<String, Dispatch>,
    decisions: &BTreeMap<DecisionRef, Decision>,
    awaiting_release: &BTreeMap<String, Vec<String>>,
    awaiting_workspace: &BTreeMap<String, crate::pool::WorkspaceHold>,
    awaiting_source: &BTreeMap<String, crate::unanswered::SourceHold>,
) -> BTreeMap<String, Vec<HoldReason>> {
    let concurrency = state.graph.concurrency as usize;
    let ahead: Vec<String> = in_flight.keys().cloned().collect();
    let mut holds: BTreeMap<String, Vec<HoldReason>> = BTreeMap::new();
    for node in state.graph.iter() {
        if in_flight.contains_key(&node.id) {
            continue;
        }
        // `Waiting` and `Parked` are left out with the outcomes on purpose. A
        // waiting human action is held by the person who has to take it, and a
        // parked node by the planner that parked it; neither is this loop
        // declining to run something, and neither is one of the four reasons.
        let status = statuses
            .get(&node.id)
            .copied()
            .unwrap_or(NodeStatus::Pending);
        if !matches!(
            status,
            NodeStatus::Pending
                | NodeStatus::Ready
                | NodeStatus::Blocked
                | NodeStatus::CompleteDraft
                | NodeStatus::CompleteHeld
        ) {
            continue;
        }
        let mut reasons: Vec<HoldReason> = Vec::new();
        let blocking = unsettled_deps(state, statuses, node);
        if !blocking.is_empty() {
            reasons.push(HoldReason::Dependencies { blocking });
        }
        if status == NodeStatus::Ready
            && node.kind != NodeKind::Human
            && in_flight.len() >= concurrency
        {
            reasons.push(HoldReason::Concurrency {
                ahead: ahead.clone(),
                limit: concurrency,
            });
        }
        // One entry per decision, because two decisions holding one node are two
        // reasons it is not running and clearing either one leaves the other.
        for decision in decisions.values() {
            if decision.unblocks.contains(&node.id) {
                reasons.push(HoldReason::Decision {
                    reference: decision.reference.clone(),
                });
            }
        }
        if let Some(awaiting) = awaiting_release.get(&node.id) {
            reasons.push(HoldReason::Release {
                awaiting: awaiting.clone(),
            });
        }
        if let Some(hold) = awaiting_workspace.get(&node.id) {
            reasons.push(HoldReason::Workspace(hold.clone()));
        }
        if let Some(hold) = awaiting_source.get(&node.id) {
            reasons.push(HoldReason::Source(hold.clone()));
        }
        if !reasons.is_empty() {
            holds.insert(node.id.clone(), reasons);
        }
    }
    holds
}

/// The dependencies of one node that have not settled `done`, as the graph
/// names them.
///
/// A dependency the graph no longer holds was detached by a `drop` and is not
/// holding anything, which is the same reading [`graph::derive`] takes of it.
fn unsettled_deps(
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    node: &Node,
) -> Vec<String> {
    node.deps
        .iter()
        .filter(|dep| {
            let status = if crate::crossdag::is_reference(dep) {
                state.cross_dag.get(*dep).copied()
            } else if state.graph.contains(dep) {
                statuses.get(*dep).copied()
            } else {
                return false;
            };
            status != Some(NodeStatus::Done)
        })
        .cloned()
        .collect()
}

/// Report every hold that began, every one that changed, and every one that
/// cleared.
///
/// **Transitions only.** The loop's floor is a wait rather than a rate, but even
/// one record a pass would be one per settlement and one per edit for every node
/// standing still — so this diffs against what it said last, exactly as
/// [`report_decisions`] and [`announce_ready`] do, and a pass on which a node is
/// held by what it was held by before says nothing at all.
fn report_holds(
    paths: &RunPaths,
    journal: &mut Journal,
    holds: &BTreeMap<String, Vec<HoldReason>>,
    reported: &mut BTreeMap<String, Vec<HoldReason>>,
) -> Result<()> {
    for (node, reasons) in holds {
        if reported.get(node) == Some(reasons) {
            continue;
        }
        journal.emit(
            journal::PipelineKind::NodeHeld,
            journal::labels(&paths.run, Some(node)),
            journal::payload(&[(
                "reasons",
                Value::Array(reasons.iter().map(HoldReason::payload).collect()),
            )]),
        )?;
    }
    let cleared: Vec<(String, Vec<HoldReason>)> = reported
        .iter()
        .filter(|(node, _)| !holds.contains_key(*node))
        .map(|(node, reasons)| (node.clone(), reasons.clone()))
        .collect();
    for (node, released) in cleared {
        journal.emit(
            journal::PipelineKind::NodeUnheld,
            journal::labels(&paths.run, Some(&node)),
            journal::payload(&[(
                "released",
                Value::Array(released.iter().map(HoldReason::payload).collect()),
            )]),
        )?;
    }
    *reported = holds.clone();
    Ok(())
}

/// Say so when the graph this loop is about to converge was folded from a
/// journal it could not read whole.
///
/// A record this build cannot read might have been an authoritative graph
/// mutation — a `drop` that removed a node this loop is about to dispatch — so a
/// driver that meets one reports rather than quietly executing a graph it knows
/// is incomplete. It still drives: refusing would leave the run with nothing
/// driving it, which is strictly worse than driving it with the operator told.
fn report_unreadable_records(paths: &RunPaths, state: &Projected) {
    // Counted by the fold as it read, rather than by reading the whole store again.
    if state.strict && state.tally().unreadable == 0 {
        return;
    }
    eprintln!(
        "onepipeline: run '{}' has a journal record this build cannot read; the graph \
         it is driving may be missing a committed edit.",
        paths.run
    );
}

/// One decision point: a blocking surface, and the dependents it holds back.
///
/// Two things are decision points, and they are the only things that pause
/// anything. A node waiting on a person is one — a `kind: human` node, or a
/// lifecycle node held at a human *step*, which settles the same way and is
/// cleared by the same `attest` — and its dependents wait with it. A
/// **blocking** planner surface is the other, and it holds whatever depends on
/// the node that raised it. A non-blocking surface is a report and holds
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decision {
    /// What clears it.
    reference: DecisionRef,
    /// What kind of decision it is, in the vocabulary its raiser used.
    kind: String,
    /// The nodes it is holding back, in graph order.
    unblocks: Vec<String>,
}

/// What clears one decision point.
///
/// The two are answered by different people through different verbs — a person
/// attests the action, a planner replies to the surface — and the reference a
/// reader sees has to say which. Spelled as the alternatives rather than as a
/// string, so a surface reference can only be a surface's own id and a node
/// reference can only be a node's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum DecisionRef {
    /// A node waiting on a person, cleared by `attest`.
    ///
    /// Named for what clears it rather than for the node's kind, because two
    /// shapes reach it: a `kind: human` node, and a lifecycle node whose
    /// workstream stopped at a human step. Both settle `waiting`, both are
    /// attested by the reference below, and neither is a thing the harness may
    /// infer happened.
    Attestation(String),
    /// A blocking surface, cleared by the reply that answers it.
    Surface(u64),
}

impl DecisionRef {
    /// The reference as the journal and the node label spell it.
    fn as_wire(&self) -> String {
        match self {
            Self::Attestation(node) => node.clone(),
            Self::Surface(id) => format!("surface:{id}"),
        }
    }

    /// The reference a journal record spelled, read back.
    ///
    /// A node id cannot contain the separator — `graph::validate` refuses one —
    /// so the two spellings cannot be confused for each other.
    fn of_wire(reference: &str) -> Self {
        reference
            .strip_prefix("surface:")
            .and_then(|id| id.parse().ok())
            .map_or_else(|| Self::Attestation(reference.to_string()), Self::Surface)
    }
}

/// The decision points outstanding right now.
///
/// The node half comes from the derived statuses, and the surface half from the
/// **channel queue** rather than from the journal: a surface is outstanding
/// until somebody answers it, and the queue is the only thing that knows that.
/// A surface waiting to be read counts exactly as one already read and
/// unanswered does — an unread question is not an answered one.
fn decisions_now(
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    channel: &ChannelState,
) -> BTreeMap<DecisionRef, Decision> {
    let mut decisions = BTreeMap::new();
    for (id, status) in statuses {
        if *status != NodeStatus::Waiting {
            continue;
        }
        decisions.insert(
            DecisionRef::Attestation(id.clone()),
            Decision {
                reference: DecisionRef::Attestation(id.clone()),
                kind: "attestation".to_string(),
                unblocks: descendants(&state.graph, std::slice::from_ref(id)),
            },
        );
    }
    let queue = channel.queue();
    for surface in queue.waiting.iter().chain(queue.pending.iter()) {
        // A surface nobody is waiting on holds nothing back. It was a decision
        // point while its asker was there to act on the answer; with that asker
        // gone there is no answer coming, and a subtree paused on one would be
        // paused for the rest of the run.
        if !surface.blocking || surface.abandoned {
            continue;
        }
        let reference = DecisionRef::Surface(surface.id);
        let unblocks = surface
            .workstream
            .clone()
            .map(|node| descendants(&state.graph, std::slice::from_ref(&node)))
            .unwrap_or_default();
        decisions.insert(
            reference.clone(),
            Decision {
                reference,
                kind: surface.kind.clone(),
                unblocks,
            },
        );
    }
    decisions
}

/// Every node reachable downstream of `roots`, excluding the roots themselves.
fn descendants(graph: &Graph, roots: &[String]) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut pending: Vec<String> = roots.to_vec();
    while let Some(current) = pending.pop() {
        for dependent in graph.dependents_of(&current) {
            if seen.insert(dependent.clone()) {
                pending.push(dependent);
            }
        }
    }
    graph
        .ids()
        .filter(|id| seen.contains(*id))
        .cloned()
        .collect()
}

/// Report every decision that began holding dependents back, and every one that
/// released them.
fn report_decisions(
    paths: &RunPaths,
    journal: &mut Journal,
    decisions: &BTreeMap<DecisionRef, Decision>,
    held: &mut BTreeMap<DecisionRef, Decision>,
) -> Result<()> {
    for (reference, decision) in decisions {
        if held.get(reference) == Some(decision) {
            continue;
        }
        journal.emit(
            journal::PipelineKind::DecisionPending,
            journal::labels(&paths.run, Some(&decision.reference.as_wire())),
            journal::payload(&[
                ("reference", json!(decision.reference.as_wire())),
                ("kind", json!(decision.kind)),
                ("unblocks", json!(decision.unblocks)),
            ]),
        )?;
    }
    let cleared: Vec<Decision> = held
        .iter()
        .filter(|(reference, _)| !decisions.contains_key(*reference))
        .map(|(_, decision)| decision.clone())
        .collect();
    for decision in cleared {
        journal.emit(
            journal::PipelineKind::DecisionCleared,
            journal::labels(&paths.run, Some(&decision.reference.as_wire())),
            journal::payload(&[
                ("reference", json!(decision.reference.as_wire())),
                ("kind", json!(decision.kind)),
                ("released", json!(decision.unblocks)),
            ]),
        )?;
    }
    *held = decisions.clone();
    Ok(())
}

/// The nodes no decision point will let start yet.
fn paused_by(decisions: &BTreeMap<DecisionRef, Decision>) -> BTreeSet<String> {
    decisions
        .values()
        .flat_map(|decision| decision.unblocks.iter().cloned())
        .collect()
}

/// Say once, of each node, that its dependencies have settled and it may go.
///
/// The fact the whole roundless contract turns on: a dependency settling is what
/// makes its dependents actionable, and this is where that is visible to a
/// reader who is not watching dispatches.
fn announce_ready(
    paths: &RunPaths,
    journal: &mut Journal,
    statuses: &BTreeMap<String, NodeStatus>,
    announced: &mut BTreeSet<String>,
) -> Result<bool> {
    announced.retain(|id| statuses.get(id).copied() == Some(NodeStatus::Ready));
    let fresh: Vec<String> = statuses
        .iter()
        .filter(|(_, status)| **status == NodeStatus::Ready)
        .map(|(id, _)| id.clone())
        .filter(|id| !announced.contains(id))
        .collect();
    let readied = !fresh.is_empty();
    for id in fresh {
        journal.emit(
            journal::PipelineKind::NodeReady,
            journal::labels(&paths.run, Some(&id)),
            journal::payload(&[]),
        )?;
        announced.insert(id);
    }
    Ok(readied)
}

/// Where a relayed envelope says its member's turn can be reached.
///
/// `oneagentgraph` stamps its own run id and the member on every envelope one of
/// its members produces, and those two values are exactly what its `interrupt`
/// addresses a turn by. This crate has no second way to learn either — a graph
/// run is not this run, and which member a node's graph runs is the graph's
/// business — so the address is read off the stream and kept current: the latest
/// envelope wins, because that is the turn a note aimed at the node now would be
/// correcting.
fn addressed_by(envelope: &Envelope) -> Option<TurnAddress> {
    if envelope.source != crate::event::Source::Agentgraph {
        return None;
    }
    TurnAddress::of(
        envelope.labels.run_id.as_deref()?,
        envelope.labels.member.as_deref()?,
    )
}

/// Whether a node derives as `waiting` with no settlement recorded for it and nothing pausing
/// it: a human action readied since the last pass started, which [`start_ready`] — reading
/// the same three things — records on the pass after, as the record `attest` validates
/// against and the decision a reply answers.
fn human_action_unrecorded(
    state: &Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    paused: &BTreeSet<String>,
) -> bool {
    statuses.iter().any(|(node, status)| {
        *status == NodeStatus::Waiting
            && !state.recorded.contains_key(node)
            && !paused.contains(node)
    })
}

/// The last answer [`awaits_an_upstream`] gave: when the upstreams it was asked over were
/// read, the statuses it was asked of, and the answer.
type AwaitedUpstreams = (Option<Instant>, BTreeMap<String, NodeStatus>, bool);

/// Whether a blocked node of this run is held back only by cross-run dependencies whose
/// runs have not ended — so the driver keeps driving, re-reading them at the upstream
/// pace — answered again only once the upstreams were read again since the last answer
/// or the run's statuses moved.
fn awaits_an_upstream(
    last: &mut Option<AwaitedUpstreams>,
    paths: &RunPaths,
    state: &RunState,
    read_upstreams: Option<Instant>,
    statuses: &BTreeMap<String, NodeStatus>,
) -> bool {
    if let Some((read, asked, answer)) = last.as_ref() {
        if *read == read_upstreams && asked == statuses {
            return *answer;
        }
    }
    if crate::crossdag::edges(&state.graph).is_empty() {
        return false;
    }
    let root = paths
        .dir
        .parent()
        .map_or_else(ledger::runs_root, std::path::Path::to_path_buf);
    let answer = crate::crossdag::waits(&state.graph, statuses, &state.cross_dag, |reference| {
        crate::crossdag::upstream(&root, reference)
    })
    .arriving;
    *last = Some((read_upstreams, statuses.clone(), answer));
    answer
}

/// Whether any node could still change state without an edit or an attestation.
///
/// `ready` and `running` are the obvious two. A node that
/// [awaits a release](NodeStatus::awaits_release) — draft- or held-complete — is
/// the third: this loop is what watches for the release that lands it, so breaking
/// here would settle the run with the temporary pin still unlanded. Everything else
/// is settled or gated by something only the channel delivers.
fn any_node_can_still_move(statuses: &BTreeMap<String, NodeStatus>) -> bool {
    statuses.values().any(|status| {
        matches!(status, NodeStatus::Ready | NodeStatus::Running) || status.awaits_release()
    })
}

/// Drain the planner's durable command queue and answer every claimed envelope.
///
/// Both edits that change only *eligibility* — `attest` and `reparent` — take
/// effect on this same pass, because the derived statuses are recomputed from
/// the graph rather than stored.
///
/// The author's allowlist is enforced here as well as at submission: the queue
/// is durable, so an envelope reaching this loop may have been written by a
/// build or a caller that did not check, and the reconciler is the last place a
/// refusal still means something.
///
/// # Three phases, and the property they exist for
///
/// **No command of an envelope takes effect — neither a graph mutation nor a note
/// reaching a party of a conversation — if any command of that envelope is going
/// to be refused.** [`edits::compile`] provides that for one command's multi-edge
/// mutation and no further, so the envelope's half is here:
///
/// 1. **Validate.** Every command, in order, against a **staged** copy of the
///    run's state carrying what the commands before it did. A refusal does not
///    end the pass — each command gets its own answer rather than "we never
///    looked" — and nothing reaches a conversation, the journal, or the graph.
///    See [`validate_envelope`].
/// 2. **Deliver.** Only once every command validated: a note is offered to the
///    conversation its validation resolved, and commits what that conversation
///    answered.
/// 3. **Journal.** Only once every delivery answered, so a refusal in either
///    phase leaves the journal — and therefore the graph — exactly as it was.
///
/// Phase 1 makes every refusal that does not need a conversation asked. The one
/// that does is named where it lives: [`deliver_envelope`].
///
/// # Where phase 2 runs
///
/// With `deliveries`, an envelope that offers a note to a conversation commits
/// everything but its notes at once, hands each receiver's notes to a delivery
/// thread of its own — see [`hand_envelope`] — and is **answered on the same
/// pass**, each of its notes `queued` in its receiver's inbox. The loop goes on
/// relaying and journalling everything else while each conversation decides,
/// and each receiver's notes are journalled, each as its own record, when
/// [`Message::NoteAnswered`] brings its answer; the envelope's outcome is not
/// written again. No envelope is held behind a note: a later note to the same
/// receiver is answered `queued` too and waits in [`NoteDeliveries`] until the
/// earlier one is answered, so a receiver takes its notes in the order they were
/// sent, and every other command is judged and applied on the pass that claims
/// it, against the record as it stands. Without `deliveries` — a writer with no
/// dispatch to relay — the phases run inline, as they always did.
///
/// # A `cancel` is not held behind its node's note
///
/// A turn that never answers would hold a cancel of its own node's notes for
/// ever, and that cancel is the one lever for stopping it. So an envelope
/// cancelling a node, where its own validation would apply it, first answers
/// each outstanding receiver waiting on that node's conversation itself — and
/// each note to it still waiting behind another — `refused` and naming the
/// cancel — see [`NoteDeliveries::preempt`] — leaving the same envelopes' other
/// receivers to their own conversations. `docs/contract-divergences.md` entry
/// 108 carries the rule.
///
/// # Every claimed envelope is answered
///
/// An envelope whose processing fails is answered refused, the failure its
/// reason, where it has no answer yet, and every envelope claimed with it is
/// still processed on this pass — see [`refused_for_failure`]. Only a failure to write that
/// answer ends the pass, and that answer and what the pass had not reached yet
/// are kept for the next pass of the same driver.
/// What composes the task a node's next dispatch is given, from the run as an envelope
/// would leave it — the plan-edit hook's view of it. The loop's own reads its release watch
/// and the attempts it holds to resume; every other writer composes as a driver starting on
/// the run would ([`crate::composition::of_a_fresh_driver`]).
pub(crate) type Composer<'a> = dyn FnMut(&RunState, &Node) -> Result<String> + 'a;

/// The composer of a writer with no loop: a driver starting on the run now.
fn fresh_composer(paths: &RunPaths) -> impl FnMut(&RunState, &Node) -> Result<String> + '_ {
    move |state: &RunState, node: &Node| crate::composition::of_a_fresh_driver(paths, state, node)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the loop's borrowed state, and what composes a dispatch's task beside it"
)]
fn reconcile_edits(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    launch: &LaunchRecord,
    in_flight: &mut BTreeMap<String, Dispatch>,
    mut deliveries: Option<&mut NoteDeliveries>,
    compose: &mut Composer<'_>,
) -> Result<bool> {
    let mut changed = false;
    crate::review::failpoint("before-claim")?;
    // One claim at a time between this loop and the claimer working beside its
    // passes, so envelopes are judged in the order they were claimed. What that
    // claimer took and handed back — an envelope naming a dispatch in flight, or
    // one that does not decode — was claimed before anything claimed now.
    let in_pass = deliveries
        .as_deref()
        .and_then(|deliveries| deliveries.in_pass.clone());
    let _claiming = in_pass.as_deref().map(InPass::claiming);
    // What the claimer applied earlier in this pass is folded before anything claimed
    // now is judged: an envelope judged without it would be judged against a run
    // that has not had it — a second `settle` of a node taken for the first.
    if in_pass.as_deref().is_some_and(InPass::take_applied) {
        state.refresh(paths);
        changed = true;
    }
    let mut fresh = in_pass
        .as_deref()
        .map(InPass::take_handed)
        .unwrap_or_default();
    // Claimed before what an earlier pass kept is taken, so a queue that refuses
    // the claim leaves it for the next pass rather than dropped with the error.
    fresh.extend(match deliveries.as_deref_mut() {
        Some(deliveries) => channel.claim_commands_moved(&mut deliveries.queue_seen)?,
        None => channel.claim_commands_answering()?,
    });
    let (mut claimed, mut owed) = deliveries
        .as_deref_mut()
        .map(|deliveries| {
            (
                std::mem::take(&mut deliveries.behind),
                std::mem::take(&mut deliveries.owed),
            )
        })
        .unwrap_or_default();
    let mut undecodable = Vec::new();
    for record in fresh {
        match record {
            Claimed::Envelope(envelope) => claimed.push_back(envelope),
            Claimed::Undecodable(record) => undecodable.push(record),
        }
    }
    // Refused as it is claimed rather than in its turn: nothing of it is applied,
    // so no envelope behind it is judged against anything it did. A record that
    // names no id has no outcome line to be answered on.
    for record in undecodable {
        if let Err(error) = refuse_undecodable(paths, journal, channel, &record) {
            if record.carries_id {
                owed.push_back(refused_for_failure(paths, record.id, &error));
            }
        }
    }
    if let Err(unanswered) = pay_owed(channel, &mut owed) {
        keep_for_next_pass(deliveries, claimed, owed);
        return Err(unanswered);
    }
    while let Some(envelope) = claimed.pop_front() {
        let id = envelope.id;
        match reconcile_claimed(
            paths,
            journal,
            state,
            channel,
            launch,
            in_flight,
            deliveries.as_deref_mut(),
            envelope,
            compose,
        ) {
            Ok(moved) => changed |= moved,
            Err(error) => {
                owed.push_back(refused_for_failure(paths, id, &error));
                if let Err(unanswered) = pay_owed(channel, &mut owed) {
                    keep_for_next_pass(deliveries, claimed, owed);
                    return Err(unanswered);
                }
                // What it committed before it failed, if anything, moved the run.
                changed = true;
            }
        }
    }
    Ok(changed)
}

/// Keep what a pass claimed and had not reached, and the answers it could not
/// write, for the same driver's next pass, ahead of anything that pass claims.
fn keep_for_next_pass(
    deliveries: Option<&mut NoteDeliveries>,
    claimed: std::collections::VecDeque<crate::channel::QueuedCommands>,
    owed: std::collections::VecDeque<CommandOutcome>,
) {
    if let Some(deliveries) = deliveries {
        deliveries.behind = claimed;
        deliveries.owed = owed;
    }
}

/// Write each answer `owed` holds, in order, until one cannot be written.
///
/// # Errors
///
/// The channel's, for the first answer it refuses, which is left at the head
/// of `owed` with every one after it.
fn pay_owed(
    channel: &ChannelState,
    owed: &mut std::collections::VecDeque<CommandOutcome>,
) -> Result<()> {
    while let Some(outcome) = owed.front() {
        // One answered before it failed keeps that answer.
        if channel.outcome_of(outcome.id).is_none() {
            channel.answer_commands(outcome)?;
        }
        owed.pop_front();
    }
    Ok(())
}

/// Reconcile one claimed envelope: answered from what the journal holds of it
/// where a driver before this one got as far as its effects, and otherwise
/// judged — a valid `cancel` first preempting the notes outstanding to the nodes
/// it cancels.
#[allow(
    clippy::too_many_arguments,
    reason = "the body `reconcile_edits` runs per envelope: the run's record, journal, \
              state and channel, the launch it validates against, the dispatches in \
              flight, the delivery threads, and the envelope"
)]
fn reconcile_claimed(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    launch: &LaunchRecord,
    in_flight: &mut BTreeMap<String, Dispatch>,
    mut deliveries: Option<&mut NoteDeliveries>,
    envelope: crate::channel::QueuedCommands,
    compose: &mut Composer<'_>,
) -> Result<bool> {
    crate::review::failing(&format!("fail-envelope-{}", envelope.id))?;
    if let Some(deliveries) = deliveries.as_deref_mut() {
        if let Some(effect) = deliveries.evidence_of(envelope.id) {
            return answer_recovered(paths, journal, state, channel, &envelope, effect);
        }
        // Only a cancel its own envelope's validation would apply preempts
        // anything: one its author may not send, or one the record refuses, is
        // judged and answered exactly as any other envelope.
        let cancelled = cancelled_in(&envelope.commands);
        if !cancelled.is_empty()
            && validate_envelope(paths, state, &envelope, launch, in_flight)
                .0
                .iter()
                .all(std::result::Result::is_ok)
        {
            deliveries.preempt(paths, journal, state, in_flight, &cancelled, envelope.id)?;
        }
    }
    reconcile_envelope(
        paths, journal, state, channel, launch, in_flight, deliveries, envelope, compose,
    )
}

/// The answer envelope `id` is owed where its processing failed with `error`:
/// refused, with that failure as its reason — written by [`pay_owed`] unless it
/// was already answered before it failed, in which case that answer stands.
///
/// A claimed envelope is off the queue, so an envelope left unanswered is one its
/// submitter is told nothing about until a later driver takes the run over,
/// which is the silence that reads as a lost message.
fn refused_for_failure(paths: &RunPaths, id: u64, error: &Error) -> CommandOutcome {
    eprintln!(
        "onepipeline: run '{}': processing command envelope {id} failed, and it is answered \
         refused: {error}",
        paths.run
    );
    CommandOutcome {
        id,
        applied: false,
        reason: Some(format!(
            "the run's driver failed while processing this envelope: {error}"
        )),
        results: Vec::new(),
    }
}

/// Take back every command envelope a driver before this one claimed and never
/// answered, in claim order, with what the journal already holds of each, for
/// this driver to answer ahead of anything it claims itself — see [`Recovered`].
///
/// What a driver starting on a run calls once, before its first pass — and
/// what `reply` calls when it becomes the run's writer itself — because a
/// claim moves the queue's cursor past an envelope before anything answers it,
/// and a driver that dies between the two takes the only copy it held with
/// it. The cursor is never moved back: these are read off the channel's own
/// commands log, at or below the cursor, with no outcome line — the list
/// `status` names as claimed with no outcome. See
/// [`ChannelState::claimed_unanswered_records`].
///
/// **Each is applied at most once.** Every record an envelope's effects leave
/// names it — `edit-committed`, `command-accepted` and `edit-rejected` beside
/// their command, `note-shown` beside its note — so an envelope the journal
/// already carries a record of got as far as its effects and no further than
/// its outcome line: in its turn it is answered from that record — `applied`
/// for a commit, `refused` with the recorded reasons for a rejection — and
/// nothing of it is judged or offered to a conversation again. Where only some
/// of its commands have their record, the rest are committed from what its
/// writer wrote down before the first — see [`answer_recovered`] — so every
/// command of it is committed exactly once, and a live note its writer was still
/// delivering when it died is refused rather than offered a second time. An envelope with no such record had
/// no effect, so judging it now is its first judgment. A record no build
/// decodes is refused here, as it would be when claimed. A note a `cancel`
/// preempted is not among these: its refusal is already its outcome line.
///
/// Called only by the run's writer, holding the ownership lock, and only
/// before it has claimed or handed anything itself: an envelope this process
/// is holding behind a note, or delivering, has no outcome line either.
/// `docs/contract-divergences.md` entry 113 carries the rule as a proposal.
fn recover_claimed(
    paths: &RunPaths,
    journal: &mut Journal,
    channel: &ChannelState,
) -> Result<Recovered> {
    let mut recovered = Recovered::default();
    recover_queued(paths, journal, channel)?;
    prune_committing(paths, channel);
    let claimed = channel.claimed_unanswered_records();
    if claimed.is_empty() {
        return Ok(recovered);
    }
    let effects = EnvelopeEffects::of(paths);
    for record in claimed {
        match record {
            Claimed::Envelope(envelope) => {
                if let Some(effect) = effects.of_envelope(envelope.id) {
                    recovered.evidence.insert(envelope.id, effect);
                }
                recovered.envelopes.push_back(envelope);
            }
            // Refused whole wherever it falls: nothing of it applies, so no envelope
            // around it is judged against anything it did.
            Claimed::Undecodable(record) => match record
                .carries_id
                .then(|| effects.of_envelope(record.id))
                .flatten()
            {
                // Its refusal is journalled and surfaced; only the answer is owed.
                Some(_) => channel.answer_commands(&CommandOutcome {
                    id: record.id,
                    applied: false,
                    reason: Some(record.reason.clone()),
                    results: Vec::new(),
                })?,
                // llmlint: ignore[changed_behavior_has_e2e] a record claimed with nothing
                // of its refusal journalled is a driver killed between the claim and the
                // first write of `refuse_undecodable`, two adjacent statements no signal can
                // be timed into from outside the binary. The arm is the refusal every
                // claimed record already gets — `malformed_envelopes`' journeys drive it —
                // and `a_claimed_undecodable_record_is_answered_once_whether_or_not_its_refusal_was_journalled`
                // drives this call over a real channel and journal on disk.
                None => refuse_undecodable(paths, journal, channel, &record)?,
            },
        }
    }
    Ok(recovered)
}

/// Journal a refusal of every note a driver before this one handed to its
/// receiver's inbox, answered `queued`, and died before recording an answer for.
///
/// The envelope was answered as its notes were handed, so it is not among the
/// envelopes claimed with no outcome, and what tells a successor its notes may
/// still be owed a record is what [`hand_envelope`] wrote down for it, which a
/// driver removes once every receiver's answer is recorded — see
/// [`NoteDeliveries::finish`]. Each such note with no record of its own — taken,
/// refused, or withdrawn — is refused as [`unanswered_note`] says, since whether
/// its conversation read it is not known, and is never offered a second time.
/// The outcome its envelope was answered with is not written again.
fn recover_queued(paths: &RunPaths, journal: &mut Journal, channel: &ChannelState) -> Result<()> {
    let Ok(written) = std::fs::read_dir(paths.dir.join(COMMITTING)) else {
        return Ok(());
    };
    let mut effects: Option<EnvelopeEffects> = None;
    for file in written.flatten() {
        let path = file.path();
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.parse::<u64>().ok())
        else {
            continue;
        };
        let queued: Vec<usize> = channel
            .outcome_of(id)
            .map(|outcome| {
                outcome
                    .results
                    .iter()
                    .filter(|result| result.outcome == crate::channel::CommandVerdict::Queued)
                    .map(|result| result.index)
                    .collect()
            })
            .unwrap_or_default();
        let Some(envelope) = channel.commands_of(id).filter(|_| !queued.is_empty()) else {
            continue;
        };
        let effect = effects
            .get_or_insert_with(|| EnvelopeEffects::of(paths))
            .of_envelope(id)
            .unwrap_or_default();
        let mut recorded: Vec<Value> = effect
            .committed
            .into_iter()
            .map(|(command, _)| command)
            .chain(effect.rejected.into_iter().map(|(command, _)| command))
            .collect();
        let withdrawn = withdrawn_notes(paths, id, &envelope.commands);
        for index in queued {
            let Some(command @ Command::Note { id: node, .. }) = envelope.commands.get(index)
            else {
                continue;
            };
            let sent = json!(command);
            if let Some(at) = recorded.iter().position(|record| *record == sent) {
                recorded.remove(at);
                continue;
            }
            if withdrawn.contains(&index) {
                continue;
            }
            record_rejection(
                paths,
                journal,
                envelope.author.clone(),
                command,
                &unanswered_note(node),
                Some((id, index)),
            )?;
        }
        // llmlint: ignore[changed_behavior_has_e2e] a run directory this writer cannot
        // remove a file from is a host fault no verb makes; left behind, the next driver
        // finds every note of it recorded and journals nothing a second time.
        let _ = std::fs::remove_file(&path);
    }
    Ok(())
}

/// What a driver starting on a run takes back — see [`recover_claimed`]: every
/// envelope claimed before it and never answered, in claim order, and what the
/// journal already holds of each that got as far as its effects.
///
/// They are reconciled in that order, ahead of anything the driver claims, and an
/// envelope the journal holds evidence of is answered from it in its turn rather
/// than judged — so one that got as far as its effects never lands ahead of an
/// earlier one that did not.
#[derive(Debug, Default)]
pub(crate) struct Recovered {
    envelopes: std::collections::VecDeque<crate::channel::QueuedCommands>,
    evidence: BTreeMap<u64, Effect>,
}

/// Answer, in its turn, a recovered envelope the journal already holds `effect`
/// of: each command the journal holds a commit of is answered `applied`, and each
/// it holds a refusal of `refused` with the reason recorded; every other one is
/// committed now from what its writer wrote down before its first record — or,
/// for a live note its writer handed to a receiver that had not answered when it
/// died, refused, since whether that conversation read it is not known (see
/// [`unanswered_note`]). Where what the rest commits cannot be read, nothing is
/// answered, and it is surfaced (see [`unrecovered`]). An envelope whose only
/// records are refusals, with nothing written down for it, was refused before
/// anything of it was delivered, and is answered as it was then. `true` where it
/// committed anything now.
fn answer_recovered(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    envelope: &crate::channel::QueuedCommands,
    effect: Effect,
) -> Result<bool> {
    let Effect {
        mut committed,
        mut rejected,
    } = effect;
    let commands = &envelope.commands;
    let path = committing_path(paths, envelope.id);
    let written = read_committing(&path, envelope);
    if committed.is_empty() && !rejected.is_empty() && written.is_err() {
        channel.answer_commands(&refused_again(envelope.id, commands, rejected))?;
        return Ok(false);
    }
    let mut answers: Vec<Option<Answered>> = commands
        .iter()
        .map(|command| {
            let sent = json!(command);
            if let Some(at) = committed.iter().position(|(recorded, _)| *recorded == sent) {
                let (_, turn) = committed.remove(at);
                Some(Answered::Committed(turn))
            } else {
                rejected
                    .iter()
                    .position(|(recorded, _)| *recorded == sent)
                    .map(|at| Answered::Refused(rejected.remove(at).1))
            }
        })
        .collect();
    let recorded = answers.iter().filter(|answer| answer.is_some()).count();
    let mut changed = false;
    if recorded < commands.len() {
        let written = match written {
            Ok(written) => written,
            Err(why) => {
                // Left unanswered: what the rest of it commits could not be read.
                unrecovered(paths, journal, envelope, recorded, &path, &why)?;
                return Ok(false);
            }
        };
        let withdrawn = withdrawn_notes(paths, envelope.id, commands);
        for (index, ((command, operations), answer)) in commands
            .iter()
            .zip(&written.operations)
            .zip(answers.iter_mut())
            .enumerate()
            .filter(|(_, (_, answer))| answer.is_none())
        {
            *answer = Some(match (operations, command) {
                // Its withdrawal is its record, and the answer below is written
                // through it.
                (_, Command::Note { .. }) if withdrawn.contains(&index) => {
                    Answered::Refused(RecordedRefusal::Text(WITHDRAWN_LIVE.to_string()))
                }
                // Refused as it was delivered, and kept nothing of this command.
                (None, _) if written.course == Course::RefusedKeepingWithdrawals => {
                    Answered::Unapplied
                }
                (Some(operations), _) => {
                    // What the driver that died wrote down was approved when it wrote
                    // it, under a lock its death let go: asked again, as it is before
                    // any attestation is journalled.
                    let (hold, unapproved) = crate::human_items::runtime::hold_approvals(
                        paths,
                        &state.graph,
                        attested(operations),
                    )?;
                    // llmlint: ignore[changed_behavior_has_e2e] reached only where a driver died between two adjacent records of one envelope and a reopen undid the approval before its successor read the write-ahead, an instant no journey can time from outside the binary; the judgement is `hold_approvals`' own, which the two reopen-overtakes-attest journeys drive through both live commit paths.
                    if let Some((node, adapter)) = unapproved.first() {
                        drop(hold);
                        let error = edits::unapproved(node, adapter);
                        record_rejection(
                            paths,
                            journal,
                            envelope.author.clone(),
                            command,
                            &error,
                            Some((envelope.id, index)),
                        )?;
                        Answered::Refused(RecordedRefusal::of(&error))
                    } else {
                        commit_command(
                            paths,
                            journal,
                            state,
                            envelope.author.clone(),
                            envelope.provenance,
                            command,
                            operations,
                            &BTreeMap::new(),
                            envelope.id,
                        )?;
                        drop(hold);
                        changed = true;
                        Answered::Committed(turn_of(operations))
                    }
                }
                (None, Command::Note { id, .. }) => {
                    let error = unanswered_note(id);
                    record_rejection(
                        paths,
                        journal,
                        envelope.author.clone(),
                        command,
                        &error,
                        Some((envelope.id, index)),
                    )?;
                    Answered::Refused(RecordedRefusal::of(&error))
                }
                // llmlint: ignore[changed_behavior_has_e2e] only a note is ever written down
                // with no operations, so no write-ahead a build makes reaches this; it keeps a
                // file edited into that shape from being read as a commit.
                (None, _) => {
                    unrecovered(
                        paths,
                        journal,
                        envelope,
                        recorded,
                        &path,
                        "it names no operations for a command that is not a note",
                    )?;
                    return Ok(false);
                }
            });
        }
    }
    channel.answer_commands(&crate::withdrawal::as_withdrawn(
        paths,
        answered_envelope(envelope.id, commands, &answers),
    )?)?;
    Ok(changed)
}

/// What the journal says one command envelope's effects were: each command it
/// holds a commit or acceptance of, and each it holds a refusal of, as sent.
#[derive(Debug, Clone, PartialEq, Default)]
struct Effect {
    /// Each command committed or accepted, as recorded, in record order, with how
    /// the live turn that took it took it where it is a note one did.
    committed: Vec<(Value, Option<crate::note::NoteTurn>)>,
    /// Each command refused, as recorded with the reason its submitter was
    /// owed, in record order.
    rejected: Vec<(Value, RecordedRefusal)>,
}

/// Every record of the run's journal that names the command envelope it came
/// in, by that envelope — what [`recover_claimed`] answers an envelope from.
///
/// A record written before records named their envelope names none, and is
/// passed over: what it says is no envelope's evidence.
struct EnvelopeEffects(BTreeMap<u64, Effect>);

impl EnvelopeEffects {
    fn of(paths: &RunPaths) -> Self {
        let mut effects: BTreeMap<u64, Effect> = BTreeMap::new();
        for record in journal::read(&paths.journal()) {
            match Evidence::of(&record) {
                Some(Evidence::Rejected {
                    envelope,
                    command,
                    reason,
                }) => effects
                    .entry(envelope)
                    .or_default()
                    .rejected
                    .push((command, reason)),
                Some(Evidence::Applied {
                    envelope,
                    command,
                    turn,
                }) => {
                    let effect = effects.entry(envelope).or_default();
                    effect
                        .committed
                        .extend(command.map(|command| (command, turn)));
                }
                None => {}
            }
        }
        Self(effects)
    }

    fn of_envelope(&self, id: u64) -> Option<Effect> {
        self.0.get(&id).cloned()
    }
}

/// What one journal record says of the envelope it names, read through its
/// kind's own payload type: a record of this engine's that does not decode as
/// one — a field missing or of the wrong kind — is no envelope's evidence, so an
/// envelope it names is judged rather than answered from it.
enum Evidence {
    /// A commit or acceptance of one command, as sent, or a presentation of one
    /// of its notes, which is no command's record.
    Applied {
        envelope: u64,
        command: Option<Value>,
        /// How the live turn that took it took it, where the record is of a note
        /// one did.
        turn: Option<crate::note::NoteTurn>,
    },
    /// One command refused: the command as sent, and the reason recorded.
    Rejected {
        envelope: u64,
        command: Value,
        reason: RecordedRefusal,
    },
}

impl Evidence {
    fn of(record: &Envelope) -> Option<Self> {
        if record.source != crate::event::Source::Pipeline {
            return None;
        }
        let payload = Value::Object(record.payload.clone());
        let applied = |envelope: Option<u64>, command: Option<serde_json::Map<String, Value>>| {
            envelope.map(|envelope| Self::Applied {
                envelope,
                command: command.map(Value::Object),
                turn: None,
            })
        };
        match journal::PipelineKind::from_wire(&record.kind)? {
            journal::PipelineKind::EditCommitted => {
                let committed =
                    serde_json::from_value::<crate::payload::EditCommitted>(payload).ok()?;
                let turn = serde_json::from_value::<Vec<edits::Operation>>(Value::Array(
                    committed
                        .operations
                        .into_iter()
                        .map(Value::Object)
                        .collect(),
                ))
                .ok()
                .and_then(|operations| turn_of(&operations));
                applied(committed.envelope, Some(committed.command)).map(|applied| match applied {
                    Self::Applied {
                        envelope, command, ..
                    } => Self::Applied {
                        envelope,
                        command,
                        turn,
                    },
                    rejected @ Self::Rejected { .. } => rejected,
                })
            }
            journal::PipelineKind::CommandAccepted => {
                let accepted =
                    serde_json::from_value::<crate::payload::CommandAccepted>(payload).ok()?;
                applied(accepted.envelope, Some(accepted.command))
            }
            // The migration a driver appended for a queued `hook migrate`, so a driver
            // that died before answering it is answered from its record rather than
            // migrating the hook a second time.
            journal::PipelineKind::HookMigrated => {
                let migrated =
                    serde_json::from_value::<crate::payload::HookMigrated>(payload).ok()?;
                let command = match serde_json::to_value(Command::MigrateHook {
                    hook: migrated.hook,
                    to: migrated.to,
                    reason: migrated.reason,
                }) {
                    Ok(Value::Object(command)) => command,
                    Ok(_) | Err(_) => return None,
                };
                applied(migrated.envelope, Some(command))
            }
            // llmlint: ignore[changed_behavior_has_e2e] a `note-shown` is written only
            // after the `edit-committed` of the delivery it confirms, so no journal a
            // build writes holds one naming an envelope without that envelope's commit,
            // which `an_envelope_journalled_and_never_answered_is_answered_from_the_journal_and_not_applied_again`
            // already answers from. It is read as evidence so a note shown is never
            // delivered again whatever else of its record survived.
            journal::PipelineKind::NoteShown => applied(
                serde_json::from_value::<crate::payload::NoteShown>(payload)
                    .ok()?
                    .envelope,
                None,
            ),
            journal::PipelineKind::EditRejected => {
                let rejected =
                    serde_json::from_value::<crate::payload::EditRejected>(payload).ok()?;
                Some(Self::Rejected {
                    envelope: rejected.envelope?,
                    command: Value::Object(rejected.command),
                    reason: match rejected.refusal {
                        Some(refusal) => RecordedRefusal::Typed(refusal),
                        None => RecordedRefusal::Text(rejected.reason),
                    },
                })
            }
            _ => None,
        }
    }
}

/// The answer a refused envelope was owed, rebuilt from its journalled
/// rejections: each command recorded as refused is answered with the reason
/// recorded beside it, and every other one as validated and not applied —
/// exactly the words [`refused_envelope`] gave them the first time.
fn refused_again(
    id: u64,
    commands: &[Command],
    mut rejections: Vec<(Value, RecordedRefusal)>,
) -> CommandOutcome {
    let evaluated: Vec<std::result::Result<Staged, RecordedRefusal>> = commands
        .iter()
        .map(|command| {
            let sent = json!(command);
            match rejections
                .iter()
                .position(|(recorded, _)| *recorded == sent)
            {
                Some(at) => Err(rejections.remove(at).1),
                None => Ok(Staged::Compiled(Vec::new())),
            }
        })
        .collect();
    refused_envelope(id, commands, &evaluated)
}

/// Judge one claimed envelope no outstanding delivery holds, and apply it or
/// answer its refusal — or, where it offers a note, hand it to `deliveries`.
///
/// `true` where it was applied on this pass, which moves the run.
#[allow(
    clippy::too_many_arguments,
    reason = "the body `reconcile_edits` ran inline: the run's record, journal, state and \
              channel, the launch it validates against, the dispatches in flight, the \
              delivery threads, the envelope, and what composes a dispatch's task"
)]
fn reconcile_envelope(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    launch: &LaunchRecord,
    in_flight: &mut BTreeMap<String, Dispatch>,
    deliveries: Option<&mut NoteDeliveries>,
    envelope: crate::channel::QueuedCommands,
    compose: &mut Composer<'_>,
) -> Result<bool> {
    if envelope.commands == [Command::Readjust {}] {
        let result = channel
            .allows(envelope.author.clone(), &Command::Readjust {})
            .and_then(|()| {
                crate::readjust::run(
                    paths,
                    journal,
                    state,
                    crate::payload::ReadjustTrigger::Readjust,
                )
            })
            .and_then(|detection| {
                crate::review::failpoint("after-readjust")?;
                match detection.failed() {
                    Some(failed) => Err(Error::Sibling {
                        tool: "onevcs",
                        message: failed,
                    }),
                    None => Ok(()),
                }
            });
        channel.answer_commands(&CommandOutcome {
            id: envelope.id,
            applied: result.is_ok(),
            reason: result.err().map(|error| error.to_string()),
            results: Vec::new(),
        })?;
        return Ok(true);
    }
    // Applying a `rework` readjusts first, so a node found landed is refused for it and
    // its replacement is placed on what has landed.
    if envelope
        .commands
        .iter()
        .any(|command| matches!(command, Command::Rework { .. }))
        && !state.readjust.read_this_pass
    {
        crate::readjust::run(
            paths,
            journal,
            state,
            crate::payload::ReadjustTrigger::Rework,
        )?;
    }
    if envelope.commands == [Command::Review {}] {
        let result = channel
            .allows(envelope.author.clone(), &Command::Review {})
            .and_then(|()| crate::review::pass(paths, state, journal));
        channel.answer_commands(&CommandOutcome {
            id: envelope.id,
            applied: result.is_ok(),
            reason: result.err().map(|error| error.to_string()),
            results: Vec::new(),
        })?;
        return Ok(false);
    }
    // A hook migration `onepipeline hook migrate` queued for this driver: appended by
    // this process, the run's single writer, and folded at once so every envelope and
    // dispatch after it runs the replacement. It changes no graph.
    if let [command @ Command::MigrateHook { hook, to, reason }] = envelope.commands.as_slice() {
        let result = channel
            .allows(envelope.author.clone(), command)
            .and_then(|()| {
                crate::hookmigrate::apply(
                    paths,
                    journal,
                    launch,
                    &state.migrated_hooks,
                    *hook,
                    to,
                    reason,
                    envelope.author.clone(),
                    envelope.provenance,
                    Some(envelope.id),
                )
            });
        if result.is_ok() {
            state.refresh(paths);
        }
        channel.answer_commands(&CommandOutcome {
            id: envelope.id,
            applied: result.is_ok(),
            reason: result.err().map(|error| error.to_string()),
            results: Vec::new(),
        })?;
        return Ok(false);
    }
    // The hooks in force: the launch's own, with the latest migration of each.
    let migrated;
    let launch = if state.migrated_hooks.is_empty() {
        launch
    } else {
        migrated = crate::hookmigrate::in_force(launch.clone(), &state.migrated_hooks);
        &migrated
    };
    let author = envelope.author.clone();
    let commands = &envelope.commands;

    let (evaluated, staged_state) = validate_envelope(paths, state, &envelope, launch, in_flight);
    let staged = match all_or_each_ruling(seated(
        paths,
        envelope.id,
        commands,
        evaluated,
        deliveries.as_deref(),
    )) {
        Ok(staged) => staged,
        Err(evaluated) => {
            // Every command that refused is recorded on its own, because
            // every one of them was judged on its own: a planner reading the
            // journal afterwards has each refusal rather than the first.
            // Nothing else of the envelope is in the record, because nothing
            // else of it happened.
            for (index, (command, ruling)) in commands.iter().zip(&evaluated).enumerate() {
                if let Err(error) = ruling {
                    record_rejection(
                        paths,
                        journal,
                        author.clone(),
                        command,
                        error,
                        Some((envelope.id, index)),
                    )?;
                }
            }
            crate::review::failpoint("after-edit-rejected")?;
            answer_through_withdrawals(
                paths,
                channel,
                commands,
                refused_envelope(envelope.id, commands, &evaluated),
            )?;
            return Ok(false);
        }
    };

    // Every node the envelope introduces or changes, offered to the plan-edit hook the run's
    // launch named, with the task its next dispatch would be given from the run as the
    // envelope leaves it — after every command passed the engine's own checks, and before
    // anything of it is delivered, applied or journalled as an edit. A refusal is the whole
    // envelope's, recorded against the command that named the node.
    if let Err((index, error, account)) =
        crate::planedit::judge(paths, launch, commands, &staged_state.graph, &mut |node| {
            compose(&staged_state, node)
        })
    {
        record_accounted_rejection(
            paths,
            journal,
            author.clone(),
            &commands[index],
            &error,
            &account,
            Some((envelope.id, index)),
        )?;
        let mut evaluated: Vec<std::result::Result<Staged, Error>> =
            staged.into_iter().map(Ok).collect();
        evaluated[index] = Err(error);
        answer_through_withdrawals(
            paths,
            channel,
            commands,
            refused_envelope(envelope.id, commands, &evaluated),
        )?;
        return Ok(false);
    }

    // The instant before any note of the envelope is offered, against which
    // the stream is read afterwards: a turn that opened before it cannot be
    // the presentation of a note offered after it.
    let offered_at = sys::now_millis();
    if let Some(deliveries) =
        deliveries.filter(|_| staged.iter().any(|step| matches!(step, Staged::Note(_))))
    {
        return hand_envelope(
            paths, journal, state, channel, in_flight, deliveries, envelope, offered_at, staged,
        );
    }
    let delivered = deliver_envelope(staged, None);
    record_delivered(
        paths,
        journal,
        state,
        channel,
        NoteAnswer {
            envelope,
            offered_at,
            delivered,
        },
        in_flight,
        &[],
    )
}

/// One envelope's validation, with each note a committed `withdraw-note` already
/// took back staged as [`Staged::Withdrawn`], and each `withdraw-note` of a live
/// note seated on the delivery holding that note — see [`TakeBack`].
///
/// A note is withdrawn here while its envelope was held unjudged behind another,
/// so it is offered to nobody and whatever its own validation said is moot. A
/// live note no delivery of `deliveries` holds and no driver before this one
/// claimed is in such an envelope, and its withdrawal needs no seat.
fn seated(
    paths: &RunPaths,
    id: u64,
    commands: &[Command],
    evaluated: Vec<std::result::Result<Staged, Error>>,
    deliveries: Option<&NoteDeliveries>,
) -> Vec<std::result::Result<Staged, Error>> {
    let withdrawn = withdrawn_notes(paths, id, commands);
    evaluated
        .into_iter()
        .enumerate()
        .map(|(index, ruling)| match ruling {
            _ if withdrawn.contains(&index) => Ok(Staged::Withdrawn),
            Ok(Staged::TakeBack(take_back)) => match deliveries {
                Some(deliveries) => deliveries
                    .seat(*take_back)
                    .map(Box::new)
                    .map(Staged::TakeBack),
                None => Ok(Staged::TakeBack(take_back)),
            },
            other => other,
        })
        .collect()
}

/// The positions of envelope `id`'s notes a committed `withdraw-note` took back.
/// Read only where the envelope carries a note at all.
///
/// The journal's withdrawals, and those a write-ahead still names: a live note
/// is taken back before its withdrawal is journalled, so a driver that died
/// between the two left the withdrawal written down and not yet recorded, and a
/// note it took back is never offered again while the driver taking the run
/// over has still to commit it — see [`refused_keeping_withdrawals`].
fn withdrawn_notes(paths: &RunPaths, id: u64, commands: &[Command]) -> BTreeSet<usize> {
    if !commands
        .iter()
        .any(|command| matches!(command, Command::Note { .. }))
    {
        return BTreeSet::new();
    }
    let mut withdrawn = crate::withdrawal::withdrawn_from(paths, id);
    withdrawn.extend(written_down_withdrawals(paths, id));
    withdrawn
}

/// The positions of envelope `id`'s notes a write-ahead of another envelope names
/// a live withdrawal of.
///
/// Each write-ahead is read as recovery reads it — through [`read_committing`],
/// against the queued envelope its name says it is for — and a withdrawal counts
/// only where the command it is written down beside is a `withdraw-note` naming
/// that very note. A write-ahead that fails either check names none — which only
/// a run directory edited by hand holds, so `only_a_valid_write_ahead_names_a_withdrawal_to_skip`
/// holds each refusal over a real run directory and channel rather than a journey.
fn written_down_withdrawals(paths: &RunPaths, id: u64) -> BTreeSet<usize> {
    let Ok(written) = std::fs::read_dir(paths.dir.join(COMMITTING)) else {
        return BTreeSet::new();
    };
    let channel = ChannelState::new(paths);
    let mut withdrawn = BTreeSet::new();
    for file in written.flatten() {
        let path = file.path();
        let Some(queued) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.parse::<u64>().ok())
            .and_then(|by| channel.commands_of(by))
        else {
            continue;
        };
        let Ok(committing) = read_committing(&path, &queued) else {
            continue;
        };
        for (command, operations) in queued.commands.iter().zip(&committing.operations) {
            for operation in operations.iter().flatten() {
                if let edits::Operation::NoteWithdrawn {
                    envelope, index, ..
                } = operation
                {
                    if *envelope == id && withdraws_as_written(command, operation) {
                        withdrawn.extend(usize::try_from(*index).ok());
                    }
                }
            }
        }
    }
    withdrawn
}

/// Answer an envelope with `outcome`, each of its notes a committed withdrawal
/// took back answered refused, carrying why.
fn answer_through_withdrawals(
    paths: &RunPaths,
    channel: &ChannelState,
    commands: &[Command],
    outcome: CommandOutcome,
) -> Result<()> {
    if commands
        .iter()
        .any(|command| matches!(command, Command::Note { .. }))
    {
        channel.answer_commands(&crate::withdrawal::as_withdrawn(paths, outcome)?)
    } else {
        channel.answer_commands(&outcome)
    }
}

/// Phases 2 and 3 of one envelope that offers a live note, with a loop to hand
/// its notes to: everything but its notes is delivered and committed now, in
/// command order, and its notes are handed to their receivers — see
/// [`NoteDeliveries::hand`].
///
/// Committed now rather than once the notes are answered because nothing about
/// them waits on a conversation: a note stages nothing the commands after it are
/// validated against, so they were judged exactly as they commit. That is what
/// lets an envelope claimed later, naming only what those commands name, be
/// judged at once without overtaking them — the only thing of this envelope
/// still outstanding is each receiver's note, and only those receivers hold
/// anything. A retitle among them that the host refuses refuses the envelope
/// whole, before any note is offered.
///
/// # The window this leaves
///
/// A note's conversation can refuse it — the reach-nobody refusal, for a note
/// nothing took and nothing can carry — after the commands beside it committed
/// and after another receiver took its own. What committed stays committed, and
/// the envelope's one outcome says so command by command: `applied` for each that
/// committed, `refused` for each that refused — see [`answered_envelope`].
#[allow(
    clippy::too_many_arguments,
    reason = "the run's record, journal, state and channel, the dispatches in flight, \
              the delivery threads, the envelope with the instant it is offered at, and \
              its validated commands"
)]
fn hand_envelope(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    in_flight: &mut BTreeMap<String, Dispatch>,
    deliveries: &mut NoteDeliveries,
    envelope: crate::channel::QueuedCommands,
    offered_at: u64,
    staged: Vec<Staged>,
) -> Result<bool> {
    let id = envelope.id;
    let commands = &envelope.commands;
    let mut notes = Vec::new();
    let mut ruled: Vec<Option<std::result::Result<Delivery, Error>>> =
        Vec::with_capacity(staged.len());
    for (index, step) in staged.into_iter().enumerate() {
        match step {
            Staged::Note(note) => {
                notes.push((index, note));
                ruled.push(None);
            }
            Staged::Withdrawn => ruled.push(Some(Ok(Delivery::Withdrawn))),
            // llmlint: ignore[changed_behavior_has_e2e] a command after a retitle the host
            // refused, in an envelope that also offers a live note, needs a host refusing one
            // retitle within a reply — the residue `commits_of` already declines to drive; the
            // refusal itself is `tests/e2e/rework.rs`'s, through the same `refused_envelope`.
            _ if ruled.iter().flatten().any(std::result::Result::is_err) => {
                ruled.push(Some(Ok(Delivery::NotAttempted)));
            }
            other => {
                let seated = is_seated(&other);
                ruled.push(Some(
                    commits_of(other).map(|operations| delivered_as(seated, operations)),
                ));
            }
        }
    }
    // llmlint: ignore-block[changed_behavior_has_e2e] a retitle the host refuses beside a live
    // note is the same host refusal `tests/e2e/rework.rs` drives for a retitle on its own,
    // answered through the same `refused_envelope`; arranging it beside a held note needs the
    // fake host to refuse one call of a reply and not the next, which `commits_of` declines.
    if ruled.iter().flatten().any(std::result::Result::is_err) {
        // Nothing of it is journalled but a live note it already took back, and
        // no note of it is offered.
        let evaluated: Vec<std::result::Result<Delivery, Error>> = ruled
            .into_iter()
            .map(|ruling| ruling.unwrap_or(Ok(Delivery::NotAttempted)))
            .collect();
        return refused_keeping_withdrawals(
            paths, journal, state, channel, in_flight, &envelope, &evaluated,
        );
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // Written down before its first record, with no operations for its notes:
    // a driver that dies before a receiver answers leaves its successor what
    // the rest committed, and which commands were notes still outstanding — see
    // [`answer_recovered`] and [`recover_queued`]. Written for an envelope of one
    // note too, since its outcome is written before that note is answered, and
    // removed once its last receiver's answer is on the record.
    let committing = Committing {
        course: Course::Delivered,
        envelope: id,
        operations: ruled
            .iter()
            .enumerate()
            .map(|(index, ruling)| match ruling {
                // A withdrawn note's record is its withdrawal's.
                Some(Ok(Delivery::Withdrawn)) => None,
                Some(Ok(delivery)) => Some(from_envelope(
                    delivery.committed(),
                    id,
                    index,
                    envelope.provenance,
                )),
                _ => None,
            })
            .collect(),
    };
    ledger::write_json(&committing_path(paths, id), &committing)?;
    let mut answers: Vec<Option<Answered>> = ruled
        .iter()
        .map(|ruling| {
            matches!(ruling, Some(Ok(Delivery::Withdrawn)))
                .then(|| Answered::Refused(RecordedRefusal::Text(WITHDRAWN_LIVE.to_string())))
        })
        .collect();
    let mut changed = false;
    for ((command, operations), answer) in commands
        .iter()
        .zip(&committing.operations)
        .zip(answers.iter_mut())
    {
        let Some(operations) = operations else {
            continue;
        };
        commit_command(
            paths,
            journal,
            state,
            envelope.author.clone(),
            envelope.provenance,
            command,
            operations,
            in_flight,
            id,
        )?;
        watch_presentations(
            paths,
            journal,
            operations,
            in_flight,
            Presented {
                offered_at,
                envelope: id,
            },
            &[],
        )?;
        *answer = Some(Answered::Committed(turn_of(operations)));
        changed = true;
    }
    // Answered now, on the pass that hands its notes off, with each note
    // `queued` in its receiver's inbox: what that receiver's turn later makes
    // of it is its own record, and never rewrites this answer.
    let mut handed = answers.clone();
    for (index, _) in &notes {
        if let Some(slot) = handed.get_mut(*index) {
            *slot = Some(Answered::Queued);
        }
    }
    answer_through_withdrawals(
        paths,
        channel,
        commands,
        answered_envelope(id, commands, &handed),
    )?;
    deliveries.hand(envelope, notes, answers, offered_at);
    Ok(changed)
}

/// The nodes an envelope's `cancel` commands park, which is what preempts a
/// live note waiting on one of them — see [`reconcile_edits`].
fn cancelled_in(commands: &[Command]) -> BTreeSet<String> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Cancel { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// The refusal a live note into node `id` is answered with when envelope `by`
/// cancels that node before the note is delivered.
fn preempted_note(id: &str, by: u64) -> Error {
    Error::Refused(format!(
        "preempted by envelope {by}, which cancels node '{id}': this live note was still \
         waiting on that node's turn, and is not delivered"
    ))
}

/// Answer an envelope a command of refused at delivery, journalling each refusal
/// — and committing, before anything else, each live note a `withdraw-note` of
/// it already took back from its delivery.
///
/// A conversation has no undo: a note its withdrawer took back is never
/// presented to any turn, whatever the commands after it then say. So that
/// withdrawal is recorded as it happened — its `note-withdrawn` committed once,
/// and the note's own envelope answered refused carrying its reason — and the
/// envelope is answered **applied in part**: each such withdrawal `applied`,
/// each command that refused `refused`, and every other command `validated`,
/// having had no effect. Where none took a note back, the envelope is refused
/// whole, as any is.
#[allow(
    clippy::too_many_arguments,
    reason = "the run's record, journal, state and channel, the dispatches in flight, \
              the envelope, and what its delivery phase answered"
)]
fn refused_keeping_withdrawals(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    in_flight: &mut BTreeMap<String, Dispatch>,
    envelope: &crate::channel::QueuedCommands,
    evaluated: &[std::result::Result<Delivery, Error>],
) -> Result<bool> {
    let commands = &envelope.commands;
    let author = envelope.author.clone();
    let kept = evaluated
        .iter()
        .any(|ruling| matches!(ruling, Ok(Delivery::TakenBack(_))));
    // Written down before its first record, as any envelope of several is: a
    // driver that dies between them answers it from this and the journal —
    // each kept withdrawal committed once, and the rest refused or of no effect.
    if kept && commands.len() > 1 {
        let committing = Committing {
            envelope: envelope.id,
            operations: evaluated
                .iter()
                .map(|ruling| match ruling {
                    Ok(Delivery::TakenBack(operations)) => Some(operations.clone()),
                    _ => None,
                })
                .collect(),
            course: Course::RefusedKeepingWithdrawals,
        };
        ledger::write_json(&committing_path(paths, envelope.id), &committing)?;
    }
    let mut answers = Vec::with_capacity(commands.len());
    for (index, (command, ruling)) in commands.iter().zip(evaluated).enumerate() {
        answers.push(match ruling {
            Err(error) => {
                record_rejection(
                    paths,
                    journal,
                    author.clone(),
                    command,
                    error,
                    Some((envelope.id, index)),
                )?;
                Answered::Refused(RecordedRefusal::of(error))
            }
            Ok(Delivery::TakenBack(_)) => Answered::Committed(None),
            Ok(_) => Answered::Unapplied,
        });
    }
    crate::review::failpoint("after-edit-rejected")?;
    for (command, ruling) in commands.iter().zip(evaluated) {
        if let Ok(Delivery::TakenBack(operations)) = ruling {
            commit_command(
                paths,
                journal,
                state,
                author.clone(),
                envelope.provenance,
                command,
                operations,
                in_flight,
                envelope.id,
            )?;
        }
    }
    let outcome = if kept {
        partly_applied(envelope.id, commands, &answers)
    } else {
        refused_envelope(envelope.id, commands, evaluated)
    };
    answer_through_withdrawals(paths, channel, commands, outcome)?;
    Ok(kept)
}

/// Phase 3 of one envelope: journal what its delivery phase answered, and answer
/// its submitter.
///
/// The same whether the delivery ran inline or on the delivery thread, which is
/// what keeps the record a note leaves identical however long its conversation
/// took to answer. `witnessed` is what the stream relayed of the addressed
/// conversations while the answer was outstanding — see
/// [`NoteDeliveries::witnessed`] — and is empty for a delivery that ran inline,
/// where nothing could be relayed in between.
///
/// `true` where the envelope was applied, which moves the run.
fn record_delivered(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    channel: &ChannelState,
    answer: NoteAnswer,
    in_flight: &mut BTreeMap<String, Dispatch>,
    witnessed: &[Envelope],
) -> Result<bool> {
    let NoteAnswer {
        envelope,
        offered_at,
        delivered,
    } = answer;
    let author = envelope.author.clone();
    let commands = &envelope.commands;
    // An attestation of an approval-bearing step was judged against its item as it
    // stood when the envelope was validated. It is judged again here, under the item
    // store's lock and held until it is journalled, so a reopen that undid the
    // approval in between refuses it rather than being followed by it.
    let (hold, unapproved) = crate::human_items::runtime::hold_approvals(
        paths,
        &state.graph,
        delivered
            .iter()
            .flatten()
            .flat_map(|delivery| attested(delivery.committed())),
    )?;
    let delivered: Vec<std::result::Result<Delivery, Error>> = delivered
        .into_iter()
        .map(|ruling| {
            let delivery = ruling?;
            let refused = attested(delivery.committed())
                .find_map(|node| unapproved.iter().find(|(held, _)| held == node))
                .map(|(node, adapter)| edits::unapproved(node, adapter));
            refused.map_or(Ok(delivery), Err)
        })
        .collect();
    let delivered = match all_or_each_ruling(delivered) {
        Ok(delivered) => delivered,
        Err(evaluated) => {
            drop(hold);
            return refused_keeping_withdrawals(
                paths, journal, state, channel, in_flight, &envelope, &evaluated,
            );
        }
    };

    // Everything the envelope commits, written down before the first record of
    // it is: its commands are journalled one record each, and a driver that dies
    // between two of them leaves its successor the rest to commit from here —
    // see [`answer_recovered`]. One command is one record, which nothing can
    // leave half written, so only an envelope of several is written down.
    let committing = Committing {
        course: Course::Delivered,
        envelope: envelope.id,
        operations: delivered
            .iter()
            .enumerate()
            .map(|(index, delivery)| {
                Some(from_envelope(
                    delivery.committed(),
                    envelope.id,
                    index,
                    envelope.provenance,
                ))
            })
            .collect(),
    };
    if commands.len() > 1 {
        ledger::write_json(&committing_path(paths, envelope.id), &committing)?;
    }
    for ((command, operations), delivery) in
        commands.iter().zip(&committing.operations).zip(&delivered)
    {
        // A withdrawn note's record is its withdrawal's.
        if matches!(delivery, Delivery::Withdrawn) {
            continue;
        }
        let operations = operations.as_deref().unwrap_or_default();
        commit_command(
            paths,
            journal,
            state,
            author.clone(),
            envelope.provenance,
            command,
            operations,
            in_flight,
            envelope.id,
        )?;
        watch_presentations(
            paths,
            journal,
            operations,
            in_flight,
            Presented {
                offered_at,
                envelope: envelope.id,
            },
            witnessed,
        )?;
    }
    // Journalled, so a reopen now finds the step attested.
    drop(hold);
    let turns: Vec<Option<crate::note::NoteTurn>> = committing
        .operations
        .iter()
        .map(|operations| operations.as_deref().and_then(turn_of))
        .collect();
    answer_through_withdrawals(
        paths,
        channel,
        commands,
        applied_envelope(envelope.id, commands, &turns),
    )?;
    Ok(!commands.is_empty())
}

/// The nodes `operations` attest.
pub(crate) fn attested(operations: &[edits::Operation]) -> impl Iterator<Item = &str> {
    operations.iter().filter_map(|operation| match operation {
        edits::Operation::HumanAttested { node } => Some(node.as_str()),
        _ => None,
    })
}

/// The directory, under the run's own, each envelope of several commands is
/// written down in before its first record — one file per envelope, named by its
/// id, so committing one envelope never overwrites what another still needs.
/// A file stays until a driver starting on the run finds its envelope answered —
/// see [`prune_committing`] — which is what keeps it for the driver that has to
/// finish that envelope.
const COMMITTING: &str = "committing";

fn committing_path(paths: &RunPaths, envelope: u64) -> std::path::PathBuf {
    paths.dir.join(COMMITTING).join(format!("{envelope}.json"))
}

/// Remove what was written down for every envelope the outcome log answers.
///
/// Read off the outcome log as it stands, so a log this reader cannot read
/// answers nothing and removes nothing.
fn prune_committing(paths: &RunPaths, channel: &ChannelState) {
    let Ok(written) = std::fs::read_dir(paths.dir.join(COMMITTING)) else {
        return;
    };
    let answered: BTreeSet<u64> = channel
        .outcomes()
        .iter()
        .map(|outcome| outcome.id)
        .collect();
    for file in written.flatten() {
        let path = file.path();
        let id = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.parse::<u64>().ok());
        if id.is_some_and(|id| answered.contains(&id)) {
            // llmlint: ignore[changed_behavior_has_e2e] a file in the run's own
            // directory this writer cannot remove is a host fault no verb makes; left
            // behind, it names an envelope already answered and is never read again.
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The operations each command of one envelope commits, in command order, as
/// the delivery phase answered them — what a driver taking the run over commits
/// the rest of an envelope from when its predecessor died part way through.
///
/// `null` for a live note handed to its receiver, whose operations are its
/// conversation's answer and are not known when this is written: a driver that
/// finds one with no record of its own knows it was still being delivered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Committing {
    envelope: u64,
    operations: Vec<Option<Vec<edits::Operation>>>,
    /// How the envelope's delivery phase ended. Omitted where it delivered.
    #[serde(default, skip_serializing_if = "Course::delivered")]
    course: Course,
}

/// How an envelope's delivery phase ended, as its writer wrote it down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Course {
    /// Every command it reached committed: each listed operation is committed.
    #[default]
    Delivered,
    /// A command of it refused as it was delivered. What it commits is only each
    /// live note a `withdraw-note` of it already took back, which is all a
    /// listed operation may be — [`read_committing`] refuses anything else —
    /// and its `null` commands refused or had no effect: see
    /// [`refused_keeping_withdrawals`].
    RefusedKeepingWithdrawals,
}

impl Course {
    fn delivered(&self) -> bool {
        *self == Self::Delivered
    }
}

/// Whether `operation` is a withdrawal of the very note `command` — a
/// `withdraw-note` — names: what a write-ahead may list beside that command.
fn withdraws_as_written(command: &Command, operation: &edits::Operation) -> bool {
    let (
        Command::WithdrawNote {
            envelope: named,
            index: at,
            ..
        },
        edits::Operation::NoteWithdrawn {
            envelope, index, ..
        },
    ) = (command, operation)
    else {
        return false;
    };
    index == at && named.trim().parse::<u64>().ok() == Some(*envelope)
}

/// Whether `operations` is one live withdrawal: all a command of an envelope
/// refused at delivery may have committed.
fn is_a_kept_withdrawal(operations: &[edits::Operation]) -> bool {
    matches!(
        operations,
        [edits::Operation::NoteWithdrawn {
            from: crate::note::WithdrawnFrom::Live,
            ..
        }]
    )
}

/// What `envelope`'s writer wrote down before journalling its first record, or
/// why that cannot be read.
fn read_committing(
    path: &std::path::Path,
    envelope: &crate::channel::QueuedCommands,
) -> std::result::Result<Committing, String> {
    std::fs::read_to_string(path)
        .map_err(|failure| failure.to_string())
        .and_then(|text| {
            serde_json::from_str::<Committing>(&text).map_err(|failure| failure.to_string())
        })
        .and_then(|written| {
            // llmlint: ignore[changed_behavior_has_e2e] only a file edited by hand carries
            // anything but a live withdrawal under this course — no verb, driver or death writes
            // one — so a journey reaching it would prove the fixture; it is the trust boundary
            // that keeps such a file from being committed as though a withdrawal kept it, held
            // by `a_refused_envelopes_write_ahead_lists_only_kept_withdrawals`.
            if written.course == Course::RefusedKeepingWithdrawals
                && !envelope.commands.iter().zip(&written.operations).all(
                    |(command, operations)| {
                        operations.as_deref().is_none_or(|operations| {
                            is_a_kept_withdrawal(operations)
                                && operations
                                    .iter()
                                    .all(|operation| withdraws_as_written(command, operation))
                        })
                    },
                )
            {
                return Err(
                    "it was refused at delivery and names operations other than a live \
                     withdrawal it kept beside the `withdraw-note` naming that note"
                        .to_string(),
                );
            }
            if written.envelope == envelope.id
                && written.operations.len() == envelope.commands.len()
            {
                Ok(written)
            } else {
                Err(format!(
                    "it names envelope {} with {} commands",
                    written.envelope,
                    written.operations.len()
                ))
            }
        })
}

/// The refusal a recovered envelope's live note is answered with when the
/// driver that handed it died before its receiver answered.
fn unanswered_note(id: &str) -> Error {
    Error::Refused(format!(
        "the driver delivering this live note to node '{id}' exited before that node's \
         conversation answered it, so whether it was read is not known and nothing of it is \
         in the run's record; resend it if it is still wanted"
    ))
}

/// Say that a recovered envelope could not be finished: only its first
/// `committed` commands have their record, and what the rest commit cannot be
/// read from `path` — `why`. It is left unanswered, so its submitter is told
/// nothing false, `status` goes on naming it claimed with no outcome, and the
/// next driver starting on the run tries again; the planner is surfaced which
/// commands of it stand, because none of this is visible on the graph alone.
fn unrecovered(
    paths: &RunPaths,
    journal: &mut Journal,
    envelope: &crate::channel::QueuedCommands,
    committed: usize,
    path: &std::path::Path,
    why: &str,
) -> Result<()> {
    let message = format!(
        "reconciler: envelope {} was journalled through command {committed} of {} by a driver \
         that died, and what the rest of it commits cannot be read from {} ({why}); it is left \
         unanswered rather than reported applied, and its first {committed} command(s) stand",
        envelope.id,
        envelope.commands.len(),
        path.display()
    );
    eprintln!("onepipeline: run '{}': {message}", paths.run);
    raise(
        paths,
        journal,
        Surface {
            domain: None,
            id: 0,
            kind: UNRECOVERED.into(),
            message,
            source: crate::channel::source::RECONCILER.into(),
            blocking: false,
            queued_at: sys::now_millis(),
            abandoned: false,
            asker: None,
            workstream: None,
            correlation: None,
            declined_ruling: None,
        },
    )
}

/// The surface kind a recovered envelope that could not be finished is raised
/// under — see [`unrecovered`].
const UNRECOVERED: &str = "envelope-unrecovered";

fn applied_envelope(
    id: u64,
    commands: &[Command],
    turns: &[Option<crate::note::NoteTurn>],
) -> CommandOutcome {
    CommandOutcome {
        id,
        applied: true,
        reason: None,
        results: commands
            .iter()
            .enumerate()
            .map(|(index, command)| crate::channel::CommandResult {
                index,
                op: crate::channel::op_of(command).to_string(),
                outcome: crate::channel::CommandVerdict::Applied,
                reason: None,
                refusal: None,
                turn: turns.get(index).copied().flatten(),
            })
            .collect(),
    }
}

/// How the live turn that took a note among `operations` took it, where one
/// did: the `turn` that note's command result carries.
fn turn_of(operations: &[edits::Operation]) -> Option<crate::note::NoteTurn> {
    operations.iter().find_map(|operation| match operation {
        edits::Operation::NoteDelivered { reached, .. } => reached.turn(),
        _ => None,
    })
}

/// The one outcome of an envelope whose commands were answered one by one —
/// a handed envelope's, each receiver answering on its own, or a recovered one's.
///
/// Every command committed: `applied`, as any envelope. None did: refused, as
/// any refused envelope is, each command that refused `refused` and every other
/// `validated` — nothing of it happened. Some did and some refused: **applied in
/// part**, which no envelope applied all-or-nothing can be — see
/// [`partly_applied`]. A command still unanswered reads as one never offered.
fn answered_envelope(
    id: u64,
    commands: &[Command],
    answers: &[Option<Answered>],
) -> CommandOutcome {
    let answer = |index: usize| {
        answers
            .get(index)
            .cloned()
            .flatten()
            .unwrap_or(Answered::NotAttempted)
    };
    let answered: Vec<Answered> = (0..commands.len()).map(answer).collect();
    let took = |answer: &Answered| matches!(answer, Answered::Committed(_) | Answered::Queued);
    if answered.iter().all(took) {
        let mut outcome = applied_envelope(id, commands, &[]);
        for (result, answer) in outcome.results.iter_mut().zip(&answered) {
            match answer {
                Answered::Committed(turn) => result.turn = *turn,
                Answered::Queued => result.outcome = crate::channel::CommandVerdict::Queued,
                Answered::Refused(_) | Answered::NotAttempted | Answered::Unapplied => {}
            }
        }
        return outcome;
    }
    if !answered.iter().any(took) {
        let evaluated: Vec<std::result::Result<Delivery, RecordedRefusal>> = answered
            .into_iter()
            .map(|answer| match answer {
                Answered::Refused(reason) => Err(reason),
                Answered::Committed(_)
                | Answered::Queued
                | Answered::NotAttempted
                | Answered::Unapplied => Ok(Delivery::NotAttempted),
            })
            .collect();
        return refused_envelope(id, commands, &evaluated);
    }
    partly_applied(id, commands, &answered)
}

/// The outcome of an envelope **applied in part**: some of its commands are
/// committed and in the run's record, and at least one refused after they were.
///
/// `applied` is `false`, because the envelope did not apply as sent, and the
/// reason opens `applied in part:` and names which commands committed and which
/// refused, so a reader of the outcome alone is never told nothing was applied
/// when something was. Each command's own verdict says the same: `applied` for
/// one that committed, `refused` with its reason for one that refused, and
/// `validated` for a note never offered because an earlier note to the same
/// node refused. What committed is not undone, so only what refused is resent.
fn partly_applied(id: u64, commands: &[Command], answered: &[Answered]) -> CommandOutcome {
    let listed = |which: fn(&Answered) -> bool| -> String {
        commands
            .iter()
            .zip(answered)
            .enumerate()
            .filter(|(_, (_, answer))| which(answer))
            .map(|(index, (command, _))| format!("{index} ('{}')", crate::channel::op_of(command)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let committed = listed(|answer| matches!(answer, Answered::Committed(_)));
    let queued = listed(|answer| matches!(answer, Answered::Queued));
    let refused = listed(|answer| matches!(answer, Answered::Refused(_)));
    let first = answered.iter().find_map(|answer| match answer {
        Answered::Refused(reason) => Some(reason.to_string()),
        _ => None,
    });
    let took = match (committed.is_empty(), queued.is_empty()) {
        (false, true) => format!("command(s) {committed} committed and are in the run's record"),
        (true, false) => format!("note(s) {queued} queued in their receivers' inboxes"),
        _ => format!(
            "command(s) {committed} committed and are in the run's record, and note(s) {queued} \
             queued in their receivers' inboxes"
        ),
    };
    CommandOutcome {
        id,
        applied: false,
        reason: Some(format!(
            "applied in part: {took}; command(s) {refused} refused — {}. What committed is not \
             undone: resend only what refused",
            first.as_deref().unwrap_or("no reason was recorded")
        )),
        results: commands
            .iter()
            .zip(answered)
            .enumerate()
            .map(|(index, (command, answer))| {
                let refusal = match answer {
                    Answered::Refused(reason) => reason.refusal(),
                    Answered::Committed(_)
                    | Answered::Queued
                    | Answered::NotAttempted
                    | Answered::Unapplied => None,
                };
                let turn = match answer {
                    Answered::Committed(turn) => *turn,
                    Answered::Refused(_)
                    | Answered::Queued
                    | Answered::NotAttempted
                    | Answered::Unapplied => None,
                };
                let (outcome, reason) = match answer {
                    Answered::Committed(_) => (crate::channel::CommandVerdict::Applied, None),
                    Answered::Queued => (crate::channel::CommandVerdict::Queued, None),
                    Answered::Refused(reason) => (
                        crate::channel::CommandVerdict::Refused,
                        Some(reason.to_string()),
                    ),
                    Answered::NotAttempted => (
                        crate::channel::CommandVerdict::Validated,
                        Some(format!(
                            "not applied: an earlier note of this envelope to the same node \
                             refused, so this one was never offered; the envelope's command(s) \
                             {committed} committed — resend this one on its own"
                        )),
                    ),
                    Answered::Unapplied => (
                        crate::channel::CommandVerdict::Validated,
                        Some(format!(
                            "not applied: command(s) {refused} of this envelope refused as it \
                             was delivered, so this one had no effect — resend it on its own"
                        )),
                    ),
                };
                crate::channel::CommandResult {
                    index,
                    op: crate::channel::op_of(command).to_string(),
                    outcome,
                    reason,
                    refusal,
                    turn,
                }
            })
            .collect(),
    }
}

/// `operations`, with each note delivery among them naming `envelope`, the
/// command envelope it came in: what a driver taking the run over reads to
/// tell a note already delivered from one it still owes, and what a
/// `withdraw-note` names a carried note by.
pub(crate) fn from_envelope(
    operations: &[edits::Operation],
    envelope: u64,
    index: usize,
    provenance: crate::provenance::Provenance,
) -> Vec<edits::Operation> {
    operations
        .iter()
        .cloned()
        .map(|mut operation| {
            match &mut operation {
                edits::Operation::NoteDelivered {
                    envelope: from,
                    index: at,
                    provenance: whose,
                    ..
                }
                | edits::Operation::TaskAmended {
                    envelope: from,
                    index: at,
                    provenance: whose,
                    ..
                } => {
                    *from = Some(envelope);
                    *at = u32::try_from(index).ok();
                    *whose = provenance;
                }
                _ => {}
            }
            operation
        })
        .collect()
}

/// Every command's value where a phase produced one for all of them, or every
/// command's ruling where any of them refused.
///
/// Phase-agnostic on purpose: both the validation pass and the delivery pass
/// produce one ruling per command and both have to answer the same question, so
/// the shape they are read through is one function rather than two that could
/// come to differ. A phase either produced something for every command or it did
/// not, and the two are different types rather than one a caller has to remember
/// to check — so a caller cannot go on to the next phase holding a refusal, and
/// the `Ok` side has no entry that could have been one.
fn all_or_each_ruling<T>(
    evaluated: Vec<std::result::Result<T, Error>>,
) -> std::result::Result<Vec<T>, Vec<std::result::Result<T, Error>>> {
    if evaluated.iter().any(std::result::Result::is_err) {
        return Err(evaluated);
    }
    Ok(evaluated.into_iter().flatten().collect())
}

/// A refusal journalled as `edit-rejected`: the refusal by kind where it was one, whose
/// text is the one [`Error::Rejected`] gives it — the text [`record_rejection`] journals
/// beside it — and otherwise the reason recorded.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RecordedRefusal {
    /// Refused for a reason no kind names, in the words recorded.
    Text(String),
    /// Refused for a reason the reconciler names by kind.
    Typed(crate::channel::Refusal),
}

impl RecordedRefusal {
    /// `error` as its journalled refusal records it: by kind where it names one.
    fn of(error: &Error) -> Self {
        match error.refusal() {
            Some(refusal) => Self::Typed(refusal),
            None => Self::Text(error.to_string()),
        }
    }
}

impl From<String> for RecordedRefusal {
    fn from(reason: String) -> Self {
        Self::Text(reason)
    }
}

impl std::fmt::Display for RecordedRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(reason) => f.write_str(reason),
            Self::Typed(refusal) => write!(f, "{}", Error::Rejected(refusal.clone())),
        }
    }
}

/// A refusal an outcome answers a command with: its text, and its kind where it
/// names one.
pub(crate) trait Refused: std::fmt::Display {
    /// The refusal by kind, where this is one.
    fn refusal(&self) -> Option<crate::channel::Refusal>;
}

impl Refused for Error {
    fn refusal(&self) -> Option<crate::channel::Refusal> {
        match self {
            Error::Rejected(refusal) => Some(refusal.clone()),
            _ => None,
        }
    }
}

impl Refused for RecordedRefusal {
    fn refusal(&self) -> Option<crate::channel::Refusal> {
        match self {
            Self::Text(_) => None,
            Self::Typed(refusal) => Some(refusal.clone()),
        }
    }
}

/// What each command of a refused envelope is told.
///
/// Every command has its own entry, and the words tell apart the facts a single
/// boolean could not: a command that **refused**, with what it said; one that
/// **validated** and went down with it, which nothing was wrong with and which a
/// manager resends unchanged; and — for the one window a conversation's own
/// refusal leaves open — a note that was already **delivered** when a later one
/// refused, which is the one a manager must not resend blind. The envelope's own
/// `reason` names the first refusal, which is what a reader of only that field
/// has always had.
fn refused_envelope<T: Unapplied, E: Refused>(
    id: u64,
    commands: &[Command],
    evaluated: &[std::result::Result<T, E>],
) -> CommandOutcome {
    let refused: Vec<String> = commands
        .iter()
        .enumerate()
        .zip(evaluated)
        .filter(|(_, ruling)| ruling.is_err())
        .map(|((index, command), _)| format!("{index} ('{}')", crate::channel::op_of(command)))
        .collect();
    let plural = if refused.len() == 1 { "" } else { "s" };
    let refused = refused.join(", ");
    let blamed = |verdict| match verdict {
        crate::channel::CommandVerdict::Delivered => format!(
            "not applied: this note reached the conversation it was addressed to, and \
             command{plural} {refused} of the same envelope then refused — an envelope \
             applies all of its commands or none, so nothing of it is in the run's \
             record. The party that read it cannot unread it: resending this envelope \
             hands it over a second time"
        ),
        _ => format!(
            "not applied: this command validated, and command{plural} {refused} of the \
             same envelope did not — an envelope applies all of its commands or none, so \
             resend this one on its own once that is answered"
        ),
    };
    CommandOutcome {
        id,
        applied: false,
        reason: evaluated
            .iter()
            .find_map(|ruling| ruling.as_ref().err().map(ToString::to_string)),
        results: commands
            .iter()
            .enumerate()
            .zip(evaluated)
            .map(|((index, command), ruling)| {
                let outcome = match ruling {
                    Ok(unapplied) => unapplied.unapplied_as(),
                    Err(_) => crate::channel::CommandVerdict::Refused,
                };
                crate::channel::CommandResult {
                    index,
                    op: crate::channel::op_of(command).to_string(),
                    outcome,
                    reason: Some(match ruling {
                        Ok(_) => blamed(outcome),
                        Err(error) => error.to_string(),
                    }),
                    refusal: ruling.as_ref().err().and_then(Refused::refusal),
                    turn: None,
                }
            })
            .collect(),
    }
}

/// One command of an envelope, validated against the staged state and not yet
/// acted on.
///
/// A note is the one command whose record is not decided by validation — what it
/// commits is the disposition a conversation answers with — so it is carried here
/// as the *validated ask* rather than as operations. That is what makes the
/// validation phase side-effect-free: there is no way to spell a delivered note
/// in this type.
pub(crate) enum Staged {
    /// Everything this command does is already compiled — including a note whose
    /// whole disposition validation could settle, because no live attempt will be
    /// made for it.
    Compiled(Vec<edits::Operation>),
    /// An explicit drop whose withdrawals are validated before any close is attempted.
    DropWithdrawal(Box<crate::withdrawals::DropWithdrawal>),
    /// A manager note with a conversation to be offered to, composed and offered
    /// to nothing yet.
    Note(Box<ValidatedNote>),
    /// A `retitle` whose title is written onto the node's change request by the
    /// delivery phase — the other command whose record a write outside the run
    /// decides, since what it replaced is what the host held.
    Retitle(Box<ValidatedRetitle>),
    /// A `decline` whose replies the delivery phase drafts and posts: what it
    /// commits names the replies the host took.
    Decline(Box<crate::reply::ValidatedDecline>),
    /// A `withdraw-note` naming a live note, which the delivery phase takes back
    /// from wherever its delivery stands — see [`TakeBack`].
    TakeBack(Box<TakeBack>),
    /// A note a committed `withdraw-note` took back while its envelope was held
    /// unjudged: it is offered to nobody and commits nothing, and its envelope's
    /// answer refuses it, carrying the withdrawal's reason.
    Withdrawn,
}

/// A `withdraw-note` of a live note, judged and not yet applied: the one
/// operation it commits, and the delivery holding the note where one does.
///
/// A note the run's record holds no answer for is in one of three places, and
/// only the driver knows which: offered to its conversation and waited on,
/// queued on its receiver's delivery thread behind an earlier note, or in an
/// envelope held unjudged behind one. The first is taken back through the
/// offer's `NoteWithdrawer`, which refuses once a turn took the note; the
/// second is marked so its thread never offers it; and the third, with no
/// `seat`, is skipped when its envelope is judged — see [`reconcile_envelope`].
pub(crate) struct TakeBack {
    /// The `note-withdrawn` it commits, from `live`.
    operation: [edits::Operation; 1],
    /// The receiver's delivery thread holding the note, with its position among
    /// that receiver's notes; `None` where no delivery holds it.
    seat: Option<Seat>,
}

/// Where one note sits on its receiver's delivery thread.
struct Seat {
    progress: std::sync::Arc<std::sync::Mutex<Progress>>,
    position: usize,
}

impl TakeBack {
    fn new(operation: edits::Operation) -> Self {
        Self {
            operation: [operation],
            seat: None,
        }
    }

    /// The envelope and command position of the note it names.
    fn names(&self) -> Option<(u64, usize)> {
        match &self.operation {
            [edits::Operation::NoteWithdrawn {
                envelope, index, ..
            }] => Some((*envelope, usize::try_from(*index).ok()?)),
            _ => None,
        }
    }

    /// Take the note back, and answer the operation that records it.
    ///
    /// # Errors
    ///
    /// The refusal naming what became of the note instead: a turn took it, or
    /// its conversation already answered it.
    fn apply(&self) -> Result<Vec<edits::Operation>> {
        let [operation] = &self.operation;
        let Some(Seat { progress, position }) = &self.seat else {
            return Ok(self.operation.to_vec());
        };
        // Held across the withdrawal, so the thread reads the note as withdrawn
        // from the moment the offer answers it so; it holds the same lock across
        // the offer, so the withdrawer is always there to be read.
        let mut now = progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *position < now.answered {
            return Err(crate::withdrawal::already_answered(
                operation,
                now.finished
                    .get(position)
                    .and_then(|operations| reached_of(operations))
                    .as_ref(),
            ));
        }
        if now
            .offering
            .as_ref()
            .is_some_and(|offering| offering.position == *position)
        {
            // llmlint: ignore[changed_behavior_has_e2e] an offer is published under the lock
            // this holds, so an offering with no withdrawer is one its member answered as it
            // was made — a run started by a build whose endpoint takes a bare note — and that
            // answer is the thread's to record; this keeps the record right were one reached.
            let Some(withdrawer) = now.withdrawer.clone() else {
                return Err(crate::withdrawal::taken_first(
                    operation,
                    "it was answered as it was offered",
                ));
            };
            now.withdrawn.insert(*position);
            // llmlint: ignore[changed_behavior_has_e2e] a turn taking the offered note between
            // this read and the withdrawal is two processes racing for one note, which no gate
            // the doubled turn reads can time from outside; the withdrawer's own answer decides
            // it, and the refusal is the same `taken_first` a note the record shows taken earns.
            if let Err(why) = withdrawer.withdraw() {
                now.withdrawn.remove(position);
                return Err(crate::withdrawal::taken_first(operation, &why.to_string()));
            }
            return Ok(self.operation.to_vec());
        }
        // Not reached yet: its thread offers it to nobody.
        now.withdrawn.insert(*position);
        Ok(self.operation.to_vec())
    }
}

/// What the delivery phase did with one command it reached and that did not
/// refuse: committed, or — for a `withdraw-note` seated on a delivery — taken
/// back from that delivery, which nothing can undo.
fn delivered_as(seated: bool, operations: Vec<edits::Operation>) -> Delivery {
    if seated {
        Delivery::TakenBack(operations)
    } else {
        Delivery::Committed(operations)
    }
}

/// Whether `step` is a `withdraw-note` seated on the delivery holding its note.
fn is_seated(step: &Staged) -> bool {
    matches!(step, Staged::TakeBack(take_back) if take_back.seat.is_some())
}

/// The disposition a note's delivery record names, where the operations are one.
fn reached_of(operations: &[edits::Operation]) -> Option<crate::note::Reached> {
    operations.iter().find_map(|operation| match operation {
        edits::Operation::NoteDelivered { reached, .. } => Some(reached.clone()),
        _ => None,
    })
}

/// A `retitle`, judged and not yet written: the one operation it compiled to, and
/// where the title it sets is written.
///
/// Built only by [`staged_retitle`], from a compile that produced exactly one
/// `retitled`, so the operation a delivery reads is always that one.
pub(crate) struct ValidatedRetitle {
    /// What the compile staged — the title moving on the graph — held as the
    /// one-element slice later commands of the envelope are validated against.
    compiled: [edits::Operation; 1],
    /// The run's term scope, which the description the host takes is checked under.
    term_scope: onevcs::TermScope,
    /// Which change request, if any, the host is asked to carry the title on.
    destination: RetitleDestination,
    /// The subject of the dispatch running the node, where one is running, which the
    /// title is handed to so its publication lands under it.
    subject: Option<crate::lifecycle::Subject>,
}

/// Where on the host a `retitle`'s title is written, decided by whether the run's
/// record holds a change request for the node. A running dispatch's subject takes it
/// either way.
enum RetitleDestination {
    /// Onto that change request, which must still be open.
    Recorded {
        /// The node's last session, which the change request is addressed through;
        /// a record naming none refuses the write.
        session: Option<onevcs::SessionToken>,
    },
    /// Onto the publication still ahead of the node, and any change request the host
    /// already holds from its branch.
    Ahead {
        /// The node's last session, where it has had one: what a change request the
        /// host holds is found and written through.
        session: Option<onevcs::SessionToken>,
        /// The node's title before, which the retitle replaced where no change
        /// request held one.
        previous: String,
    },
}

/// Stage a compiled `retitle` of `id` for the delivery phase, addressed through the
/// session the node's last dispatch opened and the subject of the dispatch running it,
/// if one is. A compile that produced anything but one `retitled` — none of this
/// build's — is staged as compiled, writing nothing.
pub(crate) fn staged_retitle(
    compiled: Vec<edits::Operation>,
    state: &RunState,
    id: &str,
    subject: Option<crate::lifecycle::Subject>,
) -> Staged {
    match <[edits::Operation; 1]>::try_from(compiled) {
        Ok(one @ [edits::Operation::Retitled { .. }]) => {
            let session = state
                .sessions
                .get(id)
                .map(|session| session.token().clone());
            let destination = if state.change_urls.contains_key(id) {
                RetitleDestination::Recorded { session }
            } else {
                RetitleDestination::Ahead {
                    session,
                    previous: state
                        .graph
                        .get(id)
                        .and_then(|node| node.title.clone())
                        .unwrap_or_default(),
                }
            };
            Staged::Retitle(Box::new(ValidatedRetitle {
                compiled: one,
                term_scope: crate::boundary::of_run(&crate::boundary::plan_now(state)).term_scope(),
                destination,
                subject,
            }))
        }
        // llmlint: ignore[changed_behavior_has_e2e] `compile_retitle` returns exactly one
        // `retitled` or refuses, so no command reaches this arm; it is the type's, written
        // out so a later compile that changed that stages nothing it cannot deliver.
        Ok(other) => Staged::Compiled(other.into()),
        Err(other) => Staged::Compiled(other),
    }
}

/// Write a `retitle`'s title where the node's subject is decided, and answer the
/// operation naming the title it replaced: onto the change request the run's record
/// holds, as it always was; otherwise onto the subject of the dispatch running the
/// node and onto any change request the host already holds from its branch.
///
/// The running dispatch's subject is held for the whole write, and the title handed to
/// it, so its closeout fixes either the title before this or the one after it. While
/// that closeout is itself writing the title it fixed onto a change request, the
/// retitle is refused: written then, it would be overwritten by the closeout's write.
///
/// # Errors
///
/// The refusal naming why nothing was written: the running publication is writing its
/// change request's title, the run's record names no session
/// for a node whose change request it holds, the host could not say which change
/// request the branch holds, the host holds none for a change request on the record,
/// the running publication has already fixed its subject with no change request open
/// to carry a new one, or the host would not take the title.
fn retitle_change(validated: &ValidatedRetitle) -> Result<Vec<edits::Operation>> {
    let [edits::Operation::Retitled {
        node, to, reason, ..
    }] = &validated.compiled
    else {
        return Ok(validated.compiled.to_vec());
    };
    let mut subject = match &validated.subject {
        Some(subject) => Some(subject.try_hold().ok_or_else(|| {
            Error::Refused(format!(
                "retitle: node '{node}': its publication is writing its change request's title \
                 now, which would overwrite the title {to:?}; send the retitle again once it has"
            ))
        })?),
        None => None,
    };
    let session = match &validated.destination {
        RetitleDestination::Recorded { session } => session,
        RetitleDestination::Ahead { session, previous } => {
            let written = retitle_ahead(
                validated,
                session.as_ref(),
                previous,
                subject
                    .as_deref()
                    .is_some_and(crate::lifecycle::SubjectState::fixed),
                (node, to, reason),
            )?;
            if let Some(subject) = subject.as_mut() {
                subject.retitle(to);
            }
            return Ok(written);
        }
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] the three refusals before the write
    // need a node whose change request is open on the run's record and whose session is not
    // — a settlement this build never writes — or a host that drops the change request, or
    // stops answering, between the run's record of it and this read: the fake host's
    // outage counts calls from the run's start and its records only grow, so neither can be
    // timed to this one read. The write's own refusal after them is driven end to end by
    // `tests/e2e/rework.rs`'s `a_title_nothing_verified_is_left_unverified_until_a_retitle_
    // sets_one`, through a host refusing the edit, with nothing appended; the residue of a
    // later command refusing the envelope after this wrote is `deliver_envelope`'s, stated
    // there for a note.
    let Some(token) = session else {
        return Err(Error::Refused(format!(
            "retitle: node '{node}' has no session on the run's record to address its change \
             request through"
        )));
    };
    let held = held_change(token, node)?;
    let Some(change) = held else {
        return Err(Error::Refused(format!(
            "retitle: node '{node}' has no open change request on the host to retitle"
        )));
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    let from = describe_title(validated, token, &change, node, to)?;
    if let Some(subject) = subject.as_mut() {
        subject.retitle(to);
    }
    Ok(vec![retitled(node, from, to, reason)])
}

/// A `retitle` of a node with no change request on the run's record: its publication
/// is still ahead, or under way with its change request not yet on the record.
///
/// A change request the host holds from the node's branch — a worker's draft, an earlier attempt's, or the one the
/// running publication opened — is retitled too, since that title is what a hosted
/// merge lands under. A subject already fixed with no such change request is one a
/// new title can no longer reach: a `local-direct` squash commit already made, or a
/// change request not yet opened under it, so the retitle is refused.
fn retitle_ahead(
    validated: &ValidatedRetitle,
    session: Option<&onevcs::SessionToken>,
    previous: &str,
    fixed: bool,
    (node, to, reason): (&str, &str, &str),
) -> Result<Vec<edits::Operation>> {
    let held = match session {
        Some(token) => held_change(token, node)?.map(|change| (token, change)),
        None => None,
    };
    let from = match held {
        Some((token, change)) => describe_title(validated, token, &change, node, to)?,
        None if fixed => {
            return Err(Error::Refused(format!(
                "retitle: node '{node}': its publication has already fixed its subject and no \
                 change request is open to carry a new one, so the title {to:?} could not reach \
                 what lands"
            )));
        }
        None => previous.to_owned(),
    };
    Ok(vec![retitled(node, from, to, reason)])
}

/// The change request the host holds from `token`'s branch, where the host could say;
/// a host that could not refuses the `retitle` of `node` rather than read as none.
fn held_change(token: &onevcs::SessionToken, node: &str) -> Result<Option<onevcs::SessionChange>> {
    // llmlint: ignore[changed_behavior_has_e2e] a host that stops answering at this one
    // read, after the run recorded the session it is asked about: the fake host's outage
    // counts calls from the run's start, so it cannot be timed to this read.
    crate::vcs::session_change(token).map_err(|error| {
        Error::Refused(format!(
            "retitle: node '{node}': the host could not say which change request its branch \
             holds: {error}"
        ))
    })
}

/// Write `to` onto `change` with the body the host holds, answering the title it
/// replaced.
fn describe_title(
    validated: &ValidatedRetitle,
    token: &onevcs::SessionToken,
    change: &onevcs::SessionChange,
    node: &str,
    to: &str,
) -> Result<String> {
    crate::vcs::describe_change(token, Some(to), &change.body, &validated.term_scope).map_err(
        |error| {
            Error::Refused(format!(
                "retitle: node '{node}': {} would not take the title: {error}",
                change.url
            ))
        },
    )?;
    Ok(change.title.clone())
}

/// The `retitled` a delivered `retitle` commits, carrying the `from` its
/// `change-retitled` is journalled with.
fn retitled(node: &str, from: String, to: &str, reason: &str) -> edits::Operation {
    edits::Operation::Retitled {
        node: node.to_owned(),
        from: Some(from),
        to: to.to_owned(),
        reason: reason.to_owned(),
    }
}

impl Staged {
    /// What the commands after this one are validated against.
    ///
    /// A note still awaiting a conversation contributes nothing: what it commits
    /// is a disposition no validation can know, and staging a guess at it would be
    /// validating later commands against a delivery that has not happened. A note
    /// whose disposition validation *did* settle is a [`Compiled`](Self::Compiled)
    /// like any other, and stages the record it commits — which is what a carried
    /// note owes the node's next dispatch.
    pub(crate) fn staged(&self) -> std::borrow::Cow<'_, [edits::Operation]> {
        match self {
            Self::Compiled(operations) => operations.into(),
            Self::DropWithdrawal(drop) => drop.operations.as_slice().into(),
            Self::Note(_) => (&[] as &[edits::Operation]).into(),
            Self::Retitle(retitle) => retitle.compiled.as_slice().into(),
            Self::Decline(decline) => vec![decline.staged()].into(),
            Self::TakeBack(take_back) => take_back.operation.as_slice().into(),
            Self::Withdrawn => (&[] as &[edits::Operation]).into(),
        }
    }
}

/// What one validated command commits, offering its note where it has one to
/// offer.
///
/// The delivery seam both writers of the graph go through, so a note reaches a
/// conversation from exactly one place however the run is being driven. It takes
/// no address and no run paths: which conversation a note goes to was resolved by
/// the validation that produced the [`Staged`], and a phase that resolved one
/// could refuse for a reason the validation had not already reported.
///
/// # Errors
///
/// The conversation's own refusal, for a note that reached nobody, and the host's,
/// for a `retitle` it would not write. They are the only errors this phase can
/// produce, and each is a write outside the run that cannot be taken back once a
/// later command of the envelope refuses — see [`deliver_envelope`] for that
/// residue, which a retitle shares with a note.
pub(crate) fn commits_of(step: Staged) -> Result<Vec<edits::Operation>> {
    match step {
        Staged::Compiled(operations) => Ok(operations),
        Staged::DropWithdrawal(drop) => drop.apply(),
        Staged::Note(note) => deliver_manager_note(&note),
        // llmlint: ignore[changed_behavior_has_e2e] the residue — this write taken by the
        // host and a later command of the same envelope then refused at delivery — needs that
        // later refusal to come from a conversation or a host answering one call and not the
        // next within one reply, which neither double can be scripted to do; the write itself
        // and its own refusal are driven by `tests/e2e/rework.rs`'s `a_title_nothing_verified_
        // is_left_unverified_until_a_retitle_sets_one`, and the all-or-nothing journalling by
        // `record_delivered`'s note journeys, the same path.
        Staged::Retitle(retitle) => retitle_change(&retitle),
        // Posting is applying it: the replies are the decline's record, so a decline
        // whose posting fails commits nothing and leaves on the host what was posted.
        Staged::Decline(decline) => crate::reply::decline(&decline),
        Staged::TakeBack(take_back) => take_back.apply(),
        Staged::Withdrawn => Ok(Vec::new()),
    }
}

/// Validate every command of one envelope, and stage what each of them does.
///
/// **Every** command, in order, whatever the ones before it said: a refusal is
/// this command's answer and not the pass's, so the command after one that
/// refused is judged on its own merits and reported on its own. A pass that
/// stopped at the first refusal reported "not applied" about commands it had
/// never looked at, which is the same word for two different facts.
///
/// The staged state is a copy the journal never sees: each command's compiled
/// operations are folded onto it through
/// [`fold_operations`](crate::projection::fold_operations), which is the same
/// derivation the journal's own reader applies to the record this pass may later
/// write. So `add extra` followed by `reparent extra` is judged exactly as it was
/// when the loop journalled between them. A command that refused stages nothing,
/// which is what makes the commands after it judged against what actually
/// happened rather than against what was asked for.
///
/// **Nothing here reaches outside the run.** No conversation is offered a note,
/// no journal record is written, and the graph the run is executing is untouched.
fn validate_envelope(
    paths: &RunPaths,
    state: &Projected,
    envelope: &crate::channel::QueuedCommands,
    launch: &LaunchRecord,
    in_flight: &BTreeMap<String, Dispatch>,
) -> (Vec<std::result::Result<Staged, Error>>, RunState) {
    let author = envelope.author.clone();
    let commands = &envelope.commands;
    let mut staged_state: RunState = (**state).clone();
    let mut evaluated = Vec::with_capacity(commands.len());
    // The run's own grants, as its launch narrowed them.
    let channel = ChannelState::of_run(paths, launch);
    // What the envelope's own command just read of what a merge requires, or, where it read
    // none or too long ago, what the host says now, in the question the boundary asks.
    let mut required = RequiredChecksRead::carried(envelope.required_checks.as_ref());
    let mut repositories = crate::boundary::Onevcs::default();
    if required.is_none() {
        repositories.merging(edits::merging(state, &author, commands));
    }
    for (index, command) in commands.iter().enumerate() {
        let ruling = channel
            .declares(&author)
            .and_then(|()| channel.allows_completion(author.clone(), None))
            .and_then(|()| channel.allows(author.clone(), command))
            .and_then(|()| {
                // The publication boundary, for a command this loop takes up — queued, or
                // claimed by a driver that died — exactly as for one submitted directly.
                crate::boundary::guard_by(
                    &staged_state,
                    &serde_json::json!({ "commands": [command] }),
                    &mut repositories,
                )
            })
            .and_then(|()| {
                if let Some(read) = repositories.required() {
                    required = Some(read.clone());
                }
                validate_command(
                    paths,
                    &staged_state,
                    Sent {
                        author: author.clone(),
                        origin: crate::ruling::Origin::of_command(
                            envelope.provenance,
                            envelope.id,
                            index,
                        ),
                        required: required.as_ref(),
                    },
                    command,
                    launch,
                    in_flight,
                )
            });
        if let Ok(step) = &ruling {
            // Stamped with the envelope it came in, as its commit will be, so the
            // state the plan-edit hook is shown composes each ruling under the
            // attribution the node's dispatch then reads.
            crate::projection::fold_operations(
                &mut staged_state,
                &from_envelope(&step.staged(), envelope.id, index, envelope.provenance),
                Some(sys::now_millis()),
            );
        }
        evaluated.push(ruling);
    }
    (evaluated, staged_state)
}

/// Offer every validated note to the conversation its validation resolved, and
/// answer what each command commits.
///
/// The **only** phase that reaches outside the run, and it is entered only once
/// every command of the envelope has validated — so a conversation is never
/// offered a note on behalf of an envelope this pass already knows it will
/// refuse. A delivery a conversation refuses ends the phase: the deliveries after
/// it would be side effects for an envelope nothing will journal.
///
/// A writer with a loop runs this on a delivery thread over one receiver's notes
/// only, each receiver on its own — see [`NoteDeliveries::hand`] — so a refusal
/// ends that receiver's phase and no other's, and the window that leaves is
/// [`hand_envelope`]'s. What follows is the window of the inline phase, which a
/// writer with no loop runs over a whole envelope.
///
/// # The one window this cannot close
///
/// A conversation has no undo, and whether a member will take a note is not
/// knowable without offering it one. Every other refusal is
/// [`validate_manager_note`]'s, made with nothing offered to anybody — so the
/// residue is exactly: **two or more** notes in one envelope each asking for a
/// live attempt, an earlier one accepted, and a later one refused by its own
/// conversation under a reach that carries it nowhere.
///
/// The envelope is then refused whole and **nothing of it is journalled**. What
/// cannot be taken back is that a party read the earlier note, so it is reported
/// rather than hidden: that command's entry is
/// [`CommandVerdict::Delivered`](crate::channel::CommandVerdict::Delivered), which
/// says the note landed, that the run recorded nothing of it, and that resending
/// the envelope hands it over a second time.
///
/// **Not closed the rest of the way, deliberately.** It could be — refuse such an
/// envelope past one such note, and offer that one first — at the price of a
/// refusal `docs/contract.md` describes nowhere and of handing a node its own
/// notes out of the order the envelope wrote them. A reported residue was judged
/// the smaller cost; whoever revisits it is revisiting a decision.
///
/// `progress`, where the phase runs on a delivery thread, is kept current as it
/// goes — see [`Progress`].
fn deliver_envelope(
    staged: Vec<Staged>,
    progress: Option<&std::sync::Mutex<Progress>>,
) -> Vec<std::result::Result<Delivery, Error>> {
    let mut delivered: Vec<std::result::Result<Delivery, Error>> = Vec::with_capacity(staged.len());
    for (position, step) in staged.into_iter().enumerate() {
        let refused = delivered.iter().any(std::result::Result::is_err);
        if let (Some(progress), Staged::Note(note)) = (progress, &step) {
            delivered.push(deliver_seated(note, progress, position, refused));
            continue;
        }
        if refused {
            // Nothing of this envelope will be journalled now, so a note offered
            // here would be a correction a worker read that the run has no record
            // of. Reported as what it is: validated, and not applied.
            delivered.push(Ok(Delivery::NotAttempted));
            continue;
        }
        if matches!(step, Staged::Withdrawn) {
            delivered.push(Ok(Delivery::Withdrawn));
            continue;
        }
        let seated = is_seated(&step);
        let committed = commits_of(step);
        if let Some(progress) = progress {
            let mut now = progress
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            now.answered += 1;
            if let Ok(operations) = &committed {
                now.finished.insert(position, operations.clone());
            }
        }
        delivered.push(committed.map(|operations| delivered_as(seated, operations)));
    }
    delivered
}

/// Offer one note of a receiver's delivery thread, at `position` among that
/// receiver's notes, and answer what it came to, keeping `progress` current.
///
/// Decided under the lock a `cancel` and a `withdraw-note` read `progress` under,
/// and the note is offered under it too: so a note into a cancelled node is
/// either preempted there or never offered here, a note withdrawn before its turn
/// is offered to nobody, and a note that is offered has its withdrawer published
/// before anything can look for it.
fn deliver_seated(
    note: &ValidatedNote,
    progress: &std::sync::Mutex<Progress>,
    position: usize,
    refused: bool,
) -> std::result::Result<Delivery, Error> {
    let lock = || {
        progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let admitted = {
        let mut now = lock();
        let skipped = if now.withdrawn.contains(&position) {
            Some(Ok(Delivery::Withdrawn))
        } else if refused {
            Some(Ok(Delivery::NotAttempted))
        } else {
            now.cancelled
                .get(&note.node)
                .map(|by| Err(preempted_note(&note.node, *by)))
        };
        if let Some(skipped) = skipped {
            now.answered += 1;
            return skipped;
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] the half of this record a CLI
        // journey can reach — which conversation the thread waits on — is what lets
        // `tests/note`'s `a_cancel_preempts_the_unanswered_note_to_its_node_and_what_waits_behind_it`
        // preempt at all, through the binary. The other half, one receiver's first note
        // read before the thread blocked on its second, needs one conversation to take a
        // note at a turn's end and then hold the very next turn before the second note is
        // offered, which no gate the doubled turn reads can be timed into from outside;
        // `a_delivery_thread_records_each_command_it_finishes` and
        // `a_cancel_preempts_its_nodes_note_and_overtakes_only_what_waits_elsewhere`
        // hold it against the real reconciler.
        now.offering = Some(Offering {
            node: note.node.clone(),
            deadline: note.deadline_at(sys::now_millis()),
            position,
        });
        // llmlint: ignore-end[changed_behavior_has_e2e]
        let admitted = offer_manager_note(note);
        if let Ok(admitted) = &admitted {
            now.withdrawer = Some(admitted.offer.withdrawer());
        }
        admitted
    };
    let answered = match admitted {
        Ok(admitted) => answer_manager_note(note, admitted),
        Err(untaken) => untaken.map(Some),
    };
    // Test failpoint only, and nothing at all where its variable is unset: a
    // journey holds the first delivery its conversation answered with a note
    // taken here — the note read, its record not yet written — to race a
    // `cancel` of the node against it.
    static NOTE_TAKEN_GATE_MET: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if matches!(answered, Ok(Some(_)))
        && !NOTE_TAKEN_GATE_MET.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_NOTE_TAKEN_GATE") {
            eprintln!("onepipeline: {error}");
        }
    }
    let mut now = lock();
    now.offering = None;
    now.withdrawer = None;
    now.answered += 1;
    match answered {
        Ok(Some(operations)) => {
            now.finished.insert(position, operations.clone());
            Ok(Delivery::Committed(operations))
        }
        // Taken back by a `withdraw-note`, whose commit is its record.
        Ok(None) if now.withdrawn.contains(&position) => Ok(Delivery::Withdrawn),
        // Taken back by a `cancel`'s preemption, which answered it already and
        // left nothing here to record it — see [`NoteDeliveries::preempt`].
        Ok(None) => Err(withdrawn_unrecorded(&note.node)),
        Err(error) => Err(error),
    }
}

/// What a note a `withdraw-note` took back is answered with until its envelope's
/// answer is written through the withdrawal, which names the withdrawal's own
/// envelope and reason instead.
const WITHDRAWN_LIVE: &str = "withdrawn by a `withdraw-note` before any turn took it";

/// The refusal for a live note into `node` whose offer was taken back by nothing
/// this delivery records: what a `cancel`'s preemption leaves its thread holding.
fn withdrawn_unrecorded(node: &str) -> Error {
    Error::Refused(format!(
        "the live note to node '{node}' was taken back before any turn took it, and is not \
         delivered"
    ))
}

/// How far one receiver's delivery thread has got through that receiver's notes,
/// which is what a `cancel` that preempts it reads — see
/// [`NoteDeliveries::preempt`].
///
/// A receiver's notes are offered in command order, one at a time, so this is
/// the whole of what the writer cannot otherwise know: which notes are behind
/// the thread, with what each committed — the conversation has read them — and
/// whether it is waiting on its conversation now.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    /// What each note the thread has finished committed, by its position among
    /// the receiver's notes: a note withdrawn, refused or never offered has none.
    finished: BTreeMap<usize, Vec<edits::Operation>>,
    /// The note the thread is waiting on its conversation for now, if it is
    /// waiting on one.
    offering: Option<Offering>,
    /// The receiver, where a `cancel` parked it while the thread was not
    /// waiting on its conversation, with the cancelling envelope's id: the
    /// thread offers no further note into it, and refuses each as preempted.
    cancelled: BTreeMap<String, u64>,
    /// How many of its notes the thread has answered, whatever each came to.
    answered: usize,
    /// What takes back the note the thread is waiting on, while it waits.
    withdrawer: Option<oneagentgraph::note::NoteWithdrawer>,
    /// The positions, among the receiver's notes, a committed `withdraw-note`
    /// took back: a note not offered yet is offered to nobody.
    withdrawn: BTreeSet<usize>,
}

/// The note a delivery thread is waiting on its conversation for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Offering {
    /// The node whose conversation it was offered to.
    node: String,
    /// When it stops waiting for a turn, in epoch milliseconds, where it carries a
    /// deadline: what `status` shows beside the delivery.
    deadline: Option<u64>,
    /// Its position among the receiver's notes.
    position: usize,
}

/// The word a `release-adopted` record names a release note's delivery with.
///
/// Spelled once, for the emitter and for the payload document that admits it:
/// a note delivered into the running turn is `live`, and one deferred to the
/// node's next dispatch is `next`.
pub(crate) fn adoption_delivery(delivery: edits::Delivery) -> &'static str {
    match delivery {
        edits::Delivery::Live => "live",
        edits::Delivery::Deferred => "next",
    }
}

/// What the delivery phase did with one validated command.
///
/// Two variants rather than an operation list, because the answer a refused
/// envelope owes each of its commands turns on which of them it is: a command
/// the phase never reached had no effect of any kind, and one it did reach may
/// have handed a note to a conversation that has now read it. An operation list
/// alone cannot tell those apart — an empty one is both.
enum Delivery {
    /// The phase reached it, and these are the operations it commits. For a note,
    /// the conversation has answered.
    Committed(Vec<edits::Operation>),
    /// The phase had already refused when this one came up, so nothing of it was
    /// offered to anything.
    NotAttempted,
    /// A note a committed `withdraw-note` took back before any turn took it: it
    /// commits nothing of its own, since the withdrawal is its record, and its
    /// envelope's answer refuses it — see [`crate::withdrawal::as_withdrawn`].
    Withdrawn,
    /// A `withdraw-note` that took a live note back from the delivery holding
    /// it, and these are the operations it commits. A conversation has no undo,
    /// so it is committed even where a later command of its envelope refuses —
    /// see [`refused_keeping_withdrawals`].
    TakenBack(Vec<edits::Operation>),
}

impl Delivery {
    /// The operations this command commits.
    ///
    /// `NotAttempted` appears only beside a refusal, and the journal phase is
    /// entered only where there is none — so nothing an envelope journals ever
    /// reads this as empty for that reason.
    fn committed(&self) -> &[edits::Operation] {
        match self {
            Self::Committed(operations) | Self::TakenBack(operations) => operations,
            Self::NotAttempted | Self::Withdrawn => &[],
        }
    }
}

/// One envelope's delivery phase, answered: what [`record_delivered`] journals.
///
/// Built in place where the phase ran inline — a writer with no loop. Where it
/// runs on delivery threads, each receiver answers on its own as a
/// [`LaneAnswer`] instead.
pub(crate) struct NoteAnswer {
    envelope: crate::channel::QueuedCommands,
    /// The instant before its first note was offered — see [`reconcile_edits`].
    offered_at: u64,
    /// One ruling per command, as [`deliver_envelope`] answered them.
    delivered: Vec<std::result::Result<Delivery, Error>>,
}

/// One receiver's notes of a handed envelope, answered by its conversation: what
/// [`NoteDeliveries::record_lane`] journals, carried back to the writer as
/// [`Message::NoteAnswered`].
pub(crate) struct LaneAnswer {
    /// The envelope the notes came in.
    envelope: u64,
    /// The receiver.
    // llmlint: ignore[invalid_states_unrepresentable] the node id its notes' `ValidatedNote::node` carries — the plan's own `String` everywhere this crate holds a node id — and only ever one a validated note of this envelope named, since `hand` builds it from those alone.
    node: String,
    /// Each of its notes, by its index among the envelope's commands, with what
    /// [`deliver_envelope`] answered for it.
    delivered: Vec<(usize, std::result::Result<Delivery, Error>)>,
}

/// What one delivery thread is handed: one receiver's notes, by command index.
struct Handed {
    notes: Vec<(usize, Box<ValidatedNote>)>,
}

/// Live note delivery, kept off the run's single writer, **one delivery per
/// receiver**.
///
/// A harness that takes a note only as its current turn ends answers when that
/// turn ends, and a writer waiting on it journals nothing meanwhile. So each
/// receiver an envelope offers a note to is handed to a thread that does nothing
/// else, and its answer returns over the loop's own channel: notes to several
/// receivers in one envelope are offered concurrently, and each receiver's record
/// is written when that receiver answers. The envelope itself was answered as
/// its notes were handed here, each note `queued`, and everything else it
/// carries was committed before that — see [`hand_envelope`].
///
/// A receiver's notes keep the order they were claimed in **within their
/// delivery mode**: a live note handed while an earlier envelope's live note to
/// the same receiver is still outstanding waits here, unoffered, until that one
/// is answered, and a turn-end note likewise behind an earlier turn-end note —
/// see [`NoteDeliveries::hand`]. A live note never waits behind a turn-end note:
/// it is offered to the running turn at once, so a turn-end note pending for a
/// turn of hours does not hold back the correction meant to interrupt it.
/// Nothing else waits on a note.
pub(crate) struct NoteDeliveries {
    /// The claimer answering envelopes beside this driver's passes, where it runs
    /// one. See [`InPass`].
    in_pass: Option<std::sync::Arc<InPass>>,
    /// The loop's own channel, which each delivery thread answers on.
    answering: Sender<Message>,
    /// What every dispatch thread reads the outstanding deliveries' nodes from.
    in_flight: DeliveriesInFlight,
    /// Each envelope with a receiver still to answer, by its id, from the moment
    /// it is handed until its last receiver's answer is recorded.
    outstanding: BTreeMap<u64, Outstanding>,
    /// What a driver before this one claimed and never answered, and what a
    /// pass of this one claimed and did not reach, in claim order, for the next
    /// pass to reconcile ahead of anything it claims.
    behind: std::collections::VecDeque<crate::channel::QueuedCommands>,
    /// The answers a pass of this driver owed and could not write — see
    /// [`reconcile_edits`] — for the next pass to write first.
    owed: std::collections::VecDeque<CommandOutcome>,
    /// What the journal holds of each envelope among `behind` a driver before
    /// this one claimed, got as far as its effects, and never answered: answered
    /// from it in its turn rather than judged — see [`Recovered`].
    recovered: BTreeMap<u64, Effect>,
    /// Where the run's live-delivery sidecar is written, and what was last
    /// written there — see [`crate::channel::deliveries`]. `None` for a
    /// reconciler with no run of its own to report on.
    sidecar: Option<Sidecar>,
    /// The command queue's change token as it stood before this driver's last
    /// claim, so a pass whose queue has not moved claims nothing — see
    /// [`ChannelState::claim_commands_moved`].
    queue_seen: Option<onemessagebus::Fingerprint>,
}

/// The live-delivery sidecar one driver keeps current.
struct Sidecar {
    paths: RunPaths,
    written: Option<crate::channel::deliveries::LiveDeliveries>,
}

/// One handed envelope, until its last receiver has answered.
struct Outstanding {
    /// The envelope itself, already answered.
    envelope: crate::channel::QueuedCommands,
    /// The instant before its first note was offered — see [`reconcile_edits`].
    offered_at: u64,
    /// One answer per command, in command order: everything but its notes was
    /// committed when it was handed, and each note is answered with its
    /// receiver.
    answers: Vec<Option<Answered>>,
    /// Each receiver whose conversation has not answered yet.
    lanes: BTreeMap<String, Lane>,
}

/// What became of one command of a handed envelope.
#[derive(Debug, Clone, PartialEq)]
enum Answered {
    /// Its record is in the journal: for a note a live turn took, with how that
    /// turn took it.
    Committed(Option<crate::note::NoteTurn>),
    /// A live note handed to its receiver's inbox, whose record is written when
    /// that receiver's turn answers it: what the envelope's outcome, written as
    /// its notes are handed off, says of it.
    Queued,
    /// It refused, for this reason, and its refusal is in the journal.
    Refused(RecordedRefusal),
    /// Never offered, because an earlier note to the same receiver refused:
    /// nothing of it happened.
    NotAttempted,
    /// Validated, and not applied because another command of its envelope
    /// refused at delivery: nothing of it happened.
    Unapplied,
}

/// One receiver of a handed envelope, until its conversation answers.
struct Lane {
    /// How far its delivery thread has got.
    progress: std::sync::Arc<std::sync::Mutex<Progress>>,
    /// What the stream relayed of the receiver's addressed conversation meanwhile.
    witnessed: Vec<Envelope>,
    /// The receiver, as every dispatch thread sees it outstanding: released when
    /// this is dropped, which is after its answer is recorded or when the loop
    /// that owns it has gone.
    pending: PendingDelivery,
    /// When its notes were handed to the receiver's inbox, in epoch
    /// milliseconds.
    since: u64,
    /// Its notes' indices among the envelope's commands, in command order.
    notes: Vec<usize>,
    /// The delivery modes its notes carry, which decide what it waits behind.
    modes: Modes,
    /// Each of its notes' delivery mode and addressee, in command order beside
    /// `notes`: what the sidecar states of each.
    kinds: Vec<(crate::channel::deliveries::NoteMode, crate::note::Addressee)>,
    /// The conversation its notes are offered to, whose turn control says
    /// whether a live note can interrupt it.
    address: Option<TurnAddress>,
    /// Its notes, while an earlier envelope's note of a mode it carries to the
    /// same receiver is still outstanding: no thread is offering them yet, and
    /// one is started for them once no such note is — see
    /// [`NoteDeliveries::start_next`].
    waiting: Option<Vec<(usize, Box<ValidatedNote>)>>,
}

/// The delivery modes one receiver's notes of one envelope carry: a live note
/// keeps its order behind earlier live notes to the same receiver, and a
/// turn-end note behind earlier turn-end notes, and neither waits on the other.
///
/// One envelope's notes to one receiver are offered by one thread in command
/// order whatever their modes, so a lane carrying both keeps its place in both
/// orders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Modes {
    live: bool,
    turn_end: bool,
}

impl Modes {
    /// The modes `notes` carry.
    fn of<'a>(notes: impl IntoIterator<Item = &'a ValidatedNote>) -> Self {
        notes.into_iter().fold(Self::default(), |modes, note| {
            let turn_end = note.mode() == crate::channel::deliveries::NoteMode::TurnEnd;
            Self {
                live: modes.live || !turn_end,
                turn_end: modes.turn_end || turn_end,
            }
        })
    }

    /// Whether a lane carrying `self` keeps its order behind one carrying
    /// `earlier`.
    fn waits_behind(self, earlier: Self) -> bool {
        (self.live && earlier.live) || (self.turn_end && earlier.turn_end)
    }
}

/// How long a re-dispatch waits for a note delivery to its node to reach the
/// run's record before it is composed from the record as it stands.
///
/// A delivery is outstanding from the moment the loop hands it to the delivery
/// thread until the loop has journalled the conversation's answer; a
/// conversation that has ended has already answered, so what is left is the
/// loop's own turn to write it. Long enough for a loop busy with a pass, and
/// bounded so a delivery thread that never answers costs a re-dispatch this
/// much and no more.
pub(crate) const DELIVERY_RECORD_PATIENCE: Duration = Duration::from_secs(30);

/// The nodes a note delivery is outstanding for, shared between the loop that
/// alone adds and removes them and the dispatch threads that compose a
/// re-dispatch from the run's record.
///
/// A note the conversation answered is journalled by the loop, and the attempt
/// after it is composed on the dispatch's own thread from the journal: nothing
/// else orders the two, and a re-dispatch composed first starts without a note
/// the worker had already read.
#[derive(Clone, Debug, Default)]
pub(crate) struct DeliveriesInFlight(std::sync::Arc<InFlight>);

/// Each node with a delivery outstanding — how many, and since when — and the
/// signal a waiting re-dispatch is woken by when one ends.
#[derive(Debug, Default)]
struct InFlight {
    held: std::sync::Mutex<BTreeMap<String, (usize, Instant)>>,
    ended: std::sync::Condvar,
}

impl DeliveriesInFlight {
    fn held(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, (usize, Instant)>> {
        self.0
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mark `nodes` outstanding until the answer this returns is dropped.
    pub(crate) fn begin(&self, nodes: &BTreeSet<String>) -> PendingDelivery {
        let mut held = self.held();
        for node in nodes {
            held.entry(node.clone()).or_insert((0, Instant::now())).0 += 1;
        }
        PendingDelivery {
            in_flight: self.clone(),
            nodes: nodes.clone(),
        }
    }

    /// Since when a delivery to `node` has been outstanding, if one is.
    pub(crate) fn outstanding_since(&self, node: &str) -> Option<Instant> {
        self.held().get(node).map(|(_, since)| *since)
    }

    /// Wait until no delivery to `node` is outstanding, for at most `patience`:
    /// `true` once none is, `false` where one still was when it ran out.
    pub(crate) fn recorded_for(&self, node: &str, patience: Duration) -> bool {
        let (held, _) = self
            .0
            .ended
            .wait_timeout_while(self.held(), patience, |held| held.contains_key(node))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !held.contains_key(node)
    }
}

/// One delivery's nodes, outstanding until this is dropped.
#[derive(Debug)]
pub(crate) struct PendingDelivery {
    in_flight: DeliveriesInFlight,
    nodes: BTreeSet<String>,
}

impl Drop for PendingDelivery {
    fn drop(&mut self) {
        let mut held = self.in_flight.held();
        for node in &self.nodes {
            if let Some((count, _)) = held.get_mut(node) {
                *count -= 1;
                if *count == 0 {
                    held.remove(node);
                }
            }
        }
        drop(held);
        self.in_flight.0.ended.notify_all();
    }
}

impl NoteDeliveries {
    fn new(tx: &Sender<Message>, in_flight: &DeliveriesInFlight, paths: &RunPaths) -> Self {
        Self {
            in_pass: None,
            answering: tx.clone(),
            in_flight: in_flight.clone(),
            outstanding: BTreeMap::new(),
            behind: std::collections::VecDeque::new(),
            owed: std::collections::VecDeque::new(),
            recovered: BTreeMap::new(),
            sidecar: Some(Sidecar {
                paths: paths.clone(),
                written: None,
            }),
            queue_seen: None,
        }
    }

    fn idle(&self) -> bool {
        self.outstanding.is_empty()
            && self.behind.is_empty()
            && self.owed.is_empty()
            && self.in_pass.as_deref().is_none_or(InPass::settled)
    }

    /// Take what the journal holds of a recovered envelope, if it holds anything:
    /// that envelope is answered from it rather than judged.
    fn evidence_of(&mut self, id: u64) -> Option<Effect> {
        self.recovered.remove(&id)
    }

    /// The latest envelope before `before` with a note to `node` outstanding —
    /// offered or waiting — of a mode `modes` keeps its order behind: what a lane
    /// of envelope `before` carrying `modes` waits on, if anything.
    fn ahead_of(&self, node: &str, modes: Modes, before: u64) -> Option<u64> {
        self.outstanding
            .range(..before)
            .rev()
            .find(|(_, outstanding)| {
                outstanding
                    .lanes
                    .get(node)
                    .is_some_and(|lane| modes.waits_behind(lane.modes))
            })
            .map(|(id, _)| *id)
    }

    /// Seat a `withdraw-note` of a live note on the delivery holding that note.
    ///
    /// A note whose receiver already answered it, its envelope still waiting on
    /// another receiver, is refused as answered; one in an envelope a driver
    /// before this one claimed is refused as undecidable; and one no delivery
    /// holds is in an envelope held unjudged, and needs no seat.
    ///
    /// # Errors
    ///
    /// The refusal naming the note's disposition, as above.
    fn seat(&self, mut take_back: TakeBack) -> Result<TakeBack> {
        let Some((id, index)) = take_back.names() else {
            return Ok(take_back);
        };
        let [operation] = &take_back.operation;
        // llmlint: ignore[changed_behavior_has_e2e] a recovered envelope is answered from its
        // evidence in claim order, ahead of any `withdraw-note` this driver claims after it,
        // and nothing is outstanding to hold it back on the pass that claims it — so no
        // sequence of verbs and deaths reaches this; it keeps the answer right in a store
        // edited into that state.
        if self.recovered.contains_key(&id) {
            return Err(crate::withdrawal::undriven(operation));
        }
        let Some(outstanding) = self.outstanding.get(&id) else {
            return Ok(take_back);
        };
        // A note a turn took is on the record, so the record already refused
        // its withdrawal: one answered here was not taken.
        if outstanding.answers.get(index).is_some_and(Option::is_some) {
            return Err(crate::withdrawal::already_answered(operation, None));
        }
        take_back.seat = outstanding.lanes.values().find_map(|lane| {
            lane.notes
                .iter()
                .position(|at| *at == index)
                .map(|position| Seat {
                    progress: std::sync::Arc::clone(&lane.progress),
                    position,
                })
        });
        Ok(take_back)
    }

    /// Hand one validated, answered envelope's notes to their receivers, one
    /// delivery thread per receiver, each offering that receiver's notes in
    /// command order.
    ///
    /// `answers` is what the envelope's other commands already came to — each
    /// was committed before this. A receiver with a note of an earlier envelope
    /// still outstanding in a mode these notes carry gets no thread yet: its
    /// notes wait here, in claim order, until that note is answered, so no
    /// receiver is offered its live notes, or its turn-end notes, out of the
    /// order they were sent. A live note pending turn-end notes alone is offered
    /// at once. A receiver whose thread the host refuses
    /// is delivered to here instead, and its answer is sent over the loop's own
    /// channel exactly as a thread's would be, so nothing of it is lost.
    fn hand(
        &mut self,
        envelope: crate::channel::QueuedCommands,
        notes: Vec<(usize, Box<ValidatedNote>)>,
        answers: Vec<Option<Answered>>,
        offered_at: u64,
    ) {
        let mut by_receiver: BTreeMap<String, Vec<(usize, Box<ValidatedNote>)>> = BTreeMap::new();
        for (index, note) in notes {
            by_receiver
                .entry(note.node.clone())
                .or_default()
                .push((index, note));
        }
        let id = envelope.id;
        let since = sys::now_millis();
        let mut lanes = BTreeMap::new();
        let mut inline = Vec::new();
        for (node, notes) in by_receiver {
            let progress = std::sync::Arc::new(std::sync::Mutex::new(Progress::default()));
            let modes = Modes::of(notes.iter().map(|(_, note)| &**note));
            let behind_another = self.ahead_of(&node, modes, id).is_some();
            // llmlint: ignore-block[changed_behavior_has_e2e] what this closes is an ordering of two threads'
            // scheduling, which no CLI journey can force. `tests/note`'s
            // `a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node` drives this
            // path end to end through the binary, and failed through it under CPU contention
            // before this change;
            // `a_redispatch_waits_for_an_answered_delivery_to_reach_the_record` forces the
            // answered-but-unrecorded delivery by construction.
            let pending = self.in_flight.begin(&BTreeSet::from([node.clone()]));
            // llmlint: ignore-end[changed_behavior_has_e2e]
            let indices = notes.iter().map(|(index, _)| *index).collect();
            let kinds = notes
                .iter()
                .map(|(_, note)| (note.mode(), note.addressee))
                .collect();
            let address = notes.first().map(|(_, note)| note.address.clone());
            let waiting = if behind_another {
                Some(notes)
            } else {
                if let Err(notes) = self.start_lane(id, &node, notes, &progress) {
                    inline.push((node.clone(), notes));
                }
                None
            };
            lanes.insert(
                node,
                Lane {
                    progress,
                    witnessed: Vec::new(),
                    pending,
                    since,
                    notes: indices,
                    modes,
                    kinds,
                    address,
                    waiting,
                },
            );
        }
        let progress: BTreeMap<String, _> = lanes
            .iter()
            .map(|(node, lane)| (node.clone(), std::sync::Arc::clone(&lane.progress)))
            .collect();
        self.outstanding.insert(
            id,
            Outstanding {
                envelope,
                offered_at,
                answers,
                lanes,
            },
        );
        // llmlint: ignore-block[changed_behavior_has_e2e] a host refusing this process one
        // thread, or a thread gone before its first instruction, is resource exhaustion no CLI
        // journey can arrange — `Writeback::start` declines the same proof for the same reason.
        // What runs here is the delivery every thread runs, and the answer is recorded by the
        // same arm a thread's is.
        for (node, notes) in inline {
            let answer = lane_delivered(id, node.clone(), notes, &progress[&node]);
            // A loop that has gone has nobody left to record the answer for.
            let _ = self.answering.send(Message::NoteAnswered(Box::new(answer)));
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }

    /// Start the delivery of each lane of notes to `node` still waiting that no
    /// earlier envelope's note to it now holds back — an earlier lane, offered
    /// or waiting, of a mode it carries — now that one of them was answered.
    fn start_next(&mut self, node: &str) {
        let waiting: Vec<(u64, Modes)> = self
            .outstanding
            .iter()
            .filter_map(|(id, outstanding)| {
                let lane = outstanding.lanes.get(node)?;
                lane.waiting.is_some().then_some((*id, lane.modes))
            })
            .collect();
        let free: Vec<u64> = waiting
            .into_iter()
            .filter(|(id, modes)| self.ahead_of(node, *modes, *id).is_none())
            .map(|(id, _)| id)
            .collect();
        for id in free {
            let Some((notes, progress)) = self
                .outstanding
                .get_mut(&id)
                .and_then(|outstanding| outstanding.lanes.get_mut(node))
                .and_then(|lane| {
                    Some((lane.waiting.take()?, std::sync::Arc::clone(&lane.progress)))
                })
            else {
                continue;
            };
            // llmlint: ignore-block[changed_behavior_has_e2e] a host refusing this process one
            // thread is resource exhaustion no CLI journey can arrange — see `hand`.
            if let Err(notes) = self.start_lane(id, node, notes, &progress) {
                let answer = lane_delivered(id, node.to_owned(), notes, &progress);
                // A loop that has gone has nobody left to record the answer for.
                let _ = self.answering.send(Message::NoteAnswered(Box::new(answer)));
            }
            // llmlint: ignore-end[changed_behavior_has_e2e]
        }
    }

    /// Start one receiver's delivery thread, or hand its notes back where the
    /// host refuses the thread.
    fn start_lane(
        &self,
        id: u64,
        node: &str,
        notes: Vec<(usize, Box<ValidatedNote>)>,
        progress: &std::sync::Arc<std::sync::Mutex<Progress>>,
    ) -> std::result::Result<(), Vec<(usize, Box<ValidatedNote>)>> {
        let reported = std::sync::Arc::clone(progress);
        // The thread is started before it is given the notes, so a host that
        // refuses it hands them straight back rather than dropping them.
        let (handing, handed) = mpsc::channel::<Handed>();
        let tx = self.answering.clone();
        let receiver = node.to_owned();
        let started = std::thread::Builder::new()
            .name("note-delivery".to_string())
            .spawn(move || {
                let Ok(Handed { notes }) = handed.recv() else {
                    return;
                };
                let answer = lane_delivered(id, receiver, notes, &reported);
                // A loop that has gone has nobody left to record the answer for.
                let _ = tx.send(Message::NoteAnswered(Box::new(answer)));
            });
        // llmlint: ignore-block[changed_behavior_has_e2e] both arms below are a host refusing
        // this process one thread, or a thread gone before its first instruction, which is
        // resource exhaustion no CLI journey can arrange — see `hand`.
        if started.is_err() {
            return Err(notes);
        }
        if let Err(mpsc::SendError(Handed { notes })) = handing.send(Handed { notes }) {
            return Err(notes);
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
        Ok(())
    }

    /// Keep one relayed envelope of a conversation a note is outstanding for.
    ///
    /// Only what could be a presentation of it — the addressed member's own
    /// stream, of a receiver still waiting — and only until that receiver's
    /// answer is recorded, when [`watch_presentations`] reads it.
    fn witnessed(&mut self, node: &str, envelope: &Envelope) {
        for outstanding in self.outstanding.values_mut() {
            if let Some(lane) = outstanding.lanes.get_mut(node) {
                lane.witnessed.push(envelope.clone());
            }
        }
    }

    /// Record one receiver's answer: each of its notes is journalled — committed
    /// or refused — as that note's own record, and its node stops being
    /// outstanding once that record is written, whatever the envelope's other
    /// receivers are doing. The envelope's outcome, written as it was handed,
    /// is not written again; the next notes waiting for this receiver are
    /// offered now.
    ///
    /// A receiver no longer outstanding — one a `cancel` preempted, already
    /// answered and journalled — records nothing a second time. `true` where it
    /// committed anything, which moves the run.
    fn record_lane(
        &mut self,
        paths: &RunPaths,
        journal: &mut Journal,
        state: &mut Projected,
        in_flight: &mut BTreeMap<String, Dispatch>,
        answer: LaneAnswer,
    ) -> Result<bool> {
        let LaneAnswer {
            envelope,
            node,
            delivered,
        } = answer;
        let Some(lane) = self.take_lane(envelope, &node) else {
            return Ok(false);
        };
        let Some(outstanding) = self.outstanding.get_mut(&envelope) else {
            return Ok(false);
        };
        let changed = settle_lane(
            paths,
            journal,
            state,
            in_flight,
            outstanding,
            delivered,
            &lane.witnessed,
        )?;
        // Held until the delivery is on the record, so a re-dispatch waiting on
        // it reads the record with the delivery in it.
        drop(lane.pending);
        self.finish(paths, envelope);
        self.start_next(&node);
        Ok(changed)
    }

    /// Take receiver `node` of envelope `id` out of what is outstanding, with
    /// its node still outstanding to every dispatch thread until the lane is
    /// dropped.
    fn take_lane(&mut self, id: u64, node: &str) -> Option<Lane> {
        self.outstanding.get_mut(&id)?.lanes.remove(node)
    }

    /// Let go of envelope `id` once its last receiver's answer is recorded, with
    /// what was written down for it: its outcome was written as it was handed,
    /// and every note of it now has a record of its own, so a driver taking the
    /// run over has nothing of it left to answer.
    fn finish(&mut self, paths: &RunPaths, id: u64) {
        if !self
            .outstanding
            .get(&id)
            .is_some_and(|outstanding| outstanding.lanes.is_empty())
        {
            return;
        }
        self.outstanding.remove(&id);
        // llmlint: ignore[changed_behavior_has_e2e] a run directory this writer cannot
        // remove a file from is a host fault no verb makes; left behind, the file names an
        // envelope whose notes all have their record, which `recover_queued` reads as owing
        // nothing and removes.
        let _ = std::fs::remove_file(committing_path(paths, id));
    }

    /// Stop waiting on every outstanding receiver among `cancelled` whose thread
    /// is waiting on that receiver's conversation, or whose notes wait behind an
    /// earlier envelope's for it, and answer each in its conversation's place:
    /// every note of it not yet taken `refused`, naming cancelling envelope `by`,
    /// and journalled as any refusal is — that note's own record, beside the
    /// outcome its envelope was answered with as it was handed.
    ///
    /// A delivery thread blocks until its conversation answers, and nothing
    /// interrupts it: a worker inside a tool call that never returns never
    /// answers, and a `cancel` of that very node — the one lever for stopping
    /// it — would otherwise wait behind it for as long. So the cancel takes the
    /// delivery's place: that receiver stops being outstanding here, and whatever
    /// its thread answers later finds nothing to record — see
    /// [`record_lane`](Self::record_lane). The envelope's other receivers are left
    /// to their own conversations.
    ///
    /// A cancelled receiver whose thread is not waiting on its conversation — not
    /// started yet, or between two notes — is marked instead, so its thread offers
    /// no further note into the cancelled node and refuses each as preempted.
    fn preempt(
        &mut self,
        paths: &RunPaths,
        journal: &mut Journal,
        state: &mut Projected,
        in_flight: &mut BTreeMap<String, Dispatch>,
        cancelled: &BTreeSet<String>,
        by: u64,
    ) -> Result<()> {
        let mut preempted: Vec<(u64, String)> = Vec::new();
        let mut taken_back: Vec<(u64, String, oneagentgraph::note::NoteWithdrawer)> = Vec::new();
        for (id, outstanding) in &self.outstanding {
            for (node, lane) in &outstanding.lanes {
                if !cancelled.contains(node) {
                    continue;
                }
                if lane.waiting.is_some() {
                    preempted.push((*id, node.clone()));
                    continue;
                }
                let mut progress = lane
                    .progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if progress
                    .offering
                    .as_ref()
                    .is_some_and(|offering| offering.node == *node)
                {
                    // Taken back from its conversation, so no turn presents a
                    // note the run answers refused — and preempted only once that
                    // succeeds. An offer with nothing to take back was never
                    // admitted, so no turn read it either.
                    match progress.withdrawer.clone() {
                        Some(withdrawer) => taken_back.push((*id, node.clone(), withdrawer)),
                        None => preempted.push((*id, node.clone())),
                    }
                } else {
                    progress.cancelled.entry(node.clone()).or_insert(by);
                }
            }
        }
        // A withdrawal the conversation refuses is a note a turn took first: the
        // worker has read it, so it is not answered refused here. Its delivery
        // thread records what the conversation answered, and refuses as preempted
        // every later note of its lane, which the node's cancel parks.
        for (id, node, withdrawer) in taken_back {
            if withdrawer.withdraw().is_ok() {
                preempted.push((id, node));
                continue;
            }
            if let Some(lane) = self
                .outstanding
                .get(&id)
                .and_then(|outstanding| outstanding.lanes.get(&node))
            {
                lane.progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .cancelled
                    .entry(node.clone())
                    .or_insert(by);
            }
        }
        for (id, node) in preempted {
            let Some(lane) = self.take_lane(id, &node) else {
                continue;
            };
            let Some(outstanding) = self.outstanding.get_mut(&id) else {
                continue;
            };
            // What the thread had finished was taken by that conversation, so it
            // is committed as delivered; the note it was waiting on, and any
            // after it, never was — and one a `withdraw-note` took back already
            // is that withdrawal's.
            let (finished, withdrawn) = {
                let mut progress = lane
                    .progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (
                    std::mem::take(&mut progress.finished),
                    progress.withdrawn.clone(),
                )
            };
            let mut finished = finished;
            let delivered = lane
                .notes
                .iter()
                .enumerate()
                .map(|(position, index)| {
                    let ruling = match finished.remove(&position) {
                        Some(operations) => Ok(Delivery::Committed(operations)),
                        None if withdrawn.contains(&position) => Ok(Delivery::Withdrawn),
                        None => Err(preempted_note(&node, by)),
                    };
                    (*index, ruling)
                })
                .collect();
            settle_lane(
                paths,
                journal,
                state,
                in_flight,
                outstanding,
                delivered,
                &lane.witnessed,
            )?;
            drop(lane.pending);
            self.finish(paths, id);
            self.start_next(&node);
        }
        Ok(())
    }

    /// Write the run's live-delivery sidecar where what is outstanding or held
    /// has changed since it was last written.
    ///
    /// A write that fails is tried again on the next call: the sidecar is what a
    /// reader is told about the deliveries, and nothing the run decides reads it.
    fn publish(&mut self) {
        let now = self.snapshot();
        let Some(sidecar) = self.sidecar.as_mut() else {
            return;
        };
        if sidecar.written.as_ref() == Some(&now) {
            return;
        }
        // llmlint: ignore[changed_behavior_has_e2e] a run directory this writer cannot
        // write into is a host fault no verb makes; the sidecar is tried again on the
        // next pass, and a reader without it reads no live delivery information.
        if now.write(&sidecar.paths).is_ok() {
            sidecar.written = Some(now);
        }
    }

    /// Every note outstanding, as the sidecar states it: one `queued` entry per
    /// note handed to a receiver's inbox and not yet taken, withdrawn, expired or
    /// answered, naming its index, its mode, and whether it is **offered** to its
    /// receiver's turn or **held** here behind an earlier note — of the same mode
    /// in an earlier envelope, or earlier in its own — with that note's envelope.
    /// An offered live note whose receiver's turn was opened without interrupt
    /// control carries the sibling's reason it cannot interrupt that turn.
    fn snapshot(&self) -> crate::channel::deliveries::LiveDeliveries {
        use crate::channel::deliveries::{
            Delivery as Live, LiveDeliveries, LiveDelivery, NoteMode, NoteStage, NoteStanding,
        };
        let mut entries = Vec::new();
        for (id, outstanding) in &self.outstanding {
            for (node, lane) in &outstanding.lanes {
                let (offering, answered, withdrawn) = {
                    let progress = lane
                        .progress
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    (
                        progress.offering.clone(),
                        progress.answered,
                        progress.withdrawn.clone(),
                    )
                };
                let ahead = lane
                    .waiting
                    .is_some()
                    .then(|| self.ahead_of(node, lane.modes, *id))
                    .flatten();
                for (position, (index, (mode, addressee))) in
                    lane.notes.iter().zip(&lane.kinds).enumerate()
                {
                    // Taken back by a committed `withdraw-note`, whose record it is.
                    if withdrawn.contains(&position) {
                        continue;
                    }
                    // One its conversation has answered stays offered until the
                    // lane's answer is journalled, so no reader finds it neither
                    // waiting nor recorded; `status` drops it once the journal
                    // holds its record.
                    let offered = lane.waiting.is_none()
                        && (position < answered
                            || offering
                                .as_ref()
                                .map_or(position == answered, |at| at.position == position));
                    let stage = if offered {
                        NoteStage::Offered
                    } else {
                        NoteStage::Held {
                            behind_envelope: ahead.unwrap_or(*id),
                        }
                    };
                    let cannot_interrupt = (offered && *mode == NoteMode::Live)
                        .then(|| {
                            lane.address
                                .as_ref()
                                .and_then(|at| agentgraph::uninterruptible(at, *addressee))
                        })
                        .flatten();
                    entries.push(LiveDelivery {
                        envelope: *id,
                        delivery: Live::Queued {
                            node: node.clone(),
                            since: lane.since,
                            deadline: offering
                                .as_ref()
                                .filter(|at| offered && at.position == position)
                                .and_then(|at| at.deadline),
                            note: NoteStanding {
                                index: u32::try_from(*index).ok(),
                                mode: Some(*mode),
                                stage: Some(stage),
                                cannot_interrupt,
                            },
                        },
                    });
                }
            }
        }
        LiveDeliveries::of(entries)
    }
}

/// The sidecar is emptied as the driver lets go of the run, so what it says is
/// only ever what a live driver holds — unless what the file holds is no longer
/// what this driver wrote, which is a driver that superseded this one writing
/// its own, and not this one's to empty.
impl Drop for NoteDeliveries {
    fn drop(&mut self) {
        let Some(sidecar) = &self.sidecar else {
            return;
        };
        let Some(written) = sidecar.written.as_ref() else {
            return;
        };
        // llmlint: ignore-block[changed_behavior_has_e2e] a driver lets go with a delivery
        // outstanding only when it is superseded or fails on its own store: `stop` and a host
        // shutdown end it by signal, and a run that completes waits for its deliveries first —
        // so no verb reaches this with entries to empty. Nothing reads what it would leave as
        // a delivery either way: `status` reads the sidecar only beside a live driver, which
        // `status_reads_a_held_delivery_as_delivering_and_what_waits_behind_it_as_held` drives
        // through a killed one.
        if written.deliveries.is_empty()
            || crate::channel::deliveries::LiveDeliveries::read(&sidecar.paths).as_ref()
                != Some(written)
        {
            return;
        }
        let _ = crate::channel::deliveries::LiveDeliveries::of(Vec::new()).write(&sidecar.paths);
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
}

/// Offer one receiver's notes, in command order, and answer what each came to.
fn lane_delivered(
    id: u64,
    node: String,
    notes: Vec<(usize, Box<ValidatedNote>)>,
    progress: &std::sync::Mutex<Progress>,
) -> LaneAnswer {
    let (indices, staged): (Vec<usize>, Vec<Staged>) = notes
        .into_iter()
        .map(|(index, note)| (index, Staged::Note(note)))
        .unzip();
    let delivered = deliver_envelope(staged, Some(progress));
    LaneAnswer {
        envelope: id,
        node,
        delivered: indices.into_iter().zip(delivered).collect(),
    }
}

/// Journal what one receiver's notes came to — each committed, refused, or never
/// offered — into the envelope's answers. `true` where any was committed.
fn settle_lane(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    in_flight: &mut BTreeMap<String, Dispatch>,
    outstanding: &mut Outstanding,
    delivered: Vec<(usize, std::result::Result<Delivery, Error>)>,
    witnessed: &[Envelope],
) -> Result<bool> {
    let id = outstanding.envelope.id;
    let author = outstanding.envelope.author.clone();
    let mut changed = false;
    for (index, ruling) in delivered {
        let Some(command) = outstanding.envelope.commands.get(index) else {
            continue;
        };
        let answered = match ruling {
            Ok(Delivery::Committed(operations) | Delivery::TakenBack(operations)) => {
                let operations =
                    from_envelope(&operations, id, index, outstanding.envelope.provenance);
                commit_command(
                    paths,
                    journal,
                    state,
                    author.clone(),
                    outstanding.envelope.provenance,
                    command,
                    &operations,
                    in_flight,
                    id,
                )?;
                watch_presentations(
                    paths,
                    journal,
                    &operations,
                    in_flight,
                    Presented {
                        offered_at: outstanding.offered_at,
                        envelope: id,
                    },
                    witnessed,
                )?;
                changed = true;
                Answered::Committed(turn_of(&operations))
            }
            // Its envelope was answered with it `queued`, so it is owed a record
            // of its own like any note handed off: refused, since it was never
            // offered.
            Ok(Delivery::NotAttempted) => {
                let error = never_offered(&outstanding.envelope.commands, index);
                record_rejection(
                    paths,
                    journal,
                    author.clone(),
                    command,
                    &error,
                    Some((id, index)),
                )?;
                Answered::Refused(RecordedRefusal::of(&error))
            }
            // Its withdrawal is its record, and its envelope is answered again
            // through it — see [`crate::withdrawal::answer_each`].
            Ok(Delivery::Withdrawn) => {
                Answered::Refused(RecordedRefusal::Text(WITHDRAWN_LIVE.to_string()))
            }
            Err(error) => {
                record_rejection(
                    paths,
                    journal,
                    author.clone(),
                    command,
                    &error,
                    Some((id, index)),
                )?;
                Answered::Refused(RecordedRefusal::of(&error))
            }
        };
        if let Some(slot) = outstanding.answers.get_mut(index) {
            *slot = Some(answered);
        }
    }
    Ok(changed)
}

/// The refusal a handed note is recorded with when its receiver's thread never
/// offered it, because an earlier note of the same envelope to that receiver
/// refused.
fn never_offered(commands: &[Command], index: usize) -> Error {
    let node = match commands.get(index) {
        Some(Command::Note { id, .. }) => id.as_str(),
        _ => "its node",
    };
    Error::Refused(format!(
        "not offered: an earlier note of this envelope to node '{node}' refused, so this one \
         was never offered to that node's conversation; resend it on its own if it is still \
         wanted"
    ))
}

/// What one command that did **not** refuse is reported as, when something else
/// in its envelope did.
///
/// One trait rather than a word chosen at each call site, because the two phases
/// answer it differently and the difference is the point: nothing validation
/// touched has had an effect, and something delivery touched may have.
trait Unapplied {
    /// This command's own word in the answer a refused envelope is given.
    fn unapplied_as(&self) -> crate::channel::CommandVerdict;
}

impl Unapplied for Staged {
    /// Validation offers nothing to any conversation and writes nothing, so a
    /// command that got no further than this phase had no effect at all.
    fn unapplied_as(&self) -> crate::channel::CommandVerdict {
        crate::channel::CommandVerdict::Validated
    }
}

impl Unapplied for Delivery {
    /// A note a conversation **read** is the one command a refusal cannot take
    /// back, and it is the only thing this phase can leave behind: a command it
    /// never reached did nothing, a compiled command commits only in the journal
    /// phase, and a note nothing took was carried rather than read.
    fn unapplied_as(&self) -> crate::channel::CommandVerdict {
        if self.committed().iter().any(|operation| {
            matches!(
                operation,
                edits::Operation::NoteDelivered { reached, .. }
                    if reached.a_conversation_read_it()
            )
        }) {
            crate::channel::CommandVerdict::Delivered
        } else {
            crate::channel::CommandVerdict::Validated
        }
    }
}

/// What a command's envelope says of it, beside the command itself.
struct Sent<'a> {
    author: crate::channel::Author,
    origin: crate::ruling::Origin,
    /// What a merge requires, as the command that sent the envelope read it.
    required: Option<&'a RequiredChecksRead>,
}

/// Validate one command against the staged state, without acting on it.
///
/// The half of the old compile-and-deliver that decides whether the ask is one
/// this run can act on. A note is validated and composed and offered to nothing:
/// [`validate_manager_note`] is the whole of what can be decided before a
/// conversation is reached, and the conversation's own answer is the delivery's.
fn validate_command(
    paths: &RunPaths,
    state: &RunState,
    sent: Sent<'_>,
    command: &Command,
    launch: &LaunchRecord,
    in_flight: &BTreeMap<String, Dispatch>,
) -> Result<Staged> {
    let Sent {
        author,
        origin,
        required,
    } = sent;
    // The loop's own frontier, which is the ledger's plus what only this process
    // knows: which dispatches are still running. A node the journal records as
    // parked can still have one, and an edit judged without that is the edit
    // that returns a node to a workspace its own predecessor is holding.
    let frontier = Frontier {
        in_flight: in_flight
            .iter()
            .map(|(id, dispatch)| (id.clone(), dispatch.live()))
            .collect(),
        // The launch's own, read off the record this loop read strictly at the
        // start of the pass — never out of this process's environment, which is
        // a driver an `adopt` started somewhere else with a different one.
        node_validator: launch.node_validator().map(str::to_owned),
        graph_validation: Some(crate::edits::GraphValidation {
            default_graph: oneagentgraph::config::ConfigRef(launch.node_graph.clone()),
            launch_node_sets: launch.node_sets.clone(),
            launch_dir: launch.dir.clone(),
        }),
        approved: crate::human_items::runtime::approved_steps(paths, launch, &state.graph),
        required_checks: required.cloned().map(std::sync::Arc::new),
        ..state.frontier()
    };
    let mut candidate = state.graph.clone();
    let operations = edits::compile(&mut candidate, &frontier, author, command)?;
    if matches!(
        command,
        Command::Drop {
            close_change_request: true,
            ..
        }
    ) {
        return crate::withdrawals::stage_drop(paths, state, &frontier, &candidate, operations);
    }
    if let Command::Retitle { id, .. } = command {
        let subject = in_flight.get(id).map(|dispatch| dispatch.subject.clone());
        return Ok(staged_retitle(operations, state, id, subject));
    }
    if let Command::Decline { .. } = command {
        return crate::reply::staged_decline(paths, state, launch.review_reply_graph(), operations);
    }
    if let Command::WithdrawNote {
        envelope,
        index,
        reason,
    } = command
    {
        return crate::withdrawal::validate(paths, envelope, *index, reason).map(|validated| {
            match validated {
                crate::withdrawal::Validated::Carried(operations) => Staged::Compiled(operations),
                crate::withdrawal::Validated::Live(operation) => {
                    Staged::TakeBack(Box::new(TakeBack::new(*operation)))
                }
            }
        });
    }
    let Command::Note {
        id,
        addressee,
        text,
        criterion,
        deliver,
        persist,
        delivery_timeout_seconds,
    } = command
    else {
        return Ok(Staged::Compiled(operations));
    };
    // The note's own record is the delivery's, so the structural compile above
    // contributed none: it established that the ask is one this run can act on.
    validate_manager_note(&Offered {
        origin,
        id,
        addressee: *addressee,
        text,
        criterion: criterion.as_ref(),
        reach: crate::note::Reach::of(id, *deliver, *persist, *delivery_timeout_seconds)?,
        dispatchable: frontier.recorded.get(id) != Some(&NodeStatus::Done),
        // Resolved here, in the pass that offers nothing to anybody: the live
        // turn of a dispatch this process is running, and otherwise the member
        // the node's last dispatch reported. A run with no member for this node
        // is refused — or carried — before any note of the envelope is offered.
        address: in_flight
            .get(id)
            .and_then(|dispatch| dispatch.control.clone())
            .or_else(|| last_turn_address(paths, id)),
    })
}

/// Write one compiled command into the run's record, and act on it.
///
/// Called only once the whole envelope has compiled, so everything here either
/// succeeds or is a failure of the run's own journal — which ends the pass
/// rather than half-applying an envelope.
#[allow(
    clippy::too_many_arguments,
    reason = "the run's record, journal and state, the command with its author and \
              operations, the dispatches it may cancel, and the envelope it came in"
)]
fn commit_command(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    author: crate::channel::Author,
    provenance: crate::provenance::Provenance,
    command: &Command,
    operations: &[edits::Operation],
    in_flight: &BTreeMap<String, Dispatch>,
    envelope: u64,
) -> Result<()> {
    // Dropping or retrying a running node raises its cooperative cancellation
    // signal: the dispatch stops and, for a lifecycle node, preserves what it
    // committed.
    for target in cancelled_by(command) {
        if let Some(dispatch) = in_flight.get(&target) {
            dispatch.cancel.cancel();
        }
    }
    journal.emit(
        journalled_as(operations),
        journal::labels(&paths.run, None),
        with_provenance(
            journal::payload(&[
                ("author", json!(author)),
                ("command", json!(command)),
                ("operations", json!(operations)),
                ("operation_kinds", json!(operation_kinds(operations))),
                ("envelope", json!(envelope)),
            ]),
            provenance,
        ),
    )?;
    record_operation_facts(paths, journal, author.clone(), operations)?;
    // A note withdrawn after its own envelope was answered is that envelope's to
    // answer again: its command is refused now, carrying why. Written after the
    // withdrawal is on the record, so a driver that dies between the two leaves
    // its successor the answer to write — see `withdrawal::answer_owed`.
    if operations
        .iter()
        .any(|operation| matches!(operation, edits::Operation::NoteWithdrawn { .. }))
    {
        crate::review::failpoint("after-note-withdrawn")?;
    }
    crate::withdrawal::answer_each(paths, operations, Some(envelope))?;
    // An edit any author but the planner made is the planner's to review: it was
    // applied on that author's own judgement, so the planner learns of it without
    // being asked to approve it first.
    if !author.is_planner() {
        if let Some(surface) = non_planner_edit(&author, command) {
            raise(paths, journal, surface)?;
        }
    }
    state.refresh(paths);
    Ok(())
}

/// Hand every note one command delivered to the watch of the dispatch it was
/// delivered into, and record what the stream has already shown of it.
///
/// A note delivered while the dispatch is live is owed a presentation the stream
/// has to show — routed onward by the conversation, or carried and still readable
/// into a turn by a lever outside the seam — and the dispatch's own watch records
/// each as it happens and nothing before. Called once the delivery's own record is
/// written, so a `note-shown` is never ahead of the `note-delivered` it confirms.
///
/// `witnessed` is the part of the stream that was relayed while the conversation's
/// answer was outstanding — a conversation that takes a note as its turn ends can
/// open the turn carrying it before the answer reaches this writer. It is read
/// through a watch holding **only** this note, since every other note of the
/// dispatch has already been shown whatever those envelopes showed it, and what
/// is still owed afterwards joins the dispatch's watch. Read whether or not the
/// dispatch is still in flight: a presentation that happened while the answer was
/// on its way happened while the dispatch was live.
fn watch_presentations(
    paths: &RunPaths,
    journal: &mut Journal,
    operations: &[edits::Operation],
    in_flight: &mut BTreeMap<String, Dispatch>,
    presented: Presented,
    witnessed: &[Envelope],
) -> Result<()> {
    let Presented {
        offered_at,
        envelope,
    } = presented;
    for operation in operations {
        let (edits::Operation::NoteDelivered { node, .. }, Some(note)) =
            (operation, crate::note::RecordedNote::of_delivery(operation))
        else {
            continue;
        };
        let mut watch = crate::note::Presentations::default();
        watch.delivered_while_live(note, offered_at, Some(envelope));
        for envelope in witnessed
            .iter()
            .filter(|envelope| envelope.labels.node.as_deref() == Some(node.as_str()))
        {
            for shown in watch.observe(envelope) {
                journal.emit(
                    journal::PipelineKind::NoteShown,
                    journal::labels(&paths.run, Some(node)),
                    shown.payload(),
                )?;
            }
        }
        if let Some(dispatch) = in_flight.get_mut(node) {
            dispatch.presentations.absorb(watch);
        }
    }
    Ok(())
}

/// Where the notes [`watch_presentations`] watches for came from: the instant
/// before the first was offered, and the command envelope that carried them.
#[derive(Debug, Clone, Copy)]
struct Presented {
    offered_at: u64,
    envelope: u64,
}

/// `payload` with whose words its command carried, where they are the user's:
/// a record of the manager's own carries no key, so it is the record a build
/// before the field wrote, and reads back as the manager's.
pub(crate) fn with_provenance(
    mut payload: serde_json::Map<String, Value>,
    provenance: crate::provenance::Provenance,
) -> serde_json::Map<String, Value> {
    if !provenance.is_manager() {
        payload.insert("provenance".into(), json!(provenance));
    }
    payload
}

/// Which kind one accepted command is journalled under.
///
/// `edit-committed` means committing this command is what made the change it
/// records, and only that. A command every one of whose operations is a
/// **report** — a `finding` that went to the planner's surface queue, a
/// `complete` journalled as its own `completion-requested` — changed nothing a
/// reader folds, and calling it a committed edit made one kind carry two
/// meanings. A correct observer raised that as a defect twice.
///
/// The question is [`edits::Operation::commits_a_change`]'s, and it is
/// deliberately wider than the desired graph: an operation that moves only the
/// node record beside it is one a reader of this record moves too.
///
/// Nothing is lost by the split, in either direction: what a reader reads off
/// this record is the operation list, and both kinds carry the same one.
pub(crate) fn journalled_as(operations: &[edits::Operation]) -> journal::PipelineKind {
    if operations.iter().any(edits::Operation::commits_a_change) {
        journal::PipelineKind::EditCommitted
    } else {
        journal::PipelineKind::CommandAccepted
    }
}

/// The kinds of the operations one record committed, in the order it committed
/// them.
///
/// So a reader keys on *what happened* without deserializing the command that
/// produced it, or the operation list, or knowing which ops each op-word can
/// compile to. Written on both kinds, because a reader that has to know which
/// kind carries the field is back to keying on the kind.
pub(crate) fn operation_kinds(operations: &[edits::Operation]) -> Vec<String> {
    operations.iter().map(edits::Operation::kind).collect()
}

/// The artifact kind an `edit-rejected`'s complete refusal is kept under.
const FULL_REASON_ARTIFACT: &str = "edit-rejected-full-reason";

/// What an `edit-rejected` records of its refusal beside `reason`: the one line a reader
/// shows it by, and the complete text it keeps as an artifact of the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefusalAccount {
    /// The record's `summary`.
    pub(crate) summary: crate::payload::Summary,
    /// The complete refusal, every line kept.
    pub(crate) full: String,
    /// Whether `full` stops short of what was said, at the bound it was read to.
    pub(crate) truncated: bool,
}

impl RefusalAccount {
    /// The account of a refusal the engine decided itself: its error's own text, the summary
    /// without the `refused: ` prefix `reason` carries.
    pub(crate) fn of(error: &Error) -> Self {
        Self::of_text(&error.to_string())
    }

    /// The account of a refusal whose whole text is `text`.
    fn of_text(text: &str) -> Self {
        Self {
            summary: crate::payload::Summary::of(text.strip_prefix("refused: ").unwrap_or(text)),
            full: text.to_owned(),
            truncated: false,
        }
    }

    /// Keep the complete text as an artifact of the record about to be written, and stamp
    /// `payload` with the summary and that artifact's id; the artifact is the record's to carry.
    fn stamp(
        &self,
        journal: &Journal,
        payload: &mut serde_json::Map<String, Value>,
    ) -> Result<crate::event::ArtifactRef> {
        let artifact = journal.artifact(FULL_REASON_ARTIFACT, &self.full)?;
        payload.insert("summary".into(), json!(self.summary));
        payload.insert("full_reason".into(), json!(artifact.id));
        payload.insert("full_reason_truncated".into(), json!(self.truncated));
        Ok(artifact)
    }
}

/// Put one refused edit into the run's record: the rejection, and the surface that
/// makes sure nobody has to go looking for it.
///
/// Both writers of the graph call this — the reconciler, and `reply` when nothing
/// is driving the run and it becomes the single writer itself — because which of
/// them judged an edit is an accident of timing and a planner reading the record
/// afterwards should not be able to tell. A note that reached nobody is the case
/// this matters most for: the whole point of refusing one is that the
/// non-delivery is *said*, and a refusal recorded on one path only is silence on
/// the other.
///
/// The refusal is one the engine decided itself; [`record_accounted_rejection`] records one
/// whose account another judge gave.
///
/// # Errors
///
/// The reason the run's own journal or channel could not be written.
pub(crate) fn record_rejection(
    paths: &RunPaths,
    journal: &mut Journal,
    author: crate::channel::Author,
    command: &Command,
    error: &Error,
    at: Option<(u64, usize)>,
) -> Result<()> {
    let account = RefusalAccount::of(error);
    record_accounted_rejection(paths, journal, author, command, error, &account, at)
}

/// [`record_rejection`], recording `account` as the refusal's summary and complete text.
///
/// The record is labelled with the node the command names, whether or not the run's graph
/// holds it, so a node-scoped read of the journal finds it; and the surface raised for it
/// names the record by its stream and `seq`, so a reader shows the two as one refusal.
///
/// # Errors
///
/// The reason the run's own journal or channel could not be written.
pub(crate) fn record_accounted_rejection(
    paths: &RunPaths,
    journal: &mut Journal,
    author: crate::channel::Author,
    command: &Command,
    error: &Error,
    account: &RefusalAccount,
    at: Option<(u64, usize)>,
) -> Result<()> {
    let node = crate::channel::target_of(command);
    let mut payload = journal::payload(&[
        ("author", json!(author)),
        ("command", json!(command)),
        ("reason", json!(error.to_string())),
    ]);
    if let Some((envelope, index)) = at {
        payload.insert("envelope".into(), json!(envelope));
        payload.insert("index".into(), json!(index));
    }
    if let Some(refusal) = error.refusal() {
        payload.insert("refusal".into(), json!(refusal));
    }
    if let Some(node) = &node {
        payload.insert("node".into(), json!(node));
    }
    let artifact = account.stamp(journal, &mut payload)?;
    journal.emit_with_artifacts(
        journal::PipelineKind::EditRejected,
        journal::labels(&paths.run, node.as_deref()),
        payload,
        vec![artifact],
    )?;
    let rejection = journal.last_written();
    // Every rejection is also surfaced, so no accepted command is silently
    // dropped.
    let surface = Surface {
        domain: None,
        id: 0,
        kind: "edit-rejected".into(),
        message: format!("reconciler: rejected — {error}"),
        source: crate::channel::source::RECONCILER.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: None,
        correlation: None,
        declined_ruling: None,
    };
    let Some(queued) = offer_surface(paths, journal, &ChannelState::of_paths(paths)?, &surface)?
    else {
        return Ok(());
    };
    journal_surface_queued(
        paths,
        journal,
        &queued,
        &queued.message,
        &[],
        Some(&rejection),
    )
}

/// Refuse, whole, a claimed record that does not decode as this build's envelope.
///
/// The claim has already moved the queue's cursor past it, so this is the only
/// answer it gets: one outcome line carrying its id and the decoder's message and
/// no per-command results, because nothing of it was judged; an `edit-rejected`
/// for each command it carried, as sent, under its own author; and one surface,
/// so nobody has to go looking for it. Nothing of the envelope applies — a
/// command in it that would decode on its own included — exactly as an envelope
/// one of whose commands is refused applies nothing.
fn refuse_undecodable(
    paths: &RunPaths,
    journal: &mut Journal,
    channel: &ChannelState,
    record: &Undecodable,
) -> Result<()> {
    let account = RefusalAccount::of_text(&record.reason);
    for command in &record.commands {
        let mut payload = refused_undecodable(record, command);
        let artifact = account.stamp(journal, &mut payload)?;
        journal.emit_with_artifacts(
            journal::PipelineKind::EditRejected,
            journal::labels(&paths.run, None),
            payload,
            vec![artifact],
        )?;
    }
    raise(
        paths,
        journal,
        Surface {
            domain: None,
            id: 0,
            kind: "edit-rejected".into(),
            message: format!(
                "reconciler: rejected envelope {} — {}",
                record.id, record.reason
            ),
            source: crate::channel::source::RECONCILER.into(),
            blocking: false,
            queued_at: sys::now_millis(),
            abandoned: false,
            asker: None,
            workstream: None,
            correlation: None,
            declined_ruling: None,
        },
    )?;
    channel.answer_commands(&CommandOutcome {
        id: record.id,
        applied: false,
        reason: Some(record.reason.clone()),
        results: Vec::new(),
    })
}

/// The `edit-rejected` payload of one command of a record [`refuse_undecodable`]
/// refuses, naming the record's envelope only where the record carries its own
/// id: one answered under `0` for want of an id names no envelope, since a real
/// envelope `0` is another envelope entirely.
fn refused_undecodable(record: &Undecodable, command: &Value) -> serde_json::Map<String, Value> {
    let mut payload = journal::payload(&[
        ("author", json!(record.author)),
        ("command", command.clone()),
        ("reason", json!(record.reason)),
    ]);
    if record.carries_id {
        payload.insert("envelope".into(), json!(record.id));
    }
    payload
}

/// One note as it is offered: the note itself, and where it may land.
///
/// A struct rather than five parameters because the note's two axes are read
/// together and mean nothing apart — see
/// [`Command::Note`](crate::channel::Command::Note), which is where what each of
/// them decides is declared, and [`crate::note::Reach`], which is the pair they
/// make once the envelope has refused the combination that lands nowhere.
pub(crate) struct Offered<'a> {
    /// Whose words the note is, and the reference it is declined by: what the
    /// attribution the conversation is handed it under says.
    pub origin: crate::ruling::Origin,
    pub id: &'a str,
    pub addressee: crate::note::Addressee,
    pub text: &'a crate::note::NoteText,
    pub criterion: Option<&'a crate::note::Criterion>,
    /// Where it may land: whether the running turn is attempted, and how — by
    /// interrupting it or at its end, and for how long — and whether a note no
    /// turn took is composed into the node's next dispatch.
    pub reach: crate::note::Reach,
    /// Whether the node has a next dispatch at all. A node that has settled `done`
    /// does not, which is what turns a carry into the reach-nobody refusal.
    // llmlint: ignore[invalid_states_unrepresentable] this is a predicate about
    // the run rather than domain state with named alternatives: it is read off
    // the frontier as `recorded != Done` and has no third value and no invalid
    // combination with anything beside it. An enum here would name the two
    // halves of one boolean question and buy nothing back.
    pub dispatchable: bool,
    /// The conversation a live attempt would be offered to, resolved **here**
    /// rather than at delivery: the control handle of a dispatch this process is
    /// running where there is one, and otherwise the member the node's last
    /// dispatch reported.
    ///
    /// `None` is a node no dispatch of which has reported a member yet, and
    /// resolving it in the validation phase is what makes "there is nobody to
    /// offer this to" a refusal decided **before** any note of the envelope has
    /// been offered to anything, rather than one made after an earlier one has
    /// already been read.
    ///
    /// Resolving it early also means a member that first reports itself *between*
    /// this pass and the delivery is not reached. That is the trade the atomicity
    /// asks for and it costs almost nothing: for a node with a next dispatch the
    /// note is carried to it rather than lost, and the only ask it turns into a
    /// refusal is `deliver: live` with `persist: false` — which is a caller saying
    /// "the running turn or nobody" about a node that had no running turn when the
    /// envelope was judged.
    pub address: Option<TurnAddress>,
}

/// One manager note, validated and composed and **not** offered to anything.
///
/// The output of [`validate_manager_note`] and the only input
/// [`deliver_manager_note`] takes, so the two halves cannot be run out of order
/// and a pass that has only validated cannot have delivered: there is no way to
/// reach a conversation without this value, and the only thing that produces one
/// touches nothing outside the run.
///
/// It owns what it carries rather than borrowing the command, because it outlives
/// the validation pass: the whole envelope is validated before any of it is
/// delivered.
pub(crate) struct ValidatedNote {
    /// The node whose conversation it is for.
    node: String,
    /// Whose task it says it is updating.
    addressee: crate::note::Addressee,
    /// What that party is to read.
    text: crate::note::NoteText,
    /// The criterion it binds, where it binds one.
    criterion: Option<crate::note::Criterion>,
    /// Where it may land, and how long it may wait for a turn to take it.
    reach: crate::note::Reach,
    /// The conversation the delivery offers it to, resolved by the validation
    /// that produced this value. Delivery resolves nothing: a note that reaches
    /// this type has somewhere to be offered, and the only thing left to decide
    /// is what that conversation says.
    address: TurnAddress,
    /// Whether the node has a next dispatch to carry it to.
    // llmlint: ignore[invalid_states_unrepresentable] the same predicate
    // `Offered::dispatchable` is, read off the frontier as `recorded != Done`, with the
    // same reasoning: it has no third value and no invalid combination with anything
    // beside it.
    dispatchable: bool,
    /// The note as the seam takes it, composed once here rather than again at
    /// delivery — so the thing that was validated is the thing that is delivered.
    composed: crate::note::Note,
}

impl ValidatedNote {
    /// How it reaches the running turn: by interrupting it, or at its end.
    fn mode(&self) -> crate::channel::deliveries::NoteMode {
        match self.reach.live().map(|live| live.delivery) {
            Some(crate::note::Delivery::TurnEnd) => crate::channel::deliveries::NoteMode::TurnEnd,
            _ => crate::channel::deliveries::NoteMode::Live,
        }
    }

    /// When this note, offered at `offered_at` in epoch milliseconds, stops
    /// waiting for a turn to take it, where it carries a deadline.
    fn deadline_at(&self, offered_at: u64) -> Option<u64> {
        self.reach
            .live()
            .and_then(|live| live.deadline)
            .map(|deadline| {
                let bounded = crate::note::bounded_deadline(deadline, offered_at);
                offered_at.saturating_add(u64::try_from(bounded.as_millis()).unwrap_or(u64::MAX))
            })
    }
}

/// Validate one offered note, deciding everything about it that does not need a
/// conversation asked.
///
/// **Everything**, and that is the whole of this function's job: what is left for
/// the delivery is the one answer only the conversation can give. The note has to
/// compose; the conversation a live attempt would go to is resolved here rather
/// than at delivery; and where there is no live attempt to make — because
/// `deliver: next` declines one, or because no dispatch of the node has reported
/// a member yet — what becomes of the note is settled here too, as the carry the
/// run owes forward or as the refusal that names what left it nowhere to go.
///
/// Split out from the delivery for the reason the whole envelope pass is split:
/// a note offered on behalf of an envelope that is about to be refused is a
/// correction a worker read and the run has no record of. Every refusal that does
/// not require offering the note to somebody is made here, so the only delivery
/// that can refuse after an earlier one has landed is one a conversation itself
/// turned away.
///
/// # Errors
///
/// [`Error::Refused`] for a note this run cannot compose, and for one whose reach
/// leaves it nowhere to go whatever a conversation would have said.
pub(crate) fn validate_manager_note(offered: &Offered<'_>) -> Result<Staged> {
    let Offered {
        origin,
        id,
        addressee,
        text,
        criterion,
        reach,
        dispatchable,
        address,
    } = offered;
    let (addressee, reach, dispatchable) = (*addressee, *reach, *dispatchable);
    let delivery = reach
        .live()
        .map_or_else(crate::note::Delivery::default, |live| live.delivery);
    // The conversation is handed the note under its attribution, as its first
    // line: what the worker and the supervisor read is whose ruling it is and
    // what authority that gives it. The run's record keeps the note's own text.
    let composed = crate::note::of(
        addressee,
        &origin.attributed(text.as_str()),
        *criterion,
        delivery,
    )
    .map_err(|refused| Error::Refused(format!("note: node '{id}': {refused}")))?;
    // A live attempt takes both a reach that asks for one and a conversation to
    // make it to. Where either is missing there is nothing to offer anybody, so
    // the note is the carried one by construction and whether it can be carried
    // is read straight off the run's own record.
    let Some(address) = address.clone().filter(|_| reach.attempts_a_live_turn()) else {
        if reach.composes_forward() && dispatchable {
            return Ok(Staged::Compiled(note_record(
                id,
                addressee,
                text,
                *criterion,
                crate::note::Reached::carried(),
            )));
        }
        return Err(if reach.attempts_a_live_turn() {
            unreached(id, NO_MEMBER_YET, reach, dispatchable)
        } else {
            nowhere_to_carry(id)
        });
    };
    Ok(Staged::Note(Box::new(ValidatedNote {
        node: id.to_string(),
        addressee,
        text: (*text).clone(),
        criterion: criterion.cloned(),
        reach,
        address,
        dispatchable,
        composed,
    })))
}

/// What the run has to say about a node it has never had a member for.
///
/// One string rather than two, because the same sentence is the first half of the
/// refusal and the reason a carry was the only thing left: a reader of either
/// should find the same words for the same fact.
const NO_MEMBER_YET: &str = "no dispatch of this node has reported a member yet, so there is no \
     conversation to hand it to";

/// The record one note commits, in the disposition it reached.
///
/// Composed in one place because both halves of the seam produce it: validation,
/// for a note whose whole story is decided before anything is offered to anybody,
/// and delivery, for one a conversation answered.
fn note_record(
    node: &str,
    addressee: crate::note::Addressee,
    text: &crate::note::NoteText,
    criterion: Option<&crate::note::Criterion>,
    reached: crate::note::Reached,
) -> Vec<edits::Operation> {
    vec![edits::Operation::NoteDelivered {
        node: node.to_string(),
        addressee,
        text: text.clone(),
        criterion: criterion.cloned(),
        shown_to: reached.shown_at_delivery().to_vec(),
        routed_to: reached.routed_to().to_vec(),
        reached,
        envelope: None,
        index: None,
        provenance: crate::provenance::Provenance::Manager,
        offer: None,
        undelivered: None,
    }]
}

/// The reach-nobody refusal for a note that no live turn took, naming what left it
/// nowhere to go after that.
///
/// `why` is what happened to the live attempt — that there was no conversation to
/// make it to, or what the conversation said — and the clause after it is the
/// field that had nothing left to fall back on. Composed here because both places
/// the rule is decided reach it: validation, where the run has no member for the
/// node at all, and delivery, where the conversation itself would not take it. A
/// note that **can** be carried is not a refusal, so a caller reaches this only
/// where the reach composes nothing forward or the node has no next dispatch.
fn unreached(node: &str, why: &str, reach: crate::note::Reach, dispatchable: bool) -> Error {
    debug_assert!(
        !(reach.composes_forward() && dispatchable),
        "a note that can still be carried is not a reach-nobody refusal"
    );
    if reach.composes_forward() {
        crate::note::reaches_nobody(
            node,
            &format!(
                "{why}; and it has settled done, so no dispatch of it will take the note \
                 either"
            ),
        )
    } else {
        crate::note::reaches_nobody(
            node,
            &format!("{why}; and `persist: false` composes it into no dispatch"),
        )
    }
}

/// Offer one validated note to the conversation its validation resolved, and
/// compile what that conversation said.
///
/// **The one thing an envelope's pass cannot decide in advance**, and therefore
/// the whole of what this does. Everything else about a note — whether it
/// composes, whether a live attempt is asked for at all, whether there is a
/// conversation to make one to, and what becomes of it where there is not — is
/// [`validate_manager_note`]'s, and is settled before any note of the envelope
/// has been offered to anybody.
///
/// The delivery is `oneagentgraph`'s and the routing `onejudge`'s: the note goes to
/// whichever party of the two-party member is live, and the other party receives it
/// with that party's response. What this crate decided is only *which member* — the
/// one the node's dispatch is running, live or not.
///
/// **Not only the live one:** a note arriving after the node's dispatch has
/// completed is still asked of the member it was for, so the answer that comes
/// back is the conversation's own — naming how it ended — rather than this crate's
/// guess that there was nothing to ask.
///
/// What that answer becomes is [`reach`](Offered::reach)'s: a note the conversation
/// took is delivered and composes forward into nothing; a note it could not take is
/// carried to the node's next dispatch, or — where the reach composes nothing
/// forward, or where there is no next dispatch to carry it to — refused under the
/// one reach-nobody rule, naming what left it nowhere to go.
///
/// # Errors
///
/// [`Error::Refused`] for a note that reached nobody, carrying the conversation's
/// own sentence where the conversation is what answered. The reconciler journals
/// that refusal and surfaces it, so a non-delivery is in the run's record and not
/// only in the caller's exit code.
pub(crate) fn deliver_manager_note(validated: &ValidatedNote) -> Result<Vec<edits::Operation>> {
    let admitted = match offer_manager_note(validated) {
        Ok(admitted) => admitted,
        Err(untaken) => return untaken,
    };
    // llmlint: ignore[changed_behavior_has_e2e] an offer delivered inline publishes its
    // withdrawer to nothing, so no `withdraw-note` can reach it and its wait never answers
    // `Withdrawn`; a delivery thread's can, which `tests/note`'s live withdrawal journeys drive.
    answer_manager_note(validated, admitted)?.ok_or_else(|| withdrawn_unrecorded(&validated.node))
}

/// One note admitted to its conversation's inbox and not answered yet.
struct Admitted {
    offer: oneagentgraph::note::NoteOffer,
    /// When its deadline falls, where it carries one: measured from the offer.
    until: Option<Instant>,
}

/// Offer one validated note to the conversation its validation resolved: the
/// admitted offer, or — where it was never admitted — what that commits.
fn offer_manager_note(
    validated: &ValidatedNote,
) -> std::result::Result<Admitted, Result<Vec<edits::Operation>>> {
    // Everything a conversation does not decide was decided by
    // [`validate_manager_note`]: this note asks for a live attempt, and the
    // conversation to make it to is the one that validation resolved. So the
    // whole of what is left here is what that conversation says. A deadline is
    // measured from the offer, so it is fixed before the note is offered.
    let offered_at = sys::now_millis();
    let until = validated
        .reach
        .live()
        .and_then(|live| live.deadline)
        .map(|deadline| {
            crate::note::deadline_instant(
                Instant::now(),
                crate::note::bounded_deadline(deadline, offered_at),
            )
        });
    match agentgraph::offer_note(&validated.address, &validated.composed) {
        Ok(offer) => Ok(Admitted { offer, until }),
        Err(why) => Err(untaken_note(validated, &why.to_string(), None)),
    }
}

/// What one admitted note commits once its conversation answers: `None` where a
/// withdrawer took it back first, which commits nothing of its own.
fn answer_manager_note(
    validated: &ValidatedNote,
    admitted: Admitted,
) -> Result<Option<Vec<edits::Operation>>> {
    let Admitted { offer, until } = admitted;
    let offered_as = offer.id().to_owned();
    let answered = match until {
        Some(until) => offer.wait_until(until),
        None => offer.wait(),
    };
    let undelivered_as = match &answered {
        Ok(oneagentgraph::note::NoteDelivery::Undelivered(why)) => Some(why.to_string()),
        _ => None,
    };
    // Every record the answer commits names the offer it answers, which the
    // relayed `note-admitted` and `turn-interrupted` name too: so the journal
    // says which turn took the note — and, where the conversation answered it
    // undelivered, its own reason.
    let named = |operations: Vec<edits::Operation>| {
        operations
            .into_iter()
            .map(|mut operation| {
                if let edits::Operation::NoteDelivered {
                    offer, undelivered, ..
                } = &mut operation
                {
                    *offer = Some(offered_as.clone());
                    undelivered.clone_from(&undelivered_as);
                }
                operation
            })
            .collect::<Vec<_>>()
    };
    answered_note(validated, answered).map(|answered| answered.map(named))
}

/// What a conversation's answer to one admitted note commits: `None` where a
/// withdrawer took it back first.
fn answered_note(
    validated: &ValidatedNote,
    answered: std::result::Result<oneagentgraph::note::NoteDelivery, oneagentgraph::error::Error>,
) -> Result<Option<Vec<edits::Operation>>> {
    match answered {
        // A turn of the running dispatch's conversation took it — including the
        // one that queues it for the next turn *of that conversation* to open,
        // which is the running dispatch and not a later one. So nothing is owed
        // forward: this is the whole of the delivery.
        Ok(oneagentgraph::note::NoteDelivery::Accepted(accepted)) => Ok(Some(recorded_note(
            validated,
            crate::note::Reached::from(&accepted),
        ))),
        // Offered, and answered undelivered: a carried note names the
        // conversation's reason as why no turn took it.
        Ok(oneagentgraph::note::NoteDelivery::Undelivered(why)) => {
            let why = why.to_string();
            untaken_note(validated, &why, Some(why.clone())).map(Some)
        }
        // The deadline passed with no turn having taken it, and the conversation
        // took it back whole: it was never presented, and never will be.
        Ok(oneagentgraph::note::NoteDelivery::Expired) => {
            let why = crate::note::expired(
                validated
                    .reach
                    .live()
                    .and_then(|live| live.deadline)
                    .unwrap_or_default(),
            );
            untaken_note(validated, &why, Some(why.clone())).map(Some)
        }
        // Taken back whole before any turn took it: never presented, and never
        // will be.
        Ok(oneagentgraph::note::NoteDelivery::Withdrawn) => Ok(None),
        // llmlint: ignore[changed_behavior_has_e2e] `NoteOffer::wait` names no
        // failure of its own in the release this links — every answer about the
        // note is a `NoteDelivery` — so no journey reaches this arm; it reads a
        // later one's as the conversation not answering.
        Err(why) => untaken_note(validated, &why.to_string(), None).map(Some),
    }
}

/// The record a note a conversation answered commits, in the disposition it
/// reached.
fn recorded_note(
    validated: &ValidatedNote,
    reached: crate::note::Reached,
) -> Vec<edits::Operation> {
    note_record(
        &validated.node,
        validated.addressee,
        &validated.text,
        validated.criterion.as_ref(),
        reached,
    )
}

/// What a note nothing took commits, which is the only case `persist` has an
/// opinion about: carried where it composes forward to a dispatch still to come,
/// and otherwise refused, naming `why`.
fn untaken_note(
    validated: &ValidatedNote,
    why: &str,
    reason: Option<String>,
) -> Result<Vec<edits::Operation>> {
    if validated.reach.composes_forward() && validated.dispatchable {
        Ok(recorded_note(
            validated,
            crate::note::Reached::Carried { reason },
        ))
    } else {
        Err(unreached(
            &validated.node,
            why,
            validated.reach,
            validated.dispatchable,
        ))
    }
}

/// The reach-nobody refusal for a note with nowhere left to be carried to.
fn nowhere_to_carry(id: &str) -> Error {
    crate::note::reaches_nobody(
        id,
        "it has settled done, so no dispatch of it will ever take the note and \
         `deliver: next` asks for no live delivery",
    )
}

/// Where the last dispatch of `node` was addressed, read back out of the run's own
/// merged store.
///
/// The same two labels [`addressed_by`] reads off a live envelope, taken from the
/// record instead — which is what makes a note to a node whose dispatch has
/// *finished* reach the member that had it, and be refused by that member's own
/// account of how it ended.
///
/// Off the run's checkpoint and what was appended past it, where the fold keeps
/// each node's latest address as [`RunState::last_turns`]: a note is answered per
/// envelope, and reading the run's whole history backwards for it made every note
/// to a long run cost that run's length.
pub(crate) fn last_turn_address(paths: &RunPaths, node: &str) -> Option<TurnAddress> {
    crate::checkpoint::current(paths).last_turns.remove(node)
}

/// Carry one arrival note into a node's running turn, falling through to that
/// node's next dispatch where there is none.
///
/// The lever a *release arrival* is delivered by, and the only caller left of the
/// sibling's `interrupt`: a manager's own note goes through the two-party note
/// seam instead, which is a different verb and reaches both parties.
///
/// `oneagentgraph interrupt`'s exit 3 — no controllable turn in flight — is the
/// answer this is built around, and it is a **fact** rather than a failure: it
/// is what the fall-through to the next dispatch is decided on. A delivery that
/// was attempted and *broke* is neither, and is refused: a caller told `deferred`
/// when the truth is that the lever failed has been told something that is not so.
fn deliver_note(
    journal: &mut Journal,
    id: &str,
    note: &str,
    in_flight: &BTreeMap<String, Dispatch>,
) -> Result<edits::Delivery> {
    let Some(address) = in_flight
        .get(id)
        .and_then(|dispatch| dispatch.control.clone())
    else {
        return Ok(edits::Delivery::Deferred);
    };
    let interrupt = agentgraph::interrupt(&address, note);
    // Whatever it answered, the sibling published an envelope saying the lever
    // was pulled and what came of it. It belongs in the merged store like any
    // other envelope this crate's processes produce — stamped with the node it
    // is about, which its producer could not know.
    for event in interrupt.events {
        let mut event = event;
        if event.labels.node.is_none() {
            event.labels.node = Some(id.to_string());
        }
        journal.relay(&event)?;
    }
    match interrupt.outcome {
        Interrupted::Delivered => Ok(edits::Delivery::Live),
        Interrupted::NoTurn(_) => Ok(edits::Delivery::Deferred),
        Interrupted::Failed(reason) => Err(Error::Refused(format!(
            "delivering the arrival note to node '{id}' failed: {reason}"
        ))),
    }
}

/// Take the release watch up for the nodes it cares about now, and report the
/// ones it holds: which nodes it watched, and which of them may not start.
fn watch_releases(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    in_flight: &BTreeMap<String, Dispatch>,
    releases: &mut crate::release::Watch,
) -> Result<(Vec<Node>, BTreeSet<String>)> {
    let watching = crate::release::watching(state, statuses, &running(in_flight));
    releases.refresh(paths, state, &watching);
    let held = releases.held(&watching);
    releases.report(paths, journal, &held, &watching)?;
    Ok((watching, held))
}

fn running(in_flight: &BTreeMap<String, Dispatch>) -> BTreeSet<String> {
    in_flight.keys().cloned().collect()
}

/// The dependency ids each held node is waiting on the release of.
fn awaited_by(
    releases: &crate::release::Watch,
    held: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    held.iter()
        .map(|node| (node.clone(), releases.awaited_deps(node)))
        .collect()
}

/// Tell every fast-adoption node whose awaited releases have all arrived, exactly
/// once — and by telling a **draft-complete** one, lift its draft.
///
/// Delivery is [`deliver_note`] — the running turn where the node has one, and
/// that node's next dispatch where it does not — and `release-adopted` is the
/// durable record that makes it deliver once across a driver's death.
///
/// A draft-complete node has no turn to reach, so that record is also what
/// returns it to the frontier — on the branch its own settlement pinned it to.
/// Moving the pin is that worker's; lifting the draft is its publication's,
/// because a publication carrying no reason is what `onevcs` lifts one on.
///
/// The note is not an edit: nobody submitted it and no author owns it, so it is
/// recorded under its own kind rather than as an `edit-committed` attributed to a
/// planner who never wrote it.
fn adopt_releases(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    releases: &mut crate::release::Watch,
    in_flight: &BTreeMap<String, Dispatch>,
) -> Result<bool> {
    // Every node an arrival is owed to: the dispatches in flight, and the nodes
    // this run stopped short of merging — held as a draft, or held unlanded on
    // their origin. A node in neither has either not been told anything to
    // correct or has already settled on what it was told.
    let told: Vec<Node> = in_flight
        .values()
        .map(|dispatch| dispatch.node.clone())
        .chain(
            state
                .graph
                .iter()
                .filter(|node| {
                    statuses
                        .get(&node.id)
                        .is_some_and(|status| status.awaits_release())
                })
                .cloned(),
        )
        .collect();
    let ready = releases.ready_to_adopt(&told);
    if ready.is_empty() {
        return Ok(false);
    }
    for (node, released) in ready {
        let note = crate::release::arrival_note(&released);
        // Whatever the lever answered, the node has been told: the delivery falls
        // through to the next dispatch where there is no controllable turn, and
        // a delivery that was *attempted and broke* is the one case that leaves
        // the note owed — so that one is not recorded and is tried again.
        let delivery = match deliver_note(journal, &node, &note, in_flight) {
            Ok(delivery) => delivery,
            Err(error) => {
                eprintln!(
                    "onepipeline: the release note for node '{node}' was not delivered: {error}"
                );
                continue;
            }
        };
        releases.adopted(&node);
        journal.emit(
            journal::PipelineKind::ReleaseAdopted,
            journal::labels(&paths.run, Some(&node)),
            journal::payload(&[
                ("node", json!(node)),
                ("delivery", json!(adoption_delivery(delivery))),
                (
                    "versions",
                    json!(released
                        .iter()
                        .map(crate::release::Released::payload)
                        .collect::<Vec<_>>()),
                ),
            ]),
        )?;
    }
    state.refresh(paths);
    Ok(true)
}

/// The nodes whose in-flight dispatch a command stops.
fn cancelled_by(command: &Command) -> Vec<String> {
    match command {
        Command::Drop { id, .. } | Command::Retry { id, .. } | Command::Cancel { id, .. } => {
            vec![id.clone()]
        }
        _ => Vec::new(),
    }
}

// Branch and resume pins change at settlement, but do not change placement.
// Keeping only these fields distinguishes a live placement edit from a registry
// changing underneath an already accepted graph, without serializing another contract.
#[derive(PartialEq, Eq)]
struct PlacementShape {
    repo: Option<String>,
    deps: Vec<String>,
    publish: crate::plan::Publish,
    base: Option<String>,
}

/// Whether two `repo` spellings name one repository, as `onevcs` resolves each.
///
/// The read [`crate::graph::stacking_bases`] makes of a preserve edge, made of a
/// landing node's dependency: a spelling `onevcs` cannot resolve names no
/// repository this run can place anything on, so it is answered `false` and the
/// dependency only orders the node.
pub(crate) fn same_identity(mine: &str, other: &str) -> bool {
    let identity = |repo: &str| {
        crate::spans::within("onevcs:release_targets", || onevcs::release_targets(repo))
            .map(|repository| repository.identity)
    };
    matches!((identity(mine), identity(other)), (Ok(mine), Ok(other)) if mine == other)
}

struct StackingPlacement {
    shape: BTreeMap<String, PlacementShape>,
    bases: std::result::Result<BTreeMap<String, String>, String>,
}

impl StackingPlacement {
    fn shape(graph: &Graph) -> BTreeMap<String, PlacementShape> {
        graph
            .iter()
            .filter(|node| node.publish == crate::plan::Publish::Preserve)
            .map(|node| {
                (
                    node.id.clone(),
                    PlacementShape {
                        repo: node.repo.clone(),
                        deps: node.deps.clone(),
                        publish: node.publish,
                        base: node.base_branch.clone(),
                    },
                )
            })
            .collect()
    }

    fn bases(graph: &Graph) -> std::result::Result<BTreeMap<String, String>, String> {
        let nodes = graph.iter().map(|node| (node.id.as_str(), node)).collect();
        crate::graph::stacking_bases(&nodes)
            .map(|bases| {
                bases
                    .into_iter()
                    .map(|(node, base)| (node.to_owned(), base.to_owned()))
                    .collect()
            })
            .map_err(|refusal| refusal.message)
    }

    fn of(graph: &Graph) -> Self {
        Self {
            shape: Self::shape(graph),
            bases: Self::bases(graph),
        }
    }

    fn base_for(
        &mut self,
        graph: &Graph,
        node: &str,
    ) -> std::result::Result<Option<String>, String> {
        let shape = Self::shape(graph);
        if shape != self.shape {
            *self = Self::of(graph);
        }
        let expected = self
            .bases
            .as_ref()
            .map_err(Clone::clone)?
            .get(node)
            .cloned();
        // A runtime refusal in another subtree cannot fail this node's placement.
        let mut pending = vec![node];
        let mut dependencies = BTreeMap::new();
        while let Some(id) = pending.pop() {
            if let Some(ancestor) = graph.get(id) {
                if dependencies
                    .insert(ancestor.id.as_str(), ancestor)
                    .is_none()
                {
                    pending.extend(ancestor.deps.iter().map(String::as_str));
                }
            }
        }
        let now = crate::graph::stacking_bases(&dependencies)
            .map_err(|refusal| refusal.message)?
            .get(node)
            .map(|base| (*base).to_owned());
        if expected != now {
            return Err(format!("node '{node}' preserve base changed from {expected:?} to {now:?} after load; repository identities changed before dispatch"));
        }
        Ok(now)
    }
}

/// Start every node whose dependencies have settled, bounded by `concurrency`.
///
/// The moment they settle: a node reaches this the same pass its last dependency
/// recorded `done`, so nothing waits on a boundary. What it does *not* start is
/// a node a decision point is holding — `paused` is that subtree, and every
/// other branch runs on regardless.
// llmlint: ignore-block[invalid_states_unrepresentable] the resolved graph stays a
// string because LaunchRecord is the durable internal schema and oneagentgraph's
// ConfigRef is transparent/string-valued. A second resolved-graph type across
// scheduling and threads would add no invariant beyond the launch check above.
#[allow(
    clippy::too_many_arguments,
    reason = "the reconcile loop's borrowed state, which cannot be bundled without \
              taking one mutable borrow where three independent ones are needed"
)]
fn start_ready(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    rules: &ExecutorRules,
    launch: &LaunchRecord,
    tx: &Sender<Message>,
    in_flight: &mut BTreeMap<String, Dispatch>,
    paused: &BTreeSet<String>,
    releases: &crate::release::Watch,
    workspaces: &mut crate::pool::Workspaces,
    stacking: &mut StackingPlacement,
    notes_in_flight: &DeliveriesInFlight,
    admit: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    // Nothing new starts once this run's shutdown has begun. Asked here rather
    // than left to the teardown that is coming: the driver goes on scheduling
    // for as long as the grace lasts, and a node it dispatched into a host that
    // is going away is a worker with nowhere to put its work. The hold outlives
    // this process — a run whose teardown left a driver standing goes on
    // dispatching nothing — and an `adopt` is what lifts it.
    if crate::shutdown::begun(paths) {
        return Ok(false);
    }
    let concurrency = state.graph.concurrency as usize;
    // Two things become actionable here. A `ready` node is dispatched, and a
    // human action that has just become ready is *recorded* as waiting — the
    // derived status is not enough, because `attest` validates against the
    // frontier the journal actually wrote.
    let actionable: Vec<Node> = state
        .graph
        .iter()
        .filter(|node| match statuses.get(&node.id) {
            Some(NodeStatus::Ready) => true,
            Some(NodeStatus::Waiting) => !state.recorded.contains_key(&node.id),
            _ => false,
        })
        .filter(|node| !in_flight.contains_key(&node.id))
        .filter(|node| !paused.contains(&node.id))
        .cloned()
        .collect();

    let mut settled_here = false;
    let mut boundary: Option<(crate::plan::Plan, crate::boundary::Resolved)> = None;
    for mut node in actionable {
        if node.kind != NodeKind::Human && in_flight.len() >= concurrency {
            break;
        }
        // A guarded node's guard runs before anything else is started for it — a dispatch,
        // a command, a person's wait — and once an attempt: a node whose guard said it is
        // needed proceeds below exactly as an unguarded node would. In flight while it runs,
        // as a command is, so it holds a `concurrency` slot — a human node's included — and
        // is stopped by what stops a dispatch.
        // A verdict journalled on this attempt and never settled — its driver stopped
        // between the two — is settled from the record: a guard that answered is not asked
        // again.
        if let Some(settlement) = state.guards_answered.get(&node.id).and_then(|answered| {
            crate::guard::recovered(paths, &node, state.guard_attempts.get(&node.id), answered)
        }) {
            settle(paths, journal, state, &settlement)?;
            settled_here = true;
            continue;
        }
        if let Some(guard) = node
            .guard
            .clone()
            .filter(|_| !state.guards_passed.contains(&node.id))
        {
            if in_flight.len() >= concurrency {
                continue;
            }
            let argv = match crate::filter::Argv::new(guard) {
                Ok(argv) => argv,
                // llmlint: ignore-block[changed_behavior_has_e2e] `graph::check_node` refuses an
                // empty guard or a blank program at load and at every live edit, which
                // `guard.rs`'s refusal journeys drive; reaching this arm means a journal edited
                // by hand, which would prove the fixture rather than the code.
                Err(why) => {
                    settle(
                        paths,
                        journal,
                        state,
                        &Settlement {
                            detail: Some(format!("the guard could not be started: {why}")),
                            ..failed(&node.id, crate::guard::GUARD_FAILED)
                        },
                    )?;
                    settled_here = true;
                    continue;
                } // llmlint: ignore-end[changed_behavior_has_e2e]
            };
            journal.emit(
                journal::PipelineKind::GuardStarted,
                journal::labels(&paths.run, Some(&node.id)),
                payload_of(&crate::guard::started(paths, &node, &argv))?,
            )?;
            let cancel = CancellationToken::new();
            // The `guard-started` just written names this attempt: what the guard's kept
            // answer is held to, so no other attempt's answer is ever taken for it.
            let attempt = journal.last_written();
            crate::guard::spawn(
                paths,
                launch,
                &node,
                &argv,
                attempt,
                cancel.clone(),
                tx.clone(),
            )?;
            let now = crate::timescale::now();
            in_flight.insert(
                node.id.clone(),
                Dispatch {
                    node,
                    cancel,
                    started: now,
                    last_progress: now,
                    // A guard records nothing while it runs, so it is never reported quiet.
                    reported_quiet: true,
                    control: None,
                    presentations: crate::note::Presentations::default(),
                    subject: crate::lifecycle::Subject::default(),
                },
            );
            settled_here = true;
            continue;
        }
        // An `expects_no_diff` node settles deterministically, without
        // dispatching: the executor never infers this from task prose.
        if node.expects_no_diff {
            settle(
                paths,
                journal,
                state,
                &Settlement::plain(&node.id, NodeStatus::Done, Some(NO_CHANGES)),
            )?;
            settled_here = true;
            continue;
        }
        if node.kind == NodeKind::Human {
            // A ready human action is a settlement, not a dispatch: the harness
            // never guesses that an approval or a deployment happened.
            settle(
                paths,
                journal,
                state,
                &Settlement::plain(&node.id, NodeStatus::Waiting, None),
            )?;
            settled_here = true;
            continue;
        }
        if node.kind == NodeKind::Command {
            // A command is run rather than dispatched: no agent, no session, and none of
            // the placement below. It is in flight like a dispatch — counted against the
            // plan's concurrency and cancelled by what cancels one — and is never reported
            // quiet, since a command records nothing while it runs.
            // The loader refused a command node naming no program, so this is the record of
            // one an earlier build wrote; it is settled rather than started.
            let argv = match crate::filter::Argv::new(node.command.clone().unwrap_or_default()) {
                Ok(argv) => argv,
                // llmlint: ignore-block[changed_behavior_has_e2e] `graph::check_node` refuses a
                // command node naming no program at load and at every live edit, which
                // `command_step.rs`'s loader journey drives; reaching this arm means a journal
                // edited by hand, which would prove the fixture rather than the code.
                Err(why) => {
                    settle(
                        paths,
                        journal,
                        state,
                        &Settlement {
                            detail: Some(format!("the command could not be started: {why}")),
                            ..failed(&node.id, crate::commandstep::COMMAND_FAILED)
                        },
                    )?;
                    settled_here = true;
                    continue;
                } // llmlint: ignore-end[changed_behavior_has_e2e]
            };
            journal.emit(
                journal::PipelineKind::CommandStarted,
                journal::labels(&paths.run, Some(&node.id)),
                payload_of(&crate::commandstep::started(paths, &node, &argv))?,
            )?;
            let cancel = CancellationToken::new();
            crate::commandstep::spawn(paths, launch, &node, &argv, cancel.clone(), tx.clone())?;
            let now = crate::timescale::now();
            in_flight.insert(
                node.id.clone(),
                Dispatch {
                    node,
                    cancel,
                    started: now,
                    last_progress: now,
                    reported_quiet: true,
                    control: None,
                    presentations: crate::note::Presentations::default(),
                    subject: crate::lifecycle::Subject::default(),
                },
            );
            settled_here = true;
            continue;
        }

        // Placement is selected from the current graph, including retry replacements.
        if node.publish == crate::plan::Publish::Preserve {
            let placement = stacking.base_for(&state.graph, &node.id).and_then(|dependency| {
                dependency.map(|dependency| state.branches.get(&dependency).cloned()
                    .ok_or_else(|| format!("preserve base dependency '{dependency}' is done with no kept branch")))
                    .transpose()
            });
            match placement {
                Ok(Some(branch)) => node.base_branch = Some(branch),
                Ok(None) => {}
                Err(detail) => {
                    settle(
                        paths,
                        journal,
                        state,
                        &Settlement {
                            detail: Some(detail),
                            ..failed(&node.id, INFRASTRUCTURE_FAILURE)
                        },
                    )?;
                    settled_here = true;
                    continue;
                }
            }
        }

        // What the publication boundary tells and gives this dispatch: the run's term
        // scope always, and in a mixed plan its side of the boundary, a neutral branch
        // name and, for an export's consumer, the export its session starts from. Read
        // once a pass and only on a pass that starts something: the graph is resolved
        // again only where its shape changed since the last dispatch asked.
        let (now, resolved) = boundary.get_or_insert_with(|| {
            let now = crate::boundary::plan_now(state);
            let resolved = crate::boundary::of_run(&now);
            (now, resolved)
        });
        let dispatching = match crate::boundary::dispatching(
            resolved,
            now,
            &node,
            &state.branches,
            &state.heads,
            &state.superseded,
        ) {
            Ok(dispatching) => dispatching,
            Err(detail) => {
                settle(
                    paths,
                    journal,
                    state,
                    &Settlement {
                        detail: Some(detail),
                        ..failed(&node.id, INFRASTRUCTURE_FAILURE)
                    },
                )?;
                settled_here = true;
                continue;
            }
        };

        // A landing node depending on unlanded work of its own repository is
        // placed on that work: one parent's branch, or the stack base merging
        // several. Decided from the landings this run has recorded, so it asks
        // no host; a node with no stack parents is placed as it always was.
        let plan_name = state
            .plan
            .as_ref()
            .and_then(|plan| plan.name.clone())
            .unwrap_or_else(|| paths.run.clone());
        let stack =
            match crate::stack::placement(state, statuses, &node, &plan_name, &same_identity) {
                Ok(stack) => stack,
                // llmlint: ignore-block[changed_behavior_has_e2e] reached only by the two refusals
                // `stack::placement` makes, each of a record this build never writes — its own
                // suppression says which — so a journey would prove a hand-edited journal.
                Err(detail) => {
                    settle(
                        paths,
                        journal,
                        state,
                        &Settlement {
                            detail: Some(detail),
                            ..failed(&node.id, INFRASTRUCTURE_FAILURE)
                        },
                    )?;
                    settled_here = true;
                    continue;
                } // llmlint: ignore-end[changed_behavior_has_e2e]
            };
        if let Some(stack) = &stack {
            node.base_branch = Some(stack.base().to_owned());
        }
        // A rework's replacement republishes onto its lineage's change request: placed
        // anywhere but where that change request was drafted, it is moved there after
        // its push, as a readjustment moves a draft.
        let readjusting = rework_readjusting(state, &node, stack.as_ref());

        // A lifecycle node is asked for only where its identity has room for
        // the session it would open. Held, it is **skipped** rather than broken
        // past: a node of another identity behind it still starts this pass.
        // The read is the sibling's advisory one and a read that fails holds
        // nothing — `open` is authoritative — so the dispatch then goes ahead
        // exactly as it did before there was a pool.
        //
        // A node the identity refused mid-loop resumes from where it stood —
        // the same attempt, pinned to the preserved branch — so it is that
        // request, and not the plan node's, the identity is asked about.
        let mut resume = workspaces.resuming(&node.id);
        // A dispatch is composed below from what the record says the node holds,
        // and a note to it may still be on its way there — answered, and waiting
        // for this loop to journal it. A resumed re-dispatch meets one where the
        // attempt before it read a note, and a driver's first dispatch of a node
        // meets one where it took back a note its dead predecessor claimed and
        // offered the node's last conversation, which died with that driver: the
        // note is answered `carried`, owed to this very dispatch. This loop is the
        // writer it would wait for, so it waits by leaving the node for a later
        // pass rather than by blocking, for as long as a dispatch thread would.
        if let Some(since) = notes_in_flight.outstanding_since(&node.id) {
            if since.elapsed() < DELIVERY_RECORD_PATIENCE {
                workspaces.keep_resuming(&node.id, resume);
                continue;
            }
            // llmlint: ignore-block[changed_behavior_has_e2e] reached only where a delivery
            // thread has not answered within `DELIVERY_RECORD_PATIENCE`; the wait above is
            // driven by `driver_exit`'s `an_adopter_answers_the_envelopes_its_dead_driver_claimed_and_never_answered`,
            // and the patience by `a_redispatch_whose_delivery_never_arrives_is_composed_from_the_record_after_its_patience`.
            eprintln!(
                "onepipeline: node '{}': a note delivered to it was still not on the run's \
                 record after {}s, so its dispatch is composed from the record as it stands",
                node.id,
                DELIVERY_RECORD_PATIENCE.as_secs()
            );
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
        let opens = resume
            .as_deref()
            .map_or(&node, |continuation| &continuation.node);
        if let Some(mut request) = crate::vcs::request_for(opens) {
            // A draft its launch reworks in place reopens the earlier dispatch's directory, so
            // the capacity read is asked about that directory: where another session holds its
            // slot, the node is held under `workspace` until the slot frees.
            request.worktree_of = carried_for(launch, state, &node.id)
                .and_then(crate::ledger::Carried::resumes)
                .map(|resumes| onevcs::SessionToken(resumes.session.clone()));
            // A `retry`'s replacement that opens a session waits for the
            // dispatch it superseded to settle. The retry raised that dispatch's
            // cancellation, but a raised token is a request: until the old
            // attempt returns it holds the node's session, and a replacement
            // pinned to the same branch would be handed that session and then
            // have it closed under it by the attempt it replaced. Skipped rather
            // than broken past, like the hold below, and dispatched on the pass
            // its predecessor's settlement wakes. A node that opens no session
            // has nothing to share with its predecessor and is not held.
            if superseded_in_flight(&state.superseded, &node.id, in_flight) {
                workspaces.keep_resuming(&node.id, resume);
                continue;
            }
            match workspaces.admit(&node.id, &request) {
                crate::pool::Admission::Admitted | crate::pool::Admission::Unread => {}
                crate::pool::Admission::Held => {
                    crate::ordering::workspace_held(&node.id);
                    workspaces.keep_resuming(&node.id, resume);
                    continue;
                }
            }
        }
        // A node an envelope the in-pass claimer applied named since the pass derived it
        // ready waits for the loop to fold that envelope.
        if !admit(&node.id) {
            workspaces.keep_resuming(&node.id, resume);
            break;
        }
        crate::continuation::before_dispatch(&node.id);
        let cancel = CancellationToken::new();
        // llmlint: ignore-block[changed_behavior_has_e2e] each `?` is the refusal of a
        // record this build cannot read, and no invocation a user can type
        // reaches it: the records the fold refuses are this crate's own and
        // their writers check what they write, so reaching it means a journal
        // edited by hand, which would prove the fixture rather than the code.
        // The refusal itself is held by `note::tests`, over exactly such a
        // record; what these sites add is that the pass ends on it rather than
        // announcing a dispatch as having spent nothing — the same answer the
        // lifecycle continuation gives, for the same reason, at its own site.
        let (payload, carried_in) = match resume.as_mut() {
            // The re-dispatch the refusal interrupted, made again: recorded as
            // the same attempt answering the same failure, and composed with
            // what the record says the node holds *now* — a note delivered
            // while it waited is owed to this dispatch, not the one after.
            Some(continuation) => {
                continuation.notes = crate::note::standing_for(paths, &node.id)
                    .and_then(|standing| crate::note::drain_carried(paths, &node.id, standing))?
                    .notes();
                (
                    redispatch_payload(&continuation.redispatch()),
                    continuation.notes.clone(),
                )
            }
            // A dispatch the plan or a manager asked for is composed from the
            // plan, and a note an earlier conversation of this node read is not
            // in it. The receipt for that note named the party that read it,
            // which looks like success, so the dispatch that spends it says so
            // here — and a manager reading the node's history can tell a ruling
            // that survived from one that has to be re-issued. Only what a
            // conversation **read**: a note no turn took rides in as the node's
            // own context, and is not spent.
            None => {
                let mut payload =
                    journal::payload(&[("persona", json!(node.persona)), ("attempt", json!(1))]);
                let AtDispatch { spent, carried_in } = notes_at_dispatch(paths, state, &node.id)?;
                if !spent.is_empty() {
                    payload.insert(
                        crate::note::SPENT_KEY.to_string(),
                        crate::note::payload_of(&spent),
                    );
                }
                (payload, carried_in)
            }
        }; // llmlint: ignore-end[changed_behavior_has_e2e]
           // A sealed node's dispatch names its domain and the live area it opens, keyed
           // `<run>/<node>/<attempt>` with the area's id: shape, never content.
        let mut payload = payload;
        crate::sealed::stamp_dispatch(&mut payload, paths, launch, state, &node);
        journal.emit(
            journal::PipelineKind::NodeDispatched,
            journal::labels(&paths.run, Some(&node.id)),
            payload,
        )?;
        // A note carried to this dispatch rides in as the node's own context, and
        // the stream will show the opening turn carry it and the judge answer:
        // watched from the start, so each presentation is recorded as it
        // happens and the carried record is not the last word on the note.
        let mut presentations = crate::note::Presentations::default();
        let composed_at = sys::now_millis();
        for note in carried_in {
            presentations.composed_into_the_task(note, composed_at);
        }
        // What the run can say about every dependency of this node that lands
        // outside its own repository. Empty for a node that has none — which is
        // every node a plan naming neither new field carries — and the dispatch
        // is then composed exactly as it always was.
        let references = releases.references(&node);
        // A rework's replacement publishes onto the change request its branch
        // already holds, and checks its title against the change it now makes — and so does a
        // draft its launch reworks in place because its task changed, whose title nothing
        // states.
        let course = match state
            .reworks
            .values()
            .find(|rework| rework.replacement == node.id)
        {
            Some(rework) => Coursed::Rework(crate::lifecycle::Reworking {
                title_stated: rework.title.is_some(),
                section: Some(crate::edits::rework_section(
                    &rework.reason,
                    &rework.instruction,
                    &rework.comments,
                )),
            }),
            None if carried_for(launch, state, &node.id)
                .is_some_and(crate::ledger::Carried::in_place) =>
            {
                Coursed::Rework(crate::lifecycle::Reworking {
                    title_stated: false,
                    section: None,
                })
            }
            None => Coursed::Work,
        };
        let subject = spawn(
            paths,
            rules,
            launch,
            &node,
            &references,
            stack,
            course,
            cancel.clone(),
            tx.clone(),
            resume,
            notes_in_flight,
            dispatching,
            review_change_for(state, &node.id).or_else(|| {
                carried_for(launch, state, &node.id)
                    .and_then(|carried| carried.change_url().map(str::to_owned))
            }),
            readjusting,
            carried_for(launch, state, &node.id),
        )?;
        let now = crate::timescale::now();
        in_flight.insert(
            node.id.clone(),
            Dispatch {
                node,
                cancel,
                started: now,
                last_progress: now,
                reported_quiet: false,
                control: None,
                presentations,
                subject,
            },
        );
        settled_here = true;
    }
    if settled_here {
        state.refresh(paths);
    }
    Ok(settled_here)
}

/// Start the restack every draft owes, bounded by `concurrency` beside the
/// dispatches already running: see [`crate::stack::restacks_owed`] for which
/// drafts owe one.
///
/// Each is recorded `node-restack-started`, naming the heads it brings the node
/// onto, before it is spawned, and is in flight as a dispatch is — counted against
/// the plan's concurrency, refused a `rework` over, and settled through the same
/// message. Nothing starts once the run's shutdown has begun, nothing a decision
/// point holds is restacked, and a node whose identity has no room for the
/// session is left for a later pass.
#[allow(
    clippy::too_many_arguments,
    reason = "the reconcile loop's borrowed state, as `start_ready` takes it"
)]
fn start_restacks(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    rules: &ExecutorRules,
    launch: &LaunchRecord,
    tx: &Sender<Message>,
    in_flight: &mut BTreeMap<String, Dispatch>,
    paused: &BTreeSet<String>,
    releases: &crate::release::Watch,
    workspaces: &mut crate::pool::Workspaces,
    notes_in_flight: &DeliveriesInFlight,
    admit: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    // llmlint: ignore-block[changed_behavior_has_e2e] the three holds a restack shares with
    // a dispatch — a shutdown begun, a decision point holding the draft, its identity with no
    // room — are `start_ready`'s own, asked here of the same `shutdown`, `paused` and
    // `workspaces` values and driven for a dispatch by `tests/e2e/shutdown.rs`, `holds.rs` and
    // the pool journeys of `lifecycle.rs`. A restack-specific journey would have to land one of
    // them in the seconds between a parent's push and the pass that reads it, which no hold of
    // the doubles is placed to do; `restacks_owed` itself, and the concurrency bound beside
    // these, are driven by every restack journey in `tests/e2e/rework.rs`.
    if crate::shutdown::begun(paths) {
        return Ok(false);
    }
    let concurrency = state.graph.concurrency as usize;
    let owed = crate::stack::restacks_owed(state, statuses, &|node| {
        in_flight.contains_key(node)
            || paused.contains(node)
            || state.readjust_owed.contains_key(node)
    });
    let mut started = false;
    for owed in owed {
        if in_flight.len() >= concurrency {
            break;
        }
        let Some(mut node) = state.graph.get(&owed.node).cloned() else {
            continue;
        };
        node.branch = Some(owed.branch.clone());
        node.base_branch = Some(owed.stack.base().to_owned());
        node.resume = None;
        // The boundary a restack publishes under is the one its dispatch would: the
        // run's term scope, and in a mixed plan the node's side of it. Its branch is
        // pinned above, so no neutral name or export is cut for it here.
        let now = crate::boundary::plan_now(state);
        let dispatching = match crate::boundary::dispatching(
            &crate::boundary::of_run(&now),
            &now,
            &node,
            &state.branches,
            &state.heads,
            &state.superseded,
        ) {
            Ok(dispatching) => dispatching,
            // llmlint: ignore[changed_behavior_has_e2e] refused only for an export's
            // consumer whose producer recorded no kept branch, and a restacked draft
            // settled `done` from a dispatch that already started from that export.
            Err(detail) => {
                settle(
                    paths,
                    journal,
                    state,
                    &Settlement {
                        detail: Some(detail),
                        ..failed(&node.id, INFRASTRUCTURE_FAILURE)
                    },
                )?;
                started = true;
                continue;
            }
        };
        if let Some(request) = crate::vcs::request_for(&node) {
            if workspaces.admit(&node.id, &request) == crate::pool::Admission::Held {
                continue;
            }
        } // llmlint: ignore-end[changed_behavior_has_e2e]
          // llmlint: ignore[changed_behavior_has_e2e] this path asks the one admission `start_ready` asks — the in-pass claimer's `admit`, through the same closure — whose refusal needs an envelope applied beside a pass in the instant between that pass deriving a node ready and starting it, a scheduling race no journey can place (see `InPass::admit`).
        if !admit(&node.id) {
            break;
        }
        journal.emit(
            journal::PipelineKind::NodeRestackStarted,
            journal::labels(&paths.run, Some(&node.id)),
            payload_of(&crate::payload::NodeRestackStarted {
                node: node.id.clone(),
                onto: owed.onto(),
                cause: owed.cause,
            })?,
        )?;
        let cancel = CancellationToken::new();
        let references = releases.references(&node);
        let subject = spawn(
            paths,
            rules,
            launch,
            &node,
            &references,
            Some(owed.stack),
            Coursed::Restack,
            cancel.clone(),
            tx.clone(),
            None,
            notes_in_flight,
            dispatching,
            review_change_for(state, &node.id),
            None,
            carried_for(launch, state, &node.id),
        )?;
        let now = crate::timescale::now();
        in_flight.insert(
            node.id.clone(),
            Dispatch {
                node,
                cancel,
                started: now,
                last_progress: now,
                reported_quiet: false,
                control: None,
                presentations: crate::note::Presentations::default(),
                subject,
            },
        );
        started = true;
    }
    if started {
        state.refresh(paths);
    }
    Ok(started)
}

/// Whether a node `node` superseded still has a dispatch in flight, which holds the
/// session `node` would open.
///
/// The direct predecessor only: a `retry` is refused for a node that is not
/// running, failed or cancelled, so a replacement that never dispatched cannot
/// itself be superseded while an older dispatch is still returning.
fn superseded_in_flight(
    superseded: &BTreeMap<String, String>,
    node: &str,
    in_flight: &BTreeMap<String, Dispatch>,
) -> bool {
    superseded
        .iter()
        .any(|(predecessor, by)| by == node && in_flight.contains_key(predecessor))
}

/// What the run's record says about a fresh dispatch of a node and the manager's
/// notes: which it was composed **with**, and which it was composed **without**.
struct AtDispatch {
    /// The notes an earlier conversation of the node read that this dispatch is
    /// composed without — everything a conversation of the node's last dispatch
    /// read, and, where this node is a `retry`'s replacement, everything that
    /// stood for the node it supersedes: a replacement's task is the manager's
    /// own and composes none of it in.
    spent: Vec<crate::note::RecordedNote>,
    /// The notes carried to this dispatch, which ride in as the node's own
    /// context and are owed a presentation the stream has to show.
    carried_in: Vec<crate::note::RecordedNote>,
}

/// Read the run's record at the moment of a dispatch — a change rather than a
/// pass, and the same fold the continuation composes its own notes from, so the
/// two cannot disagree about what a dispatch was owed.
///
/// **Only where the projected state says a note can stand**, and then over the
/// records [`RunState::recalled`] keeps rather than the run's journal: a dispatch
/// is the one act a run performs once per node, so a fold of the whole store per
/// dispatch made recording a hundred-node run pay a hundred reads of its own
/// growing store. What the fold can find is bounded by what the projection already
/// holds: see [`may_hold_a_note`]. A node it rules out, and a replacement whose
/// superseded nodes it rules out, is composed with nothing and spends nothing.
///
/// # Errors
///
/// [`crate::note::standing`]'s: a record of this crate's own that cannot be read
/// as what it says it carries, which ends the pass rather than announcing a
/// dispatch as having spent nothing.
fn notes_at_dispatch(paths: &RunPaths, state: &RunState, node: &str) -> Result<AtDispatch> {
    let supersedes: Vec<&str> = state
        .superseded
        .iter()
        .filter(|(_, replacement)| replacement.as_str() == node)
        .map(|(superseded, _)| superseded.as_str())
        .collect();
    if !may_hold_a_note(state, node) && !supersedes.iter().any(|id| may_hold_a_note(state, id)) {
        return Ok(AtDispatch {
            spent: Vec::new(),
            carried_in: Vec::new(),
        });
    }
    // The records a node's notes are folded from are the few the projection keeps
    // whole — every commit carrying a note, and each dispatch of a node one was
    // ever written for — so the fold reads those rather than the run's history.
    let journal = &state.recalled;
    let standing = crate::note::drain_carried(paths, node, crate::note::standing(journal, node)?)?;
    let mut spent = standing.read();
    for superseded in supersedes {
        spent.extend(crate::note::standing(journal, superseded)?.notes());
    }
    Ok(AtDispatch {
        spent,
        carried_in: standing.carried(),
    })
}

/// Whether the run's record can hold a manager's note for `node` at all, read
/// off the projected state rather than the store.
///
/// Every note [`crate::note::standing`] folds enters the record as a
/// `note-delivered`, and its disposition is one of two things. **Carried**: no
/// conversation took it, and the projection holds exactly that as the node's
/// pending context, from the same record, until a `node-dispatched` takes it —
/// the same record that resets the fold. **Read by a conversation**: a party of
/// a live dispatch took it, and a live dispatch is one the loop announced with a
/// `node-dispatched` first, which the projection records as when the node was
/// dispatched and never forgets. The notes a `node-dispatched` says it was
/// composed with are those same delivered notes, carried forward by the
/// continuation, so they add no third way in. A node the projection has neither
/// dispatched nor holds a note for therefore folds to nothing, and the answer is
/// known before the store is opened.
///
/// Conservative in the one direction that matters: a `context-deferred` also
/// sets the pending context, and a node dispatched once may have been noted
/// never, so this says *may*, and a `true` costs one read that finds nothing.
/// A `false` is exact.
fn may_hold_a_note(state: &RunState, node: &str) -> bool {
    state.dispatched_at.contains_key(node) || state.pending_context.contains_key(node)
}

/// What one spawned execution is beyond the node's own task, owned so it can
/// cross to the dispatch thread: [`crate::lifecycle::Course`]'s three.
enum Coursed {
    Work,
    Rework(crate::lifecycle::Reworking),
    Restack,
}

/// The recorded review draft this node, or its reworked predecessor, republishes.
fn review_change_for(state: &Projected, node: &str) -> Option<String> {
    let recorded = state
        .reworks
        .iter()
        .find_map(|(predecessor, rework)| {
            (rework.replacement == node).then_some(predecessor.as_str())
        })
        .unwrap_or(node);
    matches!(
        state.outcomes.get(recorded).map(String::as_str),
        Some(crate::vcs::REVIEW_DRAFTED | crate::vcs::REVIEW_DRAFTED_UNCHECKED)
    )
    .then(|| state.known_change_url(recorded))
    .flatten()
}

/// Claim the standings read owed by this pass's placements on unlanded drafts and its
/// restacks, for each node not read for yet, once per node however many passes it is
/// held across: marks those nodes read for, records the heads those restacks bring
/// their drafts onto as the verdicts the read defers, and answers whether any were.
fn claim_placement_reads(
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    in_flight: &BTreeMap<String, Dispatch>,
    paused: &BTreeSet<String>,
) -> bool {
    let mut wanted: Vec<String> = state
        .graph
        .iter()
        .filter(|node| statuses.get(&node.id) == Some(&NodeStatus::Ready))
        .filter(|node| node.repo.is_some() && node.kind != NodeKind::Human)
        .filter(|node| !in_flight.contains_key(&node.id) && !paused.contains(&node.id))
        .filter(|node| {
            node.deps.iter().any(|dep| {
                state.landings.get(dep) == Some(&Landing::Unlanded)
                    && state.change_urls.contains_key(dep)
            })
        })
        .map(|node| node.id.clone())
        .collect();
    let mut onto = BTreeSet::new();
    wanted.extend(
        crate::stack::restacks_owed(state, statuses, &|node| {
            in_flight.contains_key(node)
                || paused.contains(node)
                || state.readjust_owed.contains_key(node)
        })
        .into_iter()
        .map(|owed| {
            let heads: Vec<String> = owed
                .onto()
                .as_slice()
                .iter()
                .map(|onto| onto.head.clone())
                .collect();
            onto.extend(heads.iter().cloned());
            format!("{}@{}", owed.node, heads.join(","))
        }),
    );
    let fresh: Vec<String> = wanted
        .into_iter()
        .filter(|key| !state.readjust.placed.contains(key))
        .collect();
    if fresh.is_empty() {
        return false;
    }
    state.readjust.placed.extend(fresh);
    state.readjust.deferred = onto;
    true
}

/// Where `node` stands on the record now: the base its change request was drafted
/// against, and its stack parents.
fn recorded_placement(state: &RunState, node: &str) -> Option<crate::payload::Placement> {
    Some(crate::payload::Placement {
        base: state.bases.get(node)?.clone(),
        stack_parents: state
            .stacks
            .get(node)
            .map(|stack| {
                stack
                    .parents
                    .iter()
                    .map(|parent| parent.node.clone())
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Where a draft goes: the placement `stack` names, or `root` with no stack parent.
fn placement_on(stack: Option<&crate::stack::Stack>, root: &str) -> crate::payload::Placement {
    match stack {
        Some(stack) => crate::payload::Placement {
            base: stack.base().to_owned(),
            stack_parents: stack
                .parents()
                .iter()
                .map(|parent| parent.node.clone())
                .collect(),
        },
        None => crate::payload::Placement {
            base: root.to_owned(),
            stack_parents: Vec::new(),
        },
    }
}

/// The Stack block a draft placed on `stack`, or on `root` with none, carries.
fn block_on(stack: Option<&crate::stack::Stack>, root: &str) -> String {
    stack.map_or_else(
        || crate::readjust::root_block(root),
        crate::stack::Stack::block,
    )
}

/// The retarget a rework's replacement owes after its push: where its lineage's change
/// request was drafted is not where the replacement is placed now — a parent landed
/// since, or was absorbed.
fn rework_readjusting(
    state: &mut Projected,
    node: &Node,
    stack: Option<&crate::stack::Stack>,
) -> Option<Box<crate::readjust::Retarget>> {
    let predecessor = state
        .reworks
        .iter()
        .find(|(_, rework)| rework.replacement == node.id)
        .map(|(predecessor, _)| predecessor.clone())?;
    let from = recorded_placement(state, &predecessor)?;
    let root = node
        .base_branch
        .clone()
        .or_else(|| crate::stack::root_of(state, &predecessor, &mut BTreeSet::new()))?;
    let root = match stack {
        Some(crate::stack::Stack::OnStackBase { root, .. }) => root.clone(),
        _ if stack.is_some() => {
            crate::stack::root_of(state, &predecessor, &mut BTreeSet::new()).unwrap_or(root)
        }
        _ => root,
    };
    let to = placement_on(stack, &root);
    if to == from {
        return None;
    }
    let cause: Vec<String> = state
        .readjust_owed
        .get(&predecessor)
        .map(|cause| cause.iter().cloned().collect())
        .unwrap_or_default();
    state.readjust.plans.insert(
        node.id.clone(),
        crate::readjust::Plan {
            from,
            to: to.clone(),
            cause,
        },
    );
    Some(Box::new(crate::readjust::Retarget {
        repo: node.repo.clone()?,
        change: crate::readjust::lineage_change(state, &node.id)?,
        base: to.base,
        block: block_on(stack, &root),
        // Every read since the rework was applied holds the description under the
        // replacement, the lineage head; one made before it, under the node it replaced.
        body: state
            .readjust
            .bodies
            .get(&node.id)
            .or_else(|| state.readjust.bodies.get(&predecessor))
            .cloned(),
        remove_restored_base: state.reopened.contains_key(&predecessor),
    }))
}

/// Re-dispatch every draft whose deferred verdict a trigger read red onto its same
/// branch, carrying the failed checks as its refusal — the run repairing its own red
/// publication, exactly as a `checks-failed` publication's re-dispatch does, and never
/// work a comment started. Its republication defers its checks again, so the next
/// trigger reads the repair's verdict.
#[allow(
    clippy::too_many_arguments,
    reason = "the reconcile loop's borrowed state, as `start_restacks` takes it"
)]
fn repair_red_verdicts(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    rules: &ExecutorRules,
    launch: &LaunchRecord,
    tx: &Sender<Message>,
    in_flight: &mut BTreeMap<String, Dispatch>,
    paused: &BTreeSet<String>,
    releases: &crate::release::Watch,
    notes_in_flight: &DeliveriesInFlight,
    admit: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    let red: Vec<(String, crate::readjust::Red)> = state
        .readjust
        .red
        .iter()
        .map(|(node, red)| (node.clone(), red.clone()))
        .collect();
    let mut moved = false;
    for (id, red) in red {
        if in_flight.contains_key(&id) || paused.contains(&id) {
            continue;
        }
        if statuses.get(&id) != Some(&NodeStatus::Done) || state.superseded.contains_key(&id) {
            state.readjust.red.remove(&id);
            continue;
        }
        if in_flight.len() >= state.graph.concurrency as usize {
            break;
        }
        let (Some(node), Some(branch)) = (
            state.graph.get(&id).cloned(),
            state.branches.get(&id).cloned(),
        ) else {
            state.readjust.red.remove(&id);
            continue;
        };
        let now = crate::boundary::plan_now(state);
        let Ok(dispatching) = crate::boundary::dispatching(
            &crate::boundary::of_run(&now),
            &now,
            &node,
            &state.branches,
            &state.heads,
            &state.superseded,
        ) else {
            continue;
        };
        // llmlint: ignore[changed_behavior_has_e2e] this path asks the one admission `start_ready` asks — the in-pass claimer's `admit`, through the same closure — whose refusal needs an envelope applied beside a pass in the instant between that pass deriving a node ready and starting it, a scheduling race no journey can place (see `InPass::admit`).
        if !admit(&id) {
            break;
        }
        state.readjust.red.remove(&id);
        // On the placement it was published on, so its session opens on that base.
        let stack = state.stacks.get(&id).and_then(|_| {
            crate::stack::placement(
                state,
                statuses,
                &node,
                &state
                    .plan
                    .as_ref()
                    .and_then(|plan| plan.name.clone())
                    .unwrap_or_else(|| paths.run.clone()),
                &same_identity,
            )
            .ok()
            .flatten()
        });
        let mut based = node.clone();
        based.base_branch = stack
            .as_ref()
            .map(|stack| stack.base().to_owned())
            .or_else(|| state.bases.get(&id).cloned());
        let continuation =
            crate::lifecycle::Continuation::red_verdict(&based, &branch, &red.head, &red.failed);
        journal.emit(
            journal::PipelineKind::NodeDispatched,
            journal::labels(&paths.run, Some(&id)),
            redispatch_payload(&continuation.redispatch()),
        )?;
        let dispatched = continuation.node.clone();
        let cancel = CancellationToken::new();
        let references = releases.references(&dispatched);
        let subject = spawn(
            paths,
            rules,
            launch,
            &dispatched,
            &references,
            stack,
            Coursed::Work,
            cancel.clone(),
            tx.clone(),
            Some(Box::new(continuation)),
            notes_in_flight,
            dispatching,
            review_change_for(state, &id),
            None,
            carried_for(launch, state, &id),
        )?;
        let now = crate::timescale::now();
        in_flight.insert(
            id.clone(),
            Dispatch {
                node: dispatched,
                cancel,
                started: now,
                last_progress: now,
                reported_quiet: false,
                control: None,
                presentations: crate::note::Presentations::default(),
                subject,
            },
        );
        moved = true;
    }
    Ok(moved)
}

/// Start the readjustment every owed draft is ready for, bounded by `concurrency`
/// beside the dispatches already running.
///
/// A draft is owed one once a node it is connected to landed or was absorbed, or once a
/// person moved its change request off its base. It waits while it, or a stack parent
/// of its new placement, is in flight or itself owed one — so every parent's push is
/// on the origin before the draft above it is brought onto it. A draft settled `done`
/// is restacked onto its placement and retargeted after its push; one that failed or
/// was parked holding its change request is retargeted at once with no merge, which a
/// `retry` brings up to date. Nothing starts once the run's shutdown has begun, and
/// nothing a decision point holds, or an unanswered question about a merge into an
/// unknown branch, is readjusted.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the reconcile loop's borrowed state, as `start_restacks` takes it"
)]
fn start_readjustments(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &mut Projected,
    statuses: &BTreeMap<String, NodeStatus>,
    rules: &ExecutorRules,
    launch: &LaunchRecord,
    tx: &Sender<Message>,
    in_flight: &mut BTreeMap<String, Dispatch>,
    paused: &BTreeSet<String>,
    releases: &crate::release::Watch,
    notes_in_flight: &DeliveriesInFlight,
    admit: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    if crate::shutdown::begun(paths) {
        return Ok(false);
    }
    let mut moved = repair_red_verdicts(
        paths,
        journal,
        state,
        statuses,
        rules,
        launch,
        tx,
        in_flight,
        paused,
        releases,
        notes_in_flight,
        admit,
    )?;
    let owed: Vec<String> = state
        .graph
        .iter()
        .map(|node| node.id.clone())
        .filter(|id| {
            state.readjust_owed.contains_key(id) || state.readjust.overridden.contains_key(id)
        })
        .filter(|id| !state.superseded.contains_key(id) && !state.closed_changes.contains(id))
        .collect();
    if owed.is_empty() {
        if moved {
            state.refresh(paths);
        }
        return Ok(moved);
    }
    let held = crate::readjust::held_elsewhere(paths, state);
    let concurrency = state.graph.concurrency as usize;
    let plan_name = state
        .plan
        .as_ref()
        .and_then(|plan| plan.name.clone())
        .unwrap_or_else(|| paths.run.clone());
    for id in owed {
        if in_flight.contains_key(&id)
            || paused.contains(&id)
            || held.contains(&id)
            || state.readjust.tried.contains(&id)
        {
            continue;
        }
        let Some(mut node) = state.graph.get(&id).cloned() else {
            continue;
        };
        let (Some(repo), Some(branch), Some(change)) = (
            node.repo.clone(),
            state.branches.get(&id).cloned(),
            crate::readjust::lineage_change(state, &id),
        ) else {
            continue;
        };
        // Its stack parents' pushes first: a parent owed a readjustment, or in flight,
        // is not yet where this draft is brought onto.
        // A parent merged into a branch this run does not know never moves again, so it
        // holds nothing up once its question is answered.
        let waiting = node.deps.iter().any(|dep| {
            let dep = crate::readjust::head_of(state, dep);
            in_flight.contains_key(&dep)
                || (state.readjust_owed.contains_key(&dep)
                    && !state.readjust.merged_elsewhere.contains(&dep))
        });
        if waiting {
            continue;
        }
        let stack =
            match crate::stack::placement(state, statuses, &node, &plan_name, &same_identity) {
                Ok(stack) => stack,
                // llmlint: ignore[changed_behavior_has_e2e] `stack::placement`'s two refusals are
                // of records this build never writes; its own suppression says which.
                Err(_) => continue,
            };
        let Some(root) = node
            .base_branch
            .clone()
            .or_else(|| crate::stack::root_of(state, &id, &mut BTreeSet::new()))
        else {
            continue;
        };
        let root = match &stack {
            Some(crate::stack::Stack::OnStackBase { root, .. }) => root.clone(),
            _ => root,
        };
        let recorded = recorded_placement(state, &id).unwrap_or_else(|| placement_on(None, &root));
        let to = placement_on(stack.as_ref(), &root);
        // Where the host has the change request now, where the latest read saw it
        // somewhere other than where it goes: a person's own move, or a write the host
        // refused earlier.
        let host_base = state.readjust.overridden.get(&id).cloned().or_else(|| {
            state
                .readjust
                .host_bases
                .get(&id)
                .filter(|base| **base != to.base && **base != recorded.base)
                .cloned()
        });
        let from = crate::payload::Placement {
            base: host_base.clone().unwrap_or_else(|| recorded.base.clone()),
            stack_parents: recorded.stack_parents.clone(),
        };
        let cause: Vec<String> = state
            .readjust_owed
            .get(&id)
            .map(|cause| cause.iter().cloned().collect())
            .unwrap_or_default();
        let retarget = (to != recorded || host_base.is_some()).then(|| crate::readjust::Retarget {
            repo: repo.clone(),
            change: change.clone(),
            base: to.base.clone(),
            block: block_on(stack.as_ref(), &root),
            body: state.readjust.bodies.get(&id).cloned(),
            remove_restored_base: state.reopened.contains_key(&id),
        });
        let by_hand = state.readjust.overridden.get(&id).cloned();
        let overridden = |journal: &mut Journal| match &by_hand {
            Some(base) => crate::readjust::notify(
                paths,
                journal,
                crate::readjust::CHANGE_BASE_OVERRIDDEN,
                &id,
                format!(
                    "node '{id}''s change request {change} was moved by hand onto `{base}`; it \
                     is moved back onto `{}`, its computed base.",
                    to.base
                ),
            ),
            None => Ok(()),
        };
        match statuses.get(&id) {
            Some(NodeStatus::Done) => {}
            Some(NodeStatus::Failed | NodeStatus::Parked | NodeStatus::Cancelled) => {
                state.readjust.tried.insert(id.clone());
                overridden(journal)?;
                // Held, not done: its change request is moved where it belongs with no
                // merge, and a `retry` — whose placement merges the base — brings it up
                // to date.
                let word = match &retarget {
                    Some(retarget) => match crate::readjust::retarget(retarget) {
                        Ok(word) => word,
                        Err(error) => {
                            eprintln!(
                                "onepipeline: node '{id}': its change request was not moved \
                                 onto {}: {error}",
                                to.base
                            );
                            continue;
                        }
                    },
                    None => crate::payload::RetargetWord::None,
                };
                journal.emit(
                    journal::PipelineKind::NodeReadjusted,
                    journal::labels(&paths.run, Some(&id)),
                    payload_of(&crate::payload::NodeReadjusted {
                        node: id.clone(),
                        from,
                        to: to.clone(),
                        cause,
                        head: state.heads.get(&id).cloned().unwrap_or_default(),
                        agent_dispatched: false,
                        retarget: word,
                        content: crate::payload::ReadjustContent::Pending,
                    })?,
                )?;
                crate::readjust::notify(
                    paths,
                    journal,
                    crate::readjust::READJUST_PENDING,
                    &id,
                    format!(
                        "node '{id}' is not done, and its change request {change} now targets \
                         `{}` with nothing merged into its branch. Answer with a `retry` of \
                         '{id}': its replacement is placed on `{}` and merges it.",
                        to.base, to.base
                    ),
                )?;
                state.readjust.overridden.remove(&id);
                moved = true;
                continue;
            }
            _ => continue,
        }
        if in_flight.len() >= concurrency {
            break;
        }
        node.branch = Some(branch.clone());
        node.base_branch = Some(to.base.clone());
        node.resume = None;
        state.readjust.tried.insert(id.clone());
        overridden(journal)?;
        let now = crate::boundary::plan_now(state);
        let Ok(dispatching) = crate::boundary::dispatching(
            &crate::boundary::of_run(&now),
            &now,
            &node,
            &state.branches,
            &state.heads,
            &state.superseded,
        ) else {
            continue;
        };
        // llmlint: ignore[changed_behavior_has_e2e] this path asks the one admission `start_ready` asks — the in-pass claimer's `admit`, through the same closure — whose refusal needs an envelope applied beside a pass in the instant between that pass deriving a node ready and starting it, a scheduling race no journey can place (see `InPass::admit`).
        if !admit(&id) {
            break;
        }
        let onto: Vec<crate::payload::RestackOnto> = match &stack {
            Some(stack) => stack
                .parents()
                .iter()
                .map(|parent| crate::payload::RestackOnto {
                    branch: parent.branch.clone(),
                    head: state
                        .branch_heads
                        .get(&parent.branch)
                        .cloned()
                        .unwrap_or_else(|| parent.head.clone()),
                })
                .collect(),
            None => vec![crate::payload::RestackOnto {
                branch: root.clone(),
                head: cause
                    .iter()
                    .rev()
                    .find_map(|landed| state.landed_how.get(landed))
                    .map(|landed| landed.commit.clone())
                    .or_else(|| state.heads.get(&id).cloned())
                    .unwrap_or_default(),
            }],
        };
        let Ok(onto) = crate::payload::Onto::try_from(onto) else {
            continue;
        };
        journal.emit(
            journal::PipelineKind::NodeRestackStarted,
            journal::labels(&paths.run, Some(&id)),
            payload_of(&crate::payload::NodeRestackStarted {
                node: id.clone(),
                onto,
                cause: crate::payload::RestackCause::Readjust,
            })?,
        )?;
        state
            .readjust
            .plans
            .insert(id.clone(), crate::readjust::Plan { from, to, cause });
        state.readjust.overridden.remove(&id);
        let cancel = CancellationToken::new();
        let references = releases.references(&node);
        let subject = spawn(
            paths,
            rules,
            launch,
            &node,
            &references,
            stack,
            Coursed::Restack,
            cancel.clone(),
            tx.clone(),
            None,
            notes_in_flight,
            dispatching,
            review_change_for(state, &id),
            retarget.map(Box::new),
            carried_for(launch, state, &id),
        )?;
        let now = crate::timescale::now();
        in_flight.insert(
            id.clone(),
            Dispatch {
                node,
                cancel,
                started: now,
                last_progress: now,
                reported_quiet: false,
                control: None,
                presentations: crate::note::Presentations::default(),
                subject,
            },
        );
        moved = true;
    }
    if moved {
        state.refresh(paths);
    }
    Ok(moved)
}

/// Run one node's dispatch on a thread, reporting back to the single writer, and
/// answer the subject its publication lands under, which the loop's `retitle` moves.
#[allow(
    clippy::too_many_arguments,
    reason = "one dispatch's whole context: the run, the rules, the launch, the node, \
              its cross-repository references, its cancellation, where to report, \
              where a refused re-dispatch resumes from, and what its launch carries on"
)]
fn spawn(
    paths: &RunPaths,
    rules: &ExecutorRules,
    launch: &LaunchRecord,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<crate::stack::Stack>,
    course: Coursed,
    cancel: CancellationToken,
    tx: Sender<Message>,
    resume: Option<Box<crate::lifecycle::Continuation>>,
    notes_in_flight: &DeliveriesInFlight,
    boundary: crate::boundary::Dispatching,
    review_change: Option<String>,
    readjusting: Option<Box<crate::readjust::Retarget>>,
    carried: Option<&crate::ledger::Carried>,
) -> Result<crate::lifecycle::Subject> {
    // The labels a `node_label` rule selects on. An executor is chosen once per
    // node, before its steps run, so a node's own labels are what exists here.
    let labels = dispatch_labels(&paths.run, &node.id, None, node.persona.as_deref());
    let executor_name = rules.select(node.executor.as_deref(), &labels, &|name| {
        rules
            .executors
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| crate::rules::executor_for(entry).capacity())
            .unwrap_or_default()
    })?;
    let entry = rules
        .executors
        .iter()
        .find(|entry| entry.name == executor_name)
        .ok_or_else(|| Error::Invalid(format!("executor '{executor_name}' is not declared")))?
        .clone();

    let run = paths.run.clone();
    let node = node.clone();
    let references = references.to_vec();
    let paths = paths.clone();
    // Cloned off the record the loop read **strictly**, rather than re-read from
    // disk where a dispatch needs it: `launch.json` is external input, and a
    // second, leniently-read copy of it would be a graph reference or a filter
    // this build could not honour arriving where nothing can refuse it.
    let launched = crate::lifecycle::Launch {
        node_graph: launch.node_graph.clone(),
        pr_author_graph: launch.pr_author_graph().map(str::to_owned),
        vcs_filter: launch.filters.vcs.clone(),
        // Only a node that opens a session names a branch, so only one reads the
        // recorded plan for the name it renders over.
        branch_naming: node
            .repo
            .as_ref()
            .and_then(|_| crate::branchname::Naming::of_run(&paths, launch)),
        notes_in_flight: notes_in_flight.clone(),
        publication_gated: launch
            .project
            .parse::<crate::taskgraph::QualifiedId>()
            .is_ok(),
        review_change,
        readjusting,
        boundary,
        carrying: match carried {
            // A restack of a redone node brings its branch onto its parents and is no dispatch
            // of its changed task.
            Some(carried) if !matches!(course, Coursed::Restack) => {
                crate::lifecycle::Carrying::Carried(carried.clone())
            }
            _ if launch
                .restored
                .iter()
                .any(|restored| restored.node == node.id) =>
            {
                crate::lifecycle::Carrying::Restored
            }
            _ => crate::lifecycle::Carrying::Nothing,
        },
        compact_above_tokens: launch.resume_compact_above_tokens,
        // Started from the node as the graph holds it now, which a re-dispatch's
        // continuation may carry an older copy of.
        subject: crate::lifecycle::Subject::new(node.title.clone()),
    };
    let subject = launched.subject.clone();
    std::thread::Builder::new()
        .name(format!("dispatch-{}", node.id))
        .spawn(move || {
            let executor = crate::rules::executor_for(&entry);
            let ended = EndedDispatches::none();
            // Every request the node's work makes on this thread — its publication, its
            // closeout, its branch and change reads — is recorded for the node.
            let id = node.id.clone();
            let ending = crate::usage::for_node(&id, || {
                if node.repo.is_some() {
                    crate::lifecycle::execute(
                        executor.as_ref(),
                        &paths,
                        &launched,
                        &node,
                        &references,
                        stack.as_ref(),
                        match &course {
                            Coursed::Work => crate::lifecycle::Course::Work,
                            Coursed::Rework(rework) => crate::lifecycle::Course::Rework(rework),
                            Coursed::Restack => crate::lifecycle::Course::Restack,
                        },
                        &cancel,
                        &tx,
                        &ended,
                        resume.map(|continuation| *continuation),
                    )
                } else {
                    execute_direct(
                        executor.as_ref(),
                        &run,
                        &launched.node_graph,
                        &node,
                        &references,
                        launched.boundary.section(),
                        &cancel,
                        &tx,
                        &ended,
                    )
                }
            });
            let settlement = match ending {
                Ending::Settled(settlement) => *settlement,
                // No settlement to record and nothing kept: the refusal came
                // before any dispatch started, so there is no registry entry to
                // hold until the record catches up. The loop takes the node out
                // of flight on this message alone.
                Ending::Exhausted(refusal) => {
                    let _ = tx.send(Message::WorkspaceExhausted(Box::new(refusal)));
                    return;
                }
            };
            let recorded_node = settlement.node.clone();
            if let Err(error) = crate::ordering::settlement_before_queue(&recorded_node) {
                eprintln!("{error}");
            }
            let (recorded, on_record) = mpsc::channel();
            let _ = tx.send(Message::Settled(Box::new(Settled {
                settlement,
                recorded,
            })));
            if let Err(error) = crate::ordering::settlement_queued(&recorded_node) {
                eprintln!("{error}");
            }
            // Held until the loop has journaled the settlement, or has gone:
            // `EndedDispatches` says why the registry may not run ahead of the
            // record. Either answer ends the wait, and then the entries go.
            let _ = on_record.recv();
            drop(ended);
        })
        .map_err(|e| Error::Invalid(format!("cannot start a dispatch thread: {e}")))?;
    Ok(subject)
}

/// Run one direct agent node: one dispatch in the selected project directory.
#[allow(
    clippy::too_many_arguments,
    reason = "one dispatch's whole context, which is `spawn`'s own — the run, the graph, \
              the node, its cross-repository references, its cancellation, where to report, \
              and what it holds until the settlement is recorded"
)]
fn execute_direct(
    executor: &dyn Executor,
    run: &str,
    default_graph: &str,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    boundary: Option<&str>,
    cancel: &CancellationToken,
    tx: &Sender<Message>,
    ended: &EndedDispatches,
) -> Ending {
    let graph = node_graph(node.agent_graph.as_ref(), default_graph);
    // The node's controls are narrowed *before* a dispatch is composed, and a
    // declaration no dispatch can run under settles the node instead of being
    // launched with. Validation refuses one at every submission, so reaching
    // this arm means the graph came from somewhere validation did not run — a
    // journal a stale build wrote, or one edited by hand — and the answer there
    // is the same as the plan's, in the node's own settlement.
    // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
    // reaches this arm: `graph::validate` refuses the declaration at `start` and at
    // every live edit, so the only graph carrying one is
    // folded from a journal an *earlier build* wrote. This suite could reach that only
    // by writing that journal by hand, which would prove the fixture rather than the
    // code, and deleting the arm would reinstate the silent default this control
    // exists to remove. Held instead by the unit test below, which drives the real
    // `LocalExecutor`.
    let controls = match crate::controls::NodeControls::of_node(node) {
        Ok(controls) => controls,
        Err(why) => {
            return Ending::Settled(Box::new(Settlement {
                detail: Some(why),
                ..Settlement::plain(&node.id, NodeStatus::Failed, Some(INVALID_NODE))
            }))
        }
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    let request = |attempt| DispatchRequest {
        graph: graph.clone(),
        task: crate::composition::direct(node, references, boundary),
        labels: dispatch_labels(run, &node.id, None, node.persona.as_deref()),
        controls: controls.clone(),
        workspace: WorkspaceSpec::Path(project_dir()),
        cancel: cancel.clone(),
        attempt,
    };
    // A direct node's first dispatch is its first attempt: the record the loop
    // wrote for it says `1`, and only a boundary re-ask moves it.
    match attempt(executor, node, cancel, tx, &request, ended, NonZeroU32::MIN) {
        Attempted::Drained(drained) => Ending::Settled(Box::new(drained.settlement)),
        // A direct node opens no session, so nothing can refuse it one; the
        // arm is spelled because the seam is one seam.
        Attempted::Exhausted(refusal) => Ending::Exhausted(refusal),
    }
}

/// How a node's dispatch thread ends: with a settlement, or with the node
/// handed back to the queue.
///
/// Two endings rather than a settlement with a flag on it, because the second
/// is not a settlement at all: nothing is written against the node's status, and
/// a reader of the run's record sees a `node-requeued` where a `node-settled`
/// would have been.
pub(crate) enum Ending {
    /// The node settled, and this is how. Boxed, because it is much the larger
    /// of the two.
    Settled(Box<Settlement>),
    /// The identity admitted no session, so the node goes back to the queue:
    /// no settlement, and the loop holds it under `workspace` — on any attempt,
    /// a re-dispatch keeping where it stood for the dispatch that resumes it.
    Exhausted(WorkspaceRefusal),
}

/// One attempt's ending: drained, or handed back before anything began.
pub(crate) enum Attempted {
    /// It ran, or failed to, and this is how the node settles on it. Boxed,
    /// because it is much the larger of the two.
    Drained(Box<Drained>),
    /// The identity admitted no session. Ended at once — no backoff, no
    /// boundary attempt spent, no `no-agent-progress` and no
    /// `infrastructure-failure` — because none of the refusal is the node's,
    /// and asking again seconds later meets the same full identity.
    Exhausted(WorkspaceRefusal),
}

/// A node whose session would not open because its identity admits no more
/// sessions now.
///
/// Handed to the single writer rather than acted on where it is found, for
/// [`SessionConflict`]'s reason: the loop owns this crate's own stream and the
/// set of nodes in flight, and a dispatch thread writing into either beside it
/// is a second writer.
pub(crate) struct WorkspaceRefusal {
    /// The node whose session was refused, as a [`NodeRef`](crate::graph::NodeRef)
    /// for [`SessionConflict::node`]'s reason.
    pub node: crate::graph::NodeRef,
    /// `onevcs`'s own account of the refusal: the identity, its pool and
    /// overflow with where each came from, and every holder.
    pub because: String,
    /// Where a re-dispatch inside the publication-retry loop stood when it was
    /// refused, so the dispatch that resumes it continues the same attempt on
    /// the branch the attempt before preserved. `None` for a first attempt,
    /// which has nothing behind it and resumes from the plan's own node.
    pub resume: Option<Box<crate::lifecycle::Continuation>>,
}

/// How far one attempt got.
///
/// Ordered, and deliberately one value rather than two flags: an attempt that
/// spoke without starting is not a state, and a retry decision made from two
/// independent bools has to keep proving that it never happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reached {
    /// The dispatch could not be started at all. Nothing about this failure is
    /// the agent's, so asking again unchanged spends the next budget the same
    /// way.
    NotStarted,
    /// It ran and recorded nothing. This is the one case a retry exists for:
    /// the failure carries no work to lose.
    Silence,
    /// It recorded something. An attempt that answered has already answered,
    /// whatever its exit status.
    Speech,
}

/// One dispatch, drained: how it settled, and what it left behind.
pub(crate) struct Drained {
    /// How the node settled on this attempt.
    pub settlement: Settlement,
    /// How far the attempt got, which is what decides whether asking again
    /// could produce a different answer.
    pub reached: Reached,
    /// The `onevcs` session it left open, when its workspace was one.
    pub session: Option<onevcs::SessionToken>,
    /// The branch that session has checked out.
    pub branch: Option<String>,
    /// The merge that session opened with left unfinished, which this dispatch
    /// was handed to conclude. `None` for a session that opened on a clean tree
    /// and for a dispatch that opened none. Boxed, because it is the rare case
    /// and every attempt's ending carries this value by move.
    pub conflict: Option<Box<onevcs::OpenConflict>>,
}

/// Run a dispatch, asking again for one that produced *nothing*.
///
/// Only an attempt that produced no events is retried: an attempt that answered
/// has already answered, whatever its exit status, and asking again would spend
/// another budget on work that is already done. A provider that refuses before
/// the first turn is the case this exists for — the one where the failure
/// carries no work to lose.
///
/// `request` is handed the attempt number the dispatch it builds runs as —
/// the number the node's latest `node-dispatched` records, which is what the
/// executor stamps the launch with. The first dispatch here runs as `first`,
/// the caller's own attempt: `1` for a node's first dispatch, and the
/// publication attempt a lifecycle node is on when its steps are asked again.
/// Every boundary re-ask after it runs as the number the `Redispatched` below
/// announced for it.
pub(crate) fn attempt(
    executor: &dyn Executor,
    node: &Node,
    cancel: &CancellationToken,
    tx: &Sender<Message>,
    request: &dyn Fn(NonZeroU32) -> DispatchRequest,
    ended: &EndedDispatches,
    first: NonZeroU32,
) -> Attempted {
    // The node itself and not its id alone, because the one message this raises
    // crosses a thread boundary and carries the identity rather than borrowing
    // it — see [`CriterionChecked::node`]. Everything else here reads the id.
    let id = node.id.as_str();
    let attempts = boundary_attempts();
    let mut backoff = Duration::from_secs(boundary_backoff_seconds());
    let mut last = Drained {
        settlement: failed(id, INFRASTRUCTURE_FAILURE),
        reached: Reached::NotStarted,
        session: None,
        branch: None,
        conflict: None,
    };

    for attempt in 1..=attempts.get() {
        // Whether the seam refused this dispatch over a base conflict, asked of
        // the refusal while it is still the typed value the seam returned. A
        // settlement's detail is prose and a dispatch writes prose, so reading
        // it there would put this decision within reach of anything a dispatch
        // says about itself.
        let mut conflicted = false;
        // What the record says this dispatch is: the caller's attempt for the
        // first, and for each re-ask the number announced for it below — which
        // is `attempt` itself, since the announcement at the end of iteration
        // `n` names `n + 1`.
        let recorded_as = if attempt == 1 {
            first
        } else {
            NonZeroU32::new(attempt).unwrap_or(first)
        };
        let drained = match executor.dispatch(request(recorded_as)) {
            Ok(mut handle) => {
                let drained = drain(handle.as_mut(), tx, id, cancel);
                // Kept, not dropped: its registry entry outlives it until the
                // node's settlement is on the record.
                ended.keep(handle);
                drained
            }
            // The one refusal at this boundary that is the **host's** and not
            // the node's: the identity has no room for the session. The loop
            // ends here, on this attempt, spending nothing — the node goes back
            // to the queue and is asked again when the identity admits it.
            Err(error) if crate::vcs::session_open_exhausted(&error) => {
                return match crate::graph::NodeRef::of(node) {
                    Some(whose) => Attempted::Exhausted(WorkspaceRefusal {
                        node: whose,
                        because: error.to_string(),
                        resume: None,
                    }),
                    // llmlint: ignore-block[changed_behavior_has_e2e] a node the graph
                    // dispatched has an identity by construction, so no invocation
                    // reaches this arm; it settles as the refusal it is rather than
                    // panicking a dispatch thread.
                    None => Attempted::Drained(Box::new(Drained {
                        settlement: Settlement {
                            detail: Some(error.to_string()),
                            ..failed(id, INFRASTRUCTURE_FAILURE)
                        },
                        reached: Reached::NotStarted,
                        session: None,
                        branch: None,
                        conflict: None,
                    })), // llmlint: ignore-end[changed_behavior_has_e2e]
                };
            }
            // A skill the node requires is not in the worktree its worker would
            // start in. Another attempt opens the same worktree and finds the same
            // thing, so the node settles on the refusal with no turn spent.
            Err(error) if crate::skills::dispatch_refused(&error) => {
                return Attempted::Drained(Box::new(Drained {
                    settlement: Settlement {
                        detail: Some(error.to_string()),
                        ..failed(id, INVALID_NODE)
                    },
                    reached: Reached::NotStarted,
                    session: None,
                    branch: None,
                    conflict: None,
                }));
            }
            Err(error) => {
                conflicted = crate::vcs::session_open_conflicted(&error);
                crate::human_items::runtime::dispatch_refused(&error);
                Drained {
                    settlement: Settlement {
                        detail: Some(error.to_string()),
                        // Named an infrastructure failure rather than a task the
                        // agent failed, because none of it is the agent's: the
                        // dispatch layer refused before any work began. It is
                        // still retried below, and this is the case retrying is
                        // most likely to recover — an executor that was
                        // momentarily unable to start anything.
                        ..failed(id, INFRASTRUCTURE_FAILURE)
                    },
                    reached: Reached::NotStarted,
                    session: None,
                    branch: None,
                    conflict: None,
                }
            }
        };
        if drained.settlement.status != NodeStatus::Failed
            || drained.reached == Reached::Speech
            || cancel.is_cancelled()
        {
            return Attempted::Drained(Box::new(drained));
        }
        // A refusal another attempt provably cannot answer: the branch and its
        // base disagree about a file and the sibling refused to open the session
        // over it. This engine never asks for that refusal — a session opens with
        // the merge in progress and the worker concludes it — so this is a
        // sibling refusing anyway, and asking again seconds later only
        // reproduces it.
        // llmlint: ignore[changed_behavior_has_e2e] no invocation reaches this: every
        // request this engine opens leaves `refuse_conflicts` unset, so `onevcs` opens the
        // session over the conflict instead — which the conflict journeys in
        // `tests/e2e/lifecycle.rs` drive. The classification it reads is held by `vcs`'s
        // `session_open_conflicted` test over the typed refusal.
        if conflicted {
            return Attempted::Drained(Box::new(drained));
        }
        last = drained;
        if attempt == attempts.get() {
            // The budget was spent without the agent producing anything.
            // Reported apart from an ordinary task failure because retrying
            // this one unchanged spends the next budget the same way — and
            // apart from a dispatch that never started, which failed for a
            // reason that has nothing to do with the agent.
            if last.reached != Reached::NotStarted {
                last.settlement = Settlement {
                    detail: last.settlement.detail.clone(),
                    ..failed(id, NO_AGENT_PROGRESS)
                };
            }
            break;
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(BOUNDARY_BACKOFF_CEILING);
        // Announced only once the wait is over, so the record marks the moment
        // the node was actually asked again rather than the moment the last
        // attempt gave up.
        let _ = tx.send(Message::Redispatched(Box::new(Redispatch {
            node: id.to_string(),
            attempt: NonZeroU32::MIN.saturating_add(attempt),
            attempts,
            reason: last.settlement.detail.clone().unwrap_or_default(),
            // An attempt that produced nothing opened no conversation, so no
            // note was read by it: the next one is composed exactly as it was.
            carried: Vec::new(),
            composed_at: sys::now_millis(),
        })));
    }
    Attempted::Drained(Box::new(last))
}

/// A node whose dispatches were handed its branch's conflict with the base and
/// did not conclude it before the node's publication budget was spent.
///
/// Handed to the single writer rather than surfaced where it is found, for
/// [`UndraftedBody`]'s reason: the loop owns this crate's own stream and the
/// planner's queue, and a dispatch thread reporting into either beside it is a
/// second writer.
pub(crate) struct SessionConflict {
    /// The node that settled on it.
    ///
    /// A [`NodeRef`](crate::graph::NodeRef) and not a `String`, for
    /// [`CriterionChecked::node`]'s reason: this crosses a thread boundary, so
    /// what reaches the single writer arrives already being the identity of a
    /// node the graph carries.
    pub node: crate::graph::NodeRef,
    /// How many of the node's dispatches were handed a session that opened with
    /// the merge in progress.
    pub dispatched: u32,
    /// The branch the conflict is on, which a `retry` continues.
    pub branch: String,
    /// The paths the last such dispatch was handed unmerged.
    pub paths: Vec<String>,
    /// `onevcs`'s own account of the last publication's refusal.
    pub because: String,
}

/// The decision a conflict the node's dispatches did not converge on puts to
/// the supervisor.
///
/// Raised only **after** the work was handed back: every session the node
/// opened over the conflict was dispatched to the worker to conclude, and every
/// one of those dispatches spent an attempt of the node's publication budget.
/// What is left is a decision rather than a report — nothing more in this run
/// converges on it — so it is **blocking**, and what it asks for is a `retry`,
/// with an amended task where the worker needs direction it did not have.
///
/// It carries a **stable correlation**, because its text asks for a graph edit
/// and a commands-only envelope answers no question on its own: the `retry` this
/// message names is recorded against that correlation by the raise below, and
/// committing it is what answers this finding. Derived from the kind and the
/// node alone and not from the attempt: the retry that answers it takes the node
/// out of the graph, so the same finding about the same node is the same
/// question however many attempts it took.
fn session_conflict_surface(conflict: &SessionConflict) -> Surface {
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: format!(
            "node '{node}' did not converge on its conflict with the base: the worker was \
             dispatched into the conflict with the base {dispatched} time{plural}, handed the \
             unmerged merge to conclude each time, and did not conclude it before the node's \
             publication budget was spent.\n\
             Unmerged paths on the last attempt: {paths}. Branch: {branch}.\n\
             onevcs: {because}\n\
             Decide how the node goes on: answer this with a `retry` of '{node}', with an \
             amended task where the resolution needs direction the worker did not have — the \
             replacement continues the same branch and is dispatched into the conflict again.",
            node = conflict.node.as_str(),
            dispatched = conflict.dispatched,
            plural = if conflict.dispatched == 1 { "" } else { "s" },
            paths = bounded(
                &conflict
                    .paths
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            branch = conflict.branch,
            because = bounded(&crate::views::one_line(&conflict.because)),
        ),
        source: crate::channel::source::RECONCILER.into(),
        blocking: true,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(conflict.node.as_str().to_owned()),
        correlation: crate::findings::correlation(
            crate::findings::FindingKind::SessionConflict,
            conflict.node.as_str(),
        ),
        declined_ruling: None,
    }
}

/// Relay a dispatch's events into the merged stream and settle on its outcome.
///
/// Reports whether the dispatch said anything at all, which is what decides
/// whether asking again could produce a different answer.
///
/// It is also where a cancellation becomes something that *stops* the dispatch.
/// Raising the token alone stops nothing — no agent process reads it — so a
/// cancelled dispatch is asked, through the lever `oneagentgraph` already
/// exposes, to commit what it has and end its turn, and is torn down if it has
/// not exited by the deadline.
pub(crate) fn drain(
    handle: &mut dyn DispatchHandle,
    tx: &Sender<Message>,
    node: &str,
    cancel: &CancellationToken,
) -> Drained {
    let grace = Duration::from_secs(cancel_grace_seconds());
    // The stream is read on a thread of its own so this loop keeps a clock of
    // its own. A dispatch that has gone quiet is exactly the one a supervisor
    // cancels, and a drain blocked on the next envelope would notice the
    // cancellation only if the dispatch spoke again — which is how a cancelled
    // node kept committing for forty-five minutes.
    let (relayed, arriving) = mpsc::channel();
    let events = handle.events();
    // Not waited on: the channel closing is what says the stream ended, and a
    // thread that could not be started closes it immediately — which is a
    // dispatch relayed as silent rather than a drain that hangs.
    let _ = std::thread::Builder::new()
        .name(format!("relay-{node}"))
        .spawn(move || {
            for envelope in events {
                if relayed.send(envelope).is_err() {
                    return;
                }
            }
        });

    let mut spoke = false;
    // Where this dispatch's turns can be reached, learned from the stream: the
    // graph run and member are `oneagentgraph`'s own labels and this crate has
    // no second way to know either. Every member that has named a turn is asked,
    // because which of them still has a live one is the sibling's answer rather
    // than something to infer here.
    let mut addresses: Vec<TurnAddress> = Vec::new();
    // What the producer said killed this dispatch, if it said so at all. The
    // **first** such envelope and not the last: a member that dies takes the run
    // down with it, so the deaths after the first are the teardown it caused.
    let mut death = Death::Unstated;
    // What the producer published about the turns its members ran, which is what
    // a death is reconciled against before it is acted on.
    let mut turns = TurnRecords::default();
    // And about the identity chains they ran on, which is what a death that
    // stopped one is raised with.
    let mut chains = ChainRecords::default();
    let mut asked_at: Option<Instant> = None;
    // From the ask until the dispatch has exited, the profile's `wait:cancel-grace`: this
    // thread, not the verb's, sits the grace out.
    let mut graced = None;
    let mut killed = false;
    // The merge this dispatch's session opened with, read off the opening the
    // executor relays: the executor composed it into the task, and this is how
    // the node learns its dispatch was handed one.
    let mut conflict: Option<Box<onevcs::OpenConflict>> = None;
    loop {
        match arriving.recv_timeout(TEARDOWN_TICK) {
            Ok(Ok(envelope)) => {
                spoke = true;
                if conflict.is_none() {
                    conflict = crate::vcs::conflict_opened_in(&envelope).map(Box::new);
                }
                if let Some(address) = addressed_by(&envelope) {
                    if !addresses.contains(&address) {
                        addresses.push(address);
                    }
                }
                turns.read(&envelope);
                chains.read(&envelope);
                // Every such death, not only the first: each one is a chain
                // that stopped, and the settlement below is what reads only the
                // first.
                if let Some(stopped) = chains.stopped_by(&envelope, Some(node)) {
                    let _ = tx.send(Message::ChainStopped(Box::new(stopped)));
                }
                if matches!(death, Death::Unstated) {
                    if let Some(published) = MemberDeath::of(&envelope) {
                        // The turn record arrives before the death it is about —
                        // a producer closes a turn and then reports the member,
                        // in that order, on its own `seq` — so what has been read
                        // by the time a death arrives is the record for the turn
                        // that death is about.
                        death = if published.from_provider
                            && member_of(&envelope)
                                .is_some_and(|member| turns.contradicts_a_death_of(member))
                        {
                            Death::Contradicted
                        } else {
                            Death::Published(published)
                        };
                    }
                }
                let _ = tx.send(Message::Event(Box::new(envelope)));
            }
            // A line this build cannot read, skipped exactly as it always was.
            Ok(Err(_)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        match asked_at {
            None if cancel.is_cancelled() => {
                // Cooperative: the dispatch is asked to stop and preserve its
                // work, which killing the process would not. The graph's finish
                // signal is written first, so the turn the interrupt below ends
                // closes with it already there and its member opens no other.
                handle.cancel(CancelMode::Cooperative);
                let said = interrupt_turns(tx, node, &addresses, grace);
                report(tx, node, CancelPhase::Interrupted, said);
                asked_at = Some(Instant::now());
                graced = Some(crate::spans::waiting_elsewhere("wait:cancel-grace"));
            }
            // It was asked and it is still here. The work it has committed is
            // safe on its branch; whatever it has not is what the ask was for,
            // and the deadline is what stops a dispatch that ignored it.
            Some(asked) if !killed && asked.elapsed() >= grace => {
                killed = true;
                handle.cancel(CancelMode::Kill);
                report(
                    tx,
                    node,
                    CancelPhase::Killed,
                    format!(
                        "the dispatch had not exited {}s after it was asked to stop, so it \
                         was killed and its process tree reaped; anything its turn had not \
                         committed is gone",
                        grace.as_secs()
                    ),
                );
            }
            _ => {}
        }
    }

    let waited = handle.wait();
    drop(graced);
    // Where a session token stops being text and starts addressing a session.
    // `DispatchOutcome::session` is the contract's own `Option<String>` — the
    // seam is a wire shape and carries no sibling types — so this is the one
    // place a run's own token is taken into the type every reader of it uses.
    let (session, branch) = match &waited {
        Ok(outcome) => (
            outcome.session.clone().map(onevcs::SessionToken),
            outcome.branch.clone(),
        ),
        Err(_) => (None, None),
    };
    let settlement = match waited {
        Ok(outcome) if outcome.succeeded && !cancel.is_cancelled() => {
            Settlement::plain(node, NodeStatus::Done, None)
        }
        Ok(_) if cancel.is_cancelled() => Settlement {
            // How it stopped, on the settlement itself: the surfaces say it as
            // it happens, and this is what a reader of the settled node sees
            // afterwards. Absent where the cancellation arrived after the
            // dispatch had already ended, which asked nothing of anybody.
            detail: asked_at.map(|_| stopped_how(killed, grace)),
            ..Settlement::plain(node, NodeStatus::Cancelled, None)
        },
        Ok(outcome) => failed_task(node, &outcome, session.as_ref(), &death),
        Err(error) => Settlement {
            detail: Some(error.to_string()),
            ..failed(node, INFRASTRUCTURE_FAILURE)
        },
    };
    Drained {
        settlement,
        reached: if spoke {
            Reached::Speech
        } else {
            Reached::Silence
        },
        session,
        branch,
        conflict,
    }
}

/// Ask every turn this dispatch has named to stop, and say what each answered.
///
/// None of the three answers is a failure. A member on a harness with no
/// out-of-band control, a turn that was already over, and a redirection the
/// sibling would not take are all *facts* about the lever, and the deadline
/// applies either way — so each is recorded and the cancellation carries on.
fn interrupt_turns(
    tx: &Sender<Message>,
    node: &str,
    addresses: &[TurnAddress],
    grace: Duration,
) -> String {
    if addresses.is_empty() {
        return format!(
            "nothing of this dispatch has named a turn to interrupt, so there was nothing to \
             ask; the only bound on what it may still run is the deadline — it is killed in {}s \
             if it has not exited by then",
            grace.as_secs()
        );
    }
    let mut answers = Vec::new();
    for address in addresses {
        let interrupt = agentgraph::interrupt(address, CANCEL_INPUT);
        // Whatever it answered, the sibling published an envelope saying the
        // lever was pulled and what came of it. It belongs in the merged store
        // like any other, stamped with the node it is about — which its producer
        // could not know.
        for mut event in interrupt.events {
            if event.labels.node.is_none() {
                event.labels.node = Some(node.to_string());
            }
            let _ = tx.send(Message::Event(Box::new(event)));
        }
        answers.push(format!(
            "{}: {}",
            address.member(),
            answered(&interrupt.outcome)
        ));
    }
    format!(
        "interrupted the {} running turn(s) this dispatch had named, each asked to stop, commit, \
         and end — {}. That is not a budget of turns it may still run: nothing bounds how many \
         it starts, and the only bound there is is the deadline — the dispatch is killed in {}s \
         if it has not exited by then",
        addresses.len(),
        answers.join("; "),
        grace.as_secs()
    )
}

/// What one interrupt answered, as a planner reads it.
fn answered(outcome: &Interrupted) -> String {
    match outcome {
        Interrupted::Delivered => "the running turn took the redirection".to_string(),
        Interrupted::NoTurn(reason) => format!("no turn to redirect ({reason})"),
        Interrupted::Failed(reason) => format!("the lever failed ({reason})"),
    }
}

/// How a cancelled dispatch ended, on its own settlement.
fn stopped_how(killed: bool, grace: Duration) -> String {
    if killed {
        format!(
            "the dispatch was asked to stop and had not exited {}s later, so it was killed",
            grace.as_secs()
        )
    } else {
        "the dispatch stopped after its turn was asked to commit and end".to_string()
    }
}

/// Tell the run's single writer about one transition of a cancellation.
fn report(tx: &Sender<Message>, node: &str, phase: CancelPhase, detail: String) {
    let _ = tx.send(Message::Cancelling(Box::new(Cancelling {
        node: node.to_string(),
        phase,
        detail,
    })));
}

/// The surface one transition of a cancellation is raised as.
///
/// Non-blocking: the planner asked for this, so holding its dependents back to
/// report it would pause a run over a decision already made. It is raised
/// against the node, so it reaches whoever is reading that workstream.
fn cancelling_surface(step: &Cancelling) -> Surface {
    Surface {
        domain: None,
        id: 0,
        kind: step.phase.kind().into(),
        message: format!("{}: {}", step.phase.kind(), bounded(&step.detail)),
        source: crate::channel::source::RECONCILER.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(step.node.clone()),
        correlation: None,
        declined_ruling: None,
    }
}

/// The word a dispatch that ended for a reason that is not the agent's verdict
/// on its task settles under.
///
/// The line a reader will get wrong is against [`INFRASTRUCTURE_FAILURE`], which
/// is the dispatch layer refusing **before any work began** and is why [`attempt`]
/// retries that one: it carries no work to lose. This is the opposite — the
/// dispatch started and the agent worked — and it is not retried.
///
/// Not `dispatch-failed`, which [`crate::lifecycle::Undrafted::ending`] already
/// publishes for a drafting dispatch; the collision is caught by
/// [`tests::the_words_this_crate_publishes_are_one_vocabulary`] rather than
/// assumed away.
pub const DISPATCH_DIED: &str = "dispatch-died";

/// The same death, where what killed the dispatch was the **provider**.
///
/// A narrowing of [`DISPATCH_DIED`] rather than a second word for it, and the
/// narrowing is what a reader acts on: a node whose provider went is a node with
/// nothing wrong with its work, and the word it settled under used to send the
/// reader looking for what the work got wrong. The journal already said so — the
/// producer's own liveness rule is `provider-failure` — and this is that fact
/// reaching the settlement, the results, and the views instead of stopping at the
/// event.
///
/// A node that failed its own task still settles [`TASK_FAILED`], and a dispatch
/// that died to anything else — a heartbeat, a stall, a signal — still settles
/// [`DISPATCH_DIED`]. This word names provider deaths and nothing else.
pub const PROVIDER_FAILED: &str = "provider-failed";

/// A node whose declaration no dispatch could be composed from.
pub const INVALID_NODE: &str = "invalid-node";

/// A node whose work its base branch already carries — or that wrote none.
///
/// Deliberately the same word `crate::vcs::outcome_of` gives a publication with
/// nothing to publish: the two are one fact about the node, and a second spelling
/// would be a distinction no reader could act on. It is one of the two words this
/// crate publishes twice — [`INFRASTRUCTURE_FAILURE`] is the other — and
/// [`tests::the_words_this_crate_publishes_are_one_vocabulary`] names both as
/// such rather than letting the next sharing in unnoticed.
pub const NO_CHANGES: &str = "no-changes";

/// A lifecycle node whose dispatch left its branch level with its base, having
/// committed nothing to it, with no declaration that it expected to.
///
/// The situation [`NO_CHANGES`] does **not** cover, and the one it used to hide.
/// That word has two readings and both are successes: a node that declared it
/// expects no diff, and a publication whose base already carried the branch. A
/// worker that was asked for a change and produced none is neither, and settling
/// it `done` under the same word made the modelling error invisible in every
/// view — the only thing between a plan that omitted the declaration and an
/// empty change request was somebody noticing. So it fails, naming the empty
/// branch, and a manager decides: a retry carrying `expects_no_diff` accepts it
/// as the deterministic success that word is documented for, and an amended task
/// sends it back to produce a diff. Settled by `crate::lifecycle` from
/// [`crate::vcs::level_with_base`], before any drafting or publication is spent.
pub const EMPTY_BRANCH: &str = "empty-branch";

/// A lifecycle node declared `publish: "preserve"` whose branch was put on its
/// identity's origin rather than published.
///
/// Settled `done`: keeping the branch is the whole of what the plan asked of
/// the node. Its settlement names the branch, the commit it stands at and what
/// the push found to do, because a kept branch is only worth anything to a
/// reader who can find it — and it records no landing, because nothing landed
/// and nothing in the run ever will.
pub const PRESERVED: &str = "preserved";

/// The dispatch layer refused **before any work began**.
///
/// The word [`DISPATCH_DIED`] is deliberately not: see the reasoning there.
///
/// Also the word a lifecycle node settles under when its publishing push was
/// refused by the merge path for a tool or a credential **this host** is
/// missing — `crate::vcs::Failure::HOST` is this constant, on purpose. The two
/// are one fact a reader acts on the same way: the host and never the work is
/// what stands in the way, so the fix is on the host and the node is asked again
/// only once that is done. Retried differently, though: a refused launch carries
/// no work to lose and [`attempt`] re-asks it, while a refused push has a branch
/// to keep and is settled once, carrying that branch and its head, rather than
/// re-dispatched onto a refusal no edit clears. The other word two vocabularies
/// share is [`NO_CHANGES`], and the gate there names both.
pub const INFRASTRUCTURE_FAILURE: &str = "infrastructure-failure";

/// The dispatch budget was spent without the agent producing anything.
pub const NO_AGENT_PROGRESS: &str = "no-agent-progress";

/// The agent's own verdict on its task was that it failed.
pub const TASK_FAILED: &str = "task-failed";

/// The same, over a session that had already opened a change request.
pub const TASK_FAILED_CHANGE_OPEN: &str = "task-failed-change-open";

// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] there is no source to
// derive these from and no gate to reconcile them against. The classification vocabulary
// belongs to `oneharness`, which is deliberately **not** a dependency of this crate —
// AGENTS.md fixes the direction at `onepipeline → {oneagentgraph, onevcs}` — so a typed
// source would mean taking one on for two punctuation marks. And there is no vocabulary
// here to go stale: no word of the producer's is compared against anything, every
// classification is carried exactly as it was spelled, and what these two hold is three
// English words for "the machinery" and the two delimiters prose sets a token apart with.
// A producer that changed either leaves the detail unclassified, which settles the node
// `task-failed` — the outcome it settled under before this existed — rather than reporting
// something untrue.
/// The words this crate takes as a detail talking about the **machinery** rather
/// than about the task.
///
/// The guard on the lift below, which needs one: a delimited token is no evidence
/// on its own, and reading `the gate failed (clippy)` as a dispatch that died
/// would report a node whose *work* is wrong as a node whose harness broke.
const MACHINERY: [&str; 3] = ["harness", "provider", "spawn"];

/// The delimiters the machinery sets a classification apart from its prose with:
/// `harness failed (rate_limit)`, and `codex [spawn-error]` for a chain naming
/// every candidate it stepped past.
///
/// The **shape**, not a vocabulary — what the token says is carried as the
/// producer spelled it, so a classification that layer adds arrives here without
/// this crate learning it.
const CLASSIFIED_IN: [(char, char); 2] = [('(', ')'), ('[', ']')];
// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]

/// What a producer said killed one of its members, off the `member-died`
/// envelope it published while the dispatch was running.
///
/// The **stated** classification, as against the one [`dispatch_death_cause`]
/// reads out of a sentence: this is the producer saying which of its members
/// died and why, and that one is this crate reading standard error for want of
/// anything better. The reading stays as the degrade path for a producer that
/// publishes no such event.
struct MemberDeath {
    // llmlint: ignore[invalid_states_unrepresentable] a cause is the plain string every
    // classification in this crate is, for the reason `NodeResult::cause` records: the
    // word is the harness's and that vocabulary grows there, so what this crate does is
    // check the value for what it does with it — `is_a_classification`, on both edges it
    // crosses — and carry it. This is one of those edges, and the value it holds is the
    // one `Settlement::cause` and the journal payload carry unchanged.
    /// What killed the member, as its producer classified it: `oneagentgraph`'s
    /// own `Cause`, carried as the word it was spelled with.
    cause: String,
    /// Whether the liveness rule that fired was the **provider** one.
    ///
    /// A decision taken at the boundary rather than the rule carried through it:
    /// the only question anything here asks of that field is whether it is
    /// `oneagentgraph`'s own `Rule::ProviderFailure`, and a rule this build does
    /// not know is simply not that one. So nothing downstream holds another
    /// producer's unbounded string, and a rule renamed there is a compile error
    /// here rather than a word that silently stops matching.
    from_provider: bool,
    /// What the cause said, in the producer's words, bounded and on one line.
    ///
    /// Carried for the one death that is raised to a supervisor — see
    /// [`stopped_a_chain`](Self::stopped_a_chain) — because for that death the
    /// detail is the whole of the evidence: the cause names nothing.
    detail: String,
    /// Every candidate an exhausted chain attempted, in attempt order, each with
    /// its own identity, failure kind and detail — what the producer carries on
    /// a `fallback_chain_exhausted` death and on no other, so empty for every
    /// other death.
    attempted: Vec<AttemptedCandidate>,
}

/// One candidate an exhausted fallback chain attempted, as the producer's
/// `member-died` carries it (`oneagentgraph::event::AttemptedCandidate`):
/// the identity that selects it again, oneharness's own failure kind for it —
/// `None` where oneharness could not classify one — and what it said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttemptedCandidate {
    pub identity: String,
    pub failure_kind: Option<String>,
    pub detail: String,
}

/// One entry of a `member-died`'s `candidates`, as its shape is checked where it
/// crosses into this crate: an identity and a detail that are text, and a kind
/// that is text or null. Deliberately not the producer's own
/// `AttemptedCandidate`, which is `deny_unknown_fields`, for the reason
/// [`MemberDeath::of`] reads the death by field: a field a newer producer adds
/// must not make every candidate unreadable.
#[derive(Deserialize)]
struct CandidateWire {
    identity: String,
    failure_kind: Option<String>,
    #[serde(default)]
    detail: String,
}

impl AttemptedCandidate {
    /// The candidates an exhausted chain's `payload` carries, in order, each
    /// bounded to one line — read only for that cause, the one the producer
    /// carries them on.
    ///
    /// An entry that is not a candidate's shape, or names no identity, is kept
    /// in its place and named as that — the refusal as its detail — rather than
    /// dropped or read as blank, so the finding says a candidate went unread
    /// instead of misreporting how many the chain attempted; and a death of that
    /// cause carrying no list at all is named the same way, as one unread entry.
    /// A kind that is not a classification reads as none: it is another
    /// process's word, and none is rendered `unclassified`.
    // llmlint: ignore[changed_behavior_has_e2e] the unread arms are not reachable from any
    // producer in this tree: `oneagentgraph` writes each candidate through its own typed
    // `AttemptedCandidate`, exactly when the cause is this one, and the fake producer does
    // the same, so a malformed entry or a missing list is a stream something else wrote.
    // Reaching it end to end would mean hand-writing that envelope, which proves the
    // fixture. This module's unit test drives every shape past the real reading, and
    // `boundary::an_exhausted_fallback_chain_raises_a_finding_carrying_every_candidate_it_attempted`
    // is the journey for the arm a producer does reach.
    fn all_of(payload: &serde_json::Map<String, Value>) -> Vec<Self> {
        let line = |text: &str| bounded(&crate::views::one_line(text));
        let unread = |why: &str| Self {
            identity: UNREAD_CANDIDATE.to_owned(),
            failure_kind: None,
            detail: line(why),
        };
        let Some(Value::Array(candidates)) = payload.get("candidates") else {
            return vec![unread(match payload.get("candidates") {
                None => "the death carried no candidates",
                Some(_) => "the death's candidates are not a list",
            })];
        };
        if candidates.is_empty() {
            return vec![unread("the death carried no candidates")];
        }
        candidates
            .iter()
            .map(
                |candidate| match serde_json::from_value::<CandidateWire>(candidate.clone()) {
                    Ok(wire) if !wire.identity.trim().is_empty() => Self {
                        identity: line(&wire.identity),
                        failure_kind: wire.failure_kind.filter(|kind| is_a_classification(kind)),
                        detail: line(&wire.detail),
                    },
                    Ok(_) => unread("the candidate names no identity"),
                    Err(failure) => unread(&format!("the candidate did not read: {failure}")),
                },
            )
            .collect()
    }
}

const UNREAD_CANDIDATE: &str = "(unreadable candidate)";

/// The candidates an exhausted chain attempted, as one line: each identity with
/// its failure kind in brackets — `unclassified` where oneharness named none —
/// and its own detail, in attempt order.
pub(crate) fn attempted_line(attempted: &[AttemptedCandidate]) -> String {
    attempted
        .iter()
        .map(|candidate| {
            let kind = candidate
                .failure_kind
                .as_deref()
                .unwrap_or(oneagentgraph::event::Cause::Unclassified.as_str());
            if candidate.detail.is_empty() {
                format!("{} [{kind}]", candidate.identity)
            } else {
                format!("{} [{kind}]: {}", candidate.identity, candidate.detail)
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

impl MemberDeath {
    /// What a relayed envelope says killed a member, or `None` for an envelope
    /// that is not one saying so.
    ///
    /// The kind is the sibling's own spelling rather than a literal, so a rename
    /// there is a compile error here. The payload is **not** deserialized through
    /// that library's `MemberDied`, and deliberately: the producer is a program
    /// resolved on the `PATH` at dispatch time, so it may be a newer release than
    /// the one this build links, and that type is `deny_unknown_fields` — a field
    /// added there would turn every death it publishes into an unreadable payload
    /// and settle the node `task-failed` again, which is what this exists to
    /// stop. So the one value a settlement carries is read off the payload and
    /// bounded by the check every other classification crosses.
    // llmlint: ignore[changed_behavior_has_e2e] the two arms that answer `None` for an
    // envelope that *is* a death are not reachable from any producer in this tree: this
    // crate and `onevcs` publish no `member-died` at all, and `oneagentgraph` writes its
    // `cause` through a closed enum, so a payload carrying a sentence, a control
    // character, or no cause at all is a stream something else wrote. Reaching either end
    // to end would mean hand-writing that envelope, which would prove the fixture, and
    // dropping them would put another process's JSON on a rendered line unchecked. Held
    // by this module's unit test, which drives every shape past the real reading. The
    // arms a producer *does* reach are journeys:
    // `boundary::a_published_death_decides_the_settlement_ahead_of_the_sentence_the_dispatch_exits_on`
    // for a death that is read, and every `.died` journey for a producer that publishes
    // none.
    fn of(envelope: &Envelope) -> Option<Self> {
        if envelope.source != crate::event::Source::Agentgraph
            || envelope.kind.0 != oneagentgraph::event::EventKind::MemberDied.as_str()
        {
            return None;
        }
        let cause = envelope.payload.get("cause")?.as_str()?;
        is_a_classification(cause).then(|| Self {
            cause: cause.to_owned(),
            from_provider: envelope.payload.get("rule").and_then(Value::as_str)
                == Some(oneagentgraph::member::Rule::ProviderFailure.as_str()),
            detail: envelope
                .payload
                .get("detail")
                .and_then(Value::as_str)
                .map(|detail| bounded(&crate::views::one_line(detail)))
                .unwrap_or_default(),
            attempted: if cause == oneagentgraph::event::Cause::FallbackChainExhausted.as_str() {
                AttemptedCandidate::all_of(&envelope.payload)
            } else {
                Vec::new()
            },
        })
    }

    /// Whether this death is the provider rule firing where an identity chain
    /// **stopped**: on a cause the producer could not classify, or on the chain
    /// running out of candidates.
    ///
    /// A candidate that refuses to run is stepped past, and the producer says so
    /// on a `fallback-advanced`. A candidate that ran and produced no usable
    /// result is not: the chain stops there, the identities behind it are never
    /// tried, and the only record is this death — `unclassified`. A chain that
    /// stepped past every candidate it named reached none of them, and the
    /// producer says so as `fallback_chain_exhausted`, carrying each attempted
    /// candidate's own failure. Either is a decision a supervisor should see, so
    /// it is raised as a finding rather than only relayed.
    ///
    /// Read through the linked producer's own `Cause`, so a variant renamed
    /// there is a compile error here rather than a word that silently stops
    /// matching; a word this build's `Cause` does not know stopped no chain it
    /// can name.
    fn stopped_a_chain(&self) -> bool {
        use oneagentgraph::event::Cause;
        self.from_provider
            && matches!(
                serde_json::from_value::<Cause>(Value::from(self.cause.as_str())),
                Ok(Cause::Unclassified | Cause::FallbackChainExhausted)
            )
    }
}

/// What one producer's stream has said about the identity chains its members
/// ran on, kept for the death that stops one.
///
/// A chain is one member's, on one **side** of one turn: the candidates a
/// `fallback-advanced` said it stepped past, each with its reason, and the
/// identity the `oneharness-session` said then served the turn. Both are read
/// through the producer's own declared payloads, as [`crate::projection`] folds
/// them, and paired the way that fold pairs them — by member, and by the side
/// and the turn each record stamps. A two-party member runs one chain per side
/// per turn, and the two sides prefer different identities: an agent side that
/// fell through to one candidate and a judge side that fell through to another
/// at the same turn are two chains, and a finding that named the wrong side's
/// candidate would send a reader to fix the chain that was not the problem. A
/// single-sided member stamps neither side nor turn on a `fallback-advanced` and
/// publishes no invocation, which pairs its records under the same absent key.
/// The producer's stream is part of the member's key: a restarted observer is a
/// new graph run on a new stream, and its members' chains owe nothing to the
/// ones the graph before it ran.
#[derive(Debug, Default)]
pub(crate) struct ChainRecords {
    chains: BTreeMap<(String, String), MemberChains>,
}

/// One member's chains on one stream, and which of them the stream last said
/// something about.
///
/// A death names neither a side nor a turn, so the chain it stopped is the one
/// the member was last on: the producer publishes a side's advances and then
/// the invocation that ran that side, and the invocation that ran and produced
/// no usable result is the last one it published before the member died.
#[derive(Debug, Default)]
struct MemberChains {
    by_side_and_turn: BTreeMap<Side, Chain>,
    latest: Option<Side>,
}

/// One side of one turn, as the producer stamps both: the side's own spelling
/// where a record carries one, and the turn within it.
type Side = (Option<String>, Option<u64>);

/// One chain, as far as the stream has said.
#[derive(Debug, Default, Clone)]
struct Chain {
    stepped_past: Vec<(String, String)>,
    served_by: Option<String>,
}

impl ChainRecords {
    /// Fold one relayed envelope in, where it says something about a chain.
    pub(crate) fn read(&mut self, envelope: &Envelope) {
        if envelope.source != crate::event::Source::Agentgraph {
            return;
        }
        let Some(member) = member_of(envelope).map(str::to_owned) else {
            return;
        };
        let member = (envelope.stream.clone(), member);
        let kind = &envelope.kind.0;
        if kind == oneagentgraph::event::EventKind::FallbackAdvanced.as_str() {
            if let Ok(advanced) = serde_json::from_value::<oneagentgraph::event::FallbackAdvanced>(
                Value::Object(envelope.payload.clone()),
            ) {
                self.chain_of(member, (advanced.role.map(side_of), advanced.turn))
                    .stepped_past
                    .push((
                        bounded(&crate::views::one_line(&advanced.identity)),
                        bounded(&crate::views::one_line(&advanced.reason)),
                    ));
            }
        } else if kind == oneagentgraph::event::EventKind::OneharnessSession.as_str() {
            if let Ok(session) = serde_json::from_value::<oneagentgraph::event::OneharnessSession>(
                Value::Object(envelope.payload.clone()),
            ) {
                self.chain_of(member, (Some(side_of(session.role)), Some(session.turn)))
                    .served_by = Some(bounded(&crate::views::one_line(&session.identity)));
            }
        }
    }

    fn chain_of(&mut self, member: (String, String), side: Side) -> &mut Chain {
        let chains = self.chains.entry(member).or_default();
        chains.latest = Some(side.clone());
        chains.by_side_and_turn.entry(side).or_default()
    }

    /// The chain this envelope says stopped, or `None` for an envelope that is
    /// not that death.
    ///
    /// `node` is the dispatch's node where the stream is a node's, and `None`
    /// for the run's observer, whose members belong to none.
    pub(crate) fn stopped_by(
        &self,
        envelope: &Envelope,
        node: Option<&str>,
    ) -> Option<ChainStopped> {
        let death = MemberDeath::of(envelope)?;
        if !death.stopped_a_chain() {
            return None;
        }
        let member = member_of(envelope)?.to_owned();
        let (side, chain) = self
            .chains
            .get(&(envelope.stream.clone(), member.clone()))
            .and_then(|chains| {
                let latest = chains.latest.clone()?;
                let chain = chains.by_side_and_turn.get(&latest)?.clone();
                Some((latest.0, chain))
            })
            .unwrap_or_default();
        Some(ChainStopped {
            node: node.map(str::to_owned),
            side,
            candidate: chain.served_by,
            stepped_past: chain.stepped_past,
            detail: death.detail,
            attempted: death.attempted,
            member,
        })
    }
}

/// The word a side is written as, which is the producer's own spelling of its
/// `Role` on the wire and the one every view renders.
fn side_of(role: oneagentgraph::event::Role) -> String {
    serde_json::to_value(role)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// An identity chain that stopped at a candidate which ran and produced no
/// usable result, as far as the producer's own stream says.
///
/// Handed over rather than raised where it is read, for [`UndraftedBody`]'s
/// reason: the reader is a relay thread, and the run's single writer is where a
/// surface is queued and journalled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChainStopped {
    /// The node whose dispatch the chain belonged to; `None` for the observer.
    pub node: Option<String>,
    /// The member whose chain it was, as the producer labelled it.
    pub member: String,
    /// Which side of the member the chain was, where the member has sides.
    pub side: Option<String>,
    /// The identity the stream last said served this side's turn — the one the
    /// chain stopped at — where the stream named one.
    pub candidate: Option<String>,
    /// The candidates the chain stepped past before it, each with its reason.
    pub stepped_past: Vec<(String, String)>,
    /// What the death said, which is the whole of the evidence.
    pub detail: String,
    /// Every candidate the chain attempted, where it was exhausted rather than
    /// stopped at one; empty otherwise.
    pub attempted: Vec<AttemptedCandidate>,
}

/// The finding a stopped chain raises on the planner channel.
///
/// **Non-blocking**, and it fails nothing: where the chain was a node's, the node
/// settles on the death exactly as it always has, and where it was the
/// observer's, no node is involved at all. What it puts in front of a supervisor
/// is the decision the classifier could not make — whether the candidate it
/// stopped at is one to keep in the chain — with the three things the stream
/// could say about it: which candidate, what it stepped past to get there, and
/// what the candidate said.
pub(crate) fn chain_stopped_finding(stopped: &ChainStopped) -> Surface {
    let whose = match &stopped.node {
        Some(node) => format!("node '{node}'"),
        None => "the run's observer graph".to_owned(),
    };
    // The side first, where there is one: the two sides of a member prefer
    // different identities, and which chain to fix is the first thing a reader
    // gets wrong.
    let member = match &stopped.side {
        Some(side) => format!("member '{}', {side} side", stopped.member),
        None => format!("member '{}'", stopped.member),
    };
    let candidate = match &stopped.candidate {
        Some(identity) => format!("stopped at {identity}"),
        None => "stopped at a candidate the stream did not name".to_owned(),
    };
    let stepped_past = if stopped.stepped_past.is_empty() {
        "none".to_owned()
    } else {
        stopped
            .stepped_past
            .iter()
            .map(|(identity, reason)| format!("{identity} [{reason}]"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let detail = if stopped.detail.is_empty() {
        "the death carried no detail".to_owned()
    } else {
        stopped.detail.clone()
    };
    // An exhausted chain stopped at no one candidate: every one it named was
    // attempted and none ran, and the producer carries each one's own failure,
    // which is the whole of what a reader restoring one of them acts on.
    let message = if stopped.attempted.is_empty() {
        format!(
            "{whose} ({member}): its identity chain {candidate}, which ran and produced \
             no usable result. The provider failure could not be classified, so the chain \
             did not move on and no identity behind that candidate was tried.\n\
             stepped past: {stepped_past}\n\
             detail: {detail}\n\
             Nothing was failed on this: a node settles on its dispatch as it always would, \
             and the observer is restarted as it always is. It is the decision the \
             classifier could not make, for you to rule on — whether that candidate is one \
             to keep in the chain."
        )
    } else {
        let attempted = stopped
            .attempted
            .iter()
            .map(|candidate| format!("- {}", attempted_line(std::slice::from_ref(candidate))))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{whose} ({member}): its identity chain was exhausted — every candidate it \
             named was attempted and none ran, so no identity was left to try.\n\
             attempted, in order:\n{attempted}\n\
             detail: {detail}\n\
             Nothing was failed on this: a node settles on its dispatch as it always would, \
             and the observer is restarted as it always is. It is the decision the chain \
             could not make, for you to rule on — which of those candidates to restore."
        )
    };
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: bounded(&message),
        source: crate::channel::source::PROPOSAL.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: stopped.node.clone(),
        correlation: None,
        declined_ruling: None,
    }
}

/// What a producer published about the turns one dispatch ran, as far as this
/// dispatch's own stream carries it.
///
/// The **record** a death is reconciled against. `oneagentgraph` closes a turn
/// only on a harness record it could settle on — a run that reported `ok` and
/// exited `0` — and the close carries what that one turn consumed, so a turn that
/// is open *and* closed on this stream is a turn whose own record said the work
/// finished and the provider was spent on.
///
/// Keyed by the member as well as the turn, because a graph runs several and a
/// turn number is only unique within one. A producer that stamps no member is one
/// member's stream as far as anything here can tell, and keys under the same
/// empty name on both sides — which is what keeps a single-sided producer's turn
/// record readable rather than silently unmatchable.
#[derive(Debug, Default)]
struct TurnRecords {
    /// The turn each member last **started**, kept whether or not it went on to
    /// close: a completion is recorded beside this rather than taken out of it,
    /// because the two together are the question — the turn a member was last on,
    /// and whether that same turn closed billed.
    last_started: BTreeMap<String, u64>,
    /// The members and turns whose close carried a **non-zero**
    /// [`USAGE_FIGURES`] figure, which is the whole of what "billed" means here:
    /// a close carrying no usage, or a usage whose every figure is nought, is
    /// not in this set.
    with_billed_usage: BTreeSet<(String, u64)>,
}

// llmlint: ignore-block[changed_behavior_has_e2e] the half a producer reaches *is* a
// journey: a close with no start leaves a member with no turn recorded, so the death stands,
// which is what `lifecycle::a_dispatch_whose_member_died_is_settled_from_the_classification_its_producer_published`
// and `boundary::a_published_death_decides_the_settlement_ahead_of_the_sentence_the_dispatch_exits_on`
// settle `provider-failed` over. The rest are the trust boundary — a turn number that is
// not a number, a member label that is not a member name, a usage carrying no figure —
// and every one of them is a shape no producer in this tree writes: `oneagentgraph` emits
// both kinds through its own closed types. Reaching one end to end means hand-writing that
// envelope, which proves the fixture; dropping the guards would let another process's JSON
// suppress a real death. Held by this module's own test, which drives every shape past the
// real reading.
impl TurnRecords {
    /// Fold one relayed envelope in, where it says something about a turn.
    fn read(&mut self, envelope: &Envelope) {
        if envelope.source != crate::event::Source::Agentgraph {
            return;
        }
        let Some(turn) = envelope.payload.get("turn").and_then(Value::as_u64) else {
            return;
        };
        let Some(member) = member_of(envelope).map(str::to_owned) else {
            return;
        };
        let kind = &envelope.kind.0;
        if kind == oneagentgraph::event::EventKind::TurnStarted.as_str() {
            self.last_started.insert(member, turn);
        } else if kind == oneagentgraph::event::EventKind::TurnCompleted.as_str()
            && has_a_usage_figure(envelope.payload.get("usage"))
        {
            self.with_billed_usage.insert((member, turn));
        }
    }

    /// Whether the turn this member was last on is one its own record says
    /// completed, and reported usage for.
    ///
    /// The turn it was **last on**, because a death names none: a `member-died`
    /// says which member went and why, so the turn it is about is the one that
    /// member had reached. A member that started none has no record to reconcile
    /// against, and a death naming one stands.
    fn contradicts_a_death_of(&self, member: &str) -> bool {
        self.last_started
            .get(member)
            .is_some_and(|turn| self.with_billed_usage.contains(&(member.to_owned(), *turn)))
    }
} // llmlint: ignore-end[changed_behavior_has_e2e]

/// The key a relayed envelope's records pair under: the member it was stamped
/// with, [`UNSTAMPED_MEMBER`] for a producer that stamped none, and `None` for a
/// label this build cannot read as a member.
///
/// The third answer is a refusal rather than a default. The label is another
/// process's JSON and this key is what a turn record and a death are correlated
/// on, so folding an unreadable one onto the unstamped key would let a stranger's
/// record contradict a real member's death — `projection::member_label` keeps the
/// same three apart, for the same reason on the rendering side.
fn member_of(envelope: &Envelope) -> Option<&str> {
    match envelope.labels.member.as_deref() {
        None => Some(UNSTAMPED_MEMBER),
        // The same token check every other relayed string in this module crosses,
        // for the same reason: this is another process's JSON, and a member name
        // is a graph identifier — `worker`, `check-in` — so a paragraph or a
        // control character is not one, whatever it is. Bounded here because the
        // value becomes a map key held for the life of the dispatch.
        Some(member) => is_a_classification(member).then_some(member),
    }
}

/// The key a producer that stamped no member pairs its records under.
///
/// Deliberately a name no member can have — [`member_of`] refuses an empty
/// label — so a single-sided producer's records pair with each other and with
/// nothing else.
const UNSTAMPED_MEMBER: &str = "";

/// The figures on a turn's usage a non-zero one of which says the provider did
/// work for it.
///
/// Three of the five the sibling declares, and the two left out are the choice: a
/// prompt served from the provider's cache is what a turn is charged *less* for,
/// so a turn whose only non-zero figure is a cache read is not evidence the
/// provider ran one. The three here are independently optional on the wire — a
/// provider that counted tokens and reported no price still ran the turn — so any
/// of them settles it.
///
/// Field names rather than that library's `Usage`, for [`MemberDeath::of`]'s
/// reason: the producer is resolved on the `PATH`, so it may be a newer release
/// than this build links and that type is `deny_unknown_fields`. What keeps the
/// names true is
/// [`tests::the_usage_figures_this_crate_reads_are_the_ones_the_producer_writes`],
/// which asks the linked `Usage` what it serializes to and fails on a rename.
const USAGE_FIGURES: [&str; 3] = ["input_tokens", "output_tokens", "cost_usd"];

/// Whether a turn's usage carries a non-zero [`USAGE_FIGURES`] figure.
///
/// The literal question, because every stronger one would be a claim the wire
/// does not support: `cost_usd` is optional, so "was it charged" is unanswerable
/// for a provider that counts tokens and prices nothing, and "does it report
/// usage" would take a cache-only record — which is the one shape here that is
/// deliberately not evidence a turn ran.
fn has_a_usage_figure(usage: Option<&Value>) -> bool {
    let Some(usage) = usage else { return false };
    USAGE_FIGURES
        .into_iter()
        .filter_map(|figure| usage.get(figure))
        .any(|figure| figure.as_f64().is_some_and(|spent| spent > 0.0))
}

/// What the producer said killed a dispatch, once it has been reconciled against
/// the record of the turn it names.
///
/// Only the provider rule is reconciled — see divergence 49 in
/// [the divergence record](../../../docs/contract-divergences.md) — because only
/// it is a claim about a turn: a heartbeat, a stall and a signal are statements
/// about the member *after* whatever turn it completed, so a closed turn beside
/// one of those contradicts nothing.
enum Death {
    /// The producer published one, and the turn record does not contradict it.
    Published(MemberDeath),
    /// The producer published a `provider-failure` the record for that turn
    /// contradicts: the turn completed, reporting usage.
    Contradicted,
    /// The producer published none. The sentence the dispatch exited on is all
    /// there is, and [`dispatch_death_cause`] is the reading of it.
    Unstated,
}

/// The classification a dispatch death carries, lifted out of the failure's own
/// detail — or `None` where that detail is the agent's own verdict on its task.
///
/// The **last** delimited bare token in the detail, because a producer that
/// carries two puts the operation it was performing in front of the reason it
/// stopped, and a producer that names a candidate per identity ends on the one it
/// gave up at.
///
/// Read only where the detail names the machinery — see [`MACHINERY`] — because a
/// delimited token is no evidence of anything on its own.
///
/// The guard is where the reading stops, and it is a reading: a detail is the
/// whole of what this seam is given, so a detail written in the machinery's own
/// shape is the machinery as far as anything here can tell. Both sides of that
/// are driven end to end by `a_verdict_that_delimits_a_token_without_naming_the_/// machinery_stays_a_task_failure` and
/// `a_verdict_written_in_the_machinerys_own_shape_is_read_as_the_machinery`.
// llmlint: ignore[names_match_behavior] the name is the caller's question — `failed_task`
// asks what killed this dispatch and takes `None` for "the agent's own verdict" — and the
// answer is a reading of a sentence, because a sentence is all that arrives: nothing on
// this seam says whose stderr a detail came off. A name encoding the heuristic instead
// would put the mechanism in the caller's vocabulary and still not make it exact. Its cost
// is bounded by what the word does: `dispatch-died` carries the branch and the commit and
// is not re-dispatched, so the worst a misreading does is hand an operator finished work
// rather than ask for it again.
fn dispatch_death_cause(detail: &str) -> Option<String> {
    let lowered = detail.to_ascii_lowercase();
    if !MACHINERY.iter().any(|word| lowered.contains(word)) {
        return None;
    }
    CLASSIFIED_IN
        .into_iter()
        .filter_map(|(open, close)| delimited(detail, open, close))
        .max_by_key(|(at, _)| *at)
        .map(|(_, word)| word)
}

/// The most a classification can be and still be one.
///
/// A producer classifies in a token — `rate_limit`, `spawn-error` — and this value
/// is written onto a settlement, into a journal payload, and onto a rendered line.
/// Anything longer is prose that happened to be delimited, and carrying it would
/// put a paragraph where a reader looks for a word.
const CLASSIFICATION_LIMIT: usize = 64;

/// The last classification one pair of delimiters holds, and where it ended.
///
/// The position comes back with it so the caller can take whichever pair ended
/// last rather than whichever it looked at first.
fn delimited(detail: &str, open: char, close: char) -> Option<(usize, String)> {
    let mut found = None;
    let mut at = 0;
    let mut rest = detail;
    while let Some(start) = rest.find(open) {
        let after = &rest[start + open.len_utf8()..];
        let Some(end) = after.find(close) else { break };
        let inside = &after[..end];
        if is_a_classification(inside) {
            found = Some((at + start, inside.to_owned()));
        }
        at += start + open.len_utf8() + end + close.len_utf8();
        rest = &after[end + close.len_utf8()..];
    }
    found
}

/// Whether what a producer delimited is a classification this crate will carry.
///
/// The trust boundary. A dispatch's stderr is another process's output, read here
/// for one token and rendered wherever the node is; nothing about it is checked
/// before this. So it has to be a **token**: something, short, on one line, and
/// with no control character in it — which is also what keeps a parenthetical
/// clause a producer wrote in prose from being read as one. What it *says* is not
/// checked and must not be, because the words are the harness's and the set grows
/// there.
pub(crate) fn is_a_classification(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= CLASSIFICATION_LIMIT
        && !word.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// How a dispatch that did not succeed settles.
///
/// Three outcomes in one order, and the order is the point. A change request the
/// session opened wins outright — a reviewer is waiting on it whatever ended the
/// dispatch that left it, and `task-failed` over an open change sends a planner to
/// re-run work that is waiting to be read. Failing that, a death the producer
/// **stated** — or, for a producer that stated none, a detail that classifies
/// itself — settles [`DISPATCH_DIED`]; the branch is carried, never consulted, so
/// a dispatch that died holding finished work and one whose workspace disappeared
/// reach the same word.
///
/// The two sources of that classification are ranked and not merged, because one
/// of them is evidence and the other is a reading: a [`MemberDeath`] is the
/// producer saying which of its members died and why, on the stream this dispatch
/// published while it ran, and [`dispatch_death_cause`] is this crate reading a
/// sentence off standard error for want of anything better. So the stated one is
/// taken wherever there is one, and the reading remains for the producer that
/// says nothing.
///
/// A death the turn's own record **contradicts** takes neither. The record is
/// stronger than both — see [`Death`] — and the sentence a contradicted dispatch
/// exits on is the same producer saying the same thing less precisely, so
/// consulting it would put back exactly what the reconciliation took out. What
/// that node settles is the plain failure, carrying the commit its branch was
/// left at: nothing here can say the work passed its bar, and nobody should have
/// to dig through a journal to find out whether there is any.
///
/// Every unknown degrades to the plain failure this arm always produced.
fn failed_task(
    node: &str,
    outcome: &DispatchOutcome,
    session: Option<&onevcs::SessionToken>,
    death: &Death,
) -> Settlement {
    let detail = (!outcome.detail.is_empty()).then(|| outcome.detail.clone());
    if let Some(url) = session.and_then(crate::vcs::change_opened_in) {
        return Settlement {
            detail,
            change_url: Some(url),
            ..failed(node, TASK_FAILED_CHANGE_OPEN)
        };
    }
    let head = || session.and_then(crate::vcs::branch_head_in);
    let (cause, word) = match death {
        Death::Contradicted => {
            return Settlement {
                detail,
                head: head(),
                ..failed(node, TASK_FAILED)
            }
        }
        Death::Published(published) => (
            Some(published.cause.clone()),
            if published.from_provider {
                PROVIDER_FAILED
            } else {
                DISPATCH_DIED
            },
        ),
        Death::Unstated => (dispatch_death_cause(&outcome.detail), DISPATCH_DIED),
    };
    // An exhausted chain's cause names the chain, and each candidate's own
    // failure is what says why: carried beside the dispatch's own detail rather
    // than left in the journal, so the settlement a view renders names them.
    let detail = match death {
        Death::Published(published) if !published.attempted.is_empty() => {
            let attempted = format!("attempted: {}", attempted_line(&published.attempted));
            Some(match detail {
                Some(detail) => format!("{detail}; {attempted}"),
                None => attempted,
            })
        }
        _ => detail,
    };
    let Some(cause) = cause else {
        return Settlement {
            detail,
            ..failed(node, TASK_FAILED)
        };
    };
    Settlement {
        detail,
        cause: Some(cause),
        head: head(),
        ..failed(node, word)
    }
}

/// [`cancel_grace_seconds`], as a duration: what a claim states, and a takeover waits out.
pub(crate) fn cancel_grace() -> Duration {
    Duration::from_secs(cancel_grace_seconds())
}

/// How long a cancelled dispatch has to stop itself before it is torn down.
///
/// An unusable value falls back to the default rather than disabling the
/// deadline it configures — or, worse, making it zero, which would turn every
/// cooperative cancel into an immediate kill.
fn cancel_grace_seconds() -> u64 {
    std::env::var(CANCEL_GRACE_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or_else(|| crate::timescale::scaled_secs(DEFAULT_CANCEL_GRACE_SECONDS))
}

/// How many times a dispatch that produced nothing is re-asked.
///
/// A [`NonZeroU32`] for the reason [`publication_attempts`] gives, and the parse
/// *is* the `> 0` filter this used to apply afterwards.
/// [`DEFAULT_BOUNDARY_ATTEMPTS`] stays the published `u32` it has always been, so
/// the conversion happens here and once.
fn boundary_attempts() -> NonZeroU32 {
    std::env::var(BOUNDARY_ATTEMPTS_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .or_else(|| NonZeroU32::new(DEFAULT_BOUNDARY_ATTEMPTS))
        .unwrap_or(NonZeroU32::MIN)
}

/// How many times a lifecycle node whose publication keeps failing is dispatched.
///
/// An unusable value falls back to the default rather than disabling the loop it
/// configures — and `0` most of all, which read literally would settle a node
/// having never dispatched it. That is what the [`NonZeroU32`] parse is: the
/// trust boundary this value crosses, so nothing downstream carries a budget it
/// has to re-check.
pub(crate) fn publication_attempts() -> NonZeroU32 {
    std::env::var(PUBLICATION_ATTEMPTS_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_PUBLICATION_ATTEMPTS)
}

/// How many times the merge path behind a push that reached the remote is read.
///
/// A [`NonZeroU32`] for the reason [`publication_attempts`] gives, and the parse
/// *is* the `> 0` filter: a zero here would settle a node on a read nobody made.
pub(crate) fn merge_path_reads() -> NonZeroU32 {
    std::env::var(MERGE_PATH_READS_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_MERGE_PATH_READS)
}

/// The first backoff between those reads. It doubles, to [`BOUNDARY_BACKOFF_CEILING`].
///
/// Bounded at both ends, because this is a value a *run* waits out. A value meant
/// as milliseconds would hold a node open for as long as the number says while a
/// host that answered in a second sat there answering, so it is held to the
/// ceiling on the way in as well as on the way up — the same one every backoff in
/// this crate doubles to, so nothing here waits longer than anything else does.
/// And a stray zero is not a shorter wait but no wait at all: a run that read a
/// host that had gone dark as fast as the process could ask it, so the
/// [`NonZeroU64`] parse falls it back to the default for the reason
/// [`merge_path_reads`] gives about its own zero.
pub(crate) fn merge_path_backoff() -> Duration {
    Duration::from_secs(
        std::env::var(MERGE_PATH_BACKOFF_ENV)
            .ok()
            .and_then(|value| value.parse::<NonZeroU64>().ok())
            .map_or(DEFAULT_MERGE_PATH_BACKOFF_SECONDS, NonZeroU64::get),
    )
    // llmlint: ignore[changed_behavior_has_e2e] the ceiling's only effect is to make a
    // wait *shorter*, so observing it end to end means a journey that waits two minutes
    // per read to prove it did not wait longer — minutes of the offline tier to watch a
    // clock. The fallback half, which is what an operator actually mistypes, is driven by
    // `an_unusable_read_budget_falls_back_rather_than_disabling_the_recovery`; the clamp is
    // held by the unit test below.
    .min(BOUNDARY_BACKOFF_CEILING)
}

/// The next backoff after one, doubled to the ceiling every wait here shares.
pub(crate) fn doubled(backoff: Duration) -> Duration {
    // llmlint: ignore[changed_behavior_has_e2e] the same ceiling as the one on the way in,
    // and the same reason there is no journey: its only effect is to make a wait *shorter*,
    // so a journey observing it is a journey that waits two minutes per read to prove it
    // did not wait longer. What a user can reach — the reads themselves, and the settlement
    // a spent budget writes — is driven end to end in `tests/e2e/lifecycle.rs`; the arithmetic
    // is held by `the_wait_between_merge_path_reads_grows_to_the_ceiling_and_stops_there`.
    (backoff * 2).min(BOUNDARY_BACKOFF_CEILING)
}

fn boundary_backoff_seconds() -> u64 {
    std::env::var(BOUNDARY_BACKOFF_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_BOUNDARY_BACKOFF_SECONDS)
}

fn failed(node: &str, outcome: &str) -> Settlement {
    Settlement::plain(node, NodeStatus::Failed, Some(outcome))
}

/// A reason bounded to what an envelope payload may carry.
pub(crate) fn bounded(reason: &str) -> String {
    reason
        .chars()
        .take(crate::event::MAX_PAYLOAD_TEXT_BYTES / 4)
        .collect()
}

/// The labels a dispatch is stamped with. The reserved keys, and nothing else.
pub(crate) fn dispatch_labels(
    run: &str,
    node: &str,
    step: Option<&str>,
    persona: Option<&str>,
) -> Labels {
    Labels {
        run_id: Some(run.to_string()),
        // Never stamped: execution is continuous, so there is no round to name.
        round: None,
        node: Some(node.to_string()),
        step: step.map(str::to_string),
        member: None,
        persona: persona.map(str::to_string),
        extra: serde_json::Map::new(),
    }
}

/// The node-scope agent graph a dispatch runs under.
pub(crate) fn node_graph(
    override_ref: Option<&oneagentgraph::config::ConfigRef>,
    default_graph: &str,
) -> oneagentgraph::config::ConfigRef {
    override_ref
        .cloned()
        .unwrap_or_else(|| oneagentgraph::config::ConfigRef(default_graph.to_string()))
}

pub(crate) fn configured_node_graph() -> String {
    std::env::var(NODE_GRAPH_ENV)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_NODE_GRAPH.to_string())
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What [`NODE_VALIDATOR_ENV`] says, when it says anything at all.
///
/// *Set* rather than *usable*: a variable that is there answers this rung, and
/// whether what it holds names a command is settled once, by the caller, for
/// all three rungs alike. So set-and-blank means "this launch names none" and
/// stops the search rather than falling through to a config file that names
/// one — which is what a host exporting it empty to turn the hook off is saying.
///
/// # Errors
///
/// [`Error::Invalid`] for a value this build cannot read as text. That is a
/// rung that is *there* and names something unusable, and it is external input
/// like any other: refused at the boundary rather than discarded, which would
/// silently hand the run whichever validator the config file names.
// llmlint: ignore-block[invalid_states_unrepresentable] the value is a `String` because
// that is what an environment holds and what `LaunchRecord`'s schema declares; the one
// invariant a newtype could carry is applied by the caller, for all three rungs at once.
pub(crate) fn configured_node_validator() -> Result<Option<String>> {
    match std::env::var(NODE_VALIDATOR_ENV) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Error::Invalid(format!(
            "{NODE_VALIDATOR_ENV} holds something this build cannot read as text, so the \
             command it names cannot be resolved — set it to the command, or unset it to \
             declare that this launch has none"
        ))),
    }
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What [`ENVELOPE_REVIEWER_BAR_ENV`] says, when it says anything at all.
///
/// Read exactly as [`configured_envelope_reviewer`] reads its own rung.
///
/// # Errors
///
/// [`Error::Invalid`] for a value this build cannot read as text.
// llmlint: ignore-block[invalid_states_unrepresentable] the value is a `String` for the reason `configured_envelope_reviewer` gives, and the one invariant a newtype could carry is applied by the caller for all three rungs at once.
pub(crate) fn configured_envelope_reviewer_bar() -> Result<Option<String>> {
    match std::env::var(ENVELOPE_REVIEWER_BAR_ENV) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Error::Invalid(format!(
            "{ENVELOPE_REVIEWER_BAR_ENV} holds something this build cannot read as text, so the \
             command it names cannot be resolved — set it to the command, or unset it to \
             declare that this launch names no bar"
        ))),
    }
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What [`ENVELOPE_REVIEWER_ENV`] says, when it says anything at all.
///
/// Read exactly as [`configured_node_validator`] reads its own rung, and for
/// the same reasons: *set* rather than *usable*, so set-and-blank means "this
/// launch names none" and stops the search rather than falling through to a
/// config file that names one, and a value this build cannot read as text is
/// refused at the boundary rather than discarded.
///
/// # Errors
///
/// [`Error::Invalid`] for a value this build cannot read as text.
// llmlint: ignore-block[invalid_states_unrepresentable] the value is a `String` because
// that is what an environment holds and what `LaunchRecord`'s schema declares; the one
// invariant a newtype could carry is applied by the caller, for all three rungs at once.
pub(crate) fn configured_envelope_reviewer() -> Result<Option<String>> {
    match std::env::var(ENVELOPE_REVIEWER_ENV) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Error::Invalid(format!(
            "{ENVELOPE_REVIEWER_ENV} holds something this build cannot read as text, so the \
             command it names cannot be resolved — set it to the command, or unset it to \
             declare that this launch has none"
        ))),
    }
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What [`cli::WRITEBACK_ITEM_BUDGET_ENV`] says, when it says anything at all.
///
/// The middle rung of the budget's three, read at the launch as
/// [`configured_node_validator`] reads its own — *set* rather than *usable* —
/// but what it carries is a number rather than a command, so a value that is
/// not a positive whole number of seconds is refused by the variable's name
/// rather than read as the launch naming none: a budget of zero is no budget at
/// all, and a host that exported the variable as text meant something it did
/// not get.
///
/// # Errors
///
/// [`Error::Invalid`] for a value that is not a positive whole number of seconds,
/// and for one this build cannot read as text.
///
/// [`cli::WRITEBACK_ITEM_BUDGET_ENV`]: crate::cli::WRITEBACK_ITEM_BUDGET_ENV
pub(crate) fn configured_writeback_item_budget() -> Result<Option<NonZeroU64>> {
    use crate::cli::WRITEBACK_ITEM_BUDGET_ENV;
    let value = match std::env::var(WRITEBACK_ITEM_BUDGET_ENV) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(Error::Invalid(format!(
                "{WRITEBACK_ITEM_BUDGET_ENV} holds something this build cannot read as text, \
                 so the seconds per item it names cannot be resolved — set it to a positive \
                 whole number, or unset it to take the launch config's or the shipped default"
            )))
        }
    };
    match value.trim().parse::<u64>() {
        Ok(seconds) => NonZeroU64::new(seconds).map(Some).ok_or_else(|| {
            Error::Invalid(crate::writeback::refused_zero_budget(
                WRITEBACK_ITEM_BUDGET_ENV,
            ))
        }),
        Err(_) => Err(Error::Invalid(format!(
            "{WRITEBACK_ITEM_BUDGET_ENV} holds {value:?}, which is not a whole number of \
             seconds per item — set it to a positive whole number, or unset it to take the \
             launch config's or the shipped default"
        ))),
    }
}

fn project_dir() -> std::path::PathBuf {
    std::env::var_os(PROJECT_DIR_ENV)
        .map(std::path::PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

fn stall_after_seconds() -> u64 {
    std::env::var(STALL_AFTER_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or_else(|| crate::timescale::scaled_secs(DEFAULT_STALL_AFTER_SECONDS))
}

fn executor_rules() -> Result<ExecutorRules> {
    match std::env::var_os(EXECUTOR_RULES_ENV) {
        Some(path) if !path.is_empty() => ExecutorRules::load(std::path::Path::new(&path)),
        _ => Ok(ExecutorRules::shipped_default()),
    }
}

/// Put the facts one command's operations state — but its `edit-committed` does
/// not surface — into the run's own record, each under its own kind.
///
/// Four of the compiled operations are facts about the *run* rather than
/// mutations of its graph, and a reader looking for any of them should not have
/// to open an operation list to find it. Shared by the two writers of the graph
/// — the reconcile loop, and a `reply` that found nothing driving the run and
/// became the single writer itself — because which of them applied an edit is an
/// accident of timing, and a fact recorded on one path only is silence on the
/// other.
///
/// # Errors
///
/// The reason the run's own journal or channel could not be written.
pub(crate) fn record_operation_facts(
    paths: &RunPaths,
    journal: &mut Journal,
    author: crate::channel::Author,
    operations: &[edits::Operation],
) -> Result<()> {
    for operation in operations {
        match operation {
            edits::Operation::CompletionRequested { reason } => journal.emit(
                journal::PipelineKind::CompletionRequested,
                journal::labels(&paths.run, None),
                journal::payload(&[("reason", json!(reason))]),
            )?,
            edits::Operation::HumanAttested { node } => {
                let mut payload = vec![("ref", json!(node))];
                if let Some(item) = crate::human_items::runtime::attested_item(paths, node) {
                    payload.push(("item", json!(item)));
                }
                journal.emit(
                    journal::PipelineKind::HumanAttested,
                    journal::labels(&paths.run, Some(node)),
                    journal::payload(&payload),
                )?;
            }
            edits::Operation::FindingRaised {
                node,
                message,
                blocking,
            } => raise(
                paths,
                journal,
                finding_surface(author.clone(), node.clone(), message, *blocking),
            )?,
            // A node an operator settled from evidence settles like any other:
            // under this crate's own `node-settled`, so every reader of a run —
            // the views, the write-back, the telemetry, a consumer folding the
            // store — sees one settlement shape rather than one it has to know
            // to look for in an operation list. What tells the two apart is the
            // outcome word, and the evidence is the detail.
            edits::Operation::SettledFromEvidence {
                node,
                outcome,
                evidence,
            } => {
                let mut payload = journal::settled_payload(
                    outcome.as_str(),
                    Some(journal::SETTLED_FROM_EVIDENCE),
                    Some(evidence),
                );
                // A new result of the node's, named by this run as every settlement it writes
                // is; it consumed no dependency, so it records no `inputs`, and the node's
                // last `done` record stays the one its task keeps.
                if let Ok(launch) = ledger::read_json::<LaunchRecord>(&paths.launch()) {
                    payload.insert(
                        crate::payload::SETTLED_RUN.into(),
                        json!(crate::publicid::of_record(&launch).into_string()),
                    );
                }
                journal.emit(
                    journal::PipelineKind::NodeSettled,
                    journal::labels(&paths.run, Some(node)),
                    payload,
                )?;
            }
            // The title a `retitle` wrote, under the one kind every retitle is
            // recorded as, whoever decided it.
            edits::Operation::Retitled {
                node,
                from: Some(from),
                to,
                ..
            } => journal.emit(
                journal::PipelineKind::ChangeRetitled,
                journal::labels(&paths.run, Some(node)),
                payload_of(&crate::payload::ChangeRetitled {
                    node: node.clone(),
                    from: from.clone(),
                    to: to.clone(),
                    by: crate::payload::RetitledBy::Retitle,
                })?,
            )?,
            // Each reply a `decline` posted, under the kind every posted reply is
            // recorded as, after the commit that the posting was.
            edits::Operation::DeclineApplied {
                node,
                comments,
                replies,
                ..
            } => {
                for (comment, url) in comments.iter().zip(replies) {
                    journal.emit(
                        journal::PipelineKind::ReviewReplyPosted,
                        journal::labels(&paths.run, Some(node)),
                        payload_of(&crate::payload::ReviewReplyPosted {
                            node: node.clone(),
                            comment: comment.id.clone(),
                            disposition: crate::payload::ReplyDisposition::Declined,
                            url: url.clone(),
                            commits: Vec::new(),
                        })?,
                    )?;
                }
            }
            // A note no turn took is owed to the node's next dispatch: the commit
            // just journalled says so, and the bus's carry store is what hands it
            // over when that dispatch is composed.
            edits::Operation::NoteDelivered {
                node,
                addressee,
                text,
                criterion,
                reached: crate::note::Reached::Carried { .. },
                ..
            } => crate::note::carry(paths, node, *addressee, text, criterion.as_ref())?,
            _ => {}
        }
    }
    // And, beside what this edit recorded, what it *answered*: a reconciler
    // finding whose text asked for exactly this edit leaves the planner's queue
    // on the commit rather than waiting for a second reply nobody owes it.
    crate::findings::answer_requested(paths, operations)?;
    // And any decision about a node this edit took out of the graph: nothing is
    // left for it to decide, so it stops holding the run on it.
    crate::discharge::answer_removed(paths, operations)?;
    Ok(())
}

/// A payload this crate declares, as the map a journal record carries.
///
/// # Errors
///
/// A value that does not serialize, or serializes as something other than an
/// object, is refused rather than written as a record carrying no payload: the
/// record's document requires its fields, and an empty payload in their place
/// would be a record nothing could read back as what it says.
pub(crate) fn payload_of<T: Serialize>(declared: &T) -> Result<serde_json::Map<String, Value>> {
    match serde_json::to_value(declared) {
        Ok(Value::Object(payload)) => Ok(payload),
        Ok(other) => Err(Error::Invalid(format!(
            "a journal payload is an object, and this one serialized as {other}"
        ))),
        Err(error) => Err(Error::Invalid(format!(
            "a journal payload did not serialize: {error}"
        ))),
    }
}

/// Record one node's settlement.
fn settle(
    paths: &RunPaths,
    journal: &mut Journal,
    state: &RunState,
    settlement: &Settlement,
) -> Result<()> {
    let mut payload = journal::settled_payload(
        settlement.status.as_str(),
        settlement.outcome.as_deref(),
        settlement.detail.as_deref(),
    );
    if let Some(branch) = &settlement.branch {
        payload.insert("branch".into(), json!(branch));
    }
    if let Some(url) = &settlement.change_url {
        payload.insert("change_url".into(), json!(url));
    }
    if let Some(cause) = &settlement.cause {
        payload.insert(journal::SETTLED_CAUSE.into(), json!(cause));
    }
    if let Some(head) = &settlement.head {
        payload.insert(journal::SETTLED_HEAD.into(), json!(head));
    }
    if let Some(remote) = settlement.remote {
        payload.insert(
            journal::SETTLED_REMOTE.into(),
            json!(crate::vcs::preservation_word(remote)),
        );
    }
    if let Some(landing) = settlement.landing {
        payload.insert(journal::SETTLED_LANDING.into(), json!(landing.as_str()));
    }
    if !settlement.completed_steps.is_empty() {
        payload.insert("completed_steps".into(), json!(settlement.completed_steps));
    }
    if let Some(base) = &settlement.base {
        payload.insert(journal::SETTLED_BASE.into(), json!(base));
    }
    if let Some(stack) = &settlement.stack {
        payload.insert(journal::SETTLED_STACK.into(), json!(stack));
    }
    if !settlement.awaiting.is_empty() {
        payload.insert(journal::SETTLED_AWAITING.into(), json!(settlement.awaiting));
    }
    if !settlement.held_by.is_empty() {
        payload.insert(
            crate::payload::SETTLED_HELD_BY.into(),
            json!(settlement.held_by),
        );
    }
    let launch = ledger::read_json::<LaunchRecord>(&paths.launch()).ok();
    // The digest of the node's task as the launch read it, which is the task its dispatch was
    // given: a node a live edit added, or a launch that read no store, has none.
    if let Some(digest) = launch
        .as_ref()
        .and_then(|launch| launch.task_digests.get(&settlement.node).cloned())
    {
        payload.insert(crate::payload::TASK_DIGEST.into(), json!(digest));
    }
    // The run that wrote it, by the name a store not declared private may carry: what names
    // this node's result to every dependent that consumes it.
    if let Some(launch) = &launch {
        payload.insert(
            crate::payload::SETTLED_RUN.into(),
            json!(crate::publicid::of_record(launch).into_string()),
        );
    }
    if let Some(inputs) = settled_inputs(
        state,
        launch.as_ref(),
        &settlement.node,
        settlement.status == NodeStatus::Done,
    ) {
        payload.insert(crate::payload::SETTLED_INPUTS.into(), json!(inputs));
    }
    journal.emit(
        journal::PipelineKind::NodeSettled,
        journal::labels(&paths.run, Some(&settlement.node)),
        payload,
    )?;
    crate::ordering::settlement_recorded(paths, &settlement.node)
}

/// What a settlement of `node` records as its `inputs`.
///
/// A `done` one records each of the node's dependencies but an export edge's private end, by
/// its lineage root, as the run holds it now: the `run` its standing settlement names — the run continuing it carries the stored
/// one verbatim — or `None` for one that names none. Any other carries the record of the
/// node's last `done` settlement forward: its previous settlement's in this run, else the one
/// the launch read off its store, and none where the node never settled `done`.
fn settled_inputs(
    state: &RunState,
    launch: Option<&LaunchRecord>,
    node: &str,
    done: bool,
) -> Option<crate::payload::Inputs> {
    if done {
        let planned = state.graph.iter().find(|planned| planned.id == node)?;
        return Some(
            planned
                .deps
                .iter()
                // An export edge's private end is never named on its public consumer's task:
                // the boundary screens what a public settlement says about the private side.
                .filter(|dep| !crate::boundary::is_export_edge(state, dep, node))
                .map(|dep| (lineage_root(state, dep), result_of(state, dep)))
                .collect(),
        );
    }
    state
        .board_settlements
        .get(node)
        .and_then(|before| before.get(crate::payload::SETTLED_INPUTS))
        .and_then(|inputs| serde_json::from_value(inputs.clone()).ok())
        .or_else(|| launch?.inputs.get(&lineage_root(state, node)).cloned())
}

/// The `run` a node's standing settlement names: what identifies its result to a dependent,
/// `None` where it has none or names none.
pub(crate) fn result_of(state: &RunState, node: &str) -> Option<String> {
    state
        .board_settlements
        .get(node)
        .and_then(|settled| settled.get(crate::payload::SETTLED_RUN))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// What `node` carries on from its launch: its own redo, or — for a `retry`'s replacement of a
/// draft its launch reworked in place — that rework, read off the node its lineage began at. A
/// retry of a redone draft's dispatch so names the same earlier session and the same earlier
/// graph run, reopening the same directory and continuing the same worker conversation, which
/// by then also holds the failed attempt's turns.
fn carried_for<'a>(
    launch: &'a LaunchRecord,
    state: &RunState,
    node: &str,
) -> Option<&'a crate::ledger::Carried> {
    launch.carried(node).or_else(|| {
        launch
            .carried(&lineage_root(state, node))
            .filter(|carried| carried.in_place())
    })
}

/// The root of the lineage `node` heads: the node a chain of retries began at, which is the id
/// its task carries on the store. A node nothing replaced is its own.
pub(crate) fn lineage_root(state: &RunState, node: &str) -> String {
    let mut at = node.to_owned();
    // Bounded by the chain's length, so a record naming a cycle ends rather than spins.
    for _ in 0..state.superseded.len() {
        match state
            .superseded
            .iter()
            .find(|(_, replacement)| **replacement == at)
        {
            Some((replaced, _)) => at.clone_from(replaced),
            None => break,
        }
    }
    at
}

/// The surface that tells the planner what an author other than it did on that
/// author's own judgement.
///
/// Non-blocking: the edit was applied, so holding anything back to report it
/// would pause the run over a decision that has already been made. Raised by
/// whichever side applied it — the loop, or a `reply` that found nothing
/// driving the run — because which one that was is not the planner's concern.
///
/// `None` for a `finding`, which is the one op that has *already* said its piece
/// to the planner: it compiles to the surface the planner reads, so reporting it
/// a second time as an edit that author made would put two entries on the queue
/// for one thing said once — the multiplication this op exists to end.
pub(crate) fn non_planner_edit(
    author: &crate::channel::Author,
    command: &Command,
) -> Option<Surface> {
    if matches!(command, Command::Finding { .. }) {
        return None;
    }
    Some(Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::EDIT_APPLIED.into(),
        message: format!(
            "{} applied an edit: {}",
            author.as_str(),
            bounded(&serde_json::to_string(command).unwrap_or_default())
        ),
        source: author.as_str().into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: crate::channel::target_of(command),
        correlation: None,
        declined_ruling: None,
    })
}

/// The surface one accepted `finding` op raises.
///
/// Its source is the envelope's author, so the journal keeps a watcher's finding
/// and a worker's proposal apart — the same reason [`source`] separates a
/// check-in update from advice.
///
/// [`source`]: crate::channel::source
pub(crate) fn finding_surface(
    author: crate::channel::Author,
    node: Option<String>,
    message: &str,
    blocking: bool,
) -> Surface {
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: message.to_string(),
        source: if author.is_planner() {
            crate::channel::source::PROPOSAL.into()
        } else {
            author.as_str().into()
        },
        blocking,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: node,
        correlation: None,
        declined_ruling: None,
    }
}

/// What the run's own record carries one comparison as.
///
/// The three answers are one field and not the presence or absence of a record:
/// a reader asking "was this criterion checked, and what came back" gets the
/// same shaped answer for a match, a mismatch, and a file the branch would not
/// give up, and never has to read one of them off silence.
fn criterion_payload(checked: &CriterionChecked) -> serde_json::Map<String, serde_json::Value> {
    let mut payload = journal::payload(&[
        ("criterion", json!(bounded(checked.check.criterion()))),
        ("file", json!(bounded(checked.check.file()))),
        ("expected", json!(bounded(checked.check.literal()))),
        ("answer", json!(checked.answer.as_str())),
    ]);
    match &checked.answer {
        crate::criteria::Answer::Match => {}
        crate::criteria::Answer::Mismatch { holds } => {
            payload.insert("holds".into(), json!(bounded(holds)));
        }
        crate::criteria::Answer::Unread { reason } => {
            payload.insert("reason".into(), json!(bounded(reason)));
        }
    }
    payload
}

/// The finding one mismatch raises.
///
/// Non-blocking, and stated as evidence rather than as a verdict: the node has
/// settled and holding its dependents back over a reading nobody has ruled on
/// would make this check the thing it exists to prevent — a demand nobody wrote
/// failing correct work. It names all four things a manager needs to decide
/// without opening the branch: which criterion, which file, what the criterion
/// said, and what the file holds.
/// What the branch holds is passed rather than read back off the answer, so
/// there is no arm here for the two answers that raise nothing: this is reached
/// for a mismatch alone, and a function that could be handed anything else would
/// need a case nobody can ever exercise.
fn criterion_finding(checked: &CriterionChecked, holds: &str) -> Surface {
    let holds = bounded(holds);
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: format!(
            "node '{node}' settled against a criterion its branch contradicts.\n\
             criterion: {criterion}\n\
             file: {file}\n\
             expected: {expected}\n\
             the file holds: {holds}\n\
             The node settled on its own work as it always would have and nothing was \
             failed on this: it is a reading of the branch, for you to rule on.",
            node = checked.node.as_str(),
            criterion = bounded(checked.check.criterion()),
            file = bounded(checked.check.file()),
            expected = bounded(checked.check.literal()),
        ),
        source: crate::channel::source::PROPOSAL.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(checked.node.as_str().to_owned()),
        correlation: None,
        declined_ruling: None,
    }
}

/// Raise every projection that failed since this was last asked.
///
/// What it raises is **non-blocking**: a board that is behind holds no dependents
/// back, because the projection is best effort by contract and a store that
/// refused a write is not a node settlement and not a scheduling decision. What
/// it *is* is a board that no longer says what happened, which nothing else tells
/// anybody — the worker's own report is one line on the driver's standard error,
/// and a detached run writes that to a log nobody opens.
///
/// A [`raise`] that *fails* is propagated, exactly as every other one in this
/// loop is: that is the run's own ledger refusing a write, which is not this
/// worker's news arriving badly but the record this driver holds the lock on
/// being unwritable.
fn report_unprojected(
    paths: &RunPaths,
    journal: &mut Journal,
    writeback: &crate::writeback::Writeback,
) -> Result<()> {
    for failure in writeback.take_unprojected() {
        raise(paths, journal, unprojected_surface(&failure))?;
    }
    Ok(())
}

/// Journal the `landing-closures` record of every closure call that finished since this was
/// last asked, and the `home-status` record of the home's, and raise a non-blocking surface for
/// each that failed.
///
/// What a failure raises blocks nothing, exactly as a failed projection does: the issues a
/// landing closed are the store's to move, and a store that refused to move them settles no
/// node, rules on no edit and schedules nothing.
fn report_closures(
    paths: &RunPaths,
    journal: &mut Journal,
    writeback: &crate::writeback::Writeback,
) -> Result<()> {
    for record in writeback.take_closed() {
        journal.emit(
            journal::PipelineKind::LandingClosures,
            journal::labels(&paths.run, record.node.as_deref()),
            journal::object(&record)?,
        )?;
        if record.outcome == crate::payload::ClosureOutcome::Failed {
            raise(paths, journal, closure_surface(&record))?;
        }
    }
    // And the home's, raised the same way: the home is the store's to move, and a store that
    // refused to settles nothing either.
    if let Some(record) = writeback.take_homed() {
        journal.emit(
            journal::PipelineKind::HomeStatus,
            journal::labels(&paths.run, None),
            journal::object(&record)?,
        )?;
        if record.outcome == crate::payload::HomeOutcome::Failed {
            raise(paths, journal, home_surface(&record))?;
        }
    }
    Ok(())
}

/// Journal one `store-request-unanswered` for every plan-store request a backend did not
/// answer since this was last asked, whichever thread's store call sent it.
///
/// A rate-limited one is stamped `significance: progress`, which the `planner` profile leaves
/// out: the store waits and sends it again, so it is detail. A refusal or a transport error
/// carries no stamp and is shown.
fn report_store_requests(paths: &RunPaths, journal: &mut Journal) -> Result<()> {
    for report in crate::storerequests::take() {
        let mut labels = journal::labels(&paths.run, None);
        if report.outcome == onetaskgraph_plugin_api::RequestOutcome::RateLimited {
            labels.extra.insert(
                "significance".to_owned(),
                json!(crate::vocabulary::Significance::Progress),
            );
        }
        journal.emit(
            journal::PipelineKind::StoreRequestUnanswered,
            labels,
            journal::object(&crate::payload::StoreRequestUnanswered(report))?,
        )?;
    }
    Ok(())
}

/// The finding a home the store did not mark `done` raises.
fn home_surface(record: &crate::payload::HomeStatus) -> Surface {
    let class = record
        .class
        .and_then(|class| serde_json::to_value(class).ok())
        .and_then(|class| class.as_str().map(str::to_owned))
        .unwrap_or_default();
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: format!(
            "the plan store did not mark this run's home {home} done.\n\
             class: {class}\n\
             reason: {reason}\n\
             The run itself is unaffected — every node settled and nothing was failed on \
             this — but the board may still show the plan as open work; move it by hand, or \
             with `onetaskgraph project status set {home} done`.",
            home = bounded(&record.project),
            reason = bounded(&one_line(record.reason.as_deref().unwrap_or_default())),
        ),
        source: crate::channel::source::PROPOSAL.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: None,
        correlation: None,
        declined_ruling: None,
    }
}

/// The finding one failed closure call raises.
fn closure_surface(record: &crate::payload::LandingClosures) -> Surface {
    let class = record
        .class
        .and_then(|class| serde_json::to_value(class).ok())
        .and_then(|class| class.as_str().map(str::to_owned))
        .unwrap_or_default();
    Surface { domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: format!(
            "the plan store did not move to done the items of the issues the landing at              {commit} closed.\n\
             closes: {closes}\n\
             class: {class}\n\
             reason: {reason}\n\
             The run itself is unaffected — nothing was settled, scheduled or failed on \
             this — but the board may still show those issues' items as open work; move them \
             by hand, or with `onetaskgraph task status complete`.",
            commit = bounded(&record.commit),
            closes = bounded(&record.closes.join(", ")),
            reason = bounded(&one_line(record.reason.as_deref().unwrap_or_default())),
        ),
        source: crate::channel::source::PROPOSAL.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: record.node.clone(),
        correlation: None,
        declined_ruling: None,
    }
}

/// One line of whatever a producer said, with its own runs of whitespace closed
/// up.
fn one_line(said: &str) -> String {
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The finding one failed projection raises.
fn unprojected_surface(failure: &crate::writeback::Unprojected) -> Surface {
    let items = failure.items.join(", ");
    // The store's own class and kind, on a line of their own, wherever it gave them.
    let classified = failure
        .classified
        .as_ref()
        .map(|classified| format!("{}\n", bounded(&classified.said())))
        .unwrap_or_default();
    let refused = match &failure.classified {
        Some(classified) if classified.kind == crate::writeback::DEADLINE_OVERRUN => {
            " It overran its deadline too many times in a row, so it is not attempted again on \
             a timer: the projection will be attempted again when the run's graph next changes."
        }
        Some(classified) if classified.class == crate::writeback::FailureClass::Refused => {
            " The store refused it, so it is not attempted again on a timer: the projection \
             will be attempted again when the run's graph next changes."
        }
        Some(_) | None => "",
    };
    let message = match failure.work {
        crate::writeback::UnprojectedWork::StatusRepair => format!(
            "task status repair remains outstanding on onetaskgraph project '{}': {}.\n\
             {classified}The run's recorded settlements remain authoritative; the next launch \
             repairs any remaining status discrepancy.",
            bounded(failure.project.as_str()),
            bounded(&one_line(&failure.reason)),
        ),
        crate::writeback::UnprojectedWork::Projection => format!(
            "the onetaskgraph project '{project}' did not take this run's projection.\n\
             items: {items}\n\
             reason: {reason}\n\
             {classified}\
             The run itself is unaffected — nothing was settled, scheduled or failed on \
             this — but the project is behind what the run recorded until it is fixed.\
             {refused}",
            project = bounded(failure.project.as_str()),
            items = bounded(&items),
            // On one line, because the line above it is what a reader scans: a
            // sibling's refusal is several lines of its own and one of them is
            // the `next:` it ends with, which read as this surface's own advice.
            reason = bounded(&one_line(&failure.reason)),
        ),
    };
    Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message,
        source: crate::channel::source::PROPOSAL.into(),
        blocking: false,
        queued_at: sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: None,
        correlation: None,
        declined_ruling: None,
    }
}

/// Surface something to the planner, recording that it was *sent*.
pub(crate) fn raise(paths: &RunPaths, journal: &mut Journal, surface: Surface) -> Result<()> {
    raised(paths, journal, surface).map(|_| ())
}

/// [`raise`], answering the surface as the channel queued it — id and all.
///
/// A hook of the run's configuration decides it as it decides every offer. What a
/// hook dropped or refused answers the surface as offered, id `0`, and is the run's
/// record rather than the run's failure: a filter a host wrote to quieten the
/// channel must not stop the run raising it.
pub(crate) fn raised(paths: &RunPaths, journal: &mut Journal, surface: Surface) -> Result<Surface> {
    Ok(queue_surface(paths, journal, surface.clone(), &[])?.unwrap_or(surface))
}

/// [`raise`], answering the surface as the channel queued it, or `None` where a hook
/// kept it off the channel: what a record written beside a surface names it by.
pub(crate) fn queued(
    paths: &RunPaths,
    journal: &mut Journal,
    surface: Surface,
) -> Result<Option<Surface>> {
    queue_surface(paths, journal, surface, &[])
}

/// A session's `provisioning-failed` surface, its record labelled with that session
/// and with the significance the `planner` profile admits.
fn raise_provisioning_failed(
    paths: &RunPaths,
    journal: &mut Journal,
    node: &str,
    failure: &crate::provisioning::Failure,
) -> Result<()> {
    let stamps = [
        (
            "significance",
            json!(crate::vocabulary::Significance::Attention),
        ),
        (crate::provisioning::SESSION_LABEL, json!(failure.session)),
    ];
    queue_surface(paths, journal, failure.surface(node), &stamps).map(|_| ())
}

fn queue_surface(
    paths: &RunPaths,
    journal: &mut Journal,
    surface: Surface,
    stamps: &[(&str, serde_json::Value)],
) -> Result<Option<Surface>> {
    let Some(queued) = offer_surface(paths, journal, &ChannelState::of_paths(paths)?, &surface)?
    else {
        return Ok(None);
    };
    record_surface_queued(paths, journal, &queued, &queued.message, stamps)?;
    Ok(Some(queued))
}

/// Journal `planner-surface-queued` for a surface the channel queued: its channel id
/// and correlation, which join it to its `planner-surfaced`, its reply and the record
/// written beside it, and the node it names as the record's `node` label. `message`
/// is the text to record, which a writer may have bounded.
pub(crate) fn record_surface_queued(
    paths: &RunPaths,
    journal: &mut Journal,
    queued: &Surface,
    message: &str,
    stamps: &[(&str, serde_json::Value)],
) -> Result<()> {
    journal_surface_queued(paths, journal, queued, message, stamps, None)
}

/// [`record_surface_queued`], naming as `rejection` the `edit-rejected` record the surface
/// was raised for, where it was raised for one.
fn journal_surface_queued(
    paths: &RunPaths,
    journal: &mut Journal,
    queued: &Surface,
    message: &str,
    stamps: &[(&str, serde_json::Value)],
    rejection: Option<&crate::payload::RecordAt>,
) -> Result<()> {
    let mut labels = journal::labels(&paths.run, queued.workstream.as_deref());
    for (key, value) in stamps {
        labels.extra.insert((*key).to_owned(), value.clone());
    }
    let mut payload = journal::payload(&[
        ("surface", json!(queued.id)),
        ("kind", json!(queued.kind)),
        ("message", json!(message)),
        ("source", json!(queued.source)),
        ("blocking", json!(queued.blocking)),
        ("correlation", json!(queued.correlation)),
    ]);
    if let Some(rejection) = rejection {
        payload.insert("rejection".into(), json!(rejection));
    }
    journal.emit(journal::PipelineKind::PlannerSurfaceQueued, labels, payload)
}

/// Offer `surface` to `channel`, journalling what kept it off: the surface as
/// queued, or `None` where a hook dropped, rerouted or refused it, which is the
/// run's record rather than the run's failure.
pub(crate) fn offer_surface(
    paths: &RunPaths,
    journal: &mut Journal,
    channel: &ChannelState,
    surface: &Surface,
) -> Result<Option<Surface>> {
    use crate::channel::SurfaceOffer;
    use crate::payload::SurfaceDropCause;
    let cause = match channel.push(surface.clone())? {
        SurfaceOffer::Queued(queued) => return Ok(Some(*queued)),
        SurfaceOffer::Elsewhere => return Ok(None),
        SurfaceOffer::Dropped { hook, .. } => SurfaceDropCause::Dropped { hook },
        SurfaceOffer::Refused(refused) => SurfaceDropCause::Refused { refused },
    };
    record_surface_dropped(paths, journal, surface, &cause)?;
    Ok(None)
}

/// Journal a surface a hook kept off the channel.
pub(crate) fn record_surface_dropped(
    paths: &RunPaths,
    journal: &mut Journal,
    surface: &Surface,
    cause: &crate::payload::SurfaceDropCause,
) -> Result<()> {
    let mut payload = vec![
        ("kind", json!(surface.kind)),
        ("message", json!(journal::bounded_text(&surface.message))),
        ("source", json!(surface.source)),
        ("blocking", json!(surface.blocking)),
    ];
    if let Some(correlation) = &surface.correlation {
        payload.push(("correlation", json!(correlation)));
    }
    match cause {
        crate::payload::SurfaceDropCause::Dropped { hook } => payload.push(("hook", json!(hook))),
        crate::payload::SurfaceDropCause::Refused { refused } => {
            payload.push(("refused", json!(refused)));
        }
    }
    journal.emit(
        journal::PipelineKind::PlannerSurfaceDropped,
        journal::labels(&paths.run, surface.workstream.as_deref()),
        journal::payload(&payload),
    )
}

/// Report an in-flight dispatch that has recorded nothing past the threshold.
///
/// Non-blocking, because a stall is evidence rather than a verdict: the planner
/// decides whether to cancel the node, retry it, or let it run, and a blocking
/// surface would hold its dependents back to ask.
fn watch_for_quiet(
    paths: &RunPaths,
    journal: &mut Journal,
    stall_after: Duration,
    in_flight: &mut BTreeMap<String, Dispatch>,
) -> Result<()> {
    let quiet: Vec<(String, u64, bool, String)> = in_flight
        .iter()
        .filter(|(_, dispatch)| !dispatch.reported_quiet)
        .filter(|(_, dispatch)| crate::timescale::since(dispatch.last_progress) > stall_after)
        .map(|(id, dispatch)| {
            (
                id.clone(),
                crate::timescale::since(dispatch.last_progress).as_secs(),
                dispatch.last_progress == dispatch.started,
                dispatch.node.persona.clone().unwrap_or_else(|| "-".into()),
            )
        })
        .collect();

    for (node, quiet_for, never_spoke, persona) in quiet {
        if let Some(dispatch) = in_flight.get_mut(&node) {
            dispatch.reported_quiet = true;
        }
        let last = if never_spoke {
            "nothing recorded since it was dispatched".to_string()
        } else {
            format!("last activity {quiet_for}s ago")
        };
        // The surface first and the record second, so the record can name it.
        let surfaced = queued(
            paths,
            journal,
            Surface {
                domain: None,
                id: 0,
                kind: "quiet-worker".into(),
                message: format!(
                    "quiet-worker: no activity for {quiet_for}s (threshold {}s); {last}. \
                     The dispatch has not failed — decide whether to cancel it, retry it, \
                     or let it run.",
                    stall_after.as_secs()
                ),
                source: crate::channel::source::PROPOSAL.into(),
                blocking: false,
                queued_at: sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: Some(node.clone()),
                correlation: None,
                declined_ruling: None,
            },
        )?;
        let mut payload = vec![
            ("quiet_for_seconds", json!(quiet_for)),
            ("threshold_seconds", json!(stall_after.as_secs())),
            ("persona", json!(persona)),
        ];
        if let Some(surfaced) = surfaced {
            payload.push(("surface", json!(surfaced.id)));
        }
        journal.emit(
            journal::PipelineKind::QuietWorker,
            journal::labels(&paths.run, Some(&node)),
            journal::payload(&payload),
        )?;
    }
    Ok(())
}

/// Write the run's result, as the loop closes out.
///
/// One document at the run's root, rewritten each time a driver closes out: the
/// frontier is continuous, so what the ledger records is where the whole graph
/// has got to rather than what one round did.
fn record_result(paths: &RunPaths, state: &RunState, settled: GraphState) -> Result<RunResult> {
    let statuses = state.statuses();
    let landings = landings_after_asking_again(&paths.run, state);
    let mut nodes: Vec<NodeResult> = state
        .graph
        .iter()
        .map(|node| {
            let status = statuses
                .get(&node.id)
                .copied()
                .unwrap_or(NodeStatus::Pending);
            NodeResult {
                id: node.id.clone(),
                status,
                outcome: state.outcomes.get(&node.id).cloned(),
                landing: landings.get(&node.id).copied(),
                action: (status == NodeStatus::Waiting)
                    .then(|| node.task.clone())
                    .flatten(),
                unblocks: if status == NodeStatus::Waiting {
                    graph::unblocks(&state.graph, &node.id)
                } else {
                    Vec::new()
                },
                blocked_by: if status == NodeStatus::Blocked {
                    gating_humans(state, &statuses, &node.id)
                } else {
                    Vec::new()
                },
                // What the dispatch reported, falling back to what the plan
                // pinned: an unpinned lifecycle node's branch is named by the
                // sibling that cut it, so the plan cannot be the only source.
                branch: state
                    .branches
                    .get(&node.id)
                    .cloned()
                    .or_else(|| node.branch.clone()),
                change_url: state.change_urls.get(&node.id).cloned(),
                cause: state.causes.get(&node.id).cloned(),
                head: state.heads.get(&node.id).cloned(),
                remote: state
                    .remotes
                    .get(&node.id)
                    .map(|remote| crate::vcs::preservation_word(*remote).to_owned()),
                // Every node the graph still holds is one nothing superseded:
                // the supersession removes the node it replaced in the same
                // edit, so the two lists cannot overlap.
                superseded_by: None,
            }
        })
        .collect();
    nodes.extend(superseded_results(state, &landings));

    let result = RunResult {
        run_id: paths.run.clone(),
        state: settled,
        nodes,
    };
    ledger::write_json(&paths.result(), &result)?;
    Ok(result)
}

/// Every node's landing after the run has asked again about the ones that had
/// not landed.
///
/// Named for the asking rather than for the answer: a change
/// [`crate::vcs::LandingRead::proves_landed`] shows nothing about keeps the claim its
/// settlement made, so the map is not uniformly fresh and a name promising "now"
/// would say otherwise of it.
///
/// A settlement's `landing` is an observation of a moment, and the run neither
/// blocks nor polls for a merge somebody else owns — so a change merged while the
/// run was still going was reported at the end as work that had reached nobody.
/// This is the last thing the run will ever say about the node, and the reader
/// acts on it.
///
/// **Asked only of the changes that had not landed**, and only where the run
/// recorded the branch to ask about, so a run whose every change merged asks
/// nothing.
///
/// The reads are asked **side by side** — see [`crate::vcs::landings_now`]: this
/// is the run's close-out, nothing else is left running beside it, and one after
/// another they were a tail every closing command waited out.
///
/// **Except where an attach stream rendering `run` in this process has just asked
/// it** — after the run last recorded the node moving, inside the stream's reuse
/// window, and answered: that read is taken up rather than asked a second time —
/// see [`crate::views::streamed_for_close_out`]. A branch two nodes name, a rework
/// and the node it replaced, is answered by a read of either.
///
/// And handed to an attach stream rendering `run` in this process, whose last
/// render reports the same settled run a moment later — see
/// [`crate::views::closed_out`].
fn landings_after_asking_again(run: &str, state: &RunState) -> BTreeMap<String, Landing> {
    let mut landings = state.landings.clone();
    // A draft merged into another node's branch lands only with that node: its own
    // merged change request says nothing about the root.
    let asked: Vec<&String> = state
        .landings
        .iter()
        .filter(|(_, landing)| **landing == Landing::Unlanded)
        .map(|(node, _)| node)
        .filter(|node| !state.absorbed.contains_key(*node))
        .collect();
    // Each in the node's own repository, so a branch name two identities both hold
    // is asked about the one this run's work is in rather than refused as an
    // ambiguity the run has already resolved — see `vcs::landings_now`.
    let streamed = crate::vcs::sharing_work(
        state,
        &asked,
        crate::views::streamed_for_close_out(run, &asked),
    );
    let unread: Vec<&String> = asked
        .iter()
        .copied()
        .filter(|node| !streamed.contains_key(*node))
        .collect();
    let taken = std::time::Instant::now();
    // One reconcile pass of the driver, its own: each repository is read once
    // however many of its nodes are unlanded, and what a render beside it read is
    // reused only where the engine's current pass read it and nothing has moved
    // since — see `vcs::LandingPass` and `vcs::PASS_READS`.
    let fresh = {
        let _pass = crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, run);
        let _passing = crate::vcs::passing();
        crate::vcs::landings_now(state, &unread)
    };
    let read: Vec<(String, crate::vcs::LandingRead, std::time::Instant)> = fresh
        .into_iter()
        .map(|(node, read)| (node, read, taken))
        .chain(
            streamed
                .into_iter()
                .map(|(node, (read, asked))| (node, read, asked)),
        )
        .collect();
    crate::views::closed_out(run, &read);
    for (node, read, _) in read {
        if read.proves_landed() {
            landings.insert(node, Landing::Landed);
        }
    }
    landings
}

/// The nodes a `retry` replaced, as the run's own result records them.
///
/// **After the graph's own nodes, because they are no longer in it** — see
/// [`crate::projection::RunState::superseded`] for what a document built from
/// the graph alone therefore said about them. Everything each node left behind
/// rides along unchanged; the status is `cancelled`, which is what the retry's
/// own stop has always recorded, and
/// [`superseded_by`](NodeResult::superseded_by) is what separates it from a
/// `drop`, which leaves the same word.
fn superseded_results(state: &RunState, landings: &BTreeMap<String, Landing>) -> Vec<NodeResult> {
    state
        .superseded
        .iter()
        .map(|(id, replacement)| NodeResult {
            id: id.clone(),
            status: NodeStatus::Cancelled,
            outcome: state.outcomes.get(id).cloned(),
            landing: landings.get(id).copied(),
            action: None,
            unblocks: Vec::new(),
            blocked_by: Vec::new(),
            branch: state.branches.get(id).cloned(),
            change_url: state.change_urls.get(id).cloned(),
            cause: state.causes.get(id).cloned(),
            head: state.heads.get(id).cloned(),
            // A `retry` supersedes only a node that is running, failed or
            // cancelled, and only a node settled `done` kept a branch.
            remote: None,
            superseded_by: Some(replacement.clone()),
        })
        .collect()
}

/// The ready human references a blocked node is transitively gated by.
fn gating_humans(
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    id: &str,
) -> Vec<String> {
    let mut gates = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![id.to_string()];
    while let Some(current) = pending.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let Some(node) = state.graph.get(&current) else {
            continue;
        };
        for dep in &node.deps {
            match statuses.get(dep) {
                Some(NodeStatus::Waiting) => {
                    gates.insert(dep.clone());
                }
                Some(NodeStatus::Blocked) => pending.push(dep.clone()),
                _ => {}
            }
        }
    }
    gates.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn let_go_of(paths: &RunPaths, lock: OwnershipLock) -> LettingGo {
        let_go_of_saying(paths, lock, || {})
    }
    use crate::plan::{Plan, PLAN_SCHEMA_VERSION};
    use crate::projection::Recorded;

    /// A run directory of this test's own, emptied first.
    fn handover_scratch(name: &str) -> RunPaths {
        let dir = std::env::temp_dir().join(format!("onepipeline-handover-{name}-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("channel")).expect("a run directory");
        RunPaths {
            run: name.to_owned(),
            dir,
        }
    }

    /// A submitter's section, as `reply` runs it, for a caller holding the gate.
    fn a_supervisor_submits(paths: &RunPaths) -> Accepted {
        accepting_under_the_handover(paths, ledger::REPLY_VERB, || {
            ChannelState::new(paths).submit(
                crate::channel::Author::planner(),
                &[Command::Cancel {
                    id: "node".to_owned(),
                    reason: None,
                }],
            )
        })
        .expect("the submission is answered")
    }

    /// A record on the queue that this build cannot decode is still work: it is
    /// owed its refusal, so an owner about to let go stays to answer it rather
    /// than leaving it on a queue nothing will claim.
    #[test]
    fn an_undecodable_record_on_the_queue_keeps_the_owner_to_answer_it() {
        let paths = handover_scratch("undecodable-kept");
        let held = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        let transport =
            onemessagebus::LocalTransport::open(paths.channel_dir()).expect("the channel opens");
        onemessagebus::Transport::append(
            &transport,
            &crate::channel::layout::COMMANDS
                .parse()
                .expect("the command queue's name"),
            json!({"id": 0, "commands": [{"op": "drop", "id": "sign-off"}]})
                .to_string()
                .as_bytes(),
        )
        .expect("the record is appended");
        let claimable = ChannelState::new(&paths).claimable_commands();
        assert!(claimable.envelopes.is_empty());
        assert_eq!(claimable.undecodable, 1);
        assert!(
            matches!(
                letting_go_under_the_handover(&paths, held, || {}),
                LettingGo::QueueMoved(_)
            ),
            "the owner let go of a run with an unanswered record on its queue"
        );
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// **A record claimed and never answered is refused once.** Two records this
    /// build cannot decode are claimed and neither is answered; the first had its
    /// refusal journalled before its claimer went, the second had nothing. The
    /// driver after it answers both — the first from its journalled refusal,
    /// without journalling it again, and the second by refusing it now — and
    /// hands back nothing to reconcile.
    #[test]
    fn a_claimed_undecodable_record_is_answered_once_whether_or_not_its_refusal_was_journalled() {
        let paths = handover_scratch("recover-undecodable");
        let transport =
            onemessagebus::LocalTransport::open(paths.channel_dir()).expect("the channel opens");
        for id in [0, 1] {
            onemessagebus::Transport::append(
                &transport,
                &crate::channel::layout::COMMANDS
                    .parse()
                    .expect("the command queue's name"),
                json!({"id": id, "commands": [{"op": "drop", "id": "sign-off"}]})
                    .to_string()
                    .as_bytes(),
            )
            .expect("the record is appended");
        }
        let channel = ChannelState::new(&paths);
        let claimed = channel
            .claim_commands_answering()
            .expect("the queue is claimed");
        let Some(Claimed::Undecodable(first)) = claimed.first() else {
            panic!("the first record decoded: {claimed:?}");
        };
        let mut journal = Journal::open(&paths);
        journal
            .emit(
                journal::PipelineKind::EditRejected,
                journal::labels(&paths.run, None),
                refused_undecodable(first, &first.commands[0]),
            )
            .expect("the refusal is journalled");
        assert_eq!(channel.claimed_unanswered(), [0, 1]);

        let recovered = recover_claimed(&paths, &mut journal, &channel).expect("recovered");

        assert!(recovered.envelopes.is_empty(), "{recovered:?}");
        let outcomes = channel.outcomes();
        assert_eq!(
            outcomes
                .iter()
                .map(|outcome| outcome.id)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        for outcome in &outcomes {
            assert!(!outcome.applied);
            assert_eq!(outcome.reason.as_deref(), Some(first.reason.as_str()));
        }
        let rejected: Vec<Value> = journal::read(&paths.journal())
            .into_iter()
            .filter(|event| event.kind.0 == journal::PipelineKind::EditRejected.as_str())
            .map(|event| event.payload["envelope"].clone())
            .collect();
        assert_eq!(rejected, [json!(0), json!(1)]);
        assert!(channel.claimed_unanswered().is_empty());
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// Only a record that decodes as its kind's payload is evidence of the
    /// envelope it names. A claimed envelope beside an `edit-committed` naming it
    /// and carrying nothing else, and beside an `edit-rejected` whose reason is
    /// not text, is handed back to be judged; beside a whole `edit-committed`
    /// naming it, it is answered from that record.
    #[test]
    fn a_record_that_does_not_decode_as_its_payload_is_no_envelopes_evidence() {
        let paths = handover_scratch("recover-malformed-evidence");
        let channel = ChannelState::new(&paths);
        let amend = Command::Cancel {
            id: "build".to_owned(),
            reason: None,
        };
        for _ in 0..2 {
            channel
                .submit(
                    crate::channel::Author::planner(),
                    std::slice::from_ref(&amend),
                )
                .expect("the envelope is queued");
        }
        channel
            .claim_commands_answering()
            .expect("the queue is claimed");
        let mut journal = Journal::open(&paths);
        let emit = |journal: &mut Journal, kind, payload: Value| {
            let Value::Object(payload) = payload else {
                unreachable!("a payload is an object")
            };
            journal
                .emit(kind, journal::labels(&paths.run, None), payload)
                .expect("the record is journalled");
        };
        emit(
            &mut journal,
            journal::PipelineKind::EditCommitted,
            json!({"envelope": 0}),
        );
        emit(
            &mut journal,
            journal::PipelineKind::EditRejected,
            json!({"author": "planner", "command": amend, "reason": 7, "envelope": 0}),
        );
        emit(
            &mut journal,
            journal::PipelineKind::EditCommitted,
            json!({"author": "planner", "command": amend, "operations": [],
                   "operation_kinds": [], "envelope": 1}),
        );

        let recovered = recover_claimed(&paths, &mut journal, &channel).expect("recovered");

        let ids: Vec<u64> = recovered
            .envelopes
            .iter()
            .map(|envelope| envelope.id)
            .collect();
        assert_eq!(ids, [0, 1]);
        assert_eq!(
            recovered.evidence.keys().copied().collect::<Vec<_>>(),
            [1],
            "{recovered:?}"
        );
        assert_eq!(
            recovered.evidence[&1],
            Effect {
                committed: vec![(json!(amend), None)],
                rejected: Vec::new(),
            }
        );
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// A driver that died with a handed envelope's receiver still outstanding
    /// leaves the next driver what the rest of it committed: each command with a
    /// record is answered from it, and the note its predecessor was still
    /// delivering is refused — journalled once, naming why — rather than offered
    /// a second time. The envelope is answered once, applied in part.
    #[test]
    fn a_handed_envelope_its_driver_died_delivering_is_answered_from_what_committed() {
        let root = std::env::temp_dir().join(format!("onepipeline-died-handing-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let channel = ChannelState::new(&paths);
        let amend: Command = serde_json::from_value(json!({
            "op": "amend", "id": "docs", "text": "keep it short",
        }))
        .expect("an amend");
        let commands = [amend.clone(), note_to("build"), note_to("lint")];
        let id = channel
            .submit(crate::channel::Author::planner(), &commands)
            .expect("queued");
        channel
            .claim_commands_answering()
            .expect("the queue is claimed");
        // What its writer left: the amend committed as the envelope was handed,
        // `lint`'s note answered, and `build`'s still being delivered.
        ledger::write_json(
            &committing_path(&paths, id),
            &Committing {
                envelope: id,
                operations: vec![Some(Vec::new()), None, None],
                course: Course::Delivered,
            },
        )
        .expect("written down");
        let mut journal = Journal::open(&paths);
        for command in [&amend, &note_to("lint")] {
            let Value::Object(payload) = json!({
                "author": "planner", "command": command, "operations": [],
                "operation_kinds": [], "envelope": id,
            }) else {
                unreachable!("a payload is an object")
            };
            journal
                .emit(
                    journal::PipelineKind::EditCommitted,
                    journal::labels(&paths.run, None),
                    payload,
                )
                .expect("journalled");
        }

        let mut recovered = recover_claimed(&paths, &mut journal, &channel).expect("recovered");
        let envelope = recovered
            .envelopes
            .pop_front()
            .expect("claimed and unanswered");
        let effect = recovered
            .evidence
            .remove(&id)
            .expect("its records are evidence");
        let mut state = Projected::open(&paths);
        let committed = answer_recovered(
            &paths,
            &mut journal,
            &mut state,
            &channel,
            &envelope,
            effect,
        )
        .expect("answered");
        assert!(
            !committed,
            "a command with its record was committed a second time"
        );
        let outcomes = channel.outcomes();
        let [outcome] = &outcomes[..] else {
            panic!("the envelope was not answered once: {outcomes:?}");
        };
        use crate::channel::CommandVerdict::{Applied, Refused};
        assert_eq!(
            outcome
                .results
                .iter()
                .map(|result| result.outcome)
                .collect::<Vec<_>>(),
            [Applied, Refused, Applied],
            "{outcome:?}"
        );
        assert!(
            outcome
                .reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("applied in part:")),
            "{outcome:?}"
        );
        let rejected: Vec<Value> = journal::read(&paths.journal())
            .into_iter()
            .filter(|event| event.kind.0 == journal::PipelineKind::EditRejected.as_str())
            .map(|event| Value::Object(event.payload))
            .collect();
        let [rejected] = &rejected[..] else {
            panic!("the note still being delivered was not journalled refused once: {rejected:?}");
        };
        assert_eq!(rejected["command"], json!(note_to("build")));
        assert!(
            rejected["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("exited before that node's conversation")),
            "{rejected}"
        );
        assert!(channel.claimed_unanswered().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A refusal rebuilt from the journal answers each command as the first answer
    /// did: an envelope repeating a command has one rejection recorded per copy,
    /// matched to the copies in order, and a command no rejection names is the
    /// sibling that validated and went down with them.
    #[test]
    fn a_refusal_rebuilt_from_the_journal_matches_each_rejection_to_one_command() {
        let cancel = |id: &str| Command::Cancel {
            id: id.to_owned(),
            reason: None,
        };
        let commands = [cancel("build"), cancel("lint"), cancel("build")];
        let rebuilt = refused_again(
            7,
            &commands,
            vec![
                (
                    json!(cancel("build")),
                    "refused: the first copy".to_owned().into(),
                ),
                (
                    json!(cancel("build")),
                    "refused: the second copy".to_owned().into(),
                ),
            ],
        );
        assert_eq!(rebuilt.id, 7);
        assert!(!rebuilt.applied);
        assert_eq!(rebuilt.reason.as_deref(), Some("refused: the first copy"));
        let answered: Vec<(crate::channel::CommandVerdict, Option<&str>)> = rebuilt
            .results
            .iter()
            .map(|result| (result.outcome, result.reason.as_deref()))
            .collect();
        assert_eq!(
            answered[0],
            (
                crate::channel::CommandVerdict::Refused,
                Some("refused: the first copy")
            )
        );
        assert_eq!(answered[1].0, crate::channel::CommandVerdict::Validated);
        assert_eq!(
            answered[2],
            (
                crate::channel::CommandVerdict::Refused,
                Some("refused: the second copy")
            )
        );
    }

    /// Long enough that a section of two file operations would have finished
    /// several times over, and short enough to pay twice in a unit test.
    const LONG_ENOUGH_TO_HAVE_RUN: Duration = Duration::from_millis(200);

    /// **The handover, both ways round.**
    ///
    /// A departing owner reads the queue, finds it empty and releases the run; a
    /// submitter asks what is driving the run and queues behind it. Interleaved,
    /// those two produce the one outcome neither party would accept — an envelope
    /// accepted onto the queue of a run whose owner has just left it — and no
    /// amount of *not doing anything* between the two closes it, because the
    /// window is a preemption rather than a duration.
    ///
    /// Both orders are forced here: this thread holds the gate as one party and
    /// runs that party's own section under it, while the other party's whole
    /// call — gate and all — runs in a thread that cannot proceed until this one
    /// lets go. Each half asserts that exclusion held before it asserts the
    /// answer, because a gate that let both in would answer the same way by luck.
    #[test]
    fn a_submission_either_reaches_the_departing_owners_queue_or_finds_the_run_free() {
        // **The submitter is inside first.** The owner is on its way out and
        // waiting at the gate, so what it reads when it gets in has to be this
        // envelope: it may not let go of a run with an accepted edit on its queue.
        let paths = handover_scratch("submitter-first");
        let held = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        let gate = ledger::Handover::hold(&paths).expect("this thread is inside the gate");
        let letting_go = std::thread::scope(|scope| {
            let leaving = scope.spawn(|| let_go_of(&paths, held));
            std::thread::sleep(LONG_ENOUGH_TO_HAVE_RUN);
            assert!(
                !leaving.is_finished(),
                "the owner let go of the run while another party was inside the handover"
            );
            let accepted = a_supervisor_submits(&paths);
            assert!(
                matches!(accepted, Accepted::Queued(0)),
                "the run was still driven, so the commands belong on its queue"
            );
            drop(gate);
            leaving.join().expect("the owner lets go")
        });
        assert!(
            matches!(letting_go, LettingGo::QueueMoved(_)),
            "the departing owner let go of a run with an accepted edit on its queue"
        );
        std::fs::remove_dir_all(&paths.dir).ok();

        // **The owner is inside first.** It reads an empty queue and releases the
        // run in the same section, so the submitter's ask — which cannot happen
        // until that section ends — finds the run free and takes it, rather than
        // queueing behind an owner that has gone.
        let paths = handover_scratch("owner-first");
        let held = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        let gate = ledger::Handover::hold(&paths).expect("this thread is inside the gate");
        let accepted = std::thread::scope(|scope| {
            let submitting = scope.spawn(|| {
                accept_as(
                    &paths,
                    &ChannelState::new(&paths),
                    crate::channel::Author::planner(),
                    &[Command::Cancel {
                        id: "node".to_owned(),
                        reason: None,
                    }],
                    ledger::REPLY_VERB,
                )
                .expect("the submission is answered")
            });
            std::thread::sleep(LONG_ENOUGH_TO_HAVE_RUN);
            assert!(
                !submitting.is_finished(),
                "the submitter was answered while another party was inside the handover"
            );
            let letting_go = letting_go_under_the_handover(&paths, held, || {});
            assert!(
                matches!(letting_go, LettingGo::Released),
                "nothing was on the queue, so the owner had nothing to stay for"
            );
            drop(gate);
            submitting.join().expect("the submission is answered")
        });
        assert!(
            matches!(accepted, Accepted::NothingIsDriving(_)),
            "the submitter queued its commands behind an owner that had already gone"
        );
        assert!(
            ChannelState::new(&paths).claimable_commands().is_empty(),
            "an envelope reached the queue of a run nothing was driving"
        );
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    fn exits_of(paths: &RunPaths) -> Vec<Value> {
        ledger::read_lines(&paths.journal())
            .iter()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|event| event["kind"] == "driver-exited")
            .collect()
    }

    /// **A driver-side error is recorded while the run is still held, and a
    /// panic records nothing.**
    ///
    /// The error half: the body reports an error with the lock still its own, and
    /// one `error` record carrying the error's own message is written — and the
    /// lock is released only after it, with the driver told it is letting go
    /// before either. The panic half is the crash a journey
    /// cannot stage against the compiled binary: it unwinds past the record, so
    /// the run is released with nothing on it, which is how a crash reads.
    #[test]
    fn a_reported_error_is_recorded_before_the_release_and_a_panic_records_nothing() {
        let paths = handover_scratch("exit-error");
        let lock = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        // What the run held when the driver began letting go: still claimed, and
        // with nothing yet saying it was let go of.
        let at_letting_go = std::cell::Cell::new(None);
        let letting_go = || {
            at_letting_go.set(Some((paths.lock().is_file(), exits_of(&paths).len())));
        };
        let failed = exiting_from(&paths, lock, &letting_go, |paths, held, _| {
            assert!(held.is_some() && paths.lock().is_file());
            Err(Error::Invalid("the queue could not be read".to_string()))
        });
        assert!(failed.is_err());
        assert_eq!(
            at_letting_go.get(),
            Some((true, 0)),
            "the driver was told it is letting go after the run was released or said so"
        );
        let exits = exits_of(&paths);
        assert_eq!(exits.len(), 1, "{exits:?}");
        assert_eq!(
            exits[0]["payload"],
            json!({
                "pid": sys::pid(),
                "settlement": "error",
                "reason": "invalid: the queue could not be read",
                "last_answered_command": null,
            })
        );
        assert!(!paths.lock().exists(), "the run was left claimed");
        std::fs::remove_dir_all(&paths.dir).ok();

        let paths = handover_scratch("exit-panic");
        let lock = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            exiting_from(&paths, lock, &|| {}, |_, _, _| panic!("a driver bug"))
        }));
        assert!(unwound.is_err(), "the panic did not unwind");
        assert!(
            exits_of(&paths).is_empty(),
            "a panicking driver wrote an exit record"
        );
        assert!(!paths.lock().exists(), "the unwind left the run claimed");
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// **The let-go writes its record inside the handover, before the release.**
    ///
    /// What runs as a writer lets go is run with the lock still on disk, and only
    /// on the let-go that releases: a queue that moved hands the lock back with
    /// nothing said, because that writer is not leaving yet.
    #[test]
    fn the_let_go_says_its_last_word_while_the_run_is_held_and_only_when_it_releases() {
        let paths = handover_scratch("exit-last-word");
        let lock = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        let mut said_while_held = None;
        let letting = let_go_of_saying(&paths, lock, || {
            said_while_held = Some(paths.lock().is_file());
        });
        assert!(matches!(letting, LettingGo::Released));
        assert_eq!(said_while_held, Some(true));
        assert!(!paths.lock().exists());

        let lock = OwnershipLock::acquire(&paths, "drive").expect("the run is driven again");
        ChannelState::new(&paths)
            .submit(
                crate::channel::Author::planner(),
                &[Command::Cancel {
                    id: "node".to_owned(),
                    reason: None,
                }],
            )
            .expect("an edit is queued");
        let mut said = false;
        let letting = let_go_of_saying(&paths, lock, || said = true);
        assert!(matches!(letting, LettingGo::QueueMoved(_)));
        assert!(!said, "a writer the queue kept said its last word anyway");
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// A gate this host will not take at all: where its entries belong there is
    /// something that is not a directory, which is what a run store an operator
    /// has been in — or a filesystem that has run out — leaves behind.
    fn a_gate_that_cannot_be_taken(paths: &RunPaths) {
        std::fs::write(paths.channel("handover"), "not a directory")
            .expect("the gate's place is taken by something else");
    }

    /// **A gate this process could not take stops both sections.**
    ///
    /// Failing open would put the two back where they were: an edit accepted onto
    /// the queue of a run whose owner is releasing it, or an owner letting go
    /// while an acceptance is in flight. So neither party does its section, and
    /// each says what it did not do — the submitter that its commands were **not**
    /// accepted, the owner that the run is left claimed rather than released.
    #[test]
    fn a_gate_this_process_cannot_take_stops_the_submission_and_the_release() {
        let paths = handover_scratch("gate-refused");
        let held = OwnershipLock::acquire(&paths, "drive").expect("the run is driven");
        a_gate_that_cannot_be_taken(&paths);

        let refused = match accept_as(
            &paths,
            &ChannelState::new(&paths),
            crate::channel::Author::planner(),
            &[Command::Cancel {
                id: "node".to_owned(),
                reason: None,
            }],
            ledger::REPLY_VERB,
        ) {
            Ok(_) => panic!("commands were accepted without the gate that orders accepting"),
            Err(refused) => refused,
        };
        assert!(
            refused.to_string().contains("nothing was accepted"),
            "the refusal does not say the edit was not accepted: {refused}"
        );
        assert!(
            ChannelState::new(&paths).claimable_commands().is_empty(),
            "an edit was accepted onto the queue without the gate that orders it"
        );

        // And the other half: the run is handed back, not released.
        let letting_go = let_go_of(&paths, held);
        let LettingGo::NotHandedOver(still_held, why) = letting_go else {
            panic!("the run was let go of without the gate that orders letting go");
        };
        assert!(
            why.to_string().contains("nothing was released"),
            "the answer does not say the run was not released: {why}"
        );
        assert!(
            paths.lock().is_file(),
            "the run's claim was dropped by a writer that could not hand it over"
        );
        still_held.abandon();
        assert!(
            paths.lock().is_file(),
            "abandoning the claim removed it, so nothing is left for the next writer to \
             reclaim"
        );
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// **Contention that outlasts the patience is a refusal, not a free pass.**
    ///
    /// A holder inside a section of two file operations is worth waiting for, and
    /// this bounds that wait — but reaching the bound establishes nothing about
    /// whether the holder is still inside, because a live process can be stopped
    /// for as long as anything likes. So the wait ends in the same answer an
    /// unreachable gate gives: this process is not inside it.
    #[test]
    fn contention_outlasting_the_patience_refuses_rather_than_going_on_without_the_gate() {
        let paths = handover_scratch("gate-contended");
        // A live holder of this host — this thread — which is exactly the holder
        // the wait exists for, and exactly the one time may not be read as gone.
        let gate = ledger::Handover::hold(&paths).expect("this thread is inside the gate");

        let waited = std::time::Instant::now();
        let refused = ledger::Handover::hold_within(&paths, Duration::from_millis(50))
            .expect_err("a gate somebody else is inside is not taken");
        assert!(
            waited.elapsed() >= Duration::from_millis(50),
            "the patience was not spent before the answer: {:?}",
            waited.elapsed()
        );
        assert!(
            refused.to_string().contains("could not be taken"),
            "the refusal does not say the gate was not taken: {refused}"
        );
        // The gate is still the holder's, and a refused attempt took nothing away
        // from it.
        drop(gate);
        ledger::Handover::hold_within(&paths, Duration::from_millis(50))
            .expect("the gate is free once its holder lets go");
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// The two things this change publishes outside the crate are spelled the
    /// same in the README, in the divergence record, and here.
    ///
    /// The gate the publication budget's own has, for the same reason: an
    /// environment variable is set from outside this crate by a name nothing
    /// compiles, and a settlement word is read out of a run's result by one. Both
    /// are stated in three documents, each further from the constant than the
    /// last, and the README is the copy an operator actually meets. Each is
    /// asserted from the constant, so a rename fails here rather than leaving
    /// three documents describing a build that no longer exists.
    ///
    /// The **divergence record** rather than the contract, deliberately: neither
    /// is in `docs/contract.md`, both are proposals to the planner who owns it,
    /// and that is exactly the status the two entries state. A gate against the
    /// contract would be a gate against a document that must not carry them yet.
    #[test]
    fn the_scratch_variable_and_the_provider_word_are_spelled_one_way_in_every_document() {
        let read = |relative: &str| {
            std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
                .unwrap_or_else(|error| panic!("{relative} ships: {error}"))
        };
        let readme = read("README.md");
        let divergences = read("docs/contract-divergences.md");
        let contract = read("docs/contract.md");

        for named in [
            crate::executor::NODE_SCRATCH_DIR_ENV,
            PROVIDER_FAILED,
            // The word it narrows, which is what makes the narrowing legible: a
            // README naming only the new one would read as a rename.
            DISPATCH_DIED,
        ] {
            let quoted = format!("`{named}`");
            assert!(
                readme.contains(&quoted),
                "the README does not name {quoted}"
            );
            assert!(
                divergences.contains(&quoted),
                "docs/contract-divergences.md does not name {quoted}"
            );
        }
        // And the two the contract does not carry are still the two it does not
        // carry, so the README's "open divergence" is true when a reader reads it.
        for open in [crate::executor::NODE_SCRATCH_DIR_ENV, PROVIDER_FAILED] {
            assert!(
                !contract.contains(open),
                "docs/contract.md now names {open:?}, so the README must stop calling it an \
                 open divergence and the entry must be marked ruled on"
            );
        }
        assert!(
            readme.contains("open divergence 48") && readme.contains("open divergence 49"),
            "the README does not say which entries these two are waiting on"
        );
        for entry in ["## 48. ", "## 49. "] {
            assert!(
                divergences.contains(entry),
                "docs/contract-divergences.md has no entry {entry:?}"
            );
        }
    }

    /// The bound on re-dispatching a node whose publication keeps failing is
    /// named in the contract that publishes it, under the spelling an operator
    /// sets.
    ///
    /// A knob is a promise: it is set from outside this crate, by a name nothing
    /// compiles, so the name and the documents that carry it need a gate the way
    /// the closed set of kinds has one. The default travels with it, because a
    /// budget whose size a document states wrongly is worse than one it does not
    /// state at all — and so does what spending it settles, which is the other
    /// half an operator plans around.
    #[test]
    fn the_publication_budget_is_the_one_the_contract_and_the_readme_publish() {
        let contract = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"),
        )
        .expect("the contract ships");
        assert!(
            contract.contains(&format!("`{PUBLICATION_ATTEMPTS_ENV}`")),
            "docs/contract.md does not name the {PUBLICATION_ATTEMPTS_ENV} bound"
        );
        assert_eq!(DEFAULT_PUBLICATION_ATTEMPTS.get(), 3);
        assert!(
            contract.contains("and three by default"),
            "docs/contract.md does not state the default this build ships"
        );
        assert_eq!(publication_attempts(), DEFAULT_PUBLICATION_ATTEMPTS);

        // The README states the same two facts, in the prose an operator meets
        // the knob in. Nothing compiles that either, and it is the copy furthest
        // from this constant.
        let readme = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
        )
        .expect("the README ships");
        let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            prose.contains(&format!("`{PUBLICATION_ATTEMPTS_ENV}`, three by default")),
            "the README does not state the {PUBLICATION_ATTEMPTS_ENV} bound and its default"
        );
        assert!(
            prose.contains(&format!(
                "settles `{}` under the last failure's word",
                NodeStatus::Failed.as_str()
            )),
            "the README does not say what spending the budget settles the node as"
        );
    }

    /// The wait between those reads falls back when the environment is unusable
    /// and is held to the ceiling every backoff in this crate shares.
    ///
    /// The value a *run* waits out, and the one knob here whose misuse costs time
    /// rather than an answer: a stray `0` reads as no wait at all, and a value
    /// meant as milliseconds would hold a node open for eleven days.
    #[test]
    fn the_wait_between_merge_path_reads_falls_back_and_is_held_to_the_ceiling() {
        assert_eq!(
            merge_path_backoff(),
            Duration::from_secs(DEFAULT_MERGE_PATH_BACKOFF_SECONDS)
        );
        for unusable in ["", "not a number", "-1", "5.5", "0"] {
            std::env::set_var(MERGE_PATH_BACKOFF_ENV, unusable);
            assert_eq!(
                merge_path_backoff(),
                Duration::from_secs(DEFAULT_MERGE_PATH_BACKOFF_SECONDS),
                "{unusable:?} was read as a wait rather than falling back"
            );
        }
        std::env::set_var(MERGE_PATH_BACKOFF_ENV, "1000000");
        assert_eq!(
            merge_path_backoff(),
            BOUNDARY_BACKOFF_CEILING,
            "a value nobody meant holds a node open for as long as it says"
        );
        // Below the ceiling the value is the operator's, which is the whole point
        // of the knob.
        std::env::set_var(MERGE_PATH_BACKOFF_ENV, "1");
        assert_eq!(merge_path_backoff(), Duration::from_secs(1));
        std::env::remove_var(MERGE_PATH_BACKOFF_ENV);
    }

    /// And it grows by doubling until it reaches that ceiling, where it stays.
    ///
    /// The other half of the bound: the wait on the way in is clamped once, and
    /// this is what happens to it over a budget's worth of reads. Unbounded
    /// doubling from a value an operator set would overflow the ceiling in three
    /// reads and hold a node open for the rest.
    #[test]
    fn the_wait_between_merge_path_reads_grows_to_the_ceiling_and_stops_there() {
        assert_eq!(doubled(Duration::from_secs(5)), Duration::from_secs(10));
        assert_eq!(
            doubled(BOUNDARY_BACKOFF_CEILING / 2),
            BOUNDARY_BACKOFF_CEILING
        );
        assert_eq!(
            doubled(BOUNDARY_BACKOFF_CEILING),
            BOUNDARY_BACKOFF_CEILING,
            "the wait grew past the ceiling every backoff in this crate shares"
        );
    }

    /// The bound on re-reading a merge path that went dark is the one the
    /// contract and the README publish, under the spelling an operator sets.
    ///
    /// A knob is a promise, for the reason the publication budget's own gate
    /// gives: it is set from outside this crate, by a name nothing compiles. The
    /// default travels with it, and so does the one thing an operator plans
    /// around — that spending it settles the node rather than sending a worker
    /// back to a tree nothing rejected.
    #[test]
    fn the_merge_path_read_budget_is_the_one_the_contract_and_the_readme_publish() {
        let contract = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"),
        )
        .expect("the contract ships");
        assert!(
            contract.contains(&format!("`{MERGE_PATH_READS_ENV}`")),
            "docs/contract.md does not name the {MERGE_PATH_READS_ENV} bound"
        );
        assert_eq!(DEFAULT_MERGE_PATH_READS.get(), 3);
        assert_eq!(merge_path_reads(), DEFAULT_MERGE_PATH_READS);
        assert!(
            contract.contains(&format!(
                "`{MERGE_PATH_READS_ENV}`, three by default and the whole budget"
            )),
            "docs/contract.md does not state the default this build ships"
        );

        let readme = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
        )
        .expect("the README ships");
        let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            prose.contains(&format!("`{MERGE_PATH_READS_ENV}`, three by default")),
            "the README does not state the {MERGE_PATH_READS_ENV} bound and its default"
        );
        assert!(
            prose.contains("reads that never get one settle it `failed`"),
            "the README does not say what spending the read budget settles the node as"
        );
    }

    /// Every word this crate publishes for how something ended is spelled once.
    ///
    /// Three vocabularies reach an operator through the same views and the same
    /// documents — a node's settlement outcome, a publication's own ending, and
    /// the ending of a drafting dispatch that produced no body — and a word in two
    /// of them means two things to a reader who has no way to tell which. That is
    /// not hypothetical: `dispatch-failed` was already taken by a drafting
    /// dispatch when a settlement for a dispatch that died was being named, which
    /// is why the word is [`DISPATCH_DIED`] and not that.
    ///
    /// The one deliberate sharing is named rather than excluded by a rule, so the
    /// next one has to be argued for here instead of arriving unnoticed.
    #[test]
    fn the_words_this_crate_publishes_are_one_vocabulary() {
        use crate::lifecycle::Undrafted;
        use crate::vcs::outcome_of;
        use onevcs::PublishOutcome;

        let publications: std::collections::BTreeSet<&str> = [
            PublishOutcome::Merged(onevcs::Sha("abc".into())),
            PublishOutcome::ChangeOpen(url()),
            PublishOutcome::ChangeDraft(url()),
            PublishOutcome::ChangeReviewDraft(url()),
            PublishOutcome::Queued(url()),
            PublishOutcome::NothingToPublish,
        ]
        .iter()
        .map(outcome_of)
        .chain(EVERY_PUBLICATION_FAILURE.iter().map(|kind| {
            outcome_of(&PublishOutcome::Failed {
                kind: *kind,
                reason: String::new(),
                retained: None,
                armed: None,
            })
        }))
        .collect();
        let draftings: std::collections::BTreeSet<&str> = [
            Undrafted::Dispatch(String::new()),
            Undrafted::SchemaRefused,
            Undrafted::Bodyless,
        ]
        .iter()
        .map(Undrafted::ending)
        .collect();

        // Deduplicated inside each vocabulary before the three are compared, so
        // what this measures is a word meaning two things rather than one word
        // reached twice the same way: `publication-failed` is the **residual**,
        // and three kinds settling on it is the whole point of a residual.
        //
        // `no-changes` is one fact reached two ways — a node whose steps all
        // declared no diff, and a publication whose base already carried the
        // branch — and both settle a node under the one word on purpose. So is
        // `infrastructure-failure`: a host that could not launch a dispatch and
        // a host whose merge path refused the push for a tool it does not have
        // are both the host, never the work, standing in the way, and a reader
        // acts on both by fixing the host. Those two are the only words allowed
        // in two of the three lists, and taking them out here is what makes
        // every other collision fail.
        let mut seen: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        let settlements: std::collections::BTreeSet<&str> =
            SETTLEMENT_OUTCOMES.iter().copied().collect();
        assert_eq!(
            settlements.len(),
            SETTLEMENT_OUTCOMES.len(),
            "one settlement outcome is spelled twice in the list itself"
        );
        for word in settlements
            .iter()
            .copied()
            .chain(publications.iter().copied())
            .chain(draftings.iter().copied())
        {
            *seen.entry(word).or_default() += 1;
        }
        assert_eq!(
            seen.remove(NO_CHANGES),
            Some(2),
            "`{NO_CHANGES}` is documented as a word two vocabularies share"
        );
        assert_eq!(
            seen.remove(INFRASTRUCTURE_FAILURE),
            Some(2),
            "`{INFRASTRUCTURE_FAILURE}` is documented as a word two vocabularies share: \
             the dispatch layer's refusal to launch, and a merge path refusing a push \
             for a prerequisite the host is missing"
        );
        let collided: Vec<&str> = seen
            .iter()
            .filter(|(_, times)| **times > 1)
            .map(|(word, _)| *word)
            .collect();
        assert!(
            collided.is_empty(),
            "these words mean two things to a reader who cannot tell which: {collided:?}"
        );
        // And the new word is in the vocabulary at all, so a rename that emptied
        // the list would not pass this by saying nothing.
        assert!(SETTLEMENT_OUTCOMES.contains(&DISPATCH_DIED));
        assert!(SETTLEMENT_OUTCOMES.contains(&PROVIDER_FAILED));
        assert!(draftings.contains(&"dispatch-failed"));
    }

    /// The outcome a kept branch settles under, and the words its `remote` is
    /// written in, are what divergence entry 110 records.
    ///
    /// Both are engine vocabulary — [`PRESERVED`] and `vcs::preservation_word` —
    /// so `tests/contract.rs`, which drives the published surface, cannot reach
    /// either; it holds the same block to the contract and to the sibling's own
    /// spelling, and this holds it to the constants this build writes.
    #[test]
    fn the_preserved_settlement_is_what_the_divergence_record_names() {
        let record = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let block: Value = record
            .split("\n## ")
            .find(|entry| entry.starts_with("110."))
            .and_then(|entry| entry.split("```json").nth(1))
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .expect("entry 110 carries the json block this test drives");
        assert_eq!(block["outcomes"], json!([PRESERVED]));
        assert_eq!(block["status"], json!(NodeStatus::Done.as_str()));
        let written: Vec<&str> = [
            onevcs::Preservation::Pushed,
            onevcs::Preservation::AlreadyOnOrigin,
            onevcs::Preservation::NoRemote,
        ]
        .into_iter()
        .map(crate::vcs::preservation_word)
        .collect();
        assert_eq!(block["remote"], json!(written));
        for word in &written {
            assert_eq!(
                crate::vcs::preservation_of(word).map(crate::vcs::preservation_word),
                Some(*word),
                "`{word}` does not read back as the preservation it was written for"
            );
        }
        assert_eq!(crate::vcs::preservation_of("pushed-somewhere"), None);
    }

    /// Every word this crate settles a node under that a publication does not
    /// bring with it.
    ///
    /// A list beside the constants rather than a derivation, for the reason
    /// `crate::vcs`'s own `EVERY_PRESERVING` is one: nothing enumerates a set of
    /// `const`s. It does not stand alone either — every settlement in this crate
    /// names one of those constants, so a **rename** fails to compile — and what
    /// this carries is the other half: a word *added* is a deliberate edit here,
    /// and the gate below is what stops it colliding with a vocabulary an
    /// operator reads through the same views.
    const SETTLEMENT_OUTCOMES: [&str; 12] = [
        INVALID_NODE,
        NO_CHANGES,
        EMPTY_BRANCH,
        PRESERVED,
        INFRASTRUCTURE_FAILURE,
        NO_AGENT_PROGRESS,
        TASK_FAILED,
        TASK_FAILED_CHANGE_OPEN,
        DISPATCH_DIED,
        PROVIDER_FAILED,
        crate::guard::NOT_NEEDED,
        crate::guard::GUARD_FAILED,
    ];

    /// Every `FailureKind` the sibling distinguishes, for the vocabulary gate.
    ///
    /// Written out because the sibling's enum offers no enumeration of itself —
    /// the same list `crate::vcs`'s own tests keep, and for the same reason:
    /// `vcs::failure_of` matches arm by arm, so a variant added there fails
    /// *that* to compile and this list is what carries it into the gate.
    const EVERY_PUBLICATION_FAILURE: &[onevcs::FailureKind] = &[
        onevcs::FailureKind::Gate,
        onevcs::FailureKind::Invalid,
        onevcs::FailureKind::SyncConflict,
        onevcs::FailureKind::NotImplemented,
        onevcs::FailureKind::ChecksFailed,
        onevcs::FailureKind::ChecksUnsettled,
        onevcs::FailureKind::PushRejected,
        onevcs::FailureKind::PushedUnverified,
        onevcs::FailureKind::HostPrerequisite,
        onevcs::FailureKind::Cancelled,
    ];

    /// A change request URL, for the publication outcomes that carry one.
    fn url() -> onevcs::Url {
        "https://example.invalid/pull/7".parse().expect("a URL")
    }

    /// What a dispatch death's detail is classified as, and what is left alone.
    ///
    /// The two shapes the machinery writes, and — the half that matters more —
    /// the details that are the agent's own verdict and must keep settling as
    /// one. A classifier that read a parenthesis anywhere would turn a node whose
    /// *work* is wrong into a node whose harness broke, and send whoever read it
    /// to restore a subscription that was never the problem.
    #[test]
    fn a_dispatch_death_is_classified_out_of_the_detail_and_a_task_failure_is_not() {
        for (detail, cause) in [
            (
                "oneagentgraph: member 'worker' failed: provider error (respond): harness                  failed (rate_limit)",
                "rate_limit",
            ),
            ("harness failed (auth)", "auth"),
            ("provider error (quota)", "quota"),
            // A chain that stepped past every candidate brackets each reason
            // beside the identity it belongs to, and the one it gave up at is
            // last.
            (
                "no candidate ran the turn: claude-code [auth], codex [spawn-error]",
                "spawn-error",
            ),
            // Both delimiters in one sentence: what the reader wants is whichever
            // came last, not whichever kind this crate happened to look at first.
            (
                "provider error (respond): no candidate ran the turn: codex [quota]",
                "quota",
            ),
            (
                "the harness chain [claude-code, codex] ended: harness failed (overloaded)",
                "overloaded",
            ),
        ] {
            assert_eq!(
                dispatch_death_cause(detail).as_deref(),
                Some(cause),
                "{detail:?} was not classified as the machinery stopping"
            );
        }
        for verdict in [
            "the node failed its gate",
            "the judge refused the report form",
            // A parenthesis in an agent's own verdict. Nothing here names the
            // machinery, so nothing here is a dispatch that died.
            "the gate failed (clippy)",
            "",
        ] {
            assert_eq!(
                dispatch_death_cause(verdict),
                None,
                "{verdict:?} was read as a dispatch that died rather than a task that failed"
            );
        }
    }

    /// A death is read off the producer's own `member-died` and off nothing else.
    ///
    /// The end-to-end half is
    /// `lifecycle::a_dispatch_whose_member_died_is_settled_from_the_classification_its_producer_published`,
    /// which drives a producer that publishes one. What is held here is the
    /// **boundary**: a relayed envelope is another process's JSON, and every way
    /// of it not being a classification this crate will carry is a value no
    /// producer in this tree emits — `oneagentgraph` writes its `cause` through a
    /// closed enum, so a payload carrying a sentence, a control character, or no
    /// cause at all can only come from something else on the stream.
    #[test]
    fn a_death_is_read_from_the_producers_own_event_and_not_from_anything_beside_it() {
        let died = |source, kind: &str, cause| Envelope {
            v: crate::event::ENVELOPE_VERSION,
            ts: "2026-08-29T00:00:00.000Z".into(),
            stream: "oneagentgraph-1".into(),
            seq: 0,
            source,
            kind: crate::event::EventKind(kind.into()),
            dimensions: Default::default(),
            labels: Labels::default(),
            payload: match cause {
                Some(cause) => serde_json::json!({"rule": "provider-failure", "cause": cause})
                    .as_object()
                    .cloned()
                    .expect("a payload is an object"),
                None => serde_json::Map::new(),
            },
            artifacts: Vec::new(),
        };
        use crate::event::Source;
        let member_died = oneagentgraph::event::EventKind::MemberDied.as_str();

        let read = MemberDeath::of(&died(
            Source::Agentgraph,
            member_died,
            Some(serde_json::json!("quota")),
        ))
        .expect("a death this build can take a classification from");
        assert_eq!(read.cause, "quota");
        // The rule the payload names, decided here rather than carried: the
        // fixtures above are written under the provider rule, which is the one
        // this crate asks about.
        assert!(read.from_provider);
        let mut supervised = died(Source::Agentgraph, member_died, Some(json!("timeout")));
        supervised.payload.insert(
            "rule".into(),
            json!(oneagentgraph::member::Rule::Heartbeat.as_str()),
        );
        assert_eq!(
            MemberDeath::of(&supervised).map(|death| death.from_provider),
            Some(false),
            "a death under another liveness rule was read as the provider's"
        );
        for beside in [
            // This crate's own kinds and `onevcs`'s are relayed onto the same
            // store; only the producer that supervises members publishes a death.
            died(Source::Pipeline, member_died, Some(json!("quota"))),
            died(Source::Vcs, member_died, Some(json!("quota"))),
            // A kind that is not a death, however it is labelled.
            died(Source::Agentgraph, "member-settled", Some(json!("quota"))),
            // A death this build cannot take a classification from. Each of these
            // settles the node the way it settled before any of this existed.
            died(Source::Agentgraph, member_died, None),
            died(Source::Agentgraph, member_died, Some(json!(""))),
            died(Source::Agentgraph, member_died, Some(json!("rate limited"))),
            died(Source::Agentgraph, member_died, Some(json!("quota\n"))),
            died(Source::Agentgraph, member_died, Some(json!(3))),
            died(
                Source::Agentgraph,
                member_died,
                Some(json!("q".repeat(CLASSIFICATION_LIMIT + 1))),
            ),
        ] {
            assert!(
                MemberDeath::of(&beside).is_none(),
                "{beside:?} was read as a member this producer said had died"
            );
        }
    }

    /// A chain that stopped is read off the producer's own three payloads —
    /// the invocation that ran, the candidates stepped past, and the death —
    /// and the finding names all three; every other death raises nothing.
    ///
    /// The end-to-end halves are `boundary`'s two chain journeys and `driver`'s
    /// two observer ones. What is held here is the reading: the payloads go
    /// through the sibling's own types, the death has to be the provider rule
    /// on the one cause that names nothing, and a chain is one member's on one
    /// side of one turn of one stream — so another member's, an earlier turn's,
    /// the other side's, and a restarted graph's records are not this one's.
    #[test]
    fn a_stopped_chain_is_read_off_the_producers_own_payloads_and_named_whole() {
        use crate::event::Source;
        use oneagentgraph::event::Role;
        let relayed = |kind: oneagentgraph::event::EventKind, member: &str, payload: Value| {
            let labels = Labels {
                member: Some(member.into()),
                ..Labels::default()
            };
            Envelope {
                v: crate::event::ENVELOPE_VERSION,
                ts: "2026-09-10T00:00:00.000Z".into(),
                stream: "oneagentgraph-1".into(),
                seq: 0,
                source: Source::Agentgraph,
                kind: crate::event::EventKind(kind.as_str().into()),
                dimensions: Default::default(),
                labels,
                payload: payload.as_object().cloned().expect("an object"),
                artifacts: Vec::new(),
            }
        };
        let served = |member: &str, role: Role, turn: u64, identity: &str| {
            relayed(
                oneagentgraph::event::EventKind::OneharnessSession,
                member,
                serde_json::to_value(oneagentgraph::event::OneharnessSession {
                    domain: None,
                    role,
                    turn,
                    identity: identity.into(),
                    session_id: None,
                    history_id: "h".into(),
                    history_dir: "/h".into(),
                    history_project: "p".into(),
                    history_session: "s".into(),
                    truncated: false,
                })
                .expect("it serialises"),
            )
        };
        let stepped_past =
            |member: &str, side: Option<(Role, u64)>, identity: &str, reason: &str| {
                relayed(
                    oneagentgraph::event::EventKind::FallbackAdvanced,
                    member,
                    serde_json::to_value(oneagentgraph::event::FallbackAdvanced {
                        domain: None,
                        identity: identity.into(),
                        reason: reason.into(),
                        role: side.map(|(role, _)| role),
                        turn: side.map(|(_, turn)| turn),
                        truncated: false,
                    })
                    .expect("it serialises"),
                )
            };
        let died = |member: &str, rule: &str, cause: &str| {
            relayed(
                oneagentgraph::event::EventKind::MemberDied,
                member,
                json!({"rule": rule, "cause": cause,
                       "detail": "no usable result;\nsee `raw_response`"}),
            )
        };

        let mut chains = ChainRecords::default();
        // An earlier stream: the graph run before a restart, whose member of the
        // same name stepped past everything.
        let mut earlier = stepped_past("check-in", Some((Role::Agent, 2)), "old/first", "auth");
        earlier.stream = "oneagentgraph-0".into();
        for envelope in [
            earlier,
            // The member's first turn, which ran; then its second, on which the
            // agent side ran, the judge side stepped past its own candidate and
            // ran on another, and the member died.
            stepped_past("check-in", Some((Role::Agent, 1)), "a/zero", "auth"),
            served("check-in", Role::Agent, 1, "a/first"),
            stepped_past("check-in", Some((Role::Agent, 2)), "a/first", "auth"),
            stepped_past("check-in", Some((Role::Agent, 2)), "a/second", "quota"),
            served("check-in", Role::Agent, 2, "a/third"),
            stepped_past("check-in", Some((Role::Judge, 2)), "j/first", "quota"),
            served("check-in", Role::Judge, 2, "j/second"),
            // Another member's chain, which must not be read into this one's.
            stepped_past("watcher", Some((Role::Agent, 2)), "m/first", "spawn"),
        ] {
            chains.read(&envelope);
            assert!(
                chains.stopped_by(&envelope, None).is_none(),
                "an envelope that is not a death was read as a stopped chain"
            );
        }
        let stopped = chains
            .stopped_by(
                &died("check-in", "provider-failure", "unclassified"),
                Some("build"),
            )
            .expect("an unclassified provider death is a chain that stopped");
        // The judge side's chain, and only it: the side the member was last on
        // is the one whose invocation ran and produced nothing usable, and the
        // agent side's candidates at the same turn are another chain's.
        assert_eq!(
            stopped,
            ChainStopped {
                node: Some("build".into()),
                member: "check-in".into(),
                side: Some("judge".into()),
                candidate: Some("j/second".into()),
                stepped_past: vec![("j/first".into(), "quota".into())],
                // One line, as every rendered relayed value is.
                detail: "no usable result; see `raw_response`".into(),
                attempted: Vec::new(),
            }
        );
        // Had the member died before its judge side ran, the agent side's chain
        // is the one that stopped.
        let mut agent_last = ChainRecords::default();
        for envelope in [
            stepped_past("check-in", Some((Role::Judge, 1)), "j/zero", "auth"),
            served("check-in", Role::Judge, 1, "j/first"),
            stepped_past("check-in", Some((Role::Agent, 2)), "a/first", "auth"),
            served("check-in", Role::Agent, 2, "a/second"),
        ] {
            agent_last.read(&envelope);
        }
        let stopped = agent_last
            .stopped_by(&died("check-in", "provider-failure", "unclassified"), None)
            .expect("a stopped chain");
        assert_eq!(stopped.side.as_deref(), Some("agent"));
        assert_eq!(stopped.candidate.as_deref(), Some("a/second"));
        assert_eq!(
            stopped.stepped_past,
            vec![("a/first".to_string(), "auth".to_string())]
        );

        // A single-sided member stamps no turn and publishes no invocation: its
        // chain is what it stepped past, under the absent key.
        let mut single = ChainRecords::default();
        single.read(&stepped_past("check-in", None, "s/first", "auth"));
        let single_sided = single
            .stopped_by(&died("check-in", "provider-failure", "unclassified"), None)
            .expect("a stopped chain");
        assert_eq!(single_sided.side, None);
        assert_eq!(single_sided.candidate, None);
        assert_eq!(
            single_sided.stepped_past,
            vec![("s/first".to_string(), "auth".to_string())]
        );
        let finding = chain_stopped_finding(&ChainStopped {
            node: Some("build".into()),
            member: "check-in".into(),
            side: Some("judge".into()),
            candidate: Some("j/second".into()),
            stepped_past: vec![("j/first".into(), "quota".into())],
            detail: "no usable result; see `raw_response`".into(),
            attempted: Vec::new(),
        });
        assert_eq!(finding.kind, crate::channel::SurfaceKind::FINDING);
        assert!(!finding.blocking);
        assert_eq!(finding.workstream.as_deref(), Some("build"));
        for named in [
            "node 'build' (member 'check-in', judge side)",
            "stopped at j/second",
            "stepped past: j/first [quota]",
            "detail: no usable result; see `raw_response`",
            "Nothing was failed on this",
        ] {
            assert!(finding.message.contains(named), "{}", finding.message);
        }
        // The observer's: no node, no workstream, and a stream that named no
        // invocation and stepped past nothing still says what it can.
        let bare = ChainRecords::default()
            .stopped_by(&died("check-in", "provider-failure", "unclassified"), None)
            .expect("a stopped chain nothing else was said about");
        assert_eq!(bare.candidate, None);
        assert!(bare.stepped_past.is_empty());
        let finding = chain_stopped_finding(&bare);
        assert_eq!(finding.workstream, None);
        assert!(finding
            .message
            .contains("the run's observer graph (member 'check-in')"));
        assert!(finding
            .message
            .contains("stopped at a candidate the stream did not name"));
        assert!(finding.message.contains("stepped past: none"));

        // Every other death is not a chain that stopped: a classified provider
        // death, the unclassified cause under another rule, and a cause this
        // build will not carry at all.
        for other in [
            died("check-in", "provider-failure", "quota"),
            died("check-in", "provider-failure", "other"),
            died("check-in", "heartbeat", "unclassified"),
            died("check-in", "provider-failure", "not a cause"),
        ] {
            assert!(
                chains.stopped_by(&other, None).is_none(),
                "{other:?} was raised as a chain that stopped"
            );
        }
    }

    /// The usage figures this crate reads off a turn record are the ones the
    /// linked producer writes.
    ///
    /// The drift gate for [`USAGE_FIGURES`], which is the one place this crate
    /// names a sibling's payload fields rather than deserializing them. The
    /// spelling comes from that library's own type here, so a field renamed
    /// upstream fails this rather than quietly making every turn look unbilled —
    /// which would put back exactly the settlement the reconciliation removes.
    #[test]
    fn the_usage_figures_this_crate_reads_are_the_ones_the_producer_writes() {
        let written = serde_json::to_value(oneagentgraph::event::Usage {
            input_tokens: Some(1),
            output_tokens: Some(1),
            cache_read_tokens: Some(1),
            cache_write_tokens: Some(1),
            cost_usd: Some(1.0),
        })
        .expect("the sibling's usage serializes");
        for figure in USAGE_FIGURES {
            assert!(
                written.get(figure).is_some(),
                "the producer no longer writes {figure:?}: {written}"
            );
        }
        // And the two this crate deliberately does not read are still the two it
        // was deciding about, rather than names that have since become something
        // else.
        for cached in ["cache_read_tokens", "cache_write_tokens"] {
            assert!(written.get(cached).is_some(), "{written}");
            assert!(!USAGE_FIGURES.contains(&cached));
        }
    }

    /// The fields this crate reads off a `member-died` are the ones the linked
    /// producer writes, and read back as it wrote them.
    ///
    /// The drift gate for [`MemberDeath::of`], which reads the payload by field
    /// name rather than through the producer's own type — deliberately, because
    /// that type is `deny_unknown_fields` and the producer on the `PATH` may be
    /// newer than the one linked. What that costs is that a field renamed there
    /// would silently read as absent; so a death is written **through** the
    /// producer's type here and read back through this crate's, and every field
    /// this crate carries — the cause, the rule, and the detail a stopped chain is
    /// raised with — has to come back as written.
    #[test]
    fn the_death_fields_this_crate_reads_are_the_ones_the_producer_writes() {
        let (detail, truncated) =
            oneagentgraph::event::bound_text("no usable result; see `raw_response`");
        let written = serde_json::to_value(oneagentgraph::event::MemberDied {
            domain: None,
            rule: oneagentgraph::member::Rule::ProviderFailure
                .as_str()
                .to_owned(),
            cause: oneagentgraph::event::Cause::Unclassified,
            detail,
            truncated,
            exit_code: None,
            disposition: None,
            stderr_tail: None,
            candidates: Vec::new(),
        })
        .expect("the sibling's death serializes");
        let published = Envelope {
            v: crate::event::ENVELOPE_VERSION,
            ts: "2026-09-10T00:00:00.000Z".into(),
            stream: "oneagentgraph-1".into(),
            seq: 0,
            source: crate::event::Source::Agentgraph,
            kind: crate::event::EventKind(
                oneagentgraph::event::EventKind::MemberDied.as_str().into(),
            ),
            dimensions: Default::default(),
            labels: Labels::default(),
            payload: written.as_object().cloned().expect("an object"),
            artifacts: Vec::new(),
        };
        let read = MemberDeath::of(&published).expect("a death this build reads");
        assert_eq!(
            read.cause,
            oneagentgraph::event::Cause::Unclassified.as_str()
        );
        assert!(read.from_provider);
        assert_eq!(
            read.detail, "no usable result; see `raw_response`",
            "the detail the producer wrote did not come back as the one a finding carries"
        );
        assert!(read.stopped_a_chain());
    }

    /// An exhausted chain's candidates are read off the fields the linked
    /// producer writes them under, in attempt order, and the death is read as a
    /// chain that stopped only under the provider rule.
    ///
    /// The drift gate for [`AttemptedCandidate::all_of`], for the reason the
    /// test above is [`MemberDeath::of`]'s: written through the producer's own
    /// `AttemptedCandidate`, read back through this crate's field reading.
    #[test]
    fn an_exhausted_chains_candidates_are_read_as_the_producer_writes_them() {
        use oneagentgraph::event::{AttemptedCandidate as Written, Cause};
        let died = |rule: &str, cause: Cause, candidates: Vec<Written>| Envelope {
            v: crate::event::ENVELOPE_VERSION,
            ts: "2026-09-10T00:00:00.000Z".into(),
            stream: "oneagentgraph-1".into(),
            seq: 0,
            source: crate::event::Source::Agentgraph,
            kind: crate::event::EventKind(
                oneagentgraph::event::EventKind::MemberDied.as_str().into(),
            ),
            dimensions: Default::default(),
            labels: Labels::default(),
            payload: serde_json::to_value(oneagentgraph::event::MemberDied {
                domain: None,
                rule: rule.to_owned(),
                cause,
                detail: "every candidate was attempted".into(),
                truncated: false,
                exit_code: None,
                disposition: None,
                stderr_tail: None,
                candidates,
            })
            .expect("the sibling's death serializes")
            .as_object()
            .cloned()
            .expect("an object"),
            artifacts: Vec::new(),
        };
        let candidates = vec![
            Written {
                identity: "claude-code:work".into(),
                failure_kind: Some("quota".into()),
                detail: "out of extra usage\nuntil 5pm".into(),
                truncated: false,
            },
            Written {
                identity: "codex".into(),
                failure_kind: None,
                detail: String::new(),
                truncated: false,
            },
        ];
        let provider = oneagentgraph::member::Rule::ProviderFailure.as_str();
        let read = MemberDeath::of(&died(
            provider,
            Cause::FallbackChainExhausted,
            candidates.clone(),
        ))
        .expect("a death this build reads");
        assert_eq!(read.cause, Cause::FallbackChainExhausted.as_str());
        assert!(read.stopped_a_chain());
        assert_eq!(
            read.attempted,
            vec![
                AttemptedCandidate {
                    identity: "claude-code:work".into(),
                    failure_kind: Some("quota".into()),
                    detail: "out of extra usage until 5pm".into(),
                },
                AttemptedCandidate {
                    identity: "codex".into(),
                    failure_kind: None,
                    detail: String::new(),
                },
            ],
            "the candidates did not come back as the producer wrote them"
        );
        assert_eq!(
            attempted_line(&read.attempted),
            "claude-code:work [quota]: out of extra usage until 5pm; codex [unclassified]"
        );
        // Under another rule the same cause stopped no chain this crate raises.
        assert!(!MemberDeath::of(&died(
            "heartbeat",
            Cause::FallbackChainExhausted,
            candidates
        ))
        .expect("read")
        .stopped_a_chain());
        // Candidates are read for that cause alone, and a death of it carrying
        // none is named as one unread entry rather than read as an empty chain.
        let mut beside = died(provider, Cause::Unclassified, Vec::new());
        beside.payload.insert(
            "candidates".into(),
            json!([{"identity": "x", "failure_kind": null, "detail": ""}]),
        );
        assert!(MemberDeath::of(&beside).expect("read").attempted.is_empty());
        for (payload, why) in [
            (None, "the death carried no candidates"),
            (Some(json!([])), "the death carried no candidates"),
            (
                Some(json!("codex")),
                "the death's candidates are not a list",
            ),
        ] {
            let mut bare = died(provider, Cause::FallbackChainExhausted, Vec::new());
            match payload {
                Some(value) => bare.payload.insert("candidates".into(), value),
                None => bare.payload.shift_remove("candidates"),
            };
            let read = MemberDeath::of(&bare).expect("read");
            assert_eq!(
                read.attempted,
                vec![AttemptedCandidate {
                    identity: UNREAD_CANDIDATE.into(),
                    failure_kind: None,
                    detail: why.into(),
                }]
            );
        }
        // And the `unclassified` reading stands, carrying no candidates.
        let unclassified =
            MemberDeath::of(&died(provider, Cause::Unclassified, Vec::new())).expect("read");
        assert!(unclassified.stopped_a_chain());
        assert!(unclassified.attempted.is_empty());
        // A classified provider death stopped nothing.
        assert!(!MemberDeath::of(&died(provider, Cause::Quota, Vec::new()))
            .expect("read")
            .stopped_a_chain());

        // An entry that is not a candidate's shape keeps its place, named as
        // unread, and a field a newer producer adds reads past.
        let mut odd = died(provider, Cause::FallbackChainExhausted, Vec::new());
        odd.payload.insert(
            "candidates".into(),
            json!([
                {"identity": "codex", "failure_kind": "auth", "detail": "401", "added": 1},
                {"identity": 7, "failure_kind": null, "detail": ""},
                {"identity": " ", "failure_kind": "quota", "detail": "blank"},
            ]),
        );
        let read = MemberDeath::of(&odd).expect("read");
        assert_eq!(read.attempted.len(), 3, "{:?}", read.attempted);
        assert_eq!(
            read.attempted[0],
            AttemptedCandidate {
                identity: "codex".into(),
                failure_kind: Some("auth".into()),
                detail: "401".into(),
            }
        );
        for (unread, why) in [
            (
                &read.attempted[1],
                "the candidate did not read: invalid type: integer `7`",
            ),
            (&read.attempted[2], "the candidate names no identity"),
        ] {
            assert_eq!(unread.identity, UNREAD_CANDIDATE);
            assert_eq!(unread.failure_kind, None);
            assert!(unread.detail.starts_with(why), "{unread:?}");
        }
    }

    /// A death is reconciled against the record of the turn it names, and only a
    /// `provider-failure` is.
    ///
    /// The end-to-end halves are
    /// `lifecycle::a_provider_death_the_turns_own_record_contradicts_is_not_settled_as_one`,
    /// whose producer publishes both, and
    /// `lifecycle::a_task_its_agent_failed_and_a_dispatch_its_provider_killed_settle_under_different_words`,
    /// which holds the three words apart. What is held here is the **reading**:
    /// which records pair, which do not, and which figures count. Every
    /// shape below is one a producer can put on that stream, and the pairing is
    /// what decides whether about $24.72 of finished work is thrown away.
    #[test]
    fn a_turn_record_contradicts_only_the_death_of_the_member_and_turn_it_belongs_to() {
        let of = |kind: &str, member: Option<&str>, payload: serde_json::Value| {
            let mut envelope = Envelope {
                v: crate::event::ENVELOPE_VERSION,
                ts: "2026-08-29T00:00:00.000Z".into(),
                stream: "oneagentgraph-1".into(),
                seq: 0,
                source: crate::event::Source::Agentgraph,
                kind: crate::event::EventKind(kind.into()),
                dimensions: Default::default(),
                labels: Labels::default(),
                payload: payload
                    .as_object()
                    .cloned()
                    .expect("a payload is an object"),
                artifacts: Vec::new(),
            };
            if let Some(member) = member {
                envelope.labels.member = Some(member.into());
            }
            envelope
        };
        let started = oneagentgraph::event::EventKind::TurnStarted.as_str();
        let completed = oneagentgraph::event::EventKind::TurnCompleted.as_str();
        let billed = json!({"turn": 1, "usage": {"output_tokens": 12}});

        // The pair the incident produced: one member, one turn, opened and closed
        // on a record that was billed.
        let mut records = TurnRecords::default();
        records.read(&of(started, Some("worker"), json!({"turn": 1})));
        records.read(&of(completed, Some("worker"), billed.clone()));
        assert!(records.contradicts_a_death_of("worker"));
        // A member whose *next* turn is the one it had open has no record for it,
        // which is what a real provider death looks like: the turn never closed.
        records.read(&of(started, Some("worker"), json!({"turn": 2})));
        assert!(
            !records.contradicts_a_death_of("worker"),
            "a record of an earlier turn was read as the record of the turn that died"
        );
        // And another member's record says nothing about this one.
        assert!(!records.contradicts_a_death_of("reviewer"));

        // A close with no opening is not a turn record this crate can attribute:
        // a death names no turn, so the turn it is about is the one its member had
        // open, and a member with none has nothing to reconcile against.
        let mut orphan = TurnRecords::default();
        orphan.read(&of(completed, Some("worker"), billed.clone()));
        assert!(!orphan.contradicts_a_death_of("worker"));

        // A turn that closed on nothing billed is not the record either: what
        // contradicts a death is a turn the provider was paid for.
        let mut unpaid = TurnRecords::default();
        unpaid.read(&of(started, Some("worker"), json!({"turn": 1})));
        for nothing in [
            json!({"turn": 1}),
            json!({"turn": 1, "usage": {}}),
            json!({"turn": 1, "usage": {"cost_usd": 0.0}}),
            json!({"turn": 1, "usage": {"output_tokens": "many"}}),
        ] {
            unpaid.read(&of(completed, Some("worker"), nothing));
        }
        assert!(!unpaid.contradicts_a_death_of("worker"));
        unpaid.read(&of(completed, Some("worker"), billed.clone()));
        assert!(unpaid.contradicts_a_death_of("worker"));

        // A producer that stamps no member is one member's stream as far as
        // anything here can tell, and both halves key under the same name.
        let mut unstamped = TurnRecords::default();
        unstamped.read(&of(started, None, json!({"turn": 1})));
        unstamped.read(&of(completed, None, billed.clone()));
        assert!(unstamped.contradicts_a_death_of(UNSTAMPED_MEMBER));

        // A label present and unreadable is refused rather than folded onto the
        // unstamped key: a stranger's record would otherwise contradict a real
        // member's death. Every way a label can be text and not a member name; one
        // that is not text at all refuses its line where the bus reader reads it.
        for label in [
            String::new(),
            "a name with spaces in it".to_string(),
            "worker\n".to_string(),
            "m".repeat(CLASSIFICATION_LIMIT + 1),
        ] {
            let mut unreadable = TurnRecords::default();
            let mut opened = of(started, None, json!({"turn": 1}));
            opened.labels.member = Some(label.clone());
            unreadable.read(&opened);
            let mut closed = of(completed, None, billed.clone());
            closed.labels.member = Some(label);
            unreadable.read(&closed);
            assert!(!unreadable.contradicts_a_death_of(UNSTAMPED_MEMBER));
            assert!(!unreadable.contradicts_a_death_of("worker"));
        }

        // Everything that says nothing about a turn is folded as nothing: another
        // producer's stream, and a kind with no turn on it.
        let mut beside = TurnRecords::default();
        let mut relayed = of(started, Some("worker"), json!({"turn": 1}));
        relayed.source = crate::event::Source::Vcs;
        beside.read(&relayed);
        beside.read(&of(started, Some("worker"), json!({})));
        beside.read(&of("member-heartbeat", Some("worker"), json!({"turn": 1})));
        beside.read(&of(completed, Some("worker"), billed));
        assert!(
            !beside.contradicts_a_death_of("worker"),
            "a record from another producer opened a turn for this one"
        );
    }

    /// A death the producer published settles under the word its liveness rule
    /// names, and a death the record contradicts settles under neither.
    ///
    /// The mapping, held beside the journeys that drive it: three inputs on one
    /// seam, and the whole point of the word is that they do not collapse.
    #[test]
    fn each_death_settles_under_the_word_its_own_rule_and_record_leave_it() {
        let failed = DispatchOutcome {
            succeeded: false,
            detail: "oneagentgraph: member 'worker' failed: the turn exited 0 without a report"
                .into(),
            ..DispatchOutcome::default()
        };
        let word = |death: &Death| {
            failed_task("build", &failed, None, death)
                .outcome
                .expect("a failed dispatch settles under a word")
        };
        assert_eq!(
            word(&Death::Published(MemberDeath {
                cause: "quota".into(),
                from_provider: true,
                detail: String::new(),
                attempted: Vec::new(),
            })),
            PROVIDER_FAILED
        );
        assert_eq!(
            word(&Death::Published(MemberDeath {
                cause: "timeout".into(),
                from_provider: false,
                detail: String::new(),
                attempted: Vec::new(),
            })),
            DISPATCH_DIED
        );
        // The record won: neither the event nor the sentence it exited on gets a
        // say, and no classification rides a settlement the record contradicts.
        let contradicted = failed_task("build", &failed, None, &Death::Contradicted);
        assert_eq!(contradicted.outcome.as_deref(), Some(TASK_FAILED));
        assert_eq!(contradicted.cause, None);
        // And a producer that published nothing settles exactly as it always did.
        assert_eq!(word(&Death::Unstated), TASK_FAILED);
    }

    /// The checked-in shape of a schema-6 run result.
    const RUN_RESULT_GOLDEN: &str = include_str!("../tests/golden/run-result-v6.json");

    use serde_json::Value;

    /// One node that settled `done` with nothing else to say about it.
    fn settled(id: &str) -> NodeResult {
        NodeResult {
            id: id.into(),
            status: NodeStatus::Done,
            outcome: None,
            landing: None,
            action: None,
            unblocks: Vec::new(),
            blocked_by: Vec::new(),
            branch: None,
            change_url: None,
            cause: None,
            head: None,
            remote: None,
            superseded_by: None,
        }
    }

    /// The document the golden pins, built through the types.
    ///
    /// Five nodes because each pins a case the wire has and the others do not.
    /// The landing has three — a change observed on its base, one that had not
    /// reached it, and a node with no change of its own, which carries no
    /// `landing` key at all — and a golden carrying one of them would pin a third
    /// of that change. The fourth is a dispatch that died: the one node carrying a
    /// `cause` and a `head`, which is what schema `4` added. The fifth is a node a
    /// `retry` superseded, which is what schema `5` added — the one node here that
    /// is not in the run's graph at all, and the one carrying `superseded_by`,
    /// which every other node omits. The sixth is a node that kept its branch,
    /// which is what schema `6` added: the one node carrying `remote`.
    fn run_result_golden() -> RunResult {
        RunResult {
            run_id: "golden".into(),
            state: GraphState::Complete,
            nodes: vec![
                NodeResult {
                    id: "merged".into(),
                    status: NodeStatus::Done,
                    outcome: Some("merged".into()),
                    landing: Some(Landing::Landed),
                    branch: Some("onepipeline/merged".into()),
                    ..settled("merged")
                },
                NodeResult {
                    id: "opened".into(),
                    status: NodeStatus::Done,
                    outcome: Some("change-open".into()),
                    landing: Some(Landing::Unlanded),
                    branch: Some("onepipeline/opened".into()),
                    change_url: Some("https://example.invalid/pull/7".into()),
                    ..settled("opened")
                },
                NodeResult {
                    id: "died".into(),
                    status: NodeStatus::Failed,
                    outcome: Some(DISPATCH_DIED.into()),
                    branch: Some("onepipeline/died".into()),
                    cause: Some("rate_limit".into()),
                    head: Some("0123456789abcdef0123456789abcdef01234567".into()),
                    ..settled("died")
                },
                settled("built"),
                NodeResult {
                    id: "replaced".into(),
                    status: NodeStatus::Cancelled,
                    outcome: Some(TASK_FAILED.into()),
                    branch: Some("onepipeline/replaced".into()),
                    superseded_by: Some("replaced-2".into()),
                    ..settled("replaced")
                },
                NodeResult {
                    id: "kept".into(),
                    status: NodeStatus::Done,
                    outcome: Some(PRESERVED.into()),
                    branch: Some("onepipeline/kept".into()),
                    head: Some("89abcdef0123456789abcdef0123456789abcdef".into()),
                    remote: Some("pushed".into()),
                    ..settled("kept")
                },
            ],
        }
    }

    /// The shape a run result is written as, pinned to the checked-in golden.
    #[test]
    fn a_schema_6_run_result_is_the_shape_the_golden_pins() {
        let rendered = serde_json::to_string_pretty(&run_result_golden()).expect("it serialises");
        assert_eq!(
            rendered.trim(),
            RUN_RESULT_GOLDEN.trim(),
            "the run result changed shape. If that was deliberate, bump \
             RUN_RESULT_SCHEMA_VERSION and update tests/golden/run-result-v6.json together"
        );
    }

    /// Both landings survive the wire, and a node with none carries no key.
    ///
    /// The omission is the half that has to be checked at the wire rather than
    /// through the types: `None` and `landed` are different values in Rust
    /// whatever the serializer does, but a `landing: null` key on a node that
    /// published nothing would have every consumer branching on a field that is
    /// always present and usually meaningless.
    #[test]
    fn a_schema_6_run_result_round_trips_and_omits_what_it_does_not_have() {
        let value = run_result_golden();
        let read: RunResult =
            serde_json::from_str(RUN_RESULT_GOLDEN).expect("the golden reads back into the types");
        assert_eq!(read, value);
        let again: RunResult =
            serde_json::from_str(&serde_json::to_string(&value).expect("it serialises"))
                .expect("it reads back");
        assert_eq!(again, value);

        let document: Value =
            serde_json::from_str(&serde_json::to_string(&value).expect("it serialises"))
                .expect("it is JSON");
        assert_eq!(document["nodes"][0]["landing"], json!("landed"));
        assert_eq!(document["nodes"][1]["landing"], json!("unlanded"));
        assert!(
            document["nodes"][2].get("landing").is_none(),
            "a node with no change to land carries a landing key anyway: {}",
            document["nodes"][2]
        );
        // And the same for the key schema `5` added: it is on the one node a
        // retry replaced and on none of the four the graph still holds, so a
        // consumer branches on its presence rather than on a field that is there
        // for every node and meaningless for most.
        assert_eq!(document["nodes"][4]["superseded_by"], json!("replaced-2"));
        for at in [0, 1, 2, 3, 5] {
            assert!(
                document["nodes"][at].get("superseded_by").is_none(),
                "a node nothing superseded carries a superseded_by key anyway: {}",
                document["nodes"][at]
            );
        }
        // And the key schema `6` added, on the one node that kept its branch.
        assert_eq!(document["nodes"][5]["remote"], json!("pushed"));
        for at in 0..5 {
            assert!(
                document["nodes"][at].get("remote").is_none(),
                "a node that kept no branch carries a remote key anyway: {}",
                document["nodes"][at]
            );
        }
    }

    /// The version is a decision, not an accident: it moves when the shape does,
    /// and the golden is named for the one it pins.
    #[test]
    fn the_run_result_schema_version_and_the_golden_name_the_same_number() {
        assert_eq!(RUN_RESULT_SCHEMA_VERSION, 6);
        let document: Value = serde_json::from_str(RUN_RESULT_GOLDEN).expect("the golden is JSON");
        assert_eq!(document["schema_version"], RUN_RESULT_SCHEMA_VERSION);
        assert!(
            document.get("round").is_none(),
            "the run's own result document names a round: {document}"
        );
        let written: Value = serde_json::from_str(
            &serde_json::to_string(&run_result_golden()).expect("it serialises"),
        )
        .expect("it is JSON");
        assert_eq!(written["schema_version"], RUN_RESULT_SCHEMA_VERSION);
    }

    /// Which version this build will read, and which it refuses by name.
    ///
    /// One number, unlike the additive bump that first recorded a landing: `2`
    /// and `1` were a *round's* result, and this document has no round to put
    /// theirs in. Read leniently either would be normalised into a run result
    /// that looks like every other, which is the shape of the defect the version
    /// exists to make visible — and a version *ahead* of this build cannot be
    /// read honestly at all, because it may state something there is no field
    /// for.
    #[test]
    fn only_this_build_s_run_result_version_reads_and_every_other_is_refused_by_name() {
        let document = serde_json::to_value(run_result_golden()).expect("it serialises");
        let edit = |document: &Value, each: &dyn Fn(&mut serde_json::Map<String, Value>)| {
            let mut copy = document.clone();
            each(copy.as_object_mut().expect("it is an object"));
            copy
        };

        // Above is a build that knows more than this one. `4` is this document
        // before it carried the nodes a retry superseded, `3` before it carried a
        // cause, `2` and `1` the per-round document that shape replaced, and `0` a
        // number this crate has never written, so each came from somewhere that is
        // not this contract.
        for outside in [RUN_RESULT_SCHEMA_VERSION + 1, 4, 3, 2, 1, 0] {
            let claimed = edit(&document, &|object| {
                object.insert("schema_version".into(), json!(outside));
            });
            let refused = serde_json::from_value::<RunResult>(claimed)
                .expect_err("a result this build never wrote was read as one it did");
            let refusal = refused.to_string();
            assert!(
                refusal.contains(&outside.to_string())
                    && refusal.contains(&RUN_RESULT_SCHEMA_VERSION.to_string()),
                "the refusal of {outside} names neither version: {refusal}"
            );
        }

        // A document with no key at all is the unversioned `1`, and is refused as
        // the missing field it is rather than defaulted into this shape.
        let unversioned = edit(&document, &|object| {
            object.remove("schema_version");
        });
        let refusal = serde_json::from_value::<RunResult>(unversioned)
            .expect_err("an unversioned result was read as this build's version")
            .to_string();
        assert!(
            refusal.contains("schema_version"),
            "the refusal of an unversioned result does not name the field: {refusal}"
        );
    }

    fn agent(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    /// A node whose budget no dispatch can run under settles instead of being
    /// launched with.
    ///
    /// Validation refuses one at every submission, so a node reaching here with
    /// a zero came from a graph validation never saw — a journal a stale build
    /// wrote, which `Graph::from_plan` folds without re-checking. The executor
    /// is the real [`LocalExecutor`], deliberately: if the refusal regressed, it
    /// would go looking for `oneagentgraph` rather than quietly running the node
    /// under the graph's own ceiling.
    #[test]
    fn a_node_whose_budget_no_dispatch_can_run_under_settles_rather_than_launching() {
        let (tx, rx) = std::sync::mpsc::channel();
        let node = Node {
            max_turns: Some(0),
            ..agent("build", &[])
        };
        let Ending::Settled(settlement) = execute_direct(
            &crate::executor::LocalExecutor,
            "demo",
            "graphs/node-scope.yaml",
            &node,
            &[],
            None,
            &CancellationToken::new(),
            &tx,
            &EndedDispatches::none(),
        ) else {
            panic!("a direct node opens no session, so nothing could have refused it one")
        };
        assert_eq!(settlement.status, NodeStatus::Failed);
        assert_eq!(settlement.outcome.as_deref(), Some("invalid-node"));
        let detail = settlement.detail.expect("the settlement says why");
        assert!(detail.contains("no turn at all"), "{detail}");
        assert!(
            rx.try_iter().count() == 0,
            "a node that was never dispatched reported turns"
        );
    }

    fn state_of(nodes: Vec<Node>, recorded: &[(&str, NodeStatus)]) -> RunState {
        let plan = Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: None,
            name: Some("demo".into()),
            concurrency: 4,
            tasks: nodes,
            export_edges: Vec::new(),
        };
        RunState {
            graph: Graph::from_plan(&plan),
            plan: Some(plan),
            recorded: recorded
                .iter()
                .map(|(id, status)| ((*id).to_string(), Recorded::At(*status)))
                .collect(),
            ..RunState::default()
        }
    }

    /// An envelope only addresses a turn when it carries both halves of the
    /// address the sibling's `interrupt` takes, and only when the sibling is who
    /// produced it: this crate's own events name a run that verb has never heard
    /// of.
    #[test]
    fn only_a_siblings_envelope_naming_a_run_and_a_member_addresses_a_turn() {
        let envelope = |source: crate::event::Source, run: Option<&str>, member: Option<&str>| {
            let mut labels = Labels {
                run_id: run.map(str::to_string),
                node: Some("build".into()),
                ..Labels::default()
            };
            if let Some(member) = member {
                labels.member = Some(member.into());
            }
            Envelope {
                v: crate::event::ENVELOPE_VERSION,
                ts: "2026-08-12T00:00:00.000Z".into(),
                stream: "oneagentgraph-1".into(),
                seq: 0,
                source,
                kind: crate::event::EventKind("turn-started".into()),
                dimensions: Default::default(),
                labels,
                payload: serde_json::Map::new(),
                artifacts: Vec::new(),
            }
        };
        use crate::event::Source;

        assert_eq!(
            addressed_by(&envelope(
                Source::Agentgraph,
                Some("node-scope-1786304152340-19"),
                Some("worker")
            )),
            TurnAddress::of("node-scope-1786304152340-19", "worker")
        );
        for unaddressable in [
            // This crate's own event, whose `run_id` is this run rather than a
            // graph run: sent to `interrupt` it would name a run that does not
            // exist, or worse, another one that does.
            envelope(Source::Pipeline, Some("demo"), Some("worker")),
            // A sibling's envelope missing either half of the address.
            envelope(Source::Agentgraph, Some("graph-1"), None),
            envelope(Source::Agentgraph, None, Some("worker")),
            envelope(Source::Agentgraph, Some("graph-1"), Some("   ")),
            envelope(Source::Agentgraph, Some(""), Some("worker")),
            // A member name that would name a path outside the run: the
            // sibling's own predicate refuses it, so this crate never sends it.
            envelope(Source::Agentgraph, Some("graph-1"), Some("../elsewhere")),
        ] {
            assert_eq!(
                addressed_by(&unaddressable),
                None,
                "{unaddressable:?} was read as an address"
            );
        }
    }

    #[test]
    fn a_blocked_node_names_the_ready_human_gating_it_transitively() {
        let human = Node {
            id: "approve".into(),
            kind: NodeKind::Human,
            task: Some("approve it".into()),
            ..Node::default()
        };
        let state = state_of(
            vec![
                human,
                agent("ship", &["approve"]),
                agent("after", &["ship"]),
            ],
            &[("approve", NodeStatus::Waiting)],
        );
        let statuses = state.statuses();
        assert_eq!(statuses["after"], NodeStatus::Blocked);
        assert_eq!(
            gating_humans(&state, &statuses, "after"),
            vec!["approve".to_string()]
        );
    }

    /// A decision point holds exactly the subtree that depends on it, and
    /// nothing else: an independent branch is not in `unblocks`, so nothing
    /// pauses it.
    #[test]
    fn a_waiting_human_holds_its_own_subtree_and_no_other_branch() {
        let human = Node {
            id: "approve".into(),
            kind: NodeKind::Human,
            task: Some("approve it".into()),
            deps: vec!["seed".into()],
            ..Node::default()
        };
        let state = state_of(
            vec![
                agent("seed", &[]),
                human,
                agent("ship", &["approve"]),
                agent("after", &["ship"]),
                agent("probe", &[]),
                agent("report", &["probe"]),
            ],
            &[("seed", NodeStatus::Done), ("approve", NodeStatus::Waiting)],
        );
        let statuses = state.statuses();
        let decisions = decisions_now(
            &state,
            &statuses,
            &ChannelState::new(&RunPaths::under(
                std::path::Path::new("/nonexistent"),
                "demo",
            )),
        );
        let held = decisions
            .get(&DecisionRef::Attestation("approve".into()))
            .expect("the human action holds");
        assert_eq!(held.kind, "attestation");
        assert_eq!(
            held.unblocks,
            vec!["ship".to_string(), "after".to_string()],
            "the decision held more than its own subtree"
        );
        let paused = paused_by(&decisions);
        assert!(
            !paused.contains("probe"),
            "an independent branch was paused"
        );
        assert!(
            !paused.contains("report"),
            "an independent branch was paused"
        );
    }

    /// Cleared, a decision releases exactly what it held — and says so once.
    /// The two references a decision can carry are the two things that clear
    /// one, and each spells itself: a surface reference can only be a surface's
    /// own id, and a node reference can only be a node's.
    #[test]
    fn a_decision_reference_spells_which_of_the_two_things_clears_it() {
        assert_eq!(
            DecisionRef::Attestation("approve".into()).as_wire(),
            "approve"
        );
        assert_eq!(DecisionRef::Surface(7).as_wire(), "surface:7");
    }

    /// A reference read back off a journal record is the one that was written.
    #[test]
    fn a_decision_reference_reads_back_as_the_thing_that_wrote_it() {
        for reference in [
            DecisionRef::Attestation("approve".into()),
            DecisionRef::Surface(7),
        ] {
            assert_eq!(DecisionRef::of_wire(&reference.as_wire()), reference);
        }
        // A node whose name merely starts like the other spelling is still a
        // node: the id would have to carry the separator, which validation
        // refuses.
        assert_eq!(
            DecisionRef::of_wire("surface-check"),
            DecisionRef::Attestation("surface-check".into())
        );
    }

    #[test]
    fn a_decision_is_reported_when_it_begins_holding_and_again_when_it_releases() {
        let root = std::env::temp_dir().join(format!("onepipeline-decisions-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);

        let decision = Decision {
            reference: DecisionRef::Attestation("approve".into()),
            kind: "attestation".into(),
            unblocks: vec!["ship".into()],
        };
        let mut held = BTreeMap::new();
        let pending: BTreeMap<DecisionRef, Decision> = [(
            DecisionRef::Attestation("approve".to_string()),
            decision.clone(),
        )]
        .into();

        report_decisions(&paths, &mut journal, &pending, &mut held).expect("reported");
        // Reported once: a decision that has not changed is not re-announced on
        // every pass of a loop that wakes forty times a second.
        report_decisions(&paths, &mut journal, &pending, &mut held).expect("reported");
        report_decisions(&paths, &mut journal, &BTreeMap::new(), &mut held).expect("reported");

        let kinds: Vec<String> = journal::read(&paths.journal())
            .iter()
            .map(|event| event.kind.0.clone())
            .collect();
        assert_eq!(
            kinds,
            vec![
                journal::PipelineKind::DecisionPending.as_str().to_string(),
                journal::PipelineKind::DecisionCleared.as_str().to_string(),
            ]
        );
        let cleared = &journal::read(&paths.journal())[1];
        assert_eq!(cleared.payload["released"], json!(["ship"]));
        assert_eq!(cleared.labels.node.as_deref(), Some("approve"));
        assert_eq!(cleared.labels.round, None, "a round was stamped");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_node_is_announced_ready_once_and_again_when_it_becomes_ready_again() {
        let root = std::env::temp_dir().join(format!("onepipeline-ready-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let mut announced = BTreeSet::new();

        let ready: BTreeMap<String, NodeStatus> = [("build".to_string(), NodeStatus::Ready)].into();
        let running: BTreeMap<String, NodeStatus> =
            [("build".to_string(), NodeStatus::Running)].into();
        announce_ready(&paths, &mut journal, &ready, &mut announced).expect("announced");
        announce_ready(&paths, &mut journal, &ready, &mut announced).expect("announced");
        announce_ready(&paths, &mut journal, &running, &mut announced).expect("announced");
        announce_ready(&paths, &mut journal, &ready, &mut announced).expect("announced");

        assert_eq!(
            journal::read(&paths.journal()).len(),
            2,
            "a node was announced ready more than once per time it became ready"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a dispatch is composed with is answered off the projected state —
    /// the records [`RunState::recalled`] keeps whole — and never off the store,
    /// for a node nobody noted, a node a note was read or carried for, and a
    /// replacement composed from the node it supersedes.
    ///
    /// The bound is measured rather than inferred: a run of a hundred nodes was
    /// paying a whole-journal read per dispatch, and no view of the run shows
    /// that. Driven over a real run directory, through the real journal writer and
    /// the real fold, and read through the thread's own account of the store's
    /// bytes.
    #[test]
    fn a_dispatch_is_composed_with_its_notes_off_the_fold_without_reading_the_store() {
        let root = std::env::temp_dir().join(format!("onepipeline-notes-at-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let delivered =
            |node: &str, reached: crate::note::Reached| edits::Operation::NoteDelivered {
                node: node.into(),
                addressee: crate::note::Addressee::Worker,
                text: "stop re-running the judged tier"
                    .parse()
                    .expect("a usable note"),
                criterion: None,
                shown_to: reached.shown_at_delivery().to_vec(),
                routed_to: reached.routed_to().to_vec(),
                reached,
                envelope: None,
                index: None,
                provenance: crate::provenance::Provenance::Manager,
                offer: None,
                undelivered: None,
            };
        let commit = |journal: &mut Journal, operations: &[edits::Operation]| {
            journal
                .emit(
                    journalled_as(operations),
                    journal::labels(&paths.run, None),
                    journal::payload(&[
                        ("author", json!(crate::channel::Author::planner())),
                        ("operations", json!(operations)),
                        ("operation_kinds", json!(operation_kinds(operations))),
                    ]),
                )
                .expect("the commit is recorded");
        };
        // `noted` was dispatched and a live turn of it took a note; `owed` was
        // never dispatched and a note is carried to it; `fresh` is a node the run
        // has said nothing about; and `noted-2` is the replacement a `retry` of
        // `noted` names.
        journal
            .emit(
                journal::PipelineKind::NodeDispatched,
                journal::labels(&paths.run, Some("noted")),
                journal::payload(&[("attempt", json!(1))]),
            )
            .expect("the dispatch is recorded");
        commit(
            &mut journal,
            &[delivered(
                "noted",
                crate::note::Reached::Worker { turn: None },
            )],
        );
        commit(
            &mut journal,
            &[delivered(
                "owed",
                crate::note::Reached::Carried { reason: None },
            )],
        );
        commit(
            &mut journal,
            &[edits::Operation::RetryRequested {
                node: "noted".into(),
                replacement: "noted-2".into(),
                reset: vec![],
            }],
        );
        let state = projection::fold(&journal::read(&paths.journal()));

        let measured = |node: &str| {
            let before = ledger::bytes_read();
            let at = notes_at_dispatch(&paths, &state, node).expect("the record reads");
            let texts = |notes: &[crate::note::RecordedNote]| -> Vec<String> {
                notes
                    .iter()
                    .map(|note| note.text.as_str().to_string())
                    .collect()
            };
            (
                ledger::bytes_read() - before,
                texts(&at.spent),
                texts(&at.carried_in),
            )
        };
        let (bytes, spent, carried) = measured("fresh");
        assert_eq!(
            (bytes, spent, carried),
            (0, vec![], vec![]),
            "a node nothing was recorded about had the store read for its notes"
        );
        let (bytes, spent, carried) = measured("owed");
        assert_eq!(bytes, 0, "a carried note had the store read for it");
        assert_eq!(spent, Vec::<String>::new());
        assert_eq!(carried, vec!["stop re-running the judged tier".to_string()]);
        let (bytes, spent, carried) = measured("noted");
        assert_eq!(bytes, 0, "a read note had the store read for it");
        assert_eq!(spent, vec!["stop re-running the judged tier".to_string()]);
        assert_eq!(carried, Vec::<String>::new());
        // The replacement was never dispatched and holds no note of its own; what
        // it spends is what stood for the node it supersedes.
        let (bytes, spent, carried) = measured("noted-2");
        assert_eq!(
            bytes, 0,
            "a replacement had the store read for the superseded node's notes"
        );
        assert_eq!(spent, vec!["stop re-running the judged tier".to_string()]);
        assert_eq!(carried, Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The json block one divergence entry carries, which is the source a
    /// consumer in another repository reads these names out of.
    fn divergence_block(number: &str) -> Value {
        let record = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with(number))
            .unwrap_or_else(|| panic!("the record still carries entry {number}"));
        entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .unwrap_or_else(|| panic!("entry {number} carries the json block this test drives"))
    }

    /// Which kind an accepted command is journalled under, and the field that
    /// says what it committed, are the ones the divergence record proposes.
    ///
    /// `Operation::commits_a_change` is what decides the kind, and it is private
    /// vocabulary — so `tests/contract.rs`, which drives the public surface,
    /// cannot reach it, and entry 65 is the only place the split is written down.
    /// Both directions: an operation that stops being a report without a line
    /// there fails here, and so does a name the entry carries that no operation
    /// answers to.
    #[test]
    fn the_kind_an_accepted_command_is_journalled_under_is_the_one_entry_65_names() {
        let block = divergence_block("65.");

        // **One of every variant**, so a variant that changes its answer — or a
        // variant added without one — fails here rather than leaving the entry
        // describing a classification this build no longer makes. The list is
        // held to the enum by `every_operation_variant_is_classified` in
        // `src/edits.rs`, which counts it against the enum's own serialization.
        let node = || "later".to_string();
        let every = [
            edits::Operation::FindingRaised {
                node: None,
                message: "the branch has no commits yet".into(),
                blocking: false,
            },
            edits::Operation::CompletionRequested {
                reason: "publication verified".into(),
            },
            edits::Operation::NodeSetsReplaced {
                node: node(),
                sets: vec!["members.worker.agent.model=selected".into()],
            },
            edits::Operation::RunNodeSetsReplaced {
                sets: vec!["members.worker.agent.model=run".into()],
            },
            edits::Operation::NodeAdded {
                node: Box::new(crate::plan::Node {
                    id: node(),
                    ..crate::plan::Node::default()
                }),
                retry_of: None,
            },
            edits::Operation::EdgeAdded {
                from: "slow".into(),
                to: node(),
                target: None,
            },
            edits::Operation::EdgeRemoved {
                from: "slow".into(),
                to: node(),
            },
            edits::Operation::NodeDropped {
                node: node(),
                dependents: crate::channel::Dependents::Detach,
            },
            edits::Operation::Reparent {
                consumes: Default::default(),
                node: node(),
                from: vec![],
                to: vec!["slow".into()],
            },
            edits::Operation::RetryRequested {
                node: node(),
                replacement: "later2".into(),
                reset: vec![],
            },
            edits::Operation::NodeParked {
                node: node(),
                by: crate::channel::Author::planner(),
                reason: Some("the disk is full".into()),
            },
            edits::Operation::NodeRequeued {
                node: node(),
                amend: None,
            },
            edits::Operation::HumanAttested { node: node() },
            edits::Operation::SettledFromEvidence {
                node: node(),
                outcome: crate::channel::SettleOutcome::Done,
                evidence: "the change merged".into(),
            },
            edits::Operation::LandingFromEvidence {
                node: node(),
                landing: "merged".into(),
            },
            edits::Operation::TaskAmended {
                node: node(),
                text: "the corrected criterion".into(),
                envelope: None,
                index: None,
                provenance: crate::provenance::Provenance::Manager,
            },
            edits::Operation::ContextAdded {
                node: node(),
                note: "the fixture moved".into(),
                delivery: edits::Delivery::Deferred,
            },
            edits::Operation::NoteDelivered {
                node: node(),
                addressee: crate::note::Addressee::Worker,
                text: "the fixture moved".parse().expect("a usable note"),
                criterion: None,
                reached: crate::note::Reached::Carried { reason: None },
                shown_to: Vec::new(),
                routed_to: Vec::new(),
                envelope: None,
                index: None,
                provenance: crate::provenance::Provenance::Manager,
                offer: None,
                undelivered: None,
            },
            edits::Operation::NoteWithdrawn {
                node: node(),
                envelope: 3,
                index: 0,
                reason: crate::note::WithdrawalReason::try_from(
                    "the fixture moved back".to_string(),
                )
                .expect("a reason"),
                from: crate::note::WithdrawnFrom::Carried,
                text: "the fixture moved".parse().expect("a usable note"),
                alike_after: 0,
            },
            edits::Operation::ReworkRequested {
                node: node(),
                replacement: "later-rework-1".into(),
                reason: "review asked for it".into(),
                instruction: "retry instead".into(),
                comments: vec![],
                title: None,
            },
            edits::Operation::Retitled {
                node: node(),
                from: Some("feat: before".into()),
                to: "fix: after".into(),
                reason: "the title was unverified".into(),
            },
            edits::Operation::DeclineApplied {
                node: node(),
                comments: vec![],
                reason: "out of scope".into(),
                replies: vec![],
            },
        ];
        assert_eq!(
            every.iter().map(edits::Operation::kind).collect::<Vec<_>>(),
            edits::every_operation_kind(),
            "the classification above is not one of every operation this build can commit"
        );
        let reports: Vec<String> = every
            .iter()
            .filter(|operation| !operation.commits_a_change())
            .map(edits::Operation::kind)
            .collect();
        assert_eq!(
            reports,
            serde_json::from_value::<Vec<String>>(block["reporting_operations"].clone())
                .expect("entry 65 names the operations it calls reports")
        );

        // And the kind each lands under, decided by the same function the
        // reconciler and `reply` both journal through.
        assert_eq!(
            journalled_as(&every[..2]).as_str(),
            serde_json::from_value::<Vec<String>>(block["event_kinds"].clone())
                .expect("entry 65 names the kind it adds")[0]
        );
        assert_eq!(
            journalled_as(&every[2..]),
            journal::PipelineKind::EditCommitted
        );
        assert_eq!(
            serde_json::from_value::<Vec<String>>(block["carried_on"].clone())
                .expect("entry 65 names which records carry the field"),
            vec![
                journal::PipelineKind::EditCommitted.as_str().to_string(),
                journal::PipelineKind::CommandAccepted.as_str().to_string(),
            ]
        );

        // The field is written under the name the entry states, and carries every
        // operation's kind in the order it was committed — none omitted, and none
        // rewritten.
        let field = block["operation_kinds_field"]
            .as_str()
            .expect("entry 65 names the field");
        let payload = journal::payload(&[(field, json!(operation_kinds(&every)))]);
        assert_eq!(payload[field], json!(edits::every_operation_kind()));
    }

    /// A journal payload is an object: a value serializing as anything else is
    /// refused rather than written as a record with no payload.
    #[test]
    fn a_payload_that_is_not_an_object_is_refused_rather_than_written_empty() {
        let written = payload_of(&crate::payload::TitleUnverified {
            node: "a".into(),
            title: "feat: a".into(),
            reason: "nothing checked it".into(),
        })
        .expect("a declared payload is an object");
        assert_eq!(written["node"], "a");
        let refused = payload_of(&"a string").expect_err("a string is no payload");
        assert!(refused.to_string().contains("serialized as"), "{refused}");
        let unserializable = std::collections::BTreeMap::from([(vec![1u8], 1u8)]);
        let refused = payload_of(&unserializable).expect_err("a map keyed by bytes is no JSON");
        assert!(
            refused.to_string().contains("did not serialize"),
            "{refused}"
        );
    }

    /// The word each command of a refused envelope is answered with — including
    /// the one that is not about the run's record at all.
    ///
    /// [`deliver_envelope`] states the window this covers: a note a conversation
    /// **took**, and a later command of the same envelope refused after that. The
    /// envelope journals nothing either way, so the only thing that tells a
    /// manager the note landed is the word its own entry carries — and a manager
    /// reading `validated` there resends an envelope that hands the note over a
    /// second time.
    ///
    /// A unit test rather than a journey because that window cannot be arranged
    /// against this repository's doubles: it needs one node with a live
    /// conversation that accepts a note and, in the same run and the same
    /// envelope, a second node whose member has settled — and the harness double
    /// holds every turn of a run on one shared gate, so a run cannot have one of
    /// each at once. What is driven end to end is everything either side of it:
    /// `a_note_to_a_node_with_no_conversation_refuses_before_any_note_of_it_is_offered`
    /// for the refusals that are decided before any delivery, and
    /// `a_note_arriving_after_the_dispatch_has_completed_is_refused_and_recorded`
    /// for a conversation refusing one.
    #[test]
    fn a_refused_envelope_answers_a_delivered_note_differently_from_an_untouched_command() {
        let note = |id: &str| Command::Note {
            id: id.into(),
            addressee: crate::note::Addressee::Worker,
            text: "the fixture moved".parse().expect("a usable note"),
            criterion: None,
            deliver: crate::channel::Deliver::Live,
            persist: true,
            delivery_timeout_seconds: None,
        };
        let read = |reached| {
            Ok(Delivery::Committed(note_record(
                "read",
                crate::note::Addressee::Worker,
                &"the fixture moved".parse().expect("a usable note"),
                None,
                reached,
            )))
        };
        let commands = [
            note("read"),
            note("carried"),
            Command::Amend {
                id: "later".into(),
                text: "the corrected criterion".into(),
            },
            note("refused"),
        ];
        let evaluated = vec![
            // A party of this conversation has read it, and cannot unread it.
            read(crate::note::Reached::Worker { turn: None }),
            // Nothing read this one: it is owed to a dispatch that has not
            // started, and the envelope's refusal takes it back whole.
            read(crate::note::Reached::Carried { reason: None }),
            // A graph command commits in the journal phase, which this envelope
            // never reaches.
            Ok(Delivery::Committed(Vec::new())),
            Err(Error::Refused(
                "note: node 'refused': nobody took it".into(),
            )),
        ];

        let answered = refused_envelope(7, &commands, &evaluated);
        assert!(!answered.applied, "{answered:?}");
        let words: Vec<crate::channel::CommandVerdict> = answered
            .results
            .iter()
            .map(|result| result.outcome)
            .collect();
        assert_eq!(
            words,
            vec![
                crate::channel::CommandVerdict::Delivered,
                crate::channel::CommandVerdict::Validated,
                crate::channel::CommandVerdict::Validated,
                crate::channel::CommandVerdict::Refused,
            ]
        );

        // And the sentence beside the delivered one says the thing the word is
        // for: that nothing of it is recorded, and that resending it is not free.
        let delivered = answered.results[0]
            .reason
            .as_deref()
            .expect("the delivered note carries a reason");
        assert!(
            delivered.contains("reached the conversation")
                && delivered.contains("nothing of it is in the run's record")
                && delivered.contains("a second time"),
            "the delivered note's entry does not say what it costs to resend: {delivered}"
        );
        // Where the untouched one says the opposite, which is what makes the two
        // worth telling apart.
        let untouched = answered.results[1]
            .reason
            .as_deref()
            .expect("the untouched command carries a reason");
        assert!(
            untouched.contains("this command validated")
                && untouched.contains("command 3 ('note')")
                && untouched.contains("resend this one on its own"),
            "the untouched command's entry does not name what refused around it: {untouched}"
        );
    }

    /// The four reasons and their fields are the ones the divergence record
    /// proposes, and a consumer in another repository reads.
    ///
    /// They are private vocabulary, so `tests/contract.rs` — which drives the
    /// public surface — cannot reach them, and the entry proposing them is the
    /// only place they are written down. Both directions: a field added here
    /// without a line there fails, and so does one the entry names that this
    /// enum no longer carries.
    #[test]
    fn the_hold_reasons_are_the_ones_the_divergence_record_names() {
        let block = divergence_block("55.");
        // The fifth reason is entry 82's, whose block carries one entry rather
        // than a field list: its keys are the fields.
        let workspace = divergence_block("82.")["hold"].clone();

        // One of each, so every variant's own payload is read rather than a list
        // of names kept beside them.
        let reasons = [
            HoldReason::Dependencies {
                blocking: vec!["build".into()],
            },
            HoldReason::Concurrency {
                ahead: vec!["build".into()],
                limit: 1,
            },
            HoldReason::Decision {
                reference: DecisionRef::Surface(7),
            },
            HoldReason::Release {
                awaiting: vec!["build".into()],
            },
            HoldReason::Workspace(
                crate::pool::WorkspaceHold::of_payload(&workspace)
                    .expect("entry 82's hold entry reads"),
            ),
        ];
        let mine: Vec<String> = reasons
            .iter()
            .map(|reason| {
                reason.payload()["kind"]
                    .as_str()
                    .expect("a kind")
                    .to_string()
            })
            .collect();
        let mut named: Vec<String> = serde_json::from_value(block["reason_kinds"].clone())
            .expect("entry 55 names its kinds");
        named.push(workspace["kind"].as_str().expect("a kind").to_owned());
        assert_eq!(mine, named);

        for reason in &reasons {
            let payload = reason.payload();
            let kind = payload["kind"].as_str().expect("a kind");
            let fields: Vec<String> = match kind {
                crate::pool::HOLD_KIND => workspace
                    .as_object()
                    .expect("an object")
                    .keys()
                    .filter(|key| *key != "kind")
                    .cloned()
                    .collect(),
                _ => serde_json::from_value(block["fields"][kind].clone())
                    .unwrap_or_else(|e| panic!("entry 55 names {kind}'s fields: {e}")),
            };
            let carried: Vec<String> = payload
                .as_object()
                .expect("an object")
                .keys()
                .filter(|key| *key != "kind")
                .cloned()
                .collect();
            assert_eq!(carried, fields, "{kind}");
        }
        // And the two payload keys the record itself is read by.
        assert_eq!(block["held_payload"], json!("reasons"));
        assert_eq!(block["unheld_payload"], json!("released"));
        assert_eq!(
            serde_json::from_value::<Vec<String>>(block["event_kinds"].clone())
                .expect("entry 55 names its kinds"),
            vec![
                journal::PipelineKind::NodeHeld.as_str(),
                journal::PipelineKind::NodeUnheld.as_str()
            ]
        );
    }

    /// Two reasons at once are two entries of one record, and losing one of them
    /// leaves a record carrying only the other.
    #[test]
    fn a_hold_is_written_when_it_begins_when_it_changes_and_when_it_clears() {
        let root = std::env::temp_dir().join(format!("onepipeline-holds-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let mut reported = BTreeMap::new();

        let both: BTreeMap<String, Vec<HoldReason>> = [(
            "ship".to_string(),
            vec![
                HoldReason::Dependencies {
                    blocking: vec!["build".into()],
                },
                HoldReason::Concurrency {
                    ahead: vec!["build".into()],
                    limit: 1,
                },
            ],
        )]
        .into();
        let one: BTreeMap<String, Vec<HoldReason>> = [(
            "ship".to_string(),
            vec![HoldReason::Concurrency {
                ahead: vec!["build".into()],
                limit: 1,
            }],
        )]
        .into();

        report_holds(&paths, &mut journal, &both, &mut reported).expect("reported");
        // Said once. A hold that has not changed says nothing on the passes an
        // arriving envelope or a settled sibling wakes the loop for.
        report_holds(&paths, &mut journal, &both, &mut reported).expect("reported");
        report_holds(&paths, &mut journal, &one, &mut reported).expect("reported");
        report_holds(&paths, &mut journal, &one, &mut reported).expect("reported");
        report_holds(&paths, &mut journal, &BTreeMap::new(), &mut reported).expect("reported");
        // And nothing at all for a node that was never held.
        report_holds(&paths, &mut journal, &BTreeMap::new(), &mut reported).expect("reported");

        let written = journal::read(&paths.journal());
        let kinds: Vec<String> = written.iter().map(|event| event.kind.0.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                journal::PipelineKind::NodeHeld.as_str(),
                journal::PipelineKind::NodeHeld.as_str(),
                journal::PipelineKind::NodeUnheld.as_str(),
            ]
        );
        assert!(written
            .iter()
            .all(|event| event.labels.node.as_deref() == Some("ship")));
        assert_eq!(
            written[0].payload["reasons"],
            json!([
                { "kind": "dependencies", "blocking": ["build"] },
                { "kind": "concurrency", "ahead": ["build"], "limit": 1 },
            ]),
            "a node held two ways carries one entry per reason in one record"
        );
        assert_eq!(
            written[1].payload["reasons"],
            json!([{ "kind": "concurrency", "ahead": ["build"], "limit": 1 }]),
            "ceasing to be held one way leaves only the reason that remains"
        );
        assert_eq!(
            written[2].payload["released"],
            json!([{ "kind": "concurrency", "ahead": ["build"], "limit": 1 }])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the loop is holding and why, over the shapes a reader has to be able
    /// to tell apart.
    #[test]
    fn a_node_no_stated_reason_holds_carries_nothing_and_the_rest_name_theirs() {
        let mut state = state_of(
            vec![
                agent("build", &[]),
                agent("ship", &["build"]),
                Node {
                    kind: NodeKind::Human,
                    ..agent("approve", &[])
                },
                agent("after", &["approve"]),
                agent("spare", &[]),
            ],
            &[("approve", NodeStatus::Waiting)],
        );
        state.graph.concurrency = 1;
        let statuses = state.statuses();
        // One dispatch in flight, which is the run's whole concurrency.
        let in_flight: BTreeMap<String, Dispatch> = [(
            "build".to_string(),
            Dispatch {
                node: agent("build", &[]),
                cancel: CancellationToken::new(),
                started: Instant::now(),
                last_progress: Instant::now(),
                reported_quiet: false,
                control: None,
                presentations: crate::note::Presentations::default(),
                subject: crate::lifecycle::Subject::default(),
            },
        )]
        .into();
        let decisions: BTreeMap<DecisionRef, Decision> = [(
            DecisionRef::Attestation("approve".into()),
            Decision {
                reference: DecisionRef::Attestation("approve".into()),
                kind: "attestation".into(),
                unblocks: vec!["after".into()],
            },
        )]
        .into();
        let awaiting: BTreeMap<String, Vec<String>> =
            [("spare".to_string(), vec!["build".to_string()])].into();

        let held_workspace: BTreeMap<String, crate::pool::WorkspaceHold> = [(
            "later".to_string(),
            crate::pool::WorkspaceHold {
                identity: "github.com/owner/service".into(),
                pool: 1,
                slots: 1,
                idle: 0,
                maintaining: 0,
                overflow: onevcs::Bound::Bounded(0),
                overflow_in_use: 0,
            },
        )]
        .into();

        let holds = holds_now(
            &state,
            &statuses,
            &in_flight,
            &decisions,
            &awaiting,
            &held_workspace,
            &BTreeMap::new(),
        );

        // The node in flight is what the loop *is* running, and the human action
        // is waiting on a person rather than on this loop. Neither is held.
        assert_eq!(holds.get("build"), None);
        assert_eq!(holds.get("approve"), None);
        // Behind the one dispatch this run's concurrency allows, and behind the
        // dependency that dispatch is.
        assert_eq!(
            holds.get("ship"),
            Some(&vec![HoldReason::Dependencies {
                blocking: vec!["build".into()]
            }]),
            "a node whose dependency is running is held by the dependency"
        );
        // Two reasons at once: the attestation holds the subtree, and the
        // dependency it is has not settled `done`.
        assert_eq!(
            holds.get("after"),
            Some(&vec![
                HoldReason::Dependencies {
                    blocking: vec!["approve".into()]
                },
                HoldReason::Decision {
                    reference: DecisionRef::Attestation("approve".into())
                },
            ])
        );
        // Ready, nothing depends on it, and the run has no slot for it — plus
        // the release it adopts has not happened.
        assert_eq!(
            holds.get("spare"),
            Some(&vec![
                HoldReason::Concurrency {
                    ahead: vec!["build".into()],
                    limit: 1,
                },
                HoldReason::Release {
                    awaiting: vec!["build".into()]
                },
            ])
        );
    }

    /// A dependency in another run is named as the graph names it, and one a
    /// `drop` detached holds nothing.
    #[test]
    fn a_cross_dag_dependency_that_has_not_settled_is_named_as_the_plan_wrote_it() {
        let mut state = state_of(vec![agent("ship", &["run:other#build", "gone"])], &[]);
        let statuses = state.statuses();
        let holds = holds_now(
            &state,
            &statuses,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert_eq!(
            holds.get("ship"),
            Some(&vec![HoldReason::Dependencies {
                blocking: vec!["run:other#build".into()]
            }]),
            "a dependency the graph no longer holds was detached and holds nothing"
        );

        // And once that upstream settles, the loop is not holding it at all: it
        // is dispatchable and merely awaiting the pass that starts it.
        state
            .cross_dag
            .insert("run:other#build".into(), NodeStatus::Done);
        let statuses = state.statuses();
        assert_eq!(
            holds_now(
                &state,
                &statuses,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &BTreeMap::new()
            )
            .get("ship"),
            None
        );
    }

    /// The loop's own pacing: paced work is due at once and then on its interval,
    /// and a wait with nothing to wait for is unbounded rather than a spin.
    #[test]
    fn paced_work_is_due_once_and_then_on_its_interval() {
        assert!(due(None, Duration::from_secs(1)), "the first pass does it");
        assert_eq!(until_due(None, Duration::from_secs(1)), Duration::ZERO);
        let now = Instant::now();
        assert!(!due(Some(now), Duration::from_secs(60)));
        assert!(until_due(Some(now), Duration::from_secs(60)) > Duration::from_secs(50));
        assert!(
            due(Some(now), Duration::ZERO),
            "a zero interval is always due"
        );

        // Nothing in flight is no deadline of the loop's own, so it waits on the
        // channel alone rather than on a timer it invented.
        assert_eq!(
            next_quiet(&BTreeMap::new(), Duration::from_secs(2_400)),
            Duration::MAX
        );
        let in_flight: BTreeMap<String, Dispatch> = [(
            "build".to_string(),
            Dispatch {
                node: agent("build", &[]),
                cancel: CancellationToken::new(),
                started: now,
                last_progress: now,
                reported_quiet: false,
                control: None,
                presentations: crate::note::Presentations::default(),
                subject: crate::lifecycle::Subject::default(),
            },
        )]
        .into();
        let next = next_quiet(&in_flight, Duration::from_secs(2_400));
        assert!(
            next > Duration::from_secs(2_000) && next <= Duration::from_secs(2_400),
            "{next:?}"
        );
    }

    /// `tests/e2e/time_scale.rs` carries its own copy of [`DEFAULT_STALL_AFTER_SECONDS`],
    /// because this module is private, and its journey compares the scaled figure the binary
    /// reports, which whole-second rounding at a thousandth cannot tell from a neighbouring
    /// default. This reads the copy out of the suite's source and holds it exact.
    #[test]
    fn the_suites_copy_of_the_shipped_stall_threshold_is_this_one() {
        let suite = include_str!("../tests/e2e/time_scale.rs");
        let declaration = "const SHIPPED_STALL_AFTER: u64 = ";
        let start = suite
            .find(declaration)
            .expect("tests/e2e/time_scale.rs declares SHIPPED_STALL_AFTER")
            + declaration.len();
        let copied: u64 = suite[start..]
            .split(';')
            .next()
            .expect("the declaration ends in a semicolon")
            .trim()
            .replace('_', "")
            .parse()
            .expect("SHIPPED_STALL_AFTER is a plain integer literal");
        assert_eq!(copied, DEFAULT_STALL_AFTER_SECONDS);
    }

    #[test]
    fn the_stall_threshold_falls_back_when_the_environment_is_unusable() {
        // Read through the same helper the loop uses, so an unusable value
        // cannot silently disable the watch it configures.
        assert!(stall_after_seconds() > 0);
    }

    #[test]
    fn a_node_names_its_own_agent_graph_or_takes_the_shipped_default() {
        let pinned = oneagentgraph::config::ConfigRef("./custom.yaml".into());
        assert_eq!(node_graph(Some(&pinned), "default"), pinned);
        assert_eq!(node_graph(None, "default").0, "default");
    }

    #[test]
    fn only_the_commands_that_stop_a_dispatch_name_a_node_to_cancel() {
        assert_eq!(
            cancelled_by(&Command::Cancel {
                id: "a".into(),
                reason: None
            }),
            vec!["a".to_string()]
        );
        assert_eq!(
            cancelled_by(&Command::Drop {
                id: "a".into(),
                dependents: crate::channel::Dependents::Detach,
                reason: None,
                close_change_request: false,
            }),
            vec!["a".to_string()]
        );
        assert!(cancelled_by(&Command::Complete { reason: "r".into() }).is_empty());
    }

    #[test]
    fn dispatch_labels_carry_only_the_reserved_keys_and_never_a_round() {
        let labels = dispatch_labels("demo", "build", Some("implement"), Some("engineer"));
        assert_eq!(labels.run_id.as_deref(), Some("demo"));
        assert_eq!(labels.node.as_deref(), Some("build"));
        assert_eq!(labels.step.as_deref(), Some("implement"));
        assert_eq!(labels.round, None, "a dispatch was stamped with a round");
        assert!(labels.extra.is_empty());
    }

    /// A turn the stream relayed while its note's answer was on its way is read
    /// once the answer is recorded — after the delivery, and whether or not the
    /// dispatch is still in flight by then.
    ///
    /// The live half, a turn relayed ahead of the answer and shown after it, is
    /// what `tests/note`'s held-turn journey records. What no journey can order is
    /// the dispatch settling in between, because the conversation answers before
    /// it opens the turn that could end it; so this drives that order through the
    /// real journal writer, with nothing in flight.
    #[test]
    fn a_turn_relayed_before_its_notes_answer_is_shown_after_it_with_the_dispatch_gone() {
        let root = std::env::temp_dir().join(format!("onepipeline-witnessed-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let reached = crate::note::Reached::Worker { turn: None };
        let operations = [edits::Operation::NoteDelivered {
            node: "build".into(),
            addressee: crate::note::Addressee::Worker,
            text: "stop".parse().expect("a usable note"),
            criterion: None,
            shown_to: reached.shown_at_delivery().to_vec(),
            routed_to: reached.routed_to().to_vec(),
            reached,
            envelope: None,
            index: None,
            provenance: crate::provenance::Provenance::Manager,
            offer: None,
            undelivered: None,
        }];
        let opened = |node: &str, at: u64, turn: u64| Envelope {
            v: 1,
            ts: sys::rfc3339_from_millis(at),
            stream: "node-scope-1".into(),
            seq: turn,
            source: crate::event::Source::Agentgraph,
            kind: crate::event::EventKind(
                oneagentgraph::event::EventKind::TurnStarted.as_str().into(),
            ),
            dimensions: Default::default(),
            labels: journal::labels("demo", Some(node)),
            payload: journal::payload(&[
                ("turn", json!(turn)),
                ("role", json!("assistant")),
                ("origin", json!("delivered")),
                (
                    "instruction",
                    json!("## Notes delivered to you during this run\n\n- stop"),
                ),
                ("started_at", json!(sys::rfc3339_from_millis(at))),
            ]),
            artifacts: Vec::new(),
        };
        // A turn from before the note was offered, and one of another node's, are
        // no presentation of it; the turn that opened on it is.
        let witnessed = [
            opened("build", 900, 1),
            opened("other", 1_100, 2),
            opened("build", 1_200, 3),
        ];

        watch_presentations(
            &paths,
            &mut journal,
            &operations,
            &mut BTreeMap::new(),
            Presented {
                offered_at: 1_000,
                envelope: 7,
            },
            &witnessed,
        )
        .expect("the presentation is recorded");

        let shown: Vec<Envelope> = journal::read(&paths.journal())
            .into_iter()
            .filter(|envelope| envelope.kind.0 == "note-shown")
            .collect();
        let [shown] = &shown[..] else {
            panic!("the run recorded {} presentations, not one", shown.len());
        };
        assert_eq!(shown.labels.node.as_deref(), Some("build"));
        assert_eq!(shown.payload["party"], json!("worker"));
        assert_eq!(shown.payload["turn"], json!(3));
        // Named by the envelope that delivered it, which is what a driver taking
        // the run over reads to know the note is not owed again.
        assert_eq!(shown.payload["envelope"], json!(7));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A note carried into a re-dispatch is shown by that attempt's opening turn
    /// and the judge's answer to it even where the loop applies the re-dispatch
    /// only after the turn has started.
    ///
    /// The order a busy driver produces, by construction rather than by timing:
    /// the attempt is composed at 1 000 ms past the epoch, its conversation opens
    /// at 1 100 and 1 200, and the message is applied now — decades later — which
    /// is after both. A watch opened at the moment of applying reads both turns
    /// as from before the note, and records nothing.
    #[test]
    fn a_note_carried_into_a_redispatch_is_shown_by_turns_that_opened_before_the_loop_applied_it() {
        let again = Redispatch {
            node: "build".into(),
            attempt: NonZeroU32::MIN.saturating_add(1),
            attempts: NonZeroU32::MIN.saturating_add(1),
            reason: "checks-failed: llmlint".into(),
            carried: vec![crate::note::RecordedNote {
                addressee: crate::note::Addressee::Both,
                text: "stop editing src/old.rs".parse().expect("a usable note"),
                criterion: None,
                reached: crate::note::Reached::Worker { turn: None },
                provenance: crate::provenance::Provenance::Manager,
                ruling: None,
            }],
            composed_at: 1_000,
        };
        let opened = |at: u64, role: &str, origin: Option<&str>| {
            let mut payload = journal::payload(&[
                ("turn", json!(1)),
                ("role", json!(role)),
                (
                    "instruction",
                    json!("## Manager notes\n\nstop editing src/old.rs"),
                ),
                ("started_at", json!(sys::rfc3339_from_millis(at))),
            ]);
            if let Some(origin) = origin {
                payload.insert("origin".into(), json!(origin));
            }
            Envelope {
                v: 1,
                ts: sys::rfc3339_from_millis(at),
                stream: "node-scope-2".into(),
                seq: at,
                source: crate::event::Source::Agentgraph,
                kind: crate::event::EventKind(
                    oneagentgraph::event::EventKind::TurnStarted.as_str().into(),
                ),
                dimensions: Default::default(),
                labels: journal::labels("demo", Some("build")),
                payload,
                artifacts: Vec::new(),
            }
        };
        let worker = opened(1_100, "assistant", Some("task"));
        let judge = opened(1_200, "user", None);
        assert!(
            sys::now_millis() > 1_200,
            "the message is not applied after the turns opened"
        );

        let mut presentations = crate::note::Presentations::default();
        watch_carried(&mut presentations, &again);

        let shown: Vec<_> = [worker, judge]
            .iter()
            .flat_map(|turn| presentations.observe(turn))
            .map(|shown| shown.payload()["party"].clone())
            .collect();
        assert_eq!(
            shown,
            vec![json!("worker"), json!("supervisor")],
            "the re-dispatch's carried note was not shown by the turns that opened on it"
        );
    }

    /// A delivery's receiver stops being outstanding on every path that ends it:
    /// once its answer — a delivery or a refusal — has been recorded, and when the
    /// loop that owned it has gone with the answer never recorded.
    ///
    /// Either way a re-dispatch waiting on its node is woken, rather than left to
    /// wait out its patience on an entry nothing will remove.
    #[test]
    fn a_delivery_stops_being_outstanding_once_recorded_or_abandoned() {
        let held = |in_flight: &DeliveriesInFlight| {
            deliveries_holding(in_flight, [(1, outstanding_note(in_flight, 1, "build"))])
        };

        // Answered: outstanding until the caller has recorded the answer, which
        // is when it lets go of the lane it took.
        let in_flight = DeliveriesInFlight::default();
        let mut deliveries = held(&in_flight);
        let lane = deliveries
            .take_lane(1, "build")
            .expect("the delivery is outstanding");
        assert!(
            in_flight.outstanding_since("build").is_some(),
            "the delivery stopped being outstanding before its answer was recorded"
        );
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| in_flight.recorded_for("build", Duration::from_secs(30)));
            std::thread::sleep(LONG_ENOUGH_TO_HAVE_RUN);
            assert!(!waiting.is_finished(), "the wait ended before the record");
            drop(lane);
            assert!(
                waiting.join().expect("the wait returns"),
                "the wait ran out rather than seeing the answer recorded"
            );
        });

        // Abandoned: the loop has gone with the answer outstanding.
        let in_flight = DeliveriesInFlight::default();
        let deliveries = held(&in_flight);
        assert!(in_flight.outstanding_since("build").is_some());
        drop(deliveries);
        assert!(
            in_flight.outstanding_since("build").is_none(),
            "a delivery the loop abandoned is still outstanding"
        );
        assert!(in_flight.recorded_for("build", Duration::ZERO));
    }

    /// A reconciler's deliveries, holding `outstanding` and nothing behind it,
    /// with no run to write a sidecar for.
    fn deliveries_holding(
        in_flight: &DeliveriesInFlight,
        outstanding: impl IntoIterator<Item = (u64, Outstanding)>,
    ) -> NoteDeliveries {
        NoteDeliveries {
            in_pass: None,
            answering: mpsc::channel().0,
            in_flight: in_flight.clone(),
            outstanding: outstanding.into_iter().collect(),
            behind: std::collections::VecDeque::new(),
            owed: std::collections::VecDeque::new(),
            recovered: BTreeMap::new(),
            sidecar: None,
            queue_seen: None,
        }
    }

    /// One receiver of an envelope, outstanding as `hand` leaves it once its
    /// thread is waiting on that node's conversation, for the notes at `notes`.
    fn lane_offering(in_flight: &DeliveriesInFlight, node: &str, notes: Vec<usize>) -> Lane {
        Lane {
            progress: std::sync::Arc::new(std::sync::Mutex::new(Progress {
                finished: BTreeMap::new(),
                offering: Some(Offering {
                    node: node.to_owned(),
                    deadline: None,
                    position: 0,
                }),
                ..Progress::default()
            })),
            witnessed: Vec::new(),
            pending: in_flight.begin(&BTreeSet::from([node.to_owned()])),
            since: 0,
            kinds: notes
                .iter()
                .map(|_| {
                    (
                        crate::channel::deliveries::NoteMode::Live,
                        crate::note::Addressee::Worker,
                    )
                })
                .collect(),
            address: None,
            notes,
            modes: Modes {
                live: true,
                turn_end: false,
            },
            waiting: None,
        }
    }

    /// One receiver of an envelope, outstanding as `hand` leaves it while an
    /// earlier envelope's note to the same node is still outstanding: no thread
    /// offers its notes yet.
    fn lane_waiting(in_flight: &DeliveriesInFlight, node: &str, notes: Vec<usize>) -> Lane {
        Lane {
            progress: std::sync::Arc::new(std::sync::Mutex::new(Progress::default())),
            witnessed: Vec::new(),
            pending: in_flight.begin(&BTreeSet::from([node.to_owned()])),
            since: 0,
            kinds: notes
                .iter()
                .map(|_| {
                    (
                        crate::channel::deliveries::NoteMode::Live,
                        crate::note::Addressee::Worker,
                    )
                })
                .collect(),
            address: None,
            notes,
            modes: Modes {
                live: true,
                turn_end: false,
            },
            waiting: Some(Vec::new()),
        }
    }

    /// A withdrawal a pending write-ahead names keeps a note from being offered
    /// again only where that write-ahead is its envelope's own and reads back:
    /// a file named for no envelope, for one the queue does not hold, holding
    /// what does not parse, or listing a withdrawal beside a command that is not
    /// the `withdraw-note` naming that note, names none.
    #[test]
    fn only_a_valid_write_ahead_names_a_withdrawal_to_skip() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-written-withdrawals-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let channel = ChannelState::new(&paths);
        let notes = channel
            .submit(
                crate::channel::Author::planner(),
                &[note_to("build"), note_to("build")],
            )
            .expect("queued");
        let withdraw = |index: u32| -> Command {
            serde_json::from_value(json!({
                "op": "withdraw-note", "envelope": notes.to_string(), "index": index,
                "reason": "moved back",
            }))
            .expect("a withdraw-note")
        };
        let amend: Command = serde_json::from_value(json!({
            "op": "amend", "id": "build", "text": "keep it short",
        }))
        .expect("an amend");
        let by = channel
            .submit(
                crate::channel::Author::planner(),
                &[withdraw(1), withdraw(0), amend],
            )
            .expect("queued");
        let kept = |index: u32| edits::Operation::NoteWithdrawn {
            node: "build".into(),
            envelope: notes,
            index,
            reason: crate::note::WithdrawalReason::try_from("moved back".to_string())
                .expect("a reason"),
            from: crate::note::WithdrawnFrom::Live,
            text: "stop editing src/old.rs".parse().expect("a note"),
            alike_after: 0,
        };
        let write = |name: &str, operations: Vec<Option<Vec<edits::Operation>>>| {
            ledger::write_json(
                &paths.dir.join(COMMITTING).join(name),
                &Committing {
                    envelope: by,
                    operations,
                    course: Course::RefusedKeepingWithdrawals,
                },
            )
            .expect("written down");
        };
        let found = || written_down_withdrawals(&paths, notes);

        // Its own, and read back: the withdrawal of note 1 counts.
        write(&format!("{by}.json"), vec![Some(vec![kept(1)]), None, None]);
        assert_eq!(found(), BTreeSet::from([1]));
        // Listed beside the `withdraw-note` naming another note: none.
        write(&format!("{by}.json"), vec![Some(vec![kept(0)]), None, None]);
        assert_eq!(found(), BTreeSet::new());
        // Beside a command that is no `withdraw-note` at all: none.
        write(&format!("{by}.json"), vec![None, None, Some(vec![kept(1)])]);
        assert_eq!(found(), BTreeSet::new());
        std::fs::remove_file(committing_path(&paths, by)).expect("removed");
        // Named for no envelope, or for one the queue does not hold: none.
        write(
            "not-an-envelope.json",
            vec![Some(vec![kept(1)]), None, None],
        );
        write("999.json", vec![Some(vec![kept(1)]), None, None]);
        assert_eq!(found(), BTreeSet::new());
        // What does not parse, under its envelope's own name: none.
        std::fs::write(committing_path(&paths, by), "{ not json").expect("written");
        assert_eq!(found(), BTreeSet::new());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a writer wrote down for an envelope refused at delivery is read back
    /// only where every operation it lists is a live withdrawal it kept: a file
    /// edited to list anything else under that course is refused, not committed.
    #[test]
    fn a_refused_envelopes_write_ahead_lists_only_kept_withdrawals() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-kept-withdrawals-{}", sys::pid()));
        std::fs::create_dir_all(&root).expect("a scratch directory");
        let path = root.join("1.json");
        let envelope = crate::channel::QueuedCommands {
            id: 1,
            author: crate::channel::Author::planner(),
            provenance: crate::provenance::Provenance::Manager,
            required_checks: None,
            commands: vec![
                serde_json::from_value(json!({
                    "op": "withdraw-note", "envelope": "0", "index": 1, "reason": "moved back",
                }))
                .expect("a withdraw-note"),
                note_to("build"),
            ],
        };
        let kept = edits::Operation::NoteWithdrawn {
            node: "build".into(),
            envelope: 0,
            index: 1,
            reason: crate::note::WithdrawalReason::try_from("moved back".to_string())
                .expect("a reason"),
            from: crate::note::WithdrawnFrom::Live,
            text: "stop editing src/old.rs".parse().expect("a note"),
            alike_after: 0,
        };
        let written = |operations: Vec<Option<Vec<edits::Operation>>>| {
            ledger::write_json(
                &path,
                &Committing {
                    envelope: 1,
                    operations,
                    course: Course::RefusedKeepingWithdrawals,
                },
            )
            .expect("written down");
            read_committing(&path, &envelope)
        };
        assert!(written(vec![Some(vec![kept.clone()]), None]).is_ok());
        // A live withdrawal, but beside a command that is not the `withdraw-note`
        // naming it: refused too.
        let beside_a_note = written(vec![None, Some(vec![kept])]).expect_err("not its command");
        assert!(
            beside_a_note.contains("beside the `withdraw-note` naming that note"),
            "{beside_a_note}"
        );
        let refused = written(vec![Some(Vec::new()), None]).expect_err("not a kept withdrawal");
        assert!(
            refused.contains("other than a live withdrawal"),
            "{refused}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A live note to `node` from the planner.
    fn note_to(node: &str) -> Command {
        serde_json::from_value(json!({
            "op": "note", "id": node, "addressee": "worker",
            "text": "stop editing src/old.rs",
        }))
        .expect("a note command")
    }

    /// An envelope of one live note into `node`, outstanding with its one
    /// receiver waiting on that node's conversation.
    fn outstanding_note(in_flight: &DeliveriesInFlight, id: u64, node: &str) -> Outstanding {
        Outstanding {
            envelope: crate::channel::QueuedCommands {
                id,
                author: crate::channel::Author::planner(),
                provenance: crate::provenance::Provenance::Manager,
                required_checks: None,
                commands: vec![note_to(node)],
            },
            offered_at: 0,
            answers: vec![None],
            lanes: BTreeMap::from([(node.to_owned(), lane_offering(in_flight, node, vec![0]))]),
        }
    }

    /// What `node`'s worker reading the note at `index` of envelope `id` answers.
    fn read_by(id: u64, node: &str, index: usize) -> LaneAnswer {
        let Command::Note {
            addressee, text, ..
        } = note_to(node)
        else {
            unreachable!("a note command");
        };
        LaneAnswer {
            envelope: id,
            node: node.to_owned(),
            delivered: vec![(
                index,
                Ok(Delivery::Committed(note_record(
                    node,
                    addressee,
                    &text,
                    None,
                    crate::note::Reached::Worker { turn: None },
                ))),
            )],
        }
    }

    /// A delivery thread's record says what each command it finished committed,
    /// in order, and that it is waiting on no conversation once it is through.
    #[test]
    fn a_delivery_thread_records_each_command_it_finishes() {
        let note: Command = serde_json::from_value(json!({
            "op": "note", "id": "docs", "addressee": "worker", "text": "keep it short",
        }))
        .expect("a note command");
        let Command::Note {
            addressee, text, ..
        } = note
        else {
            unreachable!("a note command");
        };
        let read = note_record(
            "docs",
            addressee,
            &text,
            None,
            crate::note::Reached::Worker { turn: None },
        );
        let progress = std::sync::Mutex::new(Progress::default());
        let delivered = deliver_envelope(
            vec![Staged::Compiled(read.clone()), Staged::Compiled(Vec::new())],
            Some(&progress),
        );
        assert!(delivered.iter().all(std::result::Result::is_ok));
        let progress = progress.into_inner().expect("the progress is readable");
        assert_eq!(
            progress.finished,
            BTreeMap::from([(0, read), (1, Vec::new())])
        );
        assert_eq!(progress.offering, None);
    }

    /// A launch record naming nothing a reconciler pass reaches beyond the run's
    /// own channel and journal.
    fn bare_launch(root: &std::path::Path, launcher: &str) -> LaunchRecord {
        LaunchRecord {
            schema_version: None,
            run_id: "demo".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: root.to_path_buf(),
            graph: String::new(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: String::new(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: launcher.into(),
            session: "a-session".into(),
            pid: 0,
            host: String::new(),
            started: String::new(),
            started_at: sys::now_rfc3339(),
            heartbeat_interval: 1_800,
            writeback_item_budget: 0,
            success_hook: String::new(),
            failure_hook: String::new(),
            hook_timeout: 0,
            dispatch_env_hook: String::new(),
            dispatch_env_hook_timeout: 0,
            dag_sets: Vec::new(),
            node_sets: Vec::new(),
            adoptions: 0,
            filters: crate::filter::Filters::default(),
            bus_config: Default::default(),
            maintenance_config: None,
            branch_template: String::new(),
            template_root: String::new(),
            require_rendered: false,
            plan_edit_hook: None,
            oneharness_sessions: None,
            flow: String::new(),
            envelope_reviewer_bar: Default::default(),
            public_id: String::new(),
            name_withheld: false,
            redo: Vec::new(),
            keep_changed: false,
            writeback: crate::filter::WritebackConfig::default(),
            redone: Vec::new(),
            task_digests: std::collections::BTreeMap::new(),
            authored: std::collections::BTreeMap::new(),
            inputs: std::collections::BTreeMap::new(),
            engine_bodies: std::collections::BTreeMap::new(),
            restacked: Vec::new(),
            withdrawn: Vec::new(),
            restored: Vec::new(),
            resume_compact_above_tokens: None,
            carried: std::collections::BTreeMap::new(),
        }
    }

    /// Envelopes a driver keeps for its next pass — a predecessor's, claimed and
    /// never answered — survive a queue that refuses the next claim, and are
    /// judged, in order, once the queue answers again.
    ///
    /// A queue that refuses a claim is a run store an operator has been in or a
    /// filesystem that has run out, which no CLI journey can arrange mid-pass; so
    /// this drives the real queue and the real reconciler with the channel's
    /// directory taken by a file, and then given back.
    #[test]
    fn envelopes_kept_for_the_next_pass_outlast_a_queue_that_refuses_the_claim() {
        let root = std::env::temp_dir().join(format!("onepipeline-held-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let launch = bare_launch(&root, "held-envelopes");
        let cancel = |id: &str| Command::Cancel {
            id: id.to_owned(),
            reason: None,
        };
        let channel = ChannelState::new(&paths);
        let first = channel
            .submit(crate::channel::Author::planner(), &[cancel("first")])
            .expect("the first envelope is queued");
        let second = channel
            .submit(crate::channel::Author::planner(), &[cancel("second")])
            .expect("the second envelope is queued");
        let mut deliveries = deliveries_holding(&DeliveriesInFlight::default(), []);
        deliveries.behind = channel
            .claim_commands()
            .expect("both envelopes are claimed")
            .into();
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);

        let aside = root.join("channel-aside");
        std::fs::rename(paths.channel_dir(), &aside).expect("the channel is moved aside");
        std::fs::write(paths.channel_dir(), "not a directory").expect("its place is taken");
        let refused = reconcile_edits(
            &paths,
            &mut journal,
            &mut state,
            &ChannelState::new(&paths),
            &launch,
            &mut BTreeMap::new(),
            Some(&mut deliveries),
            &mut fresh_composer(&paths),
        );
        assert!(
            refused.is_err(),
            "a queue that cannot be opened was claimed from"
        );
        let held: Vec<u64> = deliveries
            .behind
            .iter()
            .map(|envelope| envelope.id)
            .collect();
        assert_eq!(
            held,
            [first, second],
            "the envelopes kept for the next pass were dropped with the refused claim"
        );

        std::fs::remove_file(paths.channel_dir()).expect("the file is taken away");
        std::fs::rename(&aside, paths.channel_dir()).expect("the channel is given back");
        let channel = ChannelState::new(&paths);
        reconcile_edits(
            &paths,
            &mut journal,
            &mut state,
            &channel,
            &launch,
            &mut BTreeMap::new(),
            Some(&mut deliveries),
            &mut fresh_composer(&paths),
        )
        .expect("the queue answers again");
        assert!(
            deliveries.idle(),
            "an envelope is still kept after the queue answered"
        );
        let answered: Vec<u64> = channel
            .outcomes()
            .iter()
            .map(|outcome| outcome.id)
            .collect();
        assert_eq!(
            answered,
            [first, second],
            "the kept envelopes were not each answered, in the order they were claimed"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A pass that cannot write the answers it owes keeps them, and every
    /// envelope it claimed and had not reached, for the same driver's next pass:
    /// an undecodable record whose refusal could not be answered, and the two
    /// envelopes claimed with it. Once the outcome log takes writes again, the
    /// next pass answers each — the record first, then the envelopes in claim
    /// order — and keeps nothing.
    ///
    /// An outcome log that refuses a write is a store an operator has been in or
    /// a filesystem that has run out, which no CLI journey can arrange mid-pass;
    /// so this drives the real queue and the real reconciler with the log's path
    /// taken by a directory, and then given back.
    #[test]
    fn answers_a_pass_could_not_write_are_kept_with_what_it_had_not_reached() {
        let root = std::env::temp_dir().join(format!("onepipeline-owed-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let launch = bare_launch(&root, "owed-answers");
        let transport =
            onemessagebus::LocalTransport::open(paths.channel_dir()).expect("the channel opens");
        for record in [
            json!({"id": 0, "commands": [{"op": "cancel", "id": "first"}]}),
            json!({"id": 1, "commands": [{"op": "drop", "id": "sign-off"}]}),
            json!({"id": 2, "commands": [{"op": "cancel", "id": "second"}]}),
        ] {
            onemessagebus::Transport::append(
                &transport,
                &crate::channel::layout::COMMANDS
                    .parse()
                    .expect("the command queue's name"),
                record.to_string().as_bytes(),
            )
            .expect("the record is appended");
        }
        let mut deliveries = deliveries_holding(&DeliveriesInFlight::default(), []);
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);
        let log = paths.channel_dir().join("command-outcomes.jsonl");
        let _ = std::fs::remove_file(&log);
        std::fs::create_dir_all(&log).expect("the outcome log's place is taken");

        let refused = reconcile_edits(
            &paths,
            &mut journal,
            &mut state,
            &ChannelState::new(&paths),
            &launch,
            &mut BTreeMap::new(),
            Some(&mut deliveries),
            &mut fresh_composer(&paths),
        );
        assert!(
            refused.is_err(),
            "an answer the log refused was reported written"
        );
        let kept: Vec<u64> = deliveries
            .behind
            .iter()
            .map(|envelope| envelope.id)
            .collect();
        let owed: Vec<u64> = deliveries.owed.iter().map(|outcome| outcome.id).collect();
        assert_eq!(
            (kept, owed),
            (vec![0, 2], vec![1]),
            "what the pass could not answer was not kept for the next one"
        );

        std::fs::remove_dir_all(&log).expect("the outcome log's place is given back");
        let channel = ChannelState::new(&paths);
        reconcile_edits(
            &paths,
            &mut journal,
            &mut state,
            &channel,
            &launch,
            &mut BTreeMap::new(),
            Some(&mut deliveries),
            &mut fresh_composer(&paths),
        )
        .expect("the outcome log takes writes again");
        assert!(
            deliveries.idle(),
            "something is still kept after the log took writes"
        );
        let answered: Vec<(u64, bool)> = channel
            .outcomes()
            .iter()
            .map(|outcome| (outcome.id, outcome.applied))
            .collect();
        assert_eq!(
            answered,
            [(1, false), (0, false), (2, false)],
            "the kept answers and envelopes were not each answered once, the owed one first"
        );
        assert!(
            channel.outcome_of(1).is_some_and(|outcome| outcome
                .reason
                .is_some_and(|reason| reason.contains("failed while processing"))),
            "the record whose refusal could not be answered is not answered with that failure"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `cancel` answers each outstanding receiver of its node in that
    /// conversation's place — one whose thread waits on the conversation, and
    /// one whose notes wait behind another's — journalling each note it refuses
    /// as that note's own record, naming the cancel, and writing no outcome for
    /// the envelopes those notes came in, which were answered as they were
    /// handed. It leaves the same envelopes' other receivers to their own, keeps
    /// a note a turn already read, and holds nothing back: every envelope claimed
    /// with it is answered on the same pass. A cancel its own envelope refuses
    /// preempts nothing.
    ///
    /// This drives the real queue and the real reconciler with the receivers
    /// outstanding, and records an answer as the loop does.
    #[test]
    fn a_cancel_preempts_the_notes_queued_for_its_node_and_nothing_waits_behind_them() {
        let root = std::env::temp_dir().join(format!("onepipeline-preempt-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let launch = bare_launch(&root, "preempt");
        let planner = crate::channel::Author::planner;
        let channel = ChannelState::new(&paths);
        let submit = |commands: &[Command]| channel.submit(planner(), commands).expect("queued");
        let command =
            |value: Value| -> Command { serde_json::from_value(value).expect("a command") };
        let requeue = |id: &str| command(json!({"op": "requeue", "id": id}));
        let cancel = |id: &str| command(json!({"op": "cancel", "id": id}));
        let amend_docs = || command(json!({"op": "amend", "id": "docs", "text": "keep it short"}));
        let mut journal = Journal::open(&paths);
        // The plan the run launched with, for its concurrency: every record a
        // pass folds in re-derives the graph from it.
        journal
            .emit(
                journal::PipelineKind::RunStarted,
                journal::labels(&paths.run, None),
                journal::payload(&[(
                    "plan",
                    json!(crate::plan::Plan {
                        schema_version: crate::plan::PLAN_SCHEMA_VERSION,
                        goal: None,
                        name: Some("demo".into()),
                        concurrency: 4,
                        tasks: Vec::new(),
                        export_edges: Vec::new(),
                    }),
                )]),
            )
            .expect("the launch is journalled");
        let mut state = Projected::open(&paths);
        let seeded = submit(&["build", "lint", "other", "docs"].map(|id| {
            command(
                json!({"op": "add", "node": {"id": id, "persona": "engineer",
                    "task": "## What\nDo it.\n\n## Why\nSo the run settles.\n\n## Acceptance criteria\n- It is done."}}),
            )
        }));
        let pass = |journal: &mut Journal,
                    state: &mut Projected,
                    deliveries: Option<&mut NoteDeliveries>| {
            reconcile_edits(
                &paths,
                journal,
                state,
                &channel,
                &launch,
                &mut BTreeMap::new(),
                deliveries,
                &mut fresh_composer(&paths),
            )
            .expect("the pass runs");
            channel.outcomes()
        };
        let outcomes = pass(&mut journal, &mut state, None);
        assert!(
            outcomes
                .iter()
                .all(|outcome| outcome.id == seeded && outcome.applied),
            "the graph was not seeded: {outcomes:?}"
        );

        let naming_build = submit(&[requeue("build")]);
        let unrelated = submit(&[requeue("other")]);
        let refused_cancel = submit(&[cancel("build"), requeue("nothing-by-this-name")]);
        let in_flight = DeliveriesInFlight::default();
        // A note to `build` beside an amend of `docs`, which committed when the
        // envelope was handed.
        let mut on_build = outstanding_note(&in_flight, 100, "build");
        on_build.envelope.commands.push(amend_docs());
        on_build.answers.push(Some(Answered::Committed(None)));
        // Notes to `docs` and `build`: `docs`'s thread waits on its turn, and the
        // note to `build` waits behind envelope 100's.
        let mut docs_and_build = outstanding_note(&in_flight, 300, "build");
        docs_and_build.envelope.commands.insert(0, note_to("docs"));
        docs_and_build.answers.insert(0, None);
        docs_and_build
            .lanes
            .insert("build".into(), lane_waiting(&in_flight, "build", vec![1]));
        docs_and_build
            .lanes
            .insert("docs".into(), lane_offering(&in_flight, "docs", vec![0]));
        // Two notes to `build`: its worker read the first, and the thread waits
        // on it for the second.
        let mut read_then_waiting = outstanding_note(&in_flight, 400, "build");
        read_then_waiting.envelope.commands.push(note_to("build"));
        read_then_waiting.answers.push(None);
        read_then_waiting.lanes.insert(
            "build".into(),
            lane_offering(&in_flight, "build", vec![0, 1]),
        );
        let Some(Ok(Delivery::Committed(read))) = read_by(400, "build", 0)
            .delivered
            .pop()
            .map(|(_, ruling)| ruling)
        else {
            unreachable!("a read note");
        };
        read_then_waiting.lanes["build"]
            .progress
            .lock()
            .expect("the progress is readable")
            .finished
            .insert(0, read);
        let mut deliveries = deliveries_holding(
            &in_flight,
            [
                (100, on_build),
                (200, outstanding_note(&in_flight, 200, "lint")),
                (300, docs_and_build),
                (400, read_then_waiting),
            ],
        );
        let answered = |outcomes: &[CommandOutcome]| -> Vec<u64> {
            outcomes.iter().map(|outcome| outcome.id).skip(1).collect()
        };
        assert_eq!(
            answered(&pass(&mut journal, &mut state, Some(&mut deliveries))),
            [naming_build, unrelated, refused_cancel],
            "an envelope naming a node with a note outstanding waited behind it"
        );
        assert!(
            in_flight.outstanding_since("build").is_some(),
            "a cancel its own envelope refused preempted a note"
        );

        let cancel = submit(&[cancel("build")]);
        let after = submit(&[requeue("build")]);
        let outcomes = pass(&mut journal, &mut state, Some(&mut deliveries));
        assert_eq!(
            answered(&outcomes),
            [naming_build, unrelated, refused_cancel, cancel, after],
            "the cancel and what was claimed after it were not answered on the pass that \
             claimed them, or a preempted note's envelope was answered again"
        );
        assert!(
            outcomes
                .iter()
                .find(|outcome| outcome.id == cancel)
                .is_some_and(|outcome| outcome.applied),
            "{outcomes:?}"
        );
        // Each preempted note's own record names its envelope, its index and the
        // cancel; the note a turn already read is committed.
        let refusals: Vec<(u64, u64, String)> = journal::read(&paths.journal())
            .into_iter()
            .filter(|event| event.kind.0 == "edit-rejected")
            .filter_map(|event| {
                Some((
                    event.payload.get("envelope")?.as_u64()?,
                    event.payload.get("index")?.as_u64()?,
                    event.payload.get("reason")?.as_str()?.to_owned(),
                ))
            })
            .filter(|(envelope, _, _)| [100, 300, 400].contains(envelope))
            .collect();
        let preempted: Vec<(u64, u64)> = refusals
            .iter()
            .map(|(envelope, index, _)| (*envelope, *index))
            .collect();
        assert_eq!(preempted, [(100, 0), (300, 1), (400, 1)], "{refusals:?}");
        assert!(
            refusals
                .iter()
                .all(|(_, _, reason)| reason.contains(&format!("envelope {cancel}"))),
            "{refusals:?}"
        );
        let delivered = crate::withdrawal::readable(&journal::read(&paths.journal()));
        assert!(
            crate::withdrawal::delivered(&delivered, 400, 0).is_some(),
            "the note build's worker had already read was not committed"
        );
        assert!(
            deliveries.take_lane(100, "build").is_none()
                && deliveries.take_lane(300, "build").is_none(),
            "a late answer to a preempted delivery would be recorded"
        );
        assert!(in_flight.outstanding_since("build").is_none());
        assert!(in_flight.outstanding_since("docs").is_some());
        assert!(in_flight.outstanding_since("lint").is_some());

        // The envelope's other receiver answers on its own: its note is
        // journalled, and no outcome is written for its envelope.
        deliveries
            .record_lane(
                &paths,
                &mut journal,
                &mut state,
                &mut BTreeMap::new(),
                read_by(300, "docs", 0),
            )
            .expect("recorded");
        assert!(
            crate::withdrawal::delivered(
                &crate::withdrawal::readable(&journal::read(&paths.journal())),
                300,
                0
            )
            .is_some(),
            "the note docs read was not journalled"
        );
        assert!(
            channel.outcome_of(300).is_none(),
            "a receiver's answer wrote its envelope's outcome"
        );
        assert!(!deliveries.outstanding.contains_key(&300));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Nothing waits behind an outstanding note: every envelope claimed while
    /// notes are outstanding is judged and answered on the pass that claims it,
    /// in claim order, whatever nodes it names — and the sidecar names each note
    /// outstanding as `queued` in its receiver's inbox, one entry per envelope
    /// and receiver.
    ///
    /// This drives the real queue and the real reconciler with the receivers
    /// outstanding.
    #[test]
    fn nothing_waits_behind_an_outstanding_note_and_the_sidecar_names_each_queued() {
        let root = std::env::temp_dir().join(format!("onepipeline-two-notes-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let launch = bare_launch(&root, "two-notes");
        let requeue = |id: &str| Command::Requeue {
            id: id.to_owned(),
            amend: None,
        };
        let channel = ChannelState::new(&paths);
        let submit = |commands: &[Command]| {
            channel
                .submit(crate::channel::Author::planner(), commands)
                .expect("queued")
        };
        let both = submit(&[requeue("build"), requeue("docs"), requeue("lint")]);
        let after = submit(&[requeue("lint")]);
        let neither = submit(&[requeue("other")]);
        let on_docs = submit(&[requeue("docs")]);
        let in_flight = DeliveriesInFlight::default();
        // Envelope 2 offered notes to `docs` and `test`, each still waiting.
        let mut docs_and_test = outstanding_note(&in_flight, 2, "docs");
        docs_and_test.envelope.commands.push(note_to("test"));
        docs_and_test.answers.push(None);
        docs_and_test
            .lanes
            .insert("test".into(), lane_offering(&in_flight, "test", vec![1]));
        let mut deliveries = deliveries_holding(
            &in_flight,
            [
                (1, outstanding_note(&in_flight, 1, "build")),
                (2, docs_and_test),
            ],
        );
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);
        reconcile_edits(
            &paths,
            &mut journal,
            &mut state,
            &channel,
            &launch,
            &mut BTreeMap::new(),
            Some(&mut deliveries),
            &mut fresh_composer(&paths),
        )
        .expect("the pass runs");
        let answered: Vec<u64> = channel
            .outcomes()
            .iter()
            .map(|outcome| outcome.id)
            .collect();
        assert_eq!(
            answered,
            [both, after, neither, on_docs],
            "an envelope waited behind an outstanding note"
        );
        let stated: Vec<(u64, String)> = deliveries
            .snapshot()
            .deliveries
            .into_iter()
            .map(|entry| match entry.delivery {
                crate::channel::deliveries::Delivery::Queued { node, .. } => (entry.envelope, node),
                other => {
                    panic!("the sidecar names a state this driver no longer writes: {other:?}")
                }
            })
            .collect();
        assert_eq!(
            stated,
            [
                (1, "build".to_owned()),
                (2, "docs".to_owned()),
                (2, "test".to_owned())
            ],
            "the sidecar does not name each outstanding note as queued"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A receiver's notes are offered in the order their envelopes were handed:
    /// notes handed while an earlier envelope's note to the same receiver is
    /// outstanding get no thread until that one is recorded, and then the
    /// earliest of them is offered, and only it.
    #[test]
    fn a_receivers_waiting_notes_are_offered_once_the_earlier_note_is_answered() {
        let root = std::env::temp_dir().join(format!("onepipeline-waiting-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let in_flight = DeliveriesInFlight::default();
        let mut second = outstanding_note(&in_flight, 2, "build");
        second
            .lanes
            .insert("build".into(), lane_waiting(&in_flight, "build", vec![0]));
        let mut third = outstanding_note(&in_flight, 3, "build");
        third
            .lanes
            .insert("build".into(), lane_waiting(&in_flight, "build", vec![0]));
        let (answering, answers) = mpsc::channel();
        let mut deliveries = deliveries_holding(
            &in_flight,
            [
                (1, outstanding_note(&in_flight, 1, "build")),
                (2, second),
                (3, third),
            ],
        );
        deliveries.answering = answering;
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);
        // Still offering envelope 1's note: nothing waiting is started.
        deliveries.start_next("build");
        assert!(
            answers.try_recv().is_err(),
            "a waiting note was offered early"
        );
        deliveries
            .record_lane(
                &paths,
                &mut journal,
                &mut state,
                &mut BTreeMap::new(),
                read_by(1, "build", 0),
            )
            .expect("recorded");
        let Ok(Message::NoteAnswered(started)) = answers.recv_timeout(Duration::from_secs(30))
        else {
            panic!("the next waiting note was never offered");
        };
        assert_eq!(
            started.envelope, 2,
            "a later note was offered ahead of an earlier one"
        );
        assert!(
            deliveries.outstanding[&3].lanes["build"].waiting.is_some(),
            "a note was offered while an earlier one to its receiver was still being offered"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A receiver's notes keep their order within their delivery mode and no
    /// further: with a turn-end note of envelope 1 still being offered, a live
    /// note of envelope 2 is not held behind it, while a turn-end note of
    /// envelope 3 is — and a live note of envelope 4 waits behind envelope 2's
    /// until that one is answered, whatever envelope 1's is still doing.
    #[test]
    fn a_live_note_waits_behind_live_notes_alone_and_a_turn_end_note_behind_turn_end_ones() {
        let root = std::env::temp_dir().join(format!("onepipeline-modes-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let in_flight = DeliveriesInFlight::default();
        let live = Modes {
            live: true,
            turn_end: false,
        };
        let turn_end = Modes {
            live: false,
            turn_end: true,
        };
        let with = |id: u64, lane: Lane, modes: Modes| {
            let mut outstanding = outstanding_note(&in_flight, id, "build");
            outstanding
                .lanes
                .insert("build".into(), Lane { modes, ..lane });
            (id, outstanding)
        };
        let (answering, answers) = mpsc::channel();
        let mut deliveries = deliveries_holding(
            &in_flight,
            [
                with(1, lane_offering(&in_flight, "build", vec![0]), turn_end),
                with(2, lane_waiting(&in_flight, "build", vec![0]), live),
                with(3, lane_waiting(&in_flight, "build", vec![0]), turn_end),
                with(4, lane_waiting(&in_flight, "build", vec![0]), live),
                with(
                    5,
                    lane_waiting(&in_flight, "build", vec![0]),
                    Modes {
                        live: true,
                        turn_end: true,
                    },
                ),
                with(6, lane_waiting(&in_flight, "build", vec![0]), turn_end),
            ],
        );
        deliveries.answering = answering;
        // Envelope 5 carries notes of both modes, so it keeps its place in both
        // orders: behind envelope 4's live note, and envelope 6's turn-end note
        // behind it.
        assert_eq!(
            [2, 3, 4, 5, 6].map(|id| deliveries.ahead_of(
                "build",
                deliveries.outstanding[&id].lanes["build"].modes,
                id
            )),
            [None, Some(1), Some(2), Some(4), Some(5)],
            "a note waits behind a note of the other mode, or not behind its own"
        );
        deliveries.start_next("build");
        let Ok(Message::NoteAnswered(started)) = answers.recv_timeout(Duration::from_secs(30))
        else {
            panic!("the live note was held behind the turn-end note");
        };
        assert_eq!(started.envelope, 2, "the wrong waiting note was offered");
        assert!(
            answers.try_recv().is_err(),
            "a note was offered ahead of an earlier one of its own mode"
        );
        assert!(
            [3, 4].map(|id| deliveries.outstanding[&id].lanes["build"].waiting.is_some())
                == [true, true],
            "a note left its place behind an earlier one of its own mode"
        );
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);
        deliveries
            .record_lane(
                &paths,
                &mut journal,
                &mut state,
                &mut BTreeMap::new(),
                read_by(2, "build", 0),
            )
            .expect("recorded");
        let Ok(Message::NoteAnswered(started)) = answers.recv_timeout(Duration::from_secs(30))
        else {
            panic!("the next live note was never offered");
        };
        assert_eq!(
            started.envelope, 4,
            "the live note behind the answered one was not the one offered"
        );
        assert!(
            deliveries.outstanding[&3].lanes["build"].waiting.is_some(),
            "a turn-end note was offered while an earlier turn-end note was still being offered"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Each note of one envelope to one receiver is read on its own: the note
    /// being offered is offered, the one after it is held behind its own
    /// envelope, and a note its conversation answered stays offered until its
    /// record is journalled — never neither waiting nor recorded. A waiting lane's
    /// notes are held behind the earlier envelope of their mode.
    #[test]
    fn each_note_of_a_lane_is_read_offered_or_held_behind_what_comes_first() {
        use crate::channel::deliveries::{Delivery as Live, NoteStage};
        let in_flight = DeliveriesInFlight::default();
        let stages = |deliveries: &NoteDeliveries| {
            deliveries
                .snapshot()
                .deliveries
                .into_iter()
                .map(|entry| match entry.delivery {
                    Live::Queued { note, .. } => (entry.envelope, note.index, note.stage),
                    other => panic!("a waiting note read as {other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let mut first = outstanding_note(&in_flight, 1, "build");
        first.lanes.insert(
            "build".into(),
            lane_offering(&in_flight, "build", vec![0, 1]),
        );
        let mut second = outstanding_note(&in_flight, 2, "build");
        second
            .lanes
            .insert("build".into(), lane_waiting(&in_flight, "build", vec![0]));
        let deliveries = deliveries_holding(&in_flight, [(1, first), (2, second)]);
        assert_eq!(
            stages(&deliveries),
            [
                (1, Some(0), Some(NoteStage::Offered)),
                (1, Some(1), Some(NoteStage::Held { behind_envelope: 1 })),
                (2, Some(0), Some(NoteStage::Held { behind_envelope: 1 })),
            ],
            "the lane's notes were not read one by one"
        );
        {
            let lane = &deliveries.outstanding[&1].lanes["build"];
            let mut progress = lane.progress.lock().expect("the progress");
            progress.answered = 1;
            progress.offering = Some(Offering {
                node: "build".into(),
                deadline: None,
                position: 1,
            });
        }
        assert_eq!(
            stages(&deliveries)[..2],
            [
                (1, Some(0), Some(NoteStage::Offered)),
                (1, Some(1), Some(NoteStage::Offered)),
            ],
            "an answered note left the inbox before its record, or the next was not offered"
        );
    }

    /// The placement read a restack is claimed for defers the verdict on the head that
    /// restack is brought onto — the stack parent's fresh push — and that read is the
    /// only one it defers: the next read, a later trigger's, defers nothing.
    #[test]
    fn a_restack_s_claimed_read_defers_the_pushed_head_once() {
        let root = std::env::temp_dir().join(format!("onepipeline-deferred-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "deferred");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let mut state = Projected::open(&paths);
        let mut statuses = BTreeMap::new();
        for (id, deps) in [("a", vec![]), ("b", vec!["a".to_owned()])] {
            state.graph.insert(crate::plan::Node {
                id: id.into(),
                repo: Some("service".into()),
                deps,
                ..crate::plan::Node::default()
            });
            statuses.insert(id.to_owned(), NodeStatus::Done);
            state.landings.insert(id.to_owned(), Landing::Unlanded);
            state.branches.insert(id.to_owned(), format!("me/{id}"));
            state
                .branch_heads
                .insert(format!("me/{id}"), format!("old-{id}"));
        }
        state.stacks.insert(
            "b".into(),
            crate::payload::SettledStack {
                parents: vec![crate::payload::StackParent {
                    node: "a".into(),
                    branch: "me/a".into(),
                    head: "old-a".into(),
                }],
                stack_base: None,
            },
        );
        let (in_flight, paused) = (BTreeMap::new(), BTreeSet::new());
        assert!(!claim_placement_reads(
            &mut state, &statuses, &in_flight, &paused
        ));
        assert!(state.readjust.deferred.is_empty());

        // `a`'s republication pushed: `b` is owed its restack onto that push.
        state.branch_heads.insert("me/a".into(), "new-a".into());
        assert!(claim_placement_reads(
            &mut state, &statuses, &in_flight, &paused
        ));
        assert_eq!(
            state.readjust.deferred,
            std::iter::once("new-a".to_owned()).collect::<BTreeSet<_>>()
        );
        crate::readjust::run(
            &paths,
            &mut journal,
            &mut state,
            crate::payload::ReadjustTrigger::Placement,
        )
        .expect("the placement read runs");
        assert!(
            state.readjust.deferred.is_empty(),
            "a later trigger's read would defer the pushed head too"
        );
        // Held across passes, the restack is not read for again, so nothing is deferred.
        assert!(!claim_placement_reads(
            &mut state, &statuses, &in_flight, &paused
        ));
        assert!(state.readjust.deferred.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
