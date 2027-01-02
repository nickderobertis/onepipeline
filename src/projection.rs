//! Folding the journal into the state the engine loop and every view read from.
//!
//! **The plan of record is the graph the run is executing.** The run's own
//! `plan.json` is its launch record and is never rewritten — and the project it
//! was read out of is never re-read — so a reader that derived the live graph
//! from either would lose every live edit the reconciler committed — a `retry`
//! replacement's new id, an amended budget, a branch pin. This module folds the
//! run's own authoritative journal instead.
//!
//! There is no round here, and nothing is per-round: the frontier is continuous,
//! so what a node last recorded stands until it records something else.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::edits::{self, Frontier, Operation};
use crate::event::{Envelope, Source};
use crate::graph::{Graph, Landing, NodeStatus};
use crate::journal;
use crate::plan::Plan;

/// How a run's `stop` left it.
///
/// One value rather than a pair of flags, because two booleans admit a state
/// nothing can mean — a run not stopped whose workers outlived the stop — and
/// every view that reports an in-flight node has to choose exactly one of these
/// sentences about it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopState {
    /// No stop has been recorded.
    #[default]
    NotStopped,
    /// A stop was recorded and every process the run had started was signalled.
    WorkersSignalled,
    /// A stop was recorded, but nothing established what became of the run's
    /// workers: this host gave no listing its process tree could be read from,
    /// or the driver is on a host this one cannot reach. They may still be
    /// running.
    WorkersUndetermined,
}

/// Everything the journal says about a run.
///
/// **Serialized as a whole** so a reader can resume a fold from where an earlier
/// one stopped rather than replaying the run's entire history — see
/// [`crate::checkpoint`]. Every field is written by the fold and read back by
/// it, and the one that is not — [`cross_dag`](Self::cross_dag), which
/// `crate::crossdag` fills in afterwards — is deliberately skipped, so what a
/// checkpoint carries is a fold of the journal and nothing a caller added to it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunState {
    /// Journal-only rework provenance restored by continuation.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] src/AGENTS.md keeps engine-only representations private, and Snapshot’s adjacent node-map suppressions document the String-key convention. These checkpoint keys are graph-validated node ids copied by the fold and joined to the existing String-keyed graph, status and supersession maps; this field retains that serialized identity shape.
    pub(crate) continued_reworks: BTreeMap<String, crate::payload::ContinuedRework>,
    /// The latest `hook-migrated` record of each launch-recorded hook: the command
    /// every later invocation of that hook runs in place of the launch record's,
    /// which is never rewritten. See [`crate::hookmigrate`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) migrated_hooks: crate::hookmigrate::Migrated,
    /// The desired graph the loop is converging toward, with every committed
    /// edit applied.
    pub graph: Graph,
    /// Latest journalled replacement for the launch's run-wide node overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_node_sets: Option<Vec<String>>,
    /// The plan the run was launched with, for the fields a graph does not
    /// carry — the goal and the name.
    pub plan: Option<Plan>,
    /// What the journal recorded about each node. A node absent from this map
    /// has not started, which is what `reparent` and `cancel` test for.
    pub recorded: BTreeMap<String, Recorded>,
    /// Each settled node's outcome, when it recorded one.
    pub outcomes: BTreeMap<String, String>,
    /// What each parked node's park recorded: who issued it, and why.
    ///
    /// Kept because a `requeue` is judged against the park rather than against
    /// the node, and nothing else in this state says whose decision the park
    /// was. Cleared when the node is requeued, which is the moment the park
    /// stops being a decision anything is held by.
    pub parks: BTreeMap<String, edits::Park>,
    /// The branch each settled node left behind, as its dispatch reported it.
    ///
    /// Not the same thing as the branch a node's *plan* pins: this is what the
    /// work actually landed on, which for an unpinned node the sibling named,
    /// and it is the only record of where preserved work is.
    pub branches: BTreeMap<String, String>,
    /// The `onevcs` session each node's **current** dispatch opened.
    ///
    /// Cleared when the node is dispatched again, so what it holds is the
    /// session that dispatch is working in rather than one an earlier attempt
    /// finished with. Read for a node still recorded `running`, which is the
    /// only time the question — *where is the work being done right now?* — has
    /// an answer at all.
    pub sessions: BTreeMap<String, crate::vcs::DispatchSession>,
    /// The dispatch each node had in flight when an adoption cleared it.
    ///
    /// A driver's death does not end the session its dispatch opened: the
    /// branch, the worktree, and whatever the worker had committed are all still
    /// there, and this is the only record of where. Without it the node becomes
    /// ready again, is dispatched into a fresh session, and the previous one is
    /// left unnamed anywhere a manager looks.
    pub abandoned: BTreeMap<String, crate::vcs::DispatchSession>,
    /// Where a human reads the change each published node opened.
    pub change_urls: BTreeMap<String, String>,
    /// Why each dispatch that ended for a reason other than the agent's verdict
    /// ended, in the words its producer classified it with.
    ///
    /// Written only by a settlement that carried one, like
    /// [`branches`](Self::branches) and [`change_urls`](Self::change_urls): most
    /// settlements carry none, and an entry cleared on any other event would turn
    /// a dispatch that died into one whose agent failed its task.
    //
    // llmlint: ignore[invalid_states_unrepresentable] a newtype here would have to hold the
    // producer's own word, and there is no vocabulary to hold it against: the classifications
    // belong to `oneharness`, which is deliberately not a dependency of this crate, so one
    // that layer adds has to arrive without this crate learning it. What could go wrong with
    // an unchecked one — a paragraph, or a line of its own, where a reader looks for a word —
    // is checked on both edges it crosses, by `engine::is_a_classification`: where it is
    // lifted off the dispatch's own detail, and again where this map is folded out of a
    // journal another build wrote and a person can edit.
    pub causes: BTreeMap<String, String>,
    /// The commit each node's branch was left at, as its settlement recorded it.
    ///
    /// Not the same thing as [`landing_commits`](Self::landing_commits): that one
    /// is where a change *reached its base*, and this is what the node's own
    /// branch carries — which for work that never landed is the only commit
    /// anybody can go and read.
    //
    // llmlint: ignore[invalid_states_unrepresentable] a commit is the plain string every
    // identifier in this crate is, for the reason `landing_commits` records. What could go
    // wrong with an unchecked one is checked where it enters, by `vcs::branch_head_in`.
    pub heads: BTreeMap<String, String>,
    /// What putting each kept branch on its identity's origin found to do, by
    /// node — written only by a settlement `preserved`, as its own `remote`.
    ///
    /// The sibling's own type rather than a word of this crate's: it is the
    /// sibling's answer, and a closed set of three is what keeps an unknown word
    /// a journal carried from being rendered as one of them. Omitted when empty,
    /// which is every run that kept no branch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remotes: BTreeMap<String, onevcs::Preservation>,
    /// The commit each node's change reached its base at, as `onevcs` reported
    /// it on the session's own stream.
    ///
    // llmlint: ignore[invalid_states_unrepresentable] a commit is the plain string every
    // identifier in this crate is, for the reason `src/plan.rs` and `src/crossdag.rs`
    // record: it is what the journal payload carries and what the sibling's own reference
    // grammar takes. What could go wrong with an unchecked one — a value that forges a row
    // where it is rendered — is checked where it enters, by `vcs::landing_commit_of`, which
    // is the only thing that writes this map.
    ///
    ///
    /// The one thing that names *where* a node's work landed, and therefore the
    /// only thing a release can be measured against: a baseline is captured at a
    /// landing, so asking whether a release carries this work means naming that
    /// landing. Folded from the relayed `merge-completed` rather than from a
    /// settlement, because the settlement records that a change landed and not
    /// what it landed as.
    pub landing_commits: BTreeMap<String, String>,
    /// The base each node's work is merged with, as `onevcs` named it on the
    /// session's own stream: the `base` of the session it opened, and then of
    /// the `merge-completed` its change landed with, where that one names it.
    ///
    /// What a died dispatch's guidance names its landing or its retirement
    /// against, so a reader is told *where* the work went rather than only that
    /// it went. Omitted when empty, which is every run without a lifecycle node.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] a node id and a branch are the plain strings every neighbouring map of this struct carries — `branches` holds the same kind of value — and the branch is checked where it enters, by `vcs::usable`, which is the only thing that writes this map.
    pub bases: BTreeMap<String, String>,
    /// The stack each lifecycle node was drafted on, folded from its
    /// settlement's `stack`: its stack parents and the stack base merging them.
    ///
    /// What a later pass reads a node's stack from — the root a dependent's own
    /// stack stands on, a restack, a continuation — without asking a host. A
    /// node's newest settlement that resolved a base and named no stack removes
    /// its entry, since that placement had none. Omitted when empty, which is
    /// every run whose nodes were never drafted on unlanded work.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) stacks: BTreeMap<String, crate::payload::SettledStack>,
    /// What each `rework` asked of the node it superseded, keyed by that node:
    /// its replacement, reason, instruction and the review comments it answers.
    ///
    /// Beside [`superseded`](Self::superseded), which a rework writes as a retry
    /// does, because that map cannot say a node was reworked rather than retried
    /// — and the two read opposite ways: a retried node failed, a reworked one
    /// finished and is being changed in review. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) reworks: BTreeMap<String, ReworkRecord>,
    /// The commit each branch a node of this run published last stands at, as the
    /// run saw it: off a relayed `push` of the branch while its publication runs,
    /// and off the settlement that names it.
    ///
    /// What tells a draft stacked on a branch that the branch moved — before the
    /// publication that moved it has settled, so a restack waits for its parent's
    /// push and never for its checks. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] a branch and a commit are the plain strings `branches` and `heads` beside this carry them as, each checked by `vcs::usable` where it enters, which is the only thing that writes this map.
    pub(crate) branch_heads: BTreeMap<String, String>,
    /// The restacks running now, by node, with the heads each brings its node onto.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) restacking: BTreeMap<String, crate::payload::Onto>,
    /// The nodes whose guard said they are needed on their current attempt, so the guard
    /// is not run again for it: an adopting driver dispatches such a node rather than asking
    /// again. A `requeue` starts a new attempt, which takes the node out. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] node ids, the String keys every map of this state is keyed by and the graph validates where it is loaded.
    pub(crate) guards_passed: BTreeSet<String>,
    /// The verdict each node's guard journalled on its current attempt where that verdict
    /// settles the node, until it does: a driver that stopped between the two leaves the
    /// adopting one to settle the node from this rather than run its guard again. Omitted
    /// when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] node ids, the String keys every map of this state is keyed by and the graph validates where it is loaded.
    pub(crate) guards_answered: BTreeMap<String, crate::payload::GuardEvaluated>,
    /// The `guard-started` record of each guarded node's latest guard: the attempt a kept
    /// answer has to name to be read back for the node. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] node ids, the String keys every map of this state is keyed by and the graph validates where it is loaded.
    pub(crate) guard_attempts: BTreeMap<String, crate::payload::RecordAt>,
    /// The last restack each node published. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) restacks: BTreeMap<String, RestackRecord>,
    /// Each node whose rework left its change request's title unverified, and
    /// why — until a `retitle` or another publication retitles it. Omitted when
    /// empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) titles_unverified: BTreeMap<String, crate::payload::TitleUnverified>,
    /// Each node's sessions whose provisioning failed, oldest first, one entry per
    /// session; a later session's success removes nothing. Omitted when empty.
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the plain node id every map on this struct is keyed by, which the graph validated; a node-id type for one field would not change what the struct can hold.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) provisioning_failures: BTreeMap<String, Vec<crate::provisioning::Failure>>,
    /// The sessions whose `provisioning-failed` surface is on the journal, so each
    /// raises one. Kept apart from the failures because the relay can journal a
    /// failure, and a refresh fold it, before the loop reaches it. Omitted when empty.
    // llmlint: ignore[invalid_states_unrepresentable] each is the token exactly as `onevcs` labelled its own record, compared and never parsed, as `provisioning::Failure::session` carries it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) provisioning_surfaced: BTreeSet<String>,
    // llmlint: ignore-block[invalid_states_unrepresentable] node ids, branches and commits are
    // the plain strings `bases`, `branches` and `heads` beside these carry them as — node ids
    // the graph validated, a branch and a commit `vcs::usable` or `onevcs` checked where the
    // record they fold from was written — and the payload types these hold are the published
    // records' own; a newtype on these alone would disagree with every neighbouring map.
    /// Each draft whose change request was merged into another node's branch, and that
    /// node. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) absorbed: BTreeMap<String, String>,
    /// Each draft whose change request was closed without merging, until it is reopened.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) closed_changes: BTreeSet<String>,
    /// Each draft a readjustment still owes, with the landed or absorbed nodes that made
    /// it owed. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) readjust_owed: BTreeMap<String, BTreeSet<String>>,
    /// How each node found landed by a readjustment was found. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) landed_how: BTreeMap<String, crate::payload::NodeLanded>,
    /// The last readjustment of each draft. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) readjusted: BTreeMap<String, crate::payload::NodeReadjusted>,
    /// The head each draft's check verdict was last read for. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) checks_read: BTreeMap<String, String>,
    /// Each reopened draft's restored base, until its retarget deletes it again.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) reopened: BTreeMap<String, String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The branch prefix `onevcs` reported putting in front of the branches it cut
    /// for this run's sessions — `""` once it cut one and reported none — which is
    /// what a stack base is named under. `None` until a session cut a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // llmlint: ignore[invalid_states_unrepresentable] the prefix is the plain string `onevcs` reports and every branch beside it in this struct is, checked where it enters by `vcs::usable` — the only thing that writes it, apart from the empty string a cut under no prefix is — and `onevcs` itself holds no newtype for it to borrow.
    pub(crate) branch_prefix: Option<String>,
    /// The branches an idle pass of this run's driver retired as holding no work
    /// beyond their base, folded from its `branches-retired`.
    ///
    /// A name leaves the set when a later session opens on it again, because
    /// that session cut it fresh from the base and it is a branch once more. So a
    /// name here is one that does not exist any more, which is what keeps a died
    /// dispatch's guidance from sending anybody to recover work from it. Keyed by
    /// the name alone: a pass reports its identity and a node's settlement does
    /// not, and the names a run's own nodes are cut under are its own. Omitted
    /// when empty, which is every run whose driver retired nothing.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] a branch is the plain string every neighbouring field of this struct carries it as — `branches`, `bases`, and the session's own branch, which `DispatchSession::branch` hands back as a `String` to compare — and a newtype on this one set would disagree with each of them and convert at every read. What could go wrong with an unchecked one is checked where it enters, by `vcs::usable`, which is the only thing that writes this set.
    pub retired_branches: BTreeSet<String>,
    /// Whether each published node's change reached its base branch.
    ///
    /// Written only by a settlement that observed one, like
    /// [`branches`](Self::branches) and [`change_urls`](Self::change_urls): an
    /// unmerged change request outlives the settlement that opened it, so the
    /// fact stands until the node settles again and overwrites its own entry,
    /// which is the only way the answer changes. A landing dropped on any other
    /// event would report an open change as one nobody had anything to say
    /// about, which is precisely when a planner starts deciding there is nothing
    /// left to do.
    pub landings: BTreeMap<String, Landing>,
    /// Where an operator settling each node from evidence stated its work landed.
    ///
    /// The tier the `landed` in [`landings`](Self::landings) rests on for these
    /// nodes, and the reference it was stated at: folded from a `settle`'s
    /// `landing-from-evidence`, which writes both, so every reader presents the
    /// statement rather than re-reading the branch the dispatch left behind — see
    /// [`StatedLanding`](crate::edits::StatedLanding). The newest statement about a
    /// node wins, and a later settlement **the run itself** records supersedes it,
    /// because that is a newer observation of the same node's work.
    ///
    /// Omitted when empty, which is every run nobody settled from evidence.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every neighbouring map of this struct keys by — `landings`, `branches`, `change_urls` — and it was validated where the graph took the node; a node-id newtype on this one field would disagree with each of them and convert at every read, which `src/AGENTS.md` names as drift. The value is the typed half: `StatedLanding` holds only a spelling its own parser accepted.
    pub stated_landings: BTreeMap<String, crate::edits::StatedLanding>,
    /// The change request an operator settling each node from evidence last stated
    /// its work landed in — kept when a later statement names a commit instead.
    ///
    /// What a release question about a stated commit falls back to when `onevcs`
    /// cannot resolve that commit: a squash commit sitting only on the base is not
    /// a spelling the sibling resolves work by, and the change request that carried
    /// it is. Superseded with [`stated_landings`](Self::stated_landings), by a later
    /// settlement the run records itself. See [`known_change_url`](Self::known_change_url).
    ///
    /// Omitted when empty, which is every run nobody settled at a change request.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "change_requests_only"
    )]
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every neighbouring map of this struct keys by — `landings`, `branches`, `change_urls` — and it was validated where the graph took the node; a node-id newtype on this one field would disagree with each of them and convert at every read, which `src/AGENTS.md` names as drift. The value is the typed half: `StatedLanding` holds only a spelling its own parser accepted, and `change_requests_only` refuses the commit one here.
    pub stated_change_urls: BTreeMap<String, crate::edits::StatedLanding>,
    /// The declared steps each node's attempt finished.
    ///
    /// What a continuation may skip, and the only record of it: a step is not a
    /// node, so nothing else in the journal says one finished.
    pub completed_steps: BTreeMap<String, Vec<String>>,
    /// When each node was dispatched, in epoch milliseconds.
    pub dispatched_at: BTreeMap<String, u64>,
    /// When each node settled, in epoch milliseconds.
    pub settled_at: BTreeMap<String, u64>,
    /// Human actions attested across the whole run.
    pub attestations: BTreeSet<String>,
    /// The decision points reported as holding dependents back and not yet
    /// reported as released, by the reference that clears each.
    pub decisions_pending: BTreeMap<String, PendingDecision>,
    /// The nodes reported as held and not yet reported as released, carrying the
    /// `reasons` array the record was written with.
    ///
    /// Held as the payload rather than as a parsed reason, for the same reason
    /// every other fold here keeps the producer's own words: a driver reading a
    /// record a later build wrote must not normalise a reason it has no variant
    /// for into one it has. What a fresh driver does with it is seed what it
    /// believes it is already holding, so it neither restates a hold its
    /// predecessor opened nor loses the release of one.
    ///
    /// The typed reading happens where the reasons are *used*, not here:
    /// `engine`'s `HoldReason::of_payload` refuses a payload it cannot read, and
    /// a node whose reasons do not all parse is dropped from what the driver
    /// believes it holds rather than folded in malformed.
    // llmlint: ignore[invalid_states_unrepresentable] a typed enum here cannot
    // reject anything this one accepts: the array is a persisted record a *later*
    // build may have written, so any enum able to round-trip it needs an
    // `Unknown(Value)` variant, which is this type again behind one more parse.
    // The rejecting boundary is `HoldReason::of_payload` at the point of use,
    // named above; making it the fold's boundary instead would silently discard a
    // reason a newer driver wrote, which is the bug this field exists to avoid.
    pub holds: BTreeMap<String, Vec<Value>>,
    /// When each node's open hold of each kind began, by the kind's word — and
    /// [`RELEASE_AWAITED`] for a hold awaiting a release — as the run's own
    /// `node-held` records date it: a hold of a kind starts at the first record
    /// carrying it, and ends at one that does not, at `node-unheld`, or at the
    /// node's dispatch. Folded so a reader dates a hold without reading the run's
    /// history for it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed as `holds` beside it is: by the graph-validated node id the record carries, and by the kind's own wire word.
    pub(crate) held_since: BTreeMap<String, BTreeMap<String, u64>>,
    /// The stamp of the latest node dispatch or settlement: what an elapsed watch
    /// reports as the run's last progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_progress_at: Option<u64>,
    /// Every record of the few rare kinds a driver reads back whole when it starts
    /// — a release a node adopted or that arrived for it, and the attempts a
    /// landing superseded — kept as written and in the order folded, so their
    /// readers decide from them exactly as they did from the journal without
    /// reading the run's history for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) recalled: Vec<Envelope>,
    /// The nodes a note was delivered to or withdrawn from, by any commit folded:
    /// whose dispatches [`recalled`](Self::recalled) keeps, so a fold of a node's
    /// notes over those records resets where a fold over the whole journal does.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] by the node id each note record carries, as `held_since` is keyed.
    pub(crate) noted: BTreeSet<String>,
    /// Where the latest `oneagentgraph` record of each node said its turn was:
    /// what a note to a node with no turn in flight is addressed to.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed as `held_since` beside it is, by the node id the record carries.
    pub(crate) last_turns: BTreeMap<String, crate::agentgraph::TurnAddress>,
    /// Every node a `node-dispatched` of this crate's named, whatever became of it
    /// since: what `status` counts a run's own dispatches by.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] the node ids `node-dispatched` records carry, which the graph validated when it dispatched them, as `held_since` is keyed.
    pub(crate) dispatched_nodes: BTreeSet<String>,
    /// The `detail` each node's newest `node-settled` carried, where it carried one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the node id the record carries, as `held_since` is; the value is the settlement's own prose, quoted and never parsed.
    pub(crate) settled_details: BTreeMap<String, String>,
    /// The releases each node's newest `node-settled` said it still awaits, where it
    /// named any this build can read: what `status --json` lists for a node held
    /// for a release, read off the fold rather than the run's history.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the node id the record carries, as `settled_details` beside it is.
    pub(crate) settled_awaiting: BTreeMap<String, Vec<crate::views::AwaitedRelease>>,
    /// The first record of each node's latest session `onevcs` opened: what the
    /// write-back pins a dispatch in flight to.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the node id the record carries, as `held_since` is.
    pub(crate) sessions_opened: BTreeMap<String, SessionOpened>,
    /// Every node an `edit-committed` added, as the newest addition wrote it —
    /// removed nodes included, which the graph no longer holds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the id of the node it holds, which the graph validated when the edit was committed.
    pub(crate) nodes_added: BTreeMap<String, crate::plan::Node>,
    /// Each node's settlement as the write-back board holds it: the newest
    /// `node-settled`'s payload, less a clean restack's or readjustment's that left
    /// the draft where it was.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the node id the record carries, as `held_since` is; the value is the producer's own payload, kept as written for the reason `holds` keeps its reasons so.
    pub(crate) board_settlements: BTreeMap<String, serde_json::Map<String, Value>>,
    /// The nodes whose next settlement ends a restack or readjustment no agent turn
    /// was spent on. See [`board_settlements`](Self::board_settlements).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    // llmlint: ignore[invalid_states_unrepresentable] the node ids `node-settled` records carry, as `board_settlements` beside it is keyed.
    pub(crate) settled_clean: BTreeSet<String>,
    /// The run-end hook's marker the epoch the run is now in carries, if it carries
    /// one: what [`crate::hooks::adoption_starts_epoch`] asks, folded as each
    /// record arrives by the one rule [`crate::hooks`] reads a journal by, so an
    /// adoption decides it without walking the run's history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hook_marker: Option<crate::hooks::FiredOver>,
    /// The completion reasons the planner has journalled.
    pub completion_requests: Vec<String>,
    /// Surfaces sent, and surfaces a planner actually read.
    pub surfaces_queued: u64,
    /// Surfaces consumed through `next`. This is what restarts the check-in clock.
    pub surfaces_read: u64,
    /// When the last surface was read, in epoch milliseconds.
    pub last_surface_at: Option<u64>,
    /// The last event of any kind, in epoch milliseconds — the run's own
    /// evidence that something is still writing to it.
    pub last_write_at: Option<u64>,
    /// What `stop` left the run as, **while no later adoption has driven it**.
    ///
    /// Cleared by `driver-adopted`, for the reason [`let_go_by`](Self::let_go_by)
    /// is: the stop is evidence about the driver it ended, and a driver that
    /// adopts the run afterwards is driving it. Left standing, every reader that
    /// takes a recorded stop as proof the driver is dead — the views, the watch,
    /// the unwatched reader's settlement — went on reporting the replacement
    /// driver dead and the run settled. The record itself stays on the journal
    /// as history; what ends here is its claim about the run now.
    pub stop: StopState,
    /// The driver that let go of this run to fire its run-end hook, while no later
    /// adoption has driven it since.
    ///
    /// Read off the firing's own journal stream, so a reader holding the launch
    /// record can tell whether the driver it names is the one that let go: that
    /// process is still alive while it awaits the hook, and without this it reads
    /// as driving a run it has released. Cleared by `driver-adopted`, because a
    /// driver that adopts the run afterwards is driving it. Omitted when absent, so
    /// a fold of a run that fired no hook is written as it always was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub let_go_by: Option<DriverClaim>,
    /// What the journal says about whether the run's launching session still owes
    /// it attention: the closure rule of `docs/contract-divergences.md` entry 98.
    /// Omitted when empty, so a fold of a run no driver of that release drove is
    /// written as it always was.
    #[serde(default, skip_serializing_if = "Closure::is_empty")]
    pub(crate) closure: Closure,
    /// Whether the fold met a line it could not read. Strict replay reports
    /// rather than silently folding an incomplete graph.
    pub strict: bool,
    /// Every node this run's nodes named across another run's DAG.
    pub cross_dag_watches: BTreeMap<String, u64>,
    /// Where each resolved upstream had got when this run first resolved it.
    ///
    /// Folded from the journal rather than held in a process, because a watch
    /// outlives the process that captured it: a baseline a fresh driver
    /// re-derived would never see the upstream move.
    pub cross_dag_baselines: BTreeMap<String, u64>,
    /// The `(dependency, consumer)` pairs already reported as moved, so a watch
    /// reports once rather than once per reconcile pass.
    pub cross_dag_reported: BTreeSet<(String, String)>,
    /// How each cross-DAG dependency resolved, for the caller that went and
    /// looked.
    ///
    /// Empty by default, and an absent reference derives as blocked — so a
    /// reader that cannot reach another run's ledger reports a consumer as
    /// waiting rather than inventing an answer about it. `crate::crossdag` is
    /// what fills this in.
    #[serde(skip)]
    pub cross_dag: BTreeMap<String, NodeStatus>,
    /// The notes still owed to a node's **next dispatch**.
    ///
    /// A note carries exactly one dispatch: it attaches to the node's next one
    /// and is consumed when that dispatch takes it, so a correction is stated
    /// once rather than repeated at every later attempt. A note the running turn
    /// already took never enters this set at all.
    pub pending_context: BTreeMap<String, String>,
    /// Every candidate each node's identity chains stepped past, in the order
    /// the store recorded them.
    ///
    /// The only record in the merged store that says *which* identity refused
    /// and *which side* of the conversation asked it. Without it a node that
    /// failed on an exhausted subscription reads exactly like one that failed
    /// its own gate, and the two sides of a member prefer different identities —
    /// so a fix aimed at the wrong chain changes nothing and the run fails the
    /// same way again.
    pub refusals: BTreeMap<String, Vec<Refusal>>,
    /// Every oneharness invocation each node's members actually **ran**, in the
    /// order the store recorded them.
    ///
    /// The other half of [`refusals`](Self::refusals), and the only thing that
    /// tells a chain which recovered from one which ran out: an advance names
    /// the candidate a chain stepped past, and the invocation published beside
    /// it names the identity that went on to serve that side's turn. Without it
    /// every fall-through reads as fatal, and a reader is sent at a
    /// subscription that never blocked a turn.
    pub served: BTreeMap<String, Vec<ServiceRecord>>,
    // llmlint: ignore-block[invalid_states_unrepresentable] both sides are node ids, and a
    // node id is the plain `String` every map on this struct is keyed by — `recorded`,
    // `outcomes`, `branches`, and the rest — for the reason `src/error.rs`'s file-level
    // suppression states: a `NodeId` newtype is a public item `docs/contract.md` does not
    // name. Neither side is unchecked: both come off an `edit-committed` the reconciler
    // wrote, which validated the superseded node against the live graph and refused a
    // replacement id that was blank or already taken.
    /// The replacement each superseded node was retried under.
    ///
    /// **The one record that says a failure was answered.** A `retry` takes the
    /// node it supersedes out of the graph in the same edit, so every view built
    /// from the graph loses it — while the store still carries the `node-settled`
    /// that failed it, with nothing beside that record saying it was replaced. A
    /// reader of the stream, the run's own observer included, met a `failed` node
    /// and proposed retrying work that had already been redone and merged; on one
    /// run eleven entries read `failed` and not one was a node anybody could
    /// retry. This is what every reader of that settlement is qualified by.
    pub superseded: BTreeMap<String, String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// What each node's dispatch is doing *now*, from the relayed stream.
    ///
    /// The one question no event of this crate's own can answer: a
    /// `node-dispatched` says a dispatch started and nothing after it, so a node
    /// in flight for half an hour reads the same whether it is working or
    /// wedged. The siblings say the rest, and this is where it is read.
    ///
    /// Cumulative per node, because execution is: a node is dispatched, retried,
    /// and requeued within one continuous run, and what the store holds for it
    /// is everything it has recorded. How long the *current* attempt has been
    /// going is [`dispatched_at`](Self::dispatched_at), which a view reports
    /// beside this.
    pub activity: BTreeMap<String, NodeActivity>,
}

/// What the journal recorded about one node: the status it stated, and — for the
/// one status where "what the node is" and "what is running for it" are
/// different questions — when the cancellation that parked it was asked for.
///
/// A `cancel` parks the node at once and *asks* the live turn to commit and end,
/// so `parked` is the only status that can still have a dispatch behind it — and
/// it is the same word for the opposite situation, a node the planner idled with
/// nothing running.
///
/// One value rather than a status beside a map of cancellation times, so every
/// transition writes the whole of it and a wait cannot outlive the park that
/// carried it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Recorded {
    /// The status the journal stated, with nothing left running for the node.
    At(NodeStatus),
    /// A node a `cancel` parked while its dispatch was still running.
    ///
    /// A variant rather than a timestamp beside `At(Parked)`: there is no status
    /// field left to disagree with the wait, so a cancellation in flight cannot
    /// be recorded against a node that is not parked.
    Cancelling {
        /// When the cancellation was asked for, in epoch milliseconds.
        since: u64,
    },
}

impl Recorded {
    /// The status the journal stated. A cancellation in flight is a park: the
    /// flag holding the node out of every later dispatch is already set, and
    /// only a requeue clears it.
    pub fn status(self) -> NodeStatus {
        match self {
            Self::At(status) => status,
            Self::Cancelling { .. } => NodeStatus::Parked,
        }
    }

    /// When the cancellation that parked this node was asked for, while the
    /// dispatch it asked to stop is still out there.
    pub fn cancelling_since(self) -> Option<u64> {
        match self {
            Self::At(_) => None,
            Self::Cancelling { since } => Some(since),
        }
    }
}

/// What one `rework` asked of the node it superseded, as the fold keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
// llmlint: ignore-block[invalid_states_unrepresentable] the fields of the
// `rework-requested` operation this is folded from, which `compile_rework` judged —
// a node id, and prose refused blank there — held as the `String`s that operation
// carries them as.
pub(crate) struct ReworkRecord {
    /// The replacement it was reworked under.
    pub(crate) replacement: String,
    /// Why.
    pub(crate) reason: String,
    /// What it changes.
    pub(crate) instruction: String,
    /// The review comments it answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) comments: Vec<crate::channel::ReworkComment>,
    /// The title the op stated, where it stated one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// One restack a node published, as its `node-restacked` and the
/// `node-restack-started` before it recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestackRecord {
    /// Each stack parent's branch and the head it was brought onto.
    pub(crate) onto: crate::payload::Onto,
    /// What the restack left the node's branch at, and how it published.
    pub(crate) restacked: crate::payload::NodeRestacked,
}

/// A decision point a driver reported as holding dependents back and has not
/// reported as released.
///
/// Folded from the journal rather than held in a process, because a decision
/// outlives the driver that reported it: an adoption picks up a run parked on
/// one, and a fresh loop that did not know what its predecessor was holding
/// would clear it silently — the pause reported, the release never.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingDecision {
    /// What kind of decision it is, in the vocabulary its raiser used.
    pub kind: String,
    /// The nodes it was reported as holding back.
    pub unblocks: Vec<String>,
}

/// What one node's dispatch has recorded, and what it last said it was doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeActivity {
    /// The tool the last `turn-activity` named, with its bounded detail.
    ///
    /// `None` until one arrives, and never a stand-in for one: a dispatch that
    /// has recorded something without naming a tool is not a dispatch doing
    /// "nothing", and reporting it as one is the misreading this whole readout
    /// exists to prevent.
    pub doing: Option<Doing>,
    /// What this node's dispatch has done, once it has done anything.
    ///
    /// Named for progress rather than for events because a heartbeat is an event
    /// and is not one of these — see [`evidences_progress`] — so this is what the
    /// dispatch has done rather than how long it has been alive.
    pub progress: Option<Progress>,
    /// When this node's dispatch last said it was **alive** without having
    /// produced anything, in epoch milliseconds.
    ///
    /// Held apart from [`progress`](Self::progress) because the two answer
    /// opposite questions, and their union answers neither.
    pub last_heartbeat_at: Option<u64>,
    // llmlint: ignore-block[invalid_states_unrepresentable] the read API onepipeline-ui
    // links, whose shape this node's task fixes verbatim — `NodeActivity.domain:
    // Option<String>` beside `NodeActivity.sealed: Option<SealedActivity>` — and where each
    // projection site that sets the domain sets the activity counts beside it.
    /// The confidentiality domain the node's dispatch is sealed in, or `None` for an
    /// unsealed one. Omitted when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// What a sealed node's dispatch has done, counted from the shape of its records
    /// alone: never its text. `None` for an unsealed node. Omitted when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<SealedActivity>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// A sealed node's activity as its records' shape gives it: how many turns, tool
/// calls and messages, how many characters they carried, and when the last arrived,
/// in epoch milliseconds — and nothing of what any of them said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealedActivity {
    /// Turns started.
    pub turns: u64,
    /// Tool calls made.
    pub tool_calls: u64,
    /// Messages and reasoning the turns produced.
    pub messages: u64,
    /// Characters the records carried, as their shape counts them.
    pub chars: u64,
    /// When the last one arrived, in epoch milliseconds.
    pub last_at: Option<u64>,
}

/// What a node's dispatch last said it was doing: words read off the record,
/// or the reference whose description says it.
///
/// One value rather than a text beside an optional reference, because the two
/// are never both the answer. Serialized as the text itself, or as the
/// reference, so a checkpoint carries whichever the record did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Doing {
    /// Words the record carried, or a step this crate named.
    Said(String),
    /// The last `turn-activity` this dispatch recorded, where it referenced its
    /// history rather than carrying a copy: described when the readout is drawn
    /// rather than when the record is folded — a fold reads no history file,
    /// so a state resumed from a checkpoint never carries an answer the file
    /// has since changed.
    Referenced(ActivityReference),
}

/// A `turn-activity`'s reference into its history, and nothing else: a copy, or
/// a reference of another kind, is not what a dispatch's last activity can be.
///
/// Serialized as `{"activity": …}`, the spelling the same reference has as a
/// [`crate::views::transcript::TranscriptRef`], so a checkpoint reads the same
/// either way — and one naming anything else is refused rather than read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityReference {
    activity: oneagentgraph::event::ActivityTranscript,
}

impl ActivityReference {
    /// Wrap the reference a `turn-activity` carried.
    pub fn new(activity: oneagentgraph::event::ActivityTranscript) -> Self {
        Self { activity }
    }

    /// The reference, as the resolver reads one.
    pub fn transcript(&self) -> crate::views::transcript::TranscriptRef {
        crate::views::transcript::TranscriptRef::Activity(self.activity.clone())
    }
}

impl Doing {
    /// The words, where the record carried words.
    #[must_use]
    pub fn said(&self) -> Option<&str> {
        match self {
            Self::Said(said) => Some(said),
            Self::Referenced(_) => None,
        }
    }
}

/// What one node's dispatch has done that this build can date: how many
/// envelopes evidencing progress have arrived since the first one it could place
/// in time, and when the last of those did.
///
/// One value, because they are one fact. Apart, they admit a dispatch that has
/// recorded events at no time and one that has recorded none at a time, and a
/// view rendering either claims an age nothing measured — which is the misreading
/// this whole readout exists to prevent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    events: NonZeroU64,
    last_at: u64,
}

impl Progress {
    /// The first envelope evidencing progress, where this build can place it in
    /// time.
    ///
    /// A dispatch whose every envelope so far carries a stamp this build cannot
    /// read has recorded nothing it can age, and is reported as having recorded
    /// nothing rather than as having recorded something a moment ago. Those
    /// arrivals are left out of the count as well, because there is nowhere to
    /// hold them that does not also assert a moment — a count standing alone is
    /// the half of this pair a view renders as an age.
    pub(crate) fn first(at: Option<u64>) -> Option<Self> {
        Some(Self {
            events: NonZeroU64::MIN,
            last_at: at?,
        })
    }

    /// This record with one more envelope in it.
    ///
    /// One whose stamp this build cannot read still counts — it happened — and
    /// leaves the age standing at the last arrival that could be placed, which is
    /// the only thing there is to age it by.
    pub(crate) fn and(self, at: Option<u64>) -> Self {
        Self {
            events: self.events.saturating_add(1),
            last_at: at.unwrap_or(self.last_at),
        }
    }

    /// How many have arrived since the first one this build could place in time.
    pub fn events(self) -> u64 {
        self.events.get()
    }

    /// When the last of those did, in epoch milliseconds.
    pub fn last_at(self) -> u64 {
        self.last_at
    }
}

/// One candidate a node's identity chain stepped past, and how often it was
/// recorded.
///
/// The advance itself is `oneagentgraph`'s **own** payload type, held whole
/// rather than copied field by field: the identity, `oneharness`'s
/// classification of why the candidate could not run, and — for a two-party
/// member — which side of the conversation the chain belonged to are that
/// library's contract, and a second declaration of them here is a second thing
/// to keep true. What this crate adds is what the *envelope* carried around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refusal {
    /// The advance exactly as `oneagentgraph` published it.
    pub advanced: oneagentgraph::event::FallbackAdvanced,
    /// The member whose chain it was, as the producer labelled the envelope.
    ///
    /// What names the side when the advance's own `role` does not: a
    /// single-sided member has one side and stamps none, and a record that
    /// named neither is one this crate must not invent a side for. That is the
    /// whole failure being fixed — a fix aimed at the wrong side of a
    /// conversation changes nothing.
    pub member: MemberLabel,
    /// How many records carried this same side, identity, reason, and turn.
    ///
    /// Non-zero because a refusal exists only by having been recorded once.
    /// Deliberately not a count of *turns*: one turn's chain can record the same
    /// candidate more than once, so this counts records and a view that said
    /// turns would be making a measurement nothing here made.
    pub records: std::num::NonZeroU64,
}

/// One oneharness invocation a node's member actually **ran**, and the member
/// it ran for.
///
/// The invocation is `oneagentgraph`'s **own** payload type, held whole for the
/// reason [`Refusal`] holds its advance whole: the side, the turn, and the
/// composed identity that reproduces the run are that library's contract, and a
/// second declaration of them here is a second thing to keep true.
///
/// Only a two-party member publishes these — a single-sided one has one chain
/// and attributes nothing per side or per turn — so a node whose records carry
/// none is a node this crate cannot say either way about, never one whose chains
/// ran out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRecord {
    /// The invocation exactly as `oneagentgraph` published it.
    pub session: oneagentgraph::event::OneharnessSession,
    /// The member whose invocation it was, as the producer labelled the
    /// envelope — read exactly as [`Refusal::member`] is, so the two pair on
    /// the same fact rather than on two readings of it.
    pub member: MemberLabel,
}

/// The member an envelope named, as far as this build could read it.
///
/// Three answers rather than an [`Option`], because the third is a different
/// fact and reading it as either of the others is a claim nothing supports: a
/// label a producer stamped and this build cannot read is **not** a producer
/// that stamped none, and a view saying "the record does not name a side" about
/// one would be denying a record that does name one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemberLabel {
    /// The producer stamped one, and it reads.
    Named(String),
    /// The producer stamped none. A single-sided member's envelope is the
    /// ordinary case.
    Unstamped,
}

/// Whether a relayed envelope is `oneagentgraph`'s "a chain stepped past a
/// candidate".
///
/// Read **through that library's own enum** rather than compared against a
/// string of this crate's: the kind is the sibling's vocabulary, and a literal
/// here would be a second copy of a contract it owns — one that keeps matching
/// after the producer renames the kind, and silently stops attributing anything.
/// A kind this build has no reading of simply is not one. Compared with the enum's
/// own spelling of the kind, which is the one its wire form parses back from, rather
/// than by parsing every record's kind: the fold asks this of each one it reads.
fn is_fallback_advanced(kind: &crate::event::EventKind) -> bool {
    kind.0 == oneagentgraph::event::EventKind::FallbackAdvanced.as_str()
}

/// Whether one relayed kind is `oneagentgraph`'s `oneharness-session`.
///
/// Read the same way [`is_fallback_advanced`] is, and for the same reason: the
/// kind is that library's own, so it is recognised by that library's spelling of
/// it rather than by one kept here.
fn is_oneharness_session(kind: &crate::event::EventKind) -> bool {
    kind.0 == oneagentgraph::event::EventKind::OneharnessSession.as_str()
}

/// The kind `oneagentgraph` reports a bounded tool summary as.
///
/// A wire string rather than one of [`journal::PipelineKind`]'s: it is the
/// sibling's vocabulary, and this crate reads that half of the merged store
/// without closing it.
const TURN_ACTIVITY: &str = "turn-activity";

/// Whether one relayed envelope is evidence that its dispatch **did**
/// something, rather than only that it is still there.
///
/// Every kind but two is: fetching, gating, and publishing are work as much as
/// a turn naming a tool. `member-heartbeat` is an exception by its producer's
/// own definition — "a member is alive but has produced nothing since the last
/// heartbeat" — and arrives every few seconds from any live process regardless
/// of progress, so a clock it advanced could never read a stall. A file change is
/// the other: it is read off the disk beside the turn, may be another process's
/// doing, and arrives after the call that made it, which was already counted.
///
/// The spelling is read off the producing library's enum, so a rename there is
/// a compile error rather than a clock that silently stops reading.
pub(crate) fn evidences_progress(event: &Envelope) -> bool {
    event.kind.0 != oneagentgraph::event::EventKind::MemberHeartbeat.as_str()
        && !is_file_change(event)
}

/// Whether one relayed envelope records what changed on disk during a turn.
fn is_file_change(event: &Envelope) -> bool {
    event.kind.0 == TURN_ACTIVITY
        && event.payload.get("kind").and_then(Value::as_str)
            == Some(oneharness_core::domain::file_changes::KIND)
}

/// The driver a run-end hook's firing names: the host, and the process on it that
/// let go of the run.
///
/// Read off the firing's journal stream, which this crate stamps as
/// `<host>-<pid>` on everything it writes — so a stream in any other form is not
/// one this crate wrote, identifies no driver, and folds as none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ClaimAsWritten")]
pub struct DriverClaim {
    /// The host the pid is meaningful on. Never empty: a claim naming no host
    /// names a pid on no machine, which identifies no driver. Private, so the two
    /// ways a claim is built — a stream and a checked document — are the only ones.
    host: String,
    /// The process that let go.
    pid: std::num::NonZeroU32,
}

/// A driver claim as a document carries it, before its host is checked.
///
/// The checkpoint and the summary are read back into [`DriverClaim`] through this,
/// so a document cannot put back the empty host [`DriverClaim::of_stream`]
/// refuses.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimAsWritten {
    host: String,
    pid: std::num::NonZeroU32,
}

impl TryFrom<ClaimAsWritten> for DriverClaim {
    type Error = String;

    fn try_from(written: ClaimAsWritten) -> std::result::Result<Self, Self::Error> {
        if written.host.is_empty() {
            return Err(
                "a driver claim names no host, so the pid beside it identifies no driver"
                    .to_string(),
            );
        }
        Ok(Self {
            host: written.host,
            pid: written.pid,
        })
    }
}

impl DriverClaim {
    /// The driver a journal stream names, when it names one.
    pub(crate) fn of_stream(stream: &str) -> Option<Self> {
        let (host, pid) = stream.rsplit_once('-')?;
        let pid = pid.parse().ok()?;
        (!host.is_empty()).then(|| Self {
            host: host.to_string(),
            pid,
        })
    }

    /// Whether this is the driver a launch record's claim names.
    pub(crate) fn is(&self, host: Option<&str>, pid: Option<std::num::NonZeroU32>) -> bool {
        host == Some(self.host.as_str()) && pid == Some(self.pid)
    }
}

/// [`RunState::stated_change_urls`] as a checkpoint holds it, refusing a commit
/// where only a change request's URL belongs.
fn change_requests_only<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<BTreeMap<String, edits::StatedLanding>, D::Error> {
    let read = BTreeMap::<String, edits::StatedLanding>::deserialize(reader)?;
    if let Some((node, commit)) = read
        .iter()
        .find(|(_, stated)| matches!(stated, edits::StatedLanding::Commit(_)))
    {
        return Err(serde::de::Error::custom(format!(
            "stated_change_urls names the commit {commit:?} for node {node:?}, where only a \
             change request's URL belongs",
            commit = commit.reference()
        )));
    }
    Ok(read)
}

/// The journal's own account of whether a run is **closed** — entry 98 of
/// `docs/contract-divergences.md` states the rule; this is the part of it the
/// journal holds.
///
/// Three facts and no verdict: an acknowledgement beside the run is the third
/// way a run closes, and it is not in the journal, so what is closed is decided
/// where both are in hand.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Closure {
    /// Whether a driver of the release that wrote the closure rule has driven
    /// the run: some `run-started` or `driver-adopted` carried
    /// [`journal::OWED_UNTIL_CLOSED`]. Never cleared, because a run held to the
    /// rule once is held to it for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owed_until_closed: Option<crate::payload::Owed>,
    /// Whether a `completion-requested` has been recorded since the run last
    /// re-opened.
    // llmlint: ignore[invalid_states_unrepresentable] a two-state fact with no invalid combination: it is set by a `completion-requested` and cleared by a re-opening, on a run held to the closure rule or not, and it is copied as-is into the public `RunSummary::completion_requested: bool` the run-summary v8 golden pins, so a narrower type here would only be converted back at that one read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) completion_requested: bool,
    /// When the run last re-opened — its latest `driver-adopted` or
    /// `edit-committed` — in epoch milliseconds. An acknowledgement made before
    /// it closes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reopened_at: Option<u64>,
}

impl Closure {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A later `driver-adopted` or `edit-committed`: whatever closed the run
    /// before it no longer does.
    fn reopened(&mut self, at: Option<u64>) {
        self.completion_requested = false;
        // A record whose instant this build cannot read still re-opens the run,
        // at the latest instant the fold has read; the caller hands that in.
        if at.is_some() {
            self.reopened_at = at;
        }
    }
}

impl RunState {
    /// Whether this failure's session already has its record on some node.
    fn provisioning_recorded(&self, failure: &crate::provisioning::Failure) -> bool {
        self.provisioning_failures
            .values()
            .flatten()
            .any(|recorded| recorded.session == failure.session)
    }

    /// Whether a stop has been recorded at all, however it went, with no
    /// adoption driving the run since.
    ///
    /// Not "the run's work has ended": a recorded stop may have reached nothing.
    /// [`stop`](Self::stop) is what says which, and why an adoption clears it.
    pub fn stop_recorded(&self) -> bool {
        self.stop != StopState::NotStopped
    }

    /// The change request the run knows one node's work by: the one an operator
    /// last stated it landed in, or else the one its own settlement opened.
    ///
    /// What a release question asked at a stated **commit** is asked again at when
    /// `onevcs` answers that it cannot resolve the commit — see
    /// `docs/contract-divergences.md` entry 40.
    ///
    /// Only ever a change request's URL: both sources are held to the spelling a
    /// settle may state, because each is read out of a journal or a checkpoint —
    /// files another build wrote and a person can edit — and what it becomes is a
    /// reference `onevcs` is asked about and a word printed onto a command line.
    pub(crate) fn known_change_url(&self, node: &str) -> Option<String> {
        self.stated_change_urls
            .get(node)
            .cloned()
            .or_else(|| edits::StatedLanding::parse(self.change_urls.get(node)?))
            .and_then(|known| match known {
                edits::StatedLanding::ChangeRequest(url) => Some(url),
                edits::StatedLanding::Commit(_) => None,
            })
    }

    /// The frontier an edit is judged against, as far as the *ledger* says.
    ///
    /// Which dispatches are still running is not in it, because the journal
    /// cannot say: a dispatch is a live process, and only the loop driving it
    /// knows. That half is filled in by the reconciler, which is the caller that
    /// has it — see [`Frontier::in_flight`].
    pub fn frontier(&self) -> Frontier {
        Frontier {
            recorded: self.statuses_recorded(),
            attestations: self.attestations.clone(),
            // The run's human items, which only a caller holding the launch record reads.
            approved: BTreeSet::new(),
            parks: self.parks.clone(),
            in_flight: BTreeMap::new(),
            // The launch's, and only a caller holding the launch record has it.
            node_validator: None,
            run_node_sets: self.run_node_sets.clone(),
            graph_validation: None,
            // The envelope's being judged, and only what judges one has it.
            required_checks: None,
            stated_landings: self.stated_landings.clone(),
            landings: self.landings.clone(),
            branches: self.branches.clone(),
            change_urls: self.change_urls.clone(),
            superseded: self.superseded.clone(),
            restacking: self.restacking.keys().cloned().collect(),
            absorbed: self.absorbed.clone(),
            export_edges: self
                .plan
                .as_ref()
                .map(|plan| crate::boundary::edges_now(&plan.export_edges, &self.superseded))
                .unwrap_or_default(),
        }
    }

    /// The statuses alone, for the two readers that judge a node by where it got
    /// to and have no use for what may still be running for it: an edit, which
    /// asks [`Frontier::in_flight`] that question instead, and the derivation,
    /// which is about the graph rather than about any dispatch.
    fn statuses_recorded(&self) -> BTreeMap<String, NodeStatus> {
        self.recorded
            .iter()
            .map(|(id, recorded)| (id.clone(), recorded.status()))
            .collect()
    }

    /// The session each node still recorded `running` is working in.
    ///
    /// The **sessions**, and so not every dispatch in flight: a node whose
    /// dispatch opened none is not in it, because a direct agent node has no
    /// repository and so has no branch to be anywhere. Nor is a settled node —
    /// a session an earlier attempt finished with is closed, and naming it would
    /// send a reader to a worktree that is gone.
    pub fn sessions_in_flight(&self) -> BTreeMap<String, crate::vcs::DispatchSession> {
        self.recorded
            .iter()
            .filter(|(_, recorded)| recorded.status() == NodeStatus::Running)
            .filter_map(|(id, _)| Some((id.clone(), self.sessions.get(id)?.clone())))
            .collect()
    }

    /// Whether a ready human action is outstanding: one nobody has attested.
    ///
    /// Half of what makes a stalled run *waiting on a person* rather than
    /// abandoned, re-derived from the graph rather than from any round state. The
    /// other half is a blocking surface, which lives in the channel rather than
    /// the graph and so cannot be read here — [`views::decision_outstanding`] is
    /// the whole question, and every verdict about a stalled run asks that one.
    ///
    /// [`views::decision_outstanding`]: crate::views::decision_outstanding
    pub fn awaiting_human_action(&self) -> bool {
        self.statuses()
            .values()
            .any(|status| *status == NodeStatus::Waiting)
    }

    /// Every node's status, with the derived gates recomputed against the graph
    /// as it stands now.
    ///
    /// Answered from what this process last derived where nothing the answer is
    /// a function of has moved — see [`DERIVED`]. The uncached derivation is
    /// [`statuses_with`](Self::statuses_with), which is what a caller resolving
    /// its references some other way asks.
    pub fn statuses(&self) -> BTreeMap<String, NodeStatus> {
        let settled = self.settled();
        if let Some(mut derived) = derived_already(&self.graph, &settled, &self.cross_dag) {
            self.ready_until_guard_answers(&mut derived);
            return derived;
        }
        let mut derived = crate::graph::derive(&self.graph, &settled, &|dependency| {
            self.cross_dag.get(dependency).copied()
        });
        crate::loopstats::statuses_derived();
        remember_derived(&self.graph, &settled, &self.cross_dag, &derived);
        self.ready_until_guard_answers(&mut derived);
        derived
    }

    /// Every node's status, resolving cross-DAG references through `upstream`.
    pub fn statuses_with(
        &self,
        upstream: &dyn Fn(&str) -> Option<NodeStatus>,
    ) -> BTreeMap<String, NodeStatus> {
        crate::loopstats::statuses_derived();
        let mut derived = crate::graph::derive(&self.graph, &self.settled(), upstream);
        self.ready_until_guard_answers(&mut derived);
        derived
    }

    /// A guarded human node whose guard has not yet said it is needed is `ready` — its
    /// guard is what it is ready for — rather than `waiting`: nobody is asked, no decision
    /// holds its dependents and no item is raised until the guard has answered. Applied
    /// over the derivation rather than inside it, since what a guard said is this run's
    /// record and not the graph's.
    fn ready_until_guard_answers(&self, derived: &mut BTreeMap<String, NodeStatus>) {
        for node in self.graph.iter() {
            if node.kind == crate::plan::NodeKind::Human
                && node.guard.is_some()
                && !self.guards_passed.contains(&node.id)
                && !self.recorded.contains_key(&node.id)
            {
                if let Some(status) = derived.get_mut(&node.id) {
                    if *status == NodeStatus::Waiting {
                        *status = NodeStatus::Ready;
                    }
                }
            }
        }
    }

    /// What each node's settlement said, as the derivation reads it.
    ///
    /// The status is a projection, and this is what it is a projection *of*; see
    /// [`crate::graph::Settled`], which is where the settlement's own word is
    /// read and where it stops being one.
    ///
    /// Walked over the **graph** rather than over what the journal recorded, so
    /// every key is the identity of a node this graph carries: the derivation
    /// reads it by node, and a settlement recorded for an id the graph no longer
    /// has is one nothing here could ask about anyway.
    pub(crate) fn settled(&self) -> SettledFacts {
        self.graph
            .iter()
            .filter_map(|node| {
                let id = node.id.as_str();
                let recorded = self.recorded.get(id)?;
                Some((
                    crate::graph::NodeRef::of(node)?,
                    crate::graph::Settled::of(
                        recorded.status(),
                        self.outcomes.get(id).map(String::as_str),
                        self.landings.get(id).copied(),
                    ),
                ))
            })
            .collect()
    }
}

/// What this process has already derived the graph's statuses from, and to.
///
/// Deriving is a fixpoint over every node and every edge, and a driver asks for
/// it from two places that do not know about each other: the reconcile loop,
/// once per fold, and the summary document's writer, once per record appended to
/// the journal. Both derive from the same journal, so at the ordinary moment they
/// are asking the identical question — and answering it twice is the whole of the
/// cost, since the answer is a pure function of the three things keyed here.
///
/// Keyed on the whole of that input rather than on a digest of it, because a
/// digest that collided would hand back another graph's statuses, and the
/// comparison is a walk where the derivation it saves is a fixpoint.
///
/// A few entries rather than one: the two askers are not in lockstep, and a
/// single slot would be evicted by whichever asked from the older state and then
/// miss for both.
static DERIVED: Mutex<Vec<Derivation>> = Mutex::new(Vec::new());

/// How many states are remembered at once. Small: the askers are at most a
/// record or two apart, and anything older is a state nothing will ask about
/// again.
const DERIVATIONS_HELD: usize = 4;

type Statuses = BTreeMap<String, NodeStatus>;

/// What each node settled as, keyed the way the derivation reads it.
///
/// The whole of it and not the statuses alone, because the derivation reads the
/// whole of it: a landing this run has since proved changes what the graph
/// derives without changing any status, and a key that dropped it would hand back
/// the answer taken before the proof.
///
/// Keyed by [`crate::graph::NodeRef`] and not by `String`, because every key here
/// *is* the identity of a node the graph carries — [`RunState::settled`] takes
/// them off the graph — and the type that says so is the one that can only be
/// built from a node.
type SettledFacts = BTreeMap<crate::graph::NodeRef, crate::graph::Settled>;

/// One remembered derivation: the three inputs, and what they derived to.
struct Derivation {
    graph: Graph,
    settled: SettledFacts,
    cross_dag: Statuses,
    derived: Statuses,
}

/// A lock another thread poisoned still holds sound answers: every writer pushes
/// one whole entry, so nothing can be observed half-written.
fn derivations() -> std::sync::MutexGuard<'static, Vec<Derivation>> {
    DERIVED.lock().unwrap_or_else(|held| held.into_inner())
}

fn derived_already(
    graph: &Graph,
    settled: &SettledFacts,
    cross_dag: &Statuses,
) -> Option<Statuses> {
    derivations()
        .iter()
        .find(|held| {
            held.graph == *graph && held.settled == *settled && held.cross_dag == *cross_dag
        })
        .map(|held| held.derived.clone())
}

fn remember_derived(
    graph: &Graph,
    settled: &SettledFacts,
    cross_dag: &Statuses,
    derived: &Statuses,
) {
    let mut held = derivations();
    if held.len() >= DERIVATIONS_HELD {
        held.remove(0);
    }
    held.push(Derivation {
        graph: graph.clone(),
        settled: settled.clone(),
        cross_dag: cross_dag.clone(),
        derived: derived.clone(),
    });
}

/// Fold a run's whole journal.
pub fn fold(events: &[Envelope]) -> RunState {
    let mut state = unfolded();
    for event in events {
        fold_one(&mut state, event);
    }
    state
}

/// The state a fold starts from, before [`fold_one`] takes its first record.
pub(crate) fn unfolded() -> RunState {
    RunState {
        strict: true,
        ..RunState::default()
    }
}

pub(crate) fn fold_one(state: &mut RunState, event: &Envelope) {
    fold_one_at(state, event, millis_of(&event.ts));
}

/// [`fold_one`], where the reader has already read `at`, [`millis_of`] the record's
/// `ts`, on a thread of its own.
pub(crate) fn fold_one_at(state: &mut RunState, event: &Envelope, at: Option<u64>) {
    let marked = crate::hooks::Marked::before(state, event);
    fold_record(state, event, at);
    marked.after(state, event);
}

/// [`fold_one`], short of the run-end hook's marker it keeps beside the fold.
/// `at` is [`millis_of`] the record's `ts`.
fn fold_record(state: &mut RunState, event: &Envelope, at: Option<u64>) {
    #[cfg(test)]
    crate::readprobe::folded(event);
    // A driver's account of its own ending, and nothing the run is: no node, no
    // edit, no claim — and not a write that keeps the run looking busy either,
    // so a run reads exactly as it would without it. Only `status` reads it, and
    // it reads it whole off `recalled`, where nothing else looks for one.
    if event.source == Source::Pipeline
        && journal::PipelineKind::from_wire(&event.kind)
            == Some(journal::PipelineKind::DriverExited)
    {
        state.recalled.push(event.clone());
        return;
    }
    state.last_write_at = Some(at.unwrap_or(0).max(state.last_write_at.unwrap_or(0)));
    if event.source != Source::Pipeline {
        // A relayed envelope does not decide this crate's graph state — a
        // sibling library does not settle a node — but it is the only evidence
        // of what the node it belongs to is doing while it runs, the only
        // evidence of which identity refused when it stops running, and the only
        // evidence of where it is doing it.
        fold_activity(state, event, at);
        fold_addresses(state, event);
        fold_refusal(state, event);
        fold_invocation(state, event);
        fold_session(state, event);
        fold_provisioning(state, event);
        fold_landing_commit(state, event);
        fold_push(state, event);
        // A landing that closes issues, kept whole for the closure watch a driver
        // starts on its first pass: it is owed until a `landing-closures` names it,
        // and a run holds one per landing. Kept on what the record says of itself;
        // the watch reads its `closes` through `onevcs`'s own reader when it takes it.
        if event.labels.node.is_some()
            && crate::vcs::is_landing(&event.kind)
            && event
                .payload
                .get("closes")
                .and_then(Value::as_array)
                .is_some_and(|closes| !closes.is_empty())
        {
            state.recalled.push(event.clone());
        }
        return;
    }
    // This library's own record, at an envelope schema this build does not know.
    // Only a *newer* build writes one, and what its kinds and payload mean is
    // that build's to say — an `edit-committed` at a version this one has never
    // read may be a shape this fold would take for something else. Reported
    // rather than guessed at, exactly as an operation list this build cannot
    // parse is: `strict` is what tells an operator the graph they are looking at
    // may be missing a committed edit, and a driver says so before it converges.
    //
    // Asked only of this crate's own records. A sibling's version is that
    // library's own vocabulary, and the branch above never reaches here.
    //
    // llmlint: ignore-block[changed_behavior_has_e2e] reaching this needs a journal a
    // **newer build** wrote, which no invocation a user can type produces: this build
    // stamps `ENVELOPE_VERSION` on everything it writes. It is the same half this module
    // suppresses on `fold_refusal` and on the unrenderable publication step, for the same
    // reason, and it is held by this module's own
    // `a_record_written_at_an_envelope_version_this_build_does_not_read_is_reported`.
    // What a user *can* reach — a journal at version 1 — is driven end to end by
    // `tests/e2e/compatibility.rs`.
    if !crate::event::written_at_a_known_version(event) {
        state.strict = false;
        return;
    } // llmlint: ignore-end[changed_behavior_has_e2e]
    let payload = &event.payload;
    fold_recall(state, event);
    match journal::PipelineKind::from_wire(&event.kind) {
        Some(journal::PipelineKind::RunStarted) => {
            if journal::owed_until_closed(payload) {
                state.closure.owed_until_closed = Some(crate::payload::Owed);
            }
            if let Some(plan) = plan_of(payload) {
                state.graph = Graph::from_plan(&plan);
                state.plan = Some(plan);
            }
        }
        Some(journal::PipelineKind::ConcurrentAcknowledged)
        | Some(journal::PipelineKind::ConcurrentDeferred) => {}
        // A node becoming ready changes nothing about the state: it is derived
        // from the graph and the recorded settlements, and this record is how a
        // reader sees the moment it happened.
        Some(journal::PipelineKind::NodeReady) => {}
        // A command node is running from the moment its command starts, exactly as a
        // dispatched node is: no agent is dispatched for it, so this is its only record
        // of starting. How it ended is its `node-settled`; `command-exited` adds nothing
        // the fold reads.
        Some(journal::PipelineKind::CommandStarted) => {
            if let Some(node) = &event.labels.node {
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(NodeStatus::Running));
                if let Some(ts) = millis_of(&event.ts) {
                    state.dispatched_at.insert(node.clone(), ts);
                }
            }
        }
        Some(journal::PipelineKind::CommandExited) => {}
        // A guarded node is running from the moment its guard starts, as a command node is
        // from its command's: nothing else is started for it until its verdict.
        Some(journal::PipelineKind::GuardStarted) => {
            if let Some(node) = &event.labels.node {
                state.guard_attempts.insert(
                    node.clone(),
                    crate::payload::RecordAt {
                        stream: event.stream.clone(),
                        seq: event.seq,
                    },
                );
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(NodeStatus::Running));
                if let Some(ts) = millis_of(&event.ts) {
                    state.dispatched_at.insert(node.clone(), ts);
                }
            }
        }
        // A verdict that settles the node is followed by its `node-settled`, which the fold
        // reads; one that says *needed* takes the guard's `running` off the record, so the
        // node derives from the graph again and is started as an unguarded node would be —
        // and marks the attempt's guard answered, so it is not asked again.
        Some(journal::PipelineKind::GuardEvaluated) => {
            let (Some(node), Ok(evaluated)) = (
                &event.labels.node,
                serde_json::from_value::<crate::payload::GuardEvaluated>(Value::Object(
                    payload.clone(),
                )),
            ) else {
                return;
            };
            if evaluated.verdict == crate::payload::GuardVerdict::Needed {
                if state
                    .recorded
                    .get(node)
                    .is_some_and(|recorded| *recorded == Recorded::At(NodeStatus::Running))
                {
                    state.recorded.remove(node);
                }
                state.guards_passed.insert(node.clone());
            } else {
                state.guards_answered.insert(node.clone(), evaluated);
            }
        }
        Some(journal::PipelineKind::NodeDispatched) => {
            if let Some(node) = &event.labels.node {
                // A sealed dispatch names its domain before any of its records arrive.
                if let Some(domain) = event.payload.get("domain").and_then(Value::as_str) {
                    let activity = state.activity.entry(node.clone()).or_default();
                    activity.domain = Some(domain.to_owned());
                    activity.sealed.get_or_insert_with(SealedActivity::default);
                }
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(NodeStatus::Running));
                if let Some(ts) = millis_of(&event.ts) {
                    state.dispatched_at.insert(node.clone(), ts);
                }
                // A dispatch has not opened its session yet, and the one the
                // attempt before it worked in is finished with. Left standing,
                // it would name a re-dispatched node's work on the branch its
                // *previous* attempt used.
                state.sessions.remove(node);
                // The note rode this dispatch, so it is spent. Carrying it into
                // a later one would repeat a correction the worker has already
                // been given.
                state.pending_context.remove(node);
                if let Some(dispatched) = state.graph.get_mut(node) {
                    dispatched.context = None;
                }
            }
        }
        // Handed back to the queue unsettled: the dispatch's `running` comes
        // off the record, exactly as a `requeue` edit takes it off, and the
        // node derives from the graph again.
        Some(journal::PipelineKind::NodeRequeued) => {
            if let Some(node) = &event.labels.node {
                state.recorded.remove(node);
            }
        }
        Some(journal::PipelineKind::NodeSettled) => {
            let Some(node) = &event.labels.node else {
                return;
            };
            // The settlement a journalled verdict owed is on the record now.
            state.guards_answered.remove(node);
            if let Some(rework) = payload
                .get("continued")
                .and_then(|continued| continued.get("rework"))
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok())
            {
                state.continued_reworks.insert(node.clone(), rework);
            }
            let status = payload
                .get("status")
                .and_then(Value::as_str)
                .and_then(NodeStatus::parse);
            if let Some(status) = status {
                // The whole record, so the dispatch a cancellation was waiting
                // on is not still awaited by a node that has settled.
                state.recorded.insert(node.clone(), Recorded::At(status));
                if settlement_ends_the_park(status) {
                    end_the_park(state, node);
                }
            }
            let outcome = payload.get("outcome").and_then(Value::as_str);
            if let Some(outcome) = outcome {
                state.outcomes.insert(node.clone(), outcome.to_string());
            }
            // llmlint: ignore-block[changed_behavior_has_e2e] no invocation reaches this after a
            // stated landing: `settle` is refused while the node has a dispatch in flight, and a
            // settled node cannot be dispatched again — `cancel` refuses a node that settled and
            // `requeue` takes only a parked one — so the run records no later settlement of that
            // node. It is here for a journal another build wrote or a person edited, which a fold
            // has to read the way the record means; this module's test
            // `a_stated_landing_is_the_nodes_landing_until_the_run_settles_it_again` holds it.
            // A settlement the run recorded itself is newer than what an operator
            // stated before it, so the statement stops standing — and the `landed`
            // it wrote goes with it, leaving whatever this settlement observes
            // below. A settle's own `node-settled` is the statement's, and moves
            // nothing.
            if outcome != Some(journal::SETTLED_FROM_EVIDENCE)
                && state.stated_landings.remove(node).is_some()
            {
                state.landings.remove(node);
                state.stated_change_urls.remove(node);
            } // llmlint: ignore-end[changed_behavior_has_e2e]
              // What the dispatch left behind, which nothing else records: a
              // later continuation has no other way to find the branch the work
              // is on.
            if let Some(branch) = payload.get("branch").and_then(Value::as_str) {
                state.branches.insert(node.clone(), branch.to_string());
            }
            if let Some(steps) = payload.get("completed_steps").and_then(Value::as_array) {
                state.completed_steps.insert(
                    node.clone(),
                    steps
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                );
            }
            if let Some(url) = payload.get("change_url").and_then(Value::as_str) {
                state.change_urls.insert(node.clone(), url.to_string());
            }
            // Where the node's change request is based, and the stack it was
            // drafted on: what a dependent placed later reads its root from.
            if let Some(base) = payload
                .get(journal::SETTLED_BASE)
                .and_then(Value::as_str)
                .and_then(crate::vcs::usable)
            {
                state.bases.insert(node.clone(), base);
                // llmlint: ignore-block[changed_behavior_has_e2e] a newer settlement of the
                // same node naming no stack is a node placed again after its parents landed,
                // which this build reaches only once restacking ships; this module's
                // `a_settlement_s_base_and_stack_are_folded_and_a_later_unstacked_one_drops_the_stack`
                // folds it. A record that is not a usable stack is one this build's writer
                // never produces, read as none rather than carried into placement.
                match payload
                    .get(journal::SETTLED_STACK)
                    .cloned()
                    .and_then(|stack| {
                        serde_json::from_value::<crate::payload::SettledStack>(stack).ok()
                    })
                    .filter(crate::payload::SettledStack::is_usable)
                {
                    Some(stack) => {
                        state.stacks.insert(node.clone(), stack);
                    }
                    None => {
                        state.stacks.remove(node);
                    }
                } // llmlint: ignore-end[changed_behavior_has_e2e]
            }
            // The classification the dispatch died under, and the commit its
            // branch was left at. Both are the settlement's own — nothing else in
            // the journal says either — so a fold that dropped them would leave a
            // reader of the result with the word and none of its evidence.
            //
            // Checked here as well as where each was produced, because *this* is
            // the boundary they cross: a journal is a file on disk that another
            // build wrote and a person can edit, and both of these are rendered
            // onto a line and written back into the run's own result document. A
            // value that is not one is folded as none at all rather than carried,
            // which reads as the settlement saying nothing — what a record written
            // before either field existed already reads as.
            //
            // llmlint: ignore-block[changed_behavior_has_e2e] neither refusal has an
            // invocation a user can type behind it: this crate's own writers are the only
            // producers of these two fields and both check what they write, so reaching a
            // refusal means a journal edited by hand, which would prove the fixture. Held
            // by this module's fold test, exactly as the unreadable landing below it is.
            if let Some(cause) = payload
                .get(journal::SETTLED_CAUSE)
                .and_then(Value::as_str)
                .filter(|cause| crate::engine::is_a_classification(cause))
            {
                state.causes.insert(node.clone(), cause.to_string());
            }
            if let Some(head) = payload
                .get(journal::SETTLED_HEAD)
                .and_then(Value::as_str)
                .and_then(crate::vcs::usable)
            {
                state.heads.insert(node.clone(), head);
            }
            // Where the node's branch stands, as the settlement observed it: the same
            // fact a relayed push records while the publication runs.
            if let (Some(branch), Some(head)) = (state.branches.get(node), state.heads.get(node)) {
                if payload.get(journal::SETTLED_HEAD).is_some() {
                    state.branch_heads.insert(branch.clone(), head.clone());
                }
            }
            if let Some(remote) = payload
                .get(journal::SETTLED_REMOTE)
                .and_then(Value::as_str)
                .and_then(crate::vcs::preservation_of)
            {
                state.remotes.insert(node.clone(), remote);
            } // llmlint: ignore-end[changed_behavior_has_e2e]
              // Only a word this build can interpret: an unreadable landing leaves
              // the node with none, which reads as nothing observed.
              //
              // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
              // reaches this half: an unreadable value needs a journal a *newer build* wrote.
              // Held by this module's fold test instead; what a user can reach is held in
              // `tests/e2e/lifecycle.rs`.
            if let Some(landing) = payload
                .get(journal::SETTLED_LANDING)
                .and_then(Value::as_str)
                .and_then(Landing::parse)
            {
                state.landings.insert(node.clone(), landing);
            } // llmlint: ignore-end[changed_behavior_has_e2e]
            if let Some(ts) = millis_of(&event.ts) {
                state.settled_at.insert(node.clone(), ts);
            }
            if let Some(status) = status {
                pin_preserved_branch(state, node, status);
            }
            // A settlement ends any restack the node was in, whichever path
            // reached it.
            state.restacking.remove(node);
        }
        // A restack is the node's own branch being brought onto its parents: the
        // node is running again until its settlement, exactly as a dispatch
        // makes it, and the session an earlier attempt finished with is not the
        // one it is working in.
        Some(journal::PipelineKind::NodeRestackStarted) => {
            let Ok(started) = serde_json::from_value::<crate::payload::NodeRestackStarted>(
                Value::Object(payload.clone()),
            ) else {
                return;
            };
            state
                .recorded
                .insert(started.node.clone(), Recorded::At(NodeStatus::Running));
            if let Some(ts) = millis_of(&event.ts) {
                state.dispatched_at.insert(started.node.clone(), ts);
            }
            state.sessions.remove(&started.node);
            state.restacking.insert(started.node, started.onto);
        }
        Some(journal::PipelineKind::NodeRestacked) => {
            let Ok(restacked) = serde_json::from_value::<crate::payload::NodeRestacked>(
                Value::Object(payload.clone()),
            ) else {
                return;
            };
            // A restack published is one this run saw start: a `node-restacked` naming
            // no start before it is not a record this build writes, and says nothing
            // about what the node was brought onto.
            if let Some(onto) = state.restacking.remove(&restacked.node) {
                state
                    .restacks
                    .insert(restacked.node.clone(), RestackRecord { onto, restacked });
            }
        }
        // The title moves with the change request it was written onto, so the
        // write-back projects it, and nothing is unverified about it any more.
        Some(journal::PipelineKind::ChangeRetitled) => {
            let Ok(retitled) = serde_json::from_value::<crate::payload::ChangeRetitled>(
                Value::Object(payload.clone()),
            ) else {
                return;
            };
            if let Some(node) = state.graph.get_mut(&retitled.node) {
                node.title = Some(retitled.to.clone());
            }
            state.titles_unverified.remove(&retitled.node);
        }
        Some(journal::PipelineKind::NodeLanded) => {
            let Ok(landed) = serde_json::from_value::<crate::payload::NodeLanded>(Value::Object(
                payload.clone(),
            )) else {
                return;
            };
            let node = landed.node.clone();
            state.landings.insert(node.clone(), Landing::Landed);
            state.closed_changes.remove(&node);
            state.readjust_owed.remove(&node);
            for draft in crate::readjust::connected(state, &node) {
                state
                    .readjust_owed
                    .entry(draft)
                    .or_default()
                    .insert(node.clone());
            }
            state.landed_how.insert(node, landed);
        }
        Some(journal::PipelineKind::NodeAbsorbed) => {
            let Ok(absorbed) = serde_json::from_value::<crate::payload::NodeAbsorbed>(
                Value::Object(payload.clone()),
            ) else {
                return;
            };
            state.readjust_owed.remove(&absorbed.node);
            state
                .absorbed
                .insert(absorbed.node.clone(), absorbed.into.clone());
            for draft in crate::readjust::connected(state, &absorbed.node) {
                state
                    .readjust_owed
                    .entry(draft)
                    .or_default()
                    .insert(absorbed.node.clone());
            }
        }
        Some(journal::PipelineKind::ChangeClosed) => {
            if let Ok(closed) = serde_json::from_value::<crate::payload::ChangeClosed>(
                Value::Object(payload.clone()),
            ) {
                state.closed_changes.insert(closed.node);
            }
        }
        Some(journal::PipelineKind::ChangeReopened) => {
            if let Ok(reopened) = serde_json::from_value::<crate::payload::ChangeReopened>(
                Value::Object(payload.clone()),
            ) {
                state.closed_changes.remove(&reopened.node);
                state.reopened.insert(reopened.node, reopened.restored_base);
            }
        }
        Some(journal::PipelineKind::NodeReadjusted) => {
            if let Ok(readjusted) = serde_json::from_value::<crate::payload::NodeReadjusted>(
                Value::Object(payload.clone()),
            ) {
                state.readjust_owed.remove(&readjusted.node);
                // A rework's replacement readjusted answers for the node it replaced.
                let replaced: Vec<String> = state
                    .superseded
                    .iter()
                    .filter(|(_, by)| **by == readjusted.node)
                    .map(|(predecessor, _)| predecessor.clone())
                    .collect();
                for predecessor in replaced {
                    state.readjust_owed.remove(&predecessor);
                    state.reopened.remove(&predecessor);
                }
                state.reopened.remove(&readjusted.node);
                state.restacking.remove(&readjusted.node);
                state.readjusted.insert(readjusted.node.clone(), readjusted);
            }
        }
        // A green verdict read after a deferred republication is the verdict its watch
        // would have given: the draft is the review draft it reads as from then on.
        Some(journal::PipelineKind::NodeChecksRead) => {
            if let Ok(read) = serde_json::from_value::<crate::payload::NodeChecksRead>(
                Value::Object(payload.clone()),
            ) {
                use crate::payload::ChecksVerdictWord as V;
                let outcome = state.outcomes.get(&read.node).map(String::as_str);
                match read.verdict {
                    V::Passed | V::PassedWithSkipped | V::NoneRequired => {
                        state
                            .checks_read
                            .insert(read.node.clone(), read.head.clone());
                        if outcome == Some(crate::vcs::REVIEW_DRAFTED_UNCHECKED) {
                            state
                                .outcomes
                                .insert(read.node, crate::vcs::REVIEW_DRAFTED.to_owned());
                        }
                    }
                    V::Failed => {
                        state
                            .checks_read
                            .insert(read.node.clone(), read.head.clone());
                    }
                    // A head no verdict was reached on yet stays outstanding, and is read
                    // again: a review draft whose head moved past the one recorded — a
                    // cold host's — is owed its verdict from here on.
                    V::Pending => {
                        if outcome == Some(crate::vcs::REVIEW_DRAFTED)
                            && state.heads.get(&read.node) != Some(&read.head)
                        {
                            state
                                .outcomes
                                .insert(read.node, crate::vcs::REVIEW_DRAFTED_UNCHECKED.to_owned());
                        }
                    }
                }
            }
        }
        Some(journal::PipelineKind::TitleUnverified) => {
            let Ok(unverified) = serde_json::from_value::<crate::payload::TitleUnverified>(
                Value::Object(payload.clone()),
            ) else {
                return;
            };
            state
                .titles_unverified
                .insert(unverified.node.clone(), unverified);
        }
        // Both kinds fold the same way, and deliberately: which of them a
        // command is journalled under is decided by the **emitter**, from
        // whether any operation it compiled changes anything a reader folds, and
        // a reader that folds both is right whatever a newer build decides to
        // put where. Today a `command-accepted` carries only operations this
        // fold ignores, so folding it costs nothing and cannot be wrong.
        Some(
            kind @ (journal::PipelineKind::EditCommitted | journal::PipelineKind::CommandAccepted),
        ) => {
            // Only a graph edit re-opens the run: an accepted command that changed
            // nothing a reader folds changed nothing the session owes attention to.
            if kind == journal::PipelineKind::EditCommitted {
                state
                    .closure
                    .reopened(millis_of(&event.ts).or(state.last_write_at));
            }
            let operations = payload
                .get("operations")
                .and_then(|value| serde_json::from_value::<Vec<Operation>>(value.clone()).ok());
            fold_commit(state, event, kind, operations.as_deref());
            let Some(operations) = operations else {
                // An `edit-committed` whose operations this build cannot fold
                // might have been an authoritative graph mutation.
                state.strict = false;
                return;
            };
            fold_operations(state, &operations, millis_of(&event.ts));
        }
        // A note delivered onto the node's *next* dispatch is owed to it, exactly
        // as a deferred planner note is, and this record is the only thing that
        // says so: the note itself is reconstructed from the versions the payload
        // names, by the same function that composed the one that was sent, so a
        // replayed note is the note the node was told.
        Some(journal::PipelineKind::ReleaseAdopted) => {
            let Some(node) = &event.labels.node else {
                return;
            };
            if payload.get("delivery").and_then(Value::as_str) != Some("next") {
                return;
            }
            let Some(versions) = payload.get("versions") else {
                return;
            };
            let released = crate::release::Released::of_payload(versions);
            // A record naming no release this build can read cannot say what the
            // node was told, and a note listing nothing is worse than none: it
            // would tell a worker its releases had arrived and name not one.
            if released.is_empty() {
                return;
            }
            let note = crate::release::arrival_note(&released);
            state.pending_context.insert(node.clone(), note.clone());
            if let Some(waiting) = state.graph.get_mut(node) {
                waiting.context = Some(note);
            }
            // For a node this run held back, the note also ends the hold:
            // clearing the record returns it to the frontier on the branch its own
            // settlement pinned it to, so the dispatch that takes the note
            // continues the published branch rather than cutting a fresh one
            // beside a draft nothing would then lift — or, for a node held
            // unlanded, so the branch it kept on its origin is the one that lands.
            // Only those statuses — clearing any other would dispatch finished
            // work all over again.
            if state
                .recorded
                .get(node)
                .copied()
                .map(Recorded::status)
                .is_some_and(NodeStatus::awaits_release)
            {
                state.recorded.remove(node);
            }
        }
        // Reports, both: what a run is waiting on and what has arrived are
        // derived afresh by whatever is driving it, so neither changes the graph.
        Some(journal::PipelineKind::ReleaseWait | journal::PipelineKind::ReleaseArrived) => {}
        Some(journal::PipelineKind::HumanAttested) => {
            if let Some(reference) = payload.get("ref").and_then(Value::as_str) {
                state.attestations.insert(reference.to_string());
                state
                    .recorded
                    .insert(reference.to_string(), Recorded::At(NodeStatus::Done));
            }
        }
        Some(journal::PipelineKind::CompletionRequested) => {
            if let Some(reason) = payload.get("reason").and_then(Value::as_str) {
                state.completion_requests.push(reason.to_string());
            }
            state.closure.completion_requested = true;
        }
        // A fresh driver means no dispatch the previous one started survives:
        // the process that was running them is gone, and this crate's dispatches
        // are threads of that process. A node still recorded `running` would
        // otherwise be a node nothing is running and nothing will ever settle —
        // never ready, so never dispatched again, and never terminal, so the
        // loop that adopted it would spin on it forever. The record stands as
        // history; what it means for the *frontier* ends here.
        //
        // The *work* is a different question from the process, and it does
        // survive: what the dispatch had committed is on the branch its session
        // opened, and that session is still open. So it is named before the
        // record clearing it, and the node is pinned there — see
        // [`abandon_the_dispatch_in_flight`].
        Some(journal::PipelineKind::DriverAdopted) => {
            state.let_go_by = None;
            // A run adopted is being driven again, so whatever closed it is spent;
            // and an adopting driver of the closure rule's release holds it to that
            // rule from here on, whoever drove it before.
            state
                .closure
                .reopened(millis_of(&event.ts).or(state.last_write_at));
            if journal::owed_until_closed(payload) {
                state.closure.owed_until_closed = Some(crate::payload::Owed);
            }
            // A recorded stop is the same kind of claim as a let-go: it is about
            // the driver it ended, and the one adopting the run now is driving
            // it. See `RunState::stop`.
            state.stop = StopState::NotStopped;
            abandon_the_dispatch_in_flight(state);
            // A restack its driver died in started from a node settled `done`, and
            // that is what it is again: its parents' heads still say it is owed,
            // so the adopting driver restacks it rather than dispatching its work
            // a second time.
            // llmlint: ignore[changed_behavior_has_e2e] a journey would have to kill the
            // driver inside the seconds a restack runs and before it settles, which no hold
            // of the doubles reaches without also holding the restack's publication; the
            // fold is held over real records by `a_restack_its_driver_died_in_leaves_the_node_
            // done_for_the_adopter`, and the restack the adopter then owes is `restacks_owed`'s,
            // driven by every restack journey in `tests/e2e/rework.rs`.
            for node in std::mem::take(&mut state.restacking).into_keys() {
                state.recorded.insert(node, Recorded::At(NodeStatus::Done));
            }
            state
                .recorded
                .retain(|_, recorded| recorded.status() != NodeStatus::Running);
            // A cancellation in flight is a wait on a *process*, and the same
            // proof ends it: the dispatch it asked to stop went with the driver
            // that started it. The park itself stands — only a requeue clears
            // that — and a run reporting a stop that nothing is still
            // converging on would be a supervisor waiting for good.
            for recorded in state.recorded.values_mut() {
                if matches!(recorded, Recorded::Cancelling { .. }) {
                    *recorded = Recorded::At(NodeStatus::Parked);
                }
            }
        }
        // llmlint: ignore-block[boundary_inputs_validated] the journal is this crate's own
        // record rather than external input, on the ruling `journal.rs` already carries for
        // the same reader: a record written by a build this one does not know is *skipped and
        // reported*, never refused. Validating a reason's shape here would refuse the whole
        // fold over a reason a newer driver wrote, which is the case this field exists to
        // survive; the rejecting boundary is `engine`'s `HoldReason::of_payload`, which drops
        // a node whose reasons it cannot read rather than admitting a malformed one.
        Some(journal::PipelineKind::NodeHeld) => {
            if let (Some(node), Some(reasons)) = (
                event.labels.node.clone(),
                payload.get("reasons").and_then(Value::as_array),
            ) {
                state.holds.insert(node, reasons.clone());
            }
        } // llmlint: ignore-end[boundary_inputs_validated]
        Some(journal::PipelineKind::NodeUnheld) => {
            if let Some(node) = event.labels.node.as_ref() {
                state.holds.remove(node);
            }
        }
        Some(journal::PipelineKind::DecisionPending) => {
            if let Some(reference) = payload.get("reference").and_then(Value::as_str) {
                state.decisions_pending.insert(
                    reference.to_string(),
                    PendingDecision {
                        kind: payload
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        unblocks: payload
                            .get("unblocks")
                            .and_then(Value::as_array)
                            .map(|held| {
                                held.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    },
                );
            }
        }
        Some(journal::PipelineKind::DecisionCleared) => {
            if let Some(reference) = payload.get("reference").and_then(Value::as_str) {
                state.decisions_pending.remove(reference);
            }
        }
        Some(journal::PipelineKind::PlannerSurfaceQueued) => {
            state.surfaces_queued += 1;
            fold_provisioning_surface(state, event);
        }
        Some(journal::PipelineKind::PlannerSurfaced) => {
            state.surfaces_read += 1;
            state.last_surface_at = millis_of(&event.ts);
        }
        // The firing driver's own stream: it is the process that released the run,
        // and the only one this record can prove let go. See `RunState::let_go_by`.
        Some(journal::PipelineKind::ScratchRetained) => {
            state.let_go_by = DriverClaim::of_stream(&event.stream);
        }
        Some(journal::PipelineKind::ScratchRemoved)
            if payload.get("trigger").and_then(Value::as_str) == Some("success") =>
        {
            state.let_go_by = DriverClaim::of_stream(&event.stream);
        }
        Some(journal::PipelineKind::RunHookFired) => {
            state.let_go_by = DriverClaim::of_stream(&event.stream);
        }
        // The latest migration of a hook is the one in force: a later record replaces
        // an earlier one's, and one this build cannot read changes nothing.
        Some(journal::PipelineKind::HookMigrated) => {
            if let Ok(migrated) = serde_json::from_value::<crate::payload::HookMigrated>(
                Value::Object(payload.clone()),
            ) {
                state.migrated_hooks.insert(
                    migrated.hook,
                    crate::hookmigrate::InForce {
                        command: migrated.to,
                        reason: migrated.reason,
                        at: migrated.at,
                    },
                );
            }
        }
        Some(journal::PipelineKind::RunStopped) => {
            state.stop = match journal::StopTeardown::of(payload) {
                journal::StopTeardown::Signalled => StopState::WorkersSignalled,
                // A stop that found nothing to aim at established nothing about
                // this run's workers either. It very likely means they had
                // already ended — but "ended when the run was stopped" is a
                // claim about a signal nobody sent, and a worker orphaned by a
                // dead driver is exactly the case that would make it false.
                journal::StopTeardown::NothingToStop
                | journal::StopTeardown::IdentityDeclined
                | journal::StopTeardown::NotAttempted
                | journal::StopTeardown::PartlySignalled
                // llmlint: ignore-block[changed_behavior_has_e2e] this pattern is forced by
                // exhaustiveness over a value the journal newly carries, and it renders
                // nothing new: `refused` lands on `WorkersUndetermined`, the same state the
                // four variants beside it map to, and three of those — `nothing-to-stop`,
                // `not-attempted`, and `elsewhere` — are driven through this projection end to
                // end in `tests/e2e/driver.rs`. A journey could not reach it in any case, for the
                // reason the `stop` arm that writes the value carries the same directive: a
                // `run-stopped` payload only says `refused` when every process of a run's tree
                // refused this user's signal, and a process this user may not signal is not a
                // thing for a suite to go and make. What the value is established from is
                // proved where it can be, at `sys::established`'s
                // `a_teardown_refused_by_everything_it_aimed_at_reports_no_signal_at_all` and
                // `a_stop_that_could_signal_nothing_it_aimed_at_says_so`.
                | journal::StopTeardown::Refused
                // llmlint: ignore-end[changed_behavior_has_e2e]
                | journal::StopTeardown::Elsewhere => StopState::WorkersUndetermined,
            };
        }
        Some(journal::PipelineKind::CrossDagSatisfied) => {
            if let (Some(dependency), Some(last)) = (
                payload.get("dependency").and_then(Value::as_str),
                payload.get("last_seq").and_then(Value::as_u64),
            ) {
                // The *first* baseline stands. A later one would move the mark
                // the watch measures from, which is the one thing that would
                // make a moved upstream unreportable.
                state
                    .cross_dag_baselines
                    .entry(dependency.to_string())
                    .or_insert(last);
            }
        }
        Some(journal::PipelineKind::UpstreamModified) => {
            if let Some(dependency) = payload.get("dependency").and_then(Value::as_str) {
                *state
                    .cross_dag_watches
                    .entry(dependency.to_string())
                    .or_insert(0) += 1;
                if let Some(consumer) = event.labels.node.as_deref() {
                    state
                        .cross_dag_reported
                        .insert((dependency.to_string(), consumer.to_string()));
                }
            }
        }
        Some(journal::PipelineKind::BranchesRetired) => fold_retired_branches(state, payload),
        _ => {}
    }
}

/// What a node's session's first `session-opened` said:
/// [`RunState::sessions_opened`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionOpened {
    /// The session's token, where the record named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token: Option<onevcs::SessionToken>,
    /// The base it opened against.
    pub(crate) base: crate::vcs::BranchName,
    /// The record's own `ts`.
    // llmlint: ignore[invalid_states_unrepresentable] the journal record's own `ts`, which onemessagebus's `Envelope` declares as a `String` holding an RFC 3339 instant, copied onto the store verbatim as `StoredDispatch::opened_at`; this crate has no timestamp type to parse it into and back out of, and every other `ts` it reads stays a string.
    pub(crate) at: String,
}

/// A session's failed provisioning, recorded once under the node that opened it.
fn fold_provisioning(state: &mut RunState, event: &Envelope) {
    let Some(node) = event.labels.node.as_ref() else {
        return;
    };
    let Some(failure) = crate::provisioning::Failure::of(event) else {
        return;
    };
    if !state.provisioning_recorded(&failure) {
        state
            .provisioning_failures
            .entry(node.clone())
            .or_default()
            .push(failure);
    }
}

/// The session a `provisioning-failed` surface was queued for.
fn fold_provisioning_surface(state: &mut RunState, event: &Envelope) {
    if event
        .payload
        .get("kind")
        .and_then(serde_json::Value::as_str)
        != Some(crate::channel::SurfaceKind::PROVISIONING_FAILED)
    {
        return;
    }
    if let Some(session) = event
        .labels
        .extra
        .get(crate::provisioning::SESSION_LABEL)
        .and_then(serde_json::Value::as_str)
    {
        state.provisioning_surfaced.insert(session.to_owned());
    }
}

/// Fold where a sibling's record says its node's turn is, and what session it
/// opened: [`RunState::last_turns`] and [`RunState::sessions_opened`].
fn fold_addresses(state: &mut RunState, event: &Envelope) {
    let Some(node) = event.labels.node.as_ref() else {
        return;
    };
    if event.source == Source::Agentgraph {
        // The fold meets an address on nearly every record a dispatch relays, so the one
        // a node already holds is moved in place rather than built again.
        let named = event
            .labels
            .run_id
            .as_deref()
            .zip(event.labels.member.as_deref());
        if let Some((run, member)) = named {
            if let Some(held) = state.last_turns.get_mut(node) {
                if held.run() != run.trim() || held.member() != member.trim() {
                    held.set(run, member);
                }
            } else if let Some(address) = crate::agentgraph::TurnAddress::of(run, member) {
                state.last_turns.insert(node.clone(), address);
            }
        }
    }
    if event.source != Source::Vcs || !crate::vcs::is_session_opened(&event.kind) {
        return;
    }
    let token = event
        .payload
        .get("token")
        .and_then(Value::as_str)
        .map(|token| onevcs::SessionToken(token.to_owned()));
    // One open is journalled twice — as the dispatch relays it and as `onevcs`
    // streams it — and the first of them is the one kept.
    if token.is_some()
        && state
            .sessions_opened
            .get(node)
            .is_some_and(|held| held.token == token)
    {
        return;
    }
    if let Some(base) = event
        .payload
        .get("base")
        .and_then(Value::as_str)
        .and_then(crate::vcs::BranchName::checked)
    {
        state.sessions_opened.insert(
            node.clone(),
            SessionOpened {
                token,
                base,
                at: event.ts.clone(),
            },
        );
    }
}

/// Fold what a commit says that only its readers read back: the notes it
/// carries, kept whole in [`RunState::recalled`], and the nodes it adds.
///
/// A commit whose operations this build cannot read is kept too, so a reader that
/// refuses one still meets it.
fn fold_commit(
    state: &mut RunState,
    event: &Envelope,
    kind: journal::PipelineKind,
    operations: Option<&[Operation]>,
) {
    let Some(operations) = operations else {
        state.recalled.push(event.clone());
        return;
    };
    let mut noted = false;
    for operation in operations {
        match operation {
            Operation::NoteDelivered { node, .. } | Operation::NoteWithdrawn { node, .. } => {
                state.noted.insert(node.clone());
                noted = true;
            }
            Operation::NodeAdded { node, .. } if kind == journal::PipelineKind::EditCommitted => {
                state.nodes_added.insert(node.id.clone(), (**node).clone());
            }
            _ => {}
        }
    }
    if noted {
        state.recalled.push(event.clone());
    }
}

/// Fold a node's settlement as the write-back board holds it:
/// [`RunState::board_settlements`].
fn fold_board_settlement(state: &mut RunState, event: &Envelope) {
    let Some(node) = event.labels.node.as_ref() else {
        return;
    };
    match journal::PipelineKind::from_wire(&event.kind) {
        Some(journal::PipelineKind::NodeRestacked | journal::PipelineKind::NodeReadjusted) => {
            if event.payload.get("agent_dispatched") == Some(&Value::Bool(false)) {
                state.settled_clean.insert(node.clone());
            }
        }
        Some(journal::PipelineKind::NodeSettled) => {
            // The settlement as the node reached it: which launch read it back from
            // the store is this run's record, and the board's settlement is what the
            // next launch continues — the same fields, whoever carried them.
            let mut settlement = event.payload.clone();
            settlement.remove("continued");
            // A clean restack or readjustment that left the draft where it was
            // moves only its head and its unread verdict, and neither is the
            // board's to hold. One that moved the draft's base or stack is.
            let placed = |settled: &serde_json::Map<String, Value>| {
                settled.get("stack").map(|stack| {
                    let mut stack = stack.clone();
                    if let Some(parents) = stack.get_mut("parents").and_then(Value::as_array_mut) {
                        for parent in parents {
                            // Where it stands is its branch: a parent's head moves
                            // with every push, and its node with every rework of
                            // that same branch.
                            if let Some(parent) = parent.as_object_mut() {
                                parent.remove("head");
                                parent.remove("node");
                            }
                        }
                    }
                    stack
                })
            };
            let unmoved = |before: &serde_json::Map<String, Value>| {
                ["base", "status", "branch", "change_url", "landing"]
                    .iter()
                    .all(|key| before.get(*key) == settlement.get(*key))
                    && placed(before) == placed(&settlement)
            };
            if state.settled_clean.remove(node) {
                if let Some(before) = state
                    .board_settlements
                    .get_mut(node)
                    .filter(|before| unmoved(before))
                {
                    // What the draft now stands on is the one thing a clean restack moves that
                    // the board holds: its record of each dependency's result, which the next
                    // launch reads to tell whether a dependency settled again since. Left
                    // stale, a draft restacked onto a reworked parent would be redone by that
                    // launch as the parent's dependent.
                    if let Some(inputs) = settlement.get(crate::payload::SETTLED_INPUTS) {
                        before.insert(crate::payload::SETTLED_INPUTS.to_owned(), inputs.clone());
                    }
                    return;
                }
            }
            state.board_settlements.insert(node.clone(), settlement);
        }
        _ => {}
    }
}

/// The hold kind [`RunState::held_since`] dates a release hold under: a reason
/// awaiting a dependency's release.
pub(crate) const RELEASE_AWAITED: &str = "release-awaited";

/// Fold what a reader dates a node's holds and a run's progress by, off one of
/// this crate's own records: [`RunState::held_since`] and
/// [`RunState::last_progress_at`].
fn fold_recall(state: &mut RunState, event: &Envelope) {
    let at = millis_of(&event.ts);
    if recalled_whole(state, event) {
        state.recalled.push(event.clone());
    }
    fold_board_settlement(state, event);
    match journal::PipelineKind::from_wire(&event.kind) {
        Some(journal::PipelineKind::NodeDispatched) => {
            if let Some(node) = event.labels.node.as_ref() {
                state.dispatched_nodes.insert(node.clone());
            }
        }
        Some(journal::PipelineKind::NodeSettled) => {
            if let Some(node) = event.labels.node.as_ref() {
                match event.payload.get("detail").and_then(Value::as_str) {
                    Some(detail) => {
                        state
                            .settled_details
                            .insert(node.clone(), detail.to_owned());
                    }
                    None => {
                        state.settled_details.remove(node);
                    }
                }
                match event
                    .payload
                    .get(journal::SETTLED_AWAITING)
                    .and_then(|awaiting| serde_json::from_value(awaiting.clone()).ok())
                {
                    Some(awaiting) => {
                        state.settled_awaiting.insert(node.clone(), awaiting);
                    }
                    None => {
                        state.settled_awaiting.remove(node);
                    }
                }
            }
        }
        _ => {}
    }
    match journal::PipelineKind::from_wire(&event.kind) {
        Some(journal::PipelineKind::NodeDispatched | journal::PipelineKind::NodeSettled) => {
            if let Some(at) = at {
                state.last_progress_at = Some(state.last_progress_at.map_or(at, |was| was.max(at)));
            }
            if journal::PipelineKind::from_wire(&event.kind)
                == Some(journal::PipelineKind::NodeDispatched)
            {
                if let Some(node) = event.labels.node.as_ref() {
                    state.held_since.remove(node);
                }
            }
        }
        Some(journal::PipelineKind::NodeUnheld) => {
            if let Some(node) = event.labels.node.as_ref() {
                state.held_since.remove(node);
            }
        }
        Some(journal::PipelineKind::NodeHeld) => {
            let Some(node) = event.labels.node.as_ref() else {
                return;
            };
            let reasons = event
                .payload
                .get("reasons")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut kinds: std::collections::BTreeSet<&str> = reasons
                .iter()
                .filter_map(crate::engine::hold_kind)
                .map(crate::views::HoldKind::as_str)
                .collect();
            if reasons
                .iter()
                .any(|reason| crate::engine::release_awaited(reason).is_some())
            {
                kinds.insert(RELEASE_AWAITED);
            }
            let since = state.held_since.entry(node.clone()).or_default();
            since.retain(|kind, _| kinds.contains(kind.as_str()));
            for kind in kinds {
                if !since.contains_key(kind) {
                    if let Some(at) = at {
                        since.insert(kind.to_string(), at);
                    }
                }
            }
            if since.is_empty() {
                state.held_since.remove(node);
            }
        }
        _ => {}
    }
}

/// Whether [`RunState::recalled`] keeps one of this crate's records whole.
///
/// Every kind here is one a run writes a handful of — a release told or arrived,
/// a landing's supersessions, a shutdown and what it stopped, an adoption or a
/// takeover, a refusal, a continuation off the store, a scratch ending, a
/// landing's closures, the run's home's status — or, for a dispatch,
/// one of a node some note was ever written for, whose notes reset there.
/// Commits are kept by [`fold_commit`], which reads their operations once.
fn recalled_whole(state: &RunState, event: &Envelope) -> bool {
    use journal::PipelineKind as K;
    match K::from_wire(&event.kind) {
        Some(
            K::ReleaseAdopted
            | K::ReleaseArrived
            | K::BranchesSuperseded
            | K::DriverAdopted
            | K::DispatchStopped
            | K::HostShutdown
            | K::ScratchRemoved
            | K::ScratchRetained
            | K::LandingClosures
            | K::DriverTakenOver
            | K::HomeStatus
            | K::CheckFailed
            | K::ChecksUnfollowed,
        ) => true,
        Some(K::EditRejected) => event.payload.contains_key("envelope"),
        Some(K::NodeSettled) => event.payload.contains_key("continued"),
        Some(K::NodeDispatched) => {
            event.payload.contains_key(crate::note::CARRIED_KEY)
                || event
                    .labels
                    .node
                    .as_ref()
                    .is_some_and(|node| state.noted.contains(node))
        }
        _ => false,
    }
}

/// Record where each dispatch an adoption is clearing was working, and pin its
/// node there.
///
/// Only the nodes the arm above is about to drop: a node not recorded `running`
/// has no dispatch in flight, and an adoption of a run that had none changes
/// nothing at all.
///
/// **Naming it is the floor, and pinning it is what recovers the work.** The
/// session `onevcs` opened for the dead driver's dispatch is still open, and
/// that library takes an open session up again when the branch it holds is the
/// branch the next dispatch pins — so a node pinned here continues on the branch
/// its previous dispatch committed to instead of cutting a second one beside it
/// and leaving the first unreferenced.
///
/// There is one branch to pin rather than two to choose between, which is why
/// nothing here weighs a `branch` the *planner* wrote against the session's: a
/// pin is honoured or refused, so a session that opened at all opened on the
/// branch the node named, and a node that named none has the branch `onevcs`
/// gave it. The session is asked either way — it is the one that knows.
fn abandon_the_dispatch_in_flight(state: &mut RunState) {
    // The same answer the adopting driver records in the journal, so what a
    // reader folds and what the run's own `driver-adopted` says are one
    // derivation rather than two that can come to disagree. A dispatch that had
    // opened no session — a direct agent node, or a lifecycle node the driver
    // died ahead of — is not in it: there is no branch to name and none to pin.
    for (id, session) in state.sessions_in_flight() {
        state.sessions.remove(&id);
        if let Some(node) = state.graph.get_mut(&id) {
            node.branch = Some(session.branch().as_str().to_owned());
        }
        state.abandoned.insert(id, session);
    }
}

/// Fold one relayed `session-opened` into where the node's dispatch is working.
///
/// Only `onevcs` opens a session, so only an envelope of that library's own
/// source and kind is one; both writers of it land here — the sibling's own
/// record and the copy this crate writes beside it — and the last one wins,
/// because they describe the same session.
///
/// Which node it belongs to is the *enricher's* stamp, and an envelope naming
/// none belongs to no dispatch. That is all the label decides here: it is a
/// **key**, and whether its node still has a dispatch running is asked at read
/// time, by [`RunState::sessions_in_flight`].
///
/// What the record has to be for this crate to act on it is
/// [`DispatchSession::read_from`](crate::vcs::DispatchSession::read_from)'s
/// question, which is where it is answered.
/// Record where one node's change reached its base.
///
/// Off the sibling's own `merge-completed`, which is the one record that carries
/// the landing commit: `landing_of` reads it out of git on the direct path and
/// out of the host's answer on the change-request one, and neither reaches this
/// crate's settlement. A payload without a usable `sha` records nothing, which
/// leaves the run naming a dependency's branch instead of its landing.
fn fold_landing_commit(state: &mut RunState, event: &Envelope) {
    let Some(node) = event.labels.node.as_deref() else {
        return;
    };
    let Some(commit) = crate::vcs::landing_commit_of(event) else {
        return;
    };
    state.landing_commits.insert(node.to_string(), commit);
    // The direct path names the base it landed on; the change-request one does
    // not, and leaves the base its session opened on standing.
    if let Some(base) = base_named_by(event) {
        state.bases.insert(node.to_string(), base);
    }
}

/// The `base` a relayed `onevcs` record names, where [`crate::vcs::usable`]
/// accepts it as one a view can print on a line of its own.
fn base_named_by(event: &Envelope) -> Option<String> {
    crate::vcs::usable(event.payload.get("base")?.as_str()?)
}

/// Record where a branch a node of this run published stands, off the relayed
/// `push` that moved it.
///
/// Only a push the origin **accepted** of the publication's own branch: that is
/// the one `onevcs` records a `head` on — a push of the base under it lands a
/// commit no change request is opened from — and a refused push moved nothing.
fn fold_push(state: &mut RunState, event: &Envelope) {
    if event.source != Source::Vcs || !crate::vcs::is_push(&event.kind) {
        return;
    }
    if event.labels.node.is_none()
        || event.payload.get("accepted").and_then(Value::as_bool) != Some(true)
    {
        return;
    }
    let read = |key: &str| {
        event
            .payload
            .get(key)
            .and_then(Value::as_str)
            .and_then(crate::vcs::usable)
    };
    if let (Some(branch), Some(head)) = (read("branch"), read("head")) {
        state.branch_heads.insert(branch, head);
    }
}

fn fold_session(state: &mut RunState, event: &Envelope) {
    if event.source != Source::Vcs || !crate::vcs::is_session_opened(&event.kind) {
        return;
    }
    let Some(node) = event.labels.node.as_deref() else {
        return;
    };
    let Some(session) = crate::vcs::DispatchSession::read_from(event) else {
        return;
    };
    // Cut fresh from the base if a pass had retired it, so it exists again.
    state.retired_branches.remove(session.branch().as_str());
    // The prefix `onevcs` put in front of a branch it cut, read off its own record
    // of the cut — the one carrying the `placement` it always writes, rather than
    // the shorter account of the same open this crate relays beside it: reported
    // where one was applied, and absent on a fresh cut where none was. A continued
    // or resumed session, and one pinned to the node's own `branch`, cut nothing,
    // so they say nothing about it. `tests/e2e/stacked_drafts.rs` opens each after
    // a cut and names a stack base with the prefix: a continued retry in
    // `landing_dependents_of_unlanded_parents_are_drafted_on_them`, a pinned node in
    // `a_pinned_parent_leaves_the_prefix_a_stack_base_is_named_with`.
    let pinned = state
        .graph
        .get(node)
        .is_some_and(|planned| planned.branch.is_some());
    let cut = !pinned
        && event.payload.get("placement").is_some()
        && event.payload.get("continued").is_none()
        && event.payload.get("reused").is_none();
    if let Some(prefix) = event
        .payload
        .get("branch_prefix")
        .and_then(|prefix| prefix.get("prefix"))
        .and_then(Value::as_str)
        .and_then(crate::vcs::usable)
    {
        state.branch_prefix = Some(prefix);
    } else if cut {
        state.branch_prefix = Some(String::new());
    }
    if let Some(base) = base_named_by(event) {
        state.bases.insert(node.to_string(), base);
    }
    state.sessions.insert(node.to_string(), session);
}

/// Record every branch one `branches-retired` says its pass deleted.
///
/// Read through the payload's own declaration, so a record this build cannot
/// read records nothing rather than half of what it says; a branch name
/// [`crate::vcs::usable`] refuses is one no node's settlement could carry
/// either, so it is dropped with nothing lost.
fn fold_retired_branches(state: &mut RunState, payload: &serde_json::Map<String, Value>) {
    // llmlint: ignore-block[changed_behavior_has_e2e] no invocation of this build writes a
    // `branches-retired` this reads as nothing: its one writer, `maintenance`, serializes this
    // same type. An unreadable one is a journal another build wrote or a person edited, which
    // no journey can produce without writing that journal by hand; this module's
    // `a_retired_branch_a_session_opens_again_is_a_branch_once_more` folds one instead.
    let Ok(record) =
        serde_json::from_value::<crate::payload::BranchesRetired>(Value::Object(payload.clone()))
    else {
        return;
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    state.retired_branches.extend(
        record
            .retired
            .iter()
            .filter_map(|retired| crate::vcs::usable(&retired.branch)),
    );
}

/// Statuses whose work is still on the branch the attempt left behind.
///
/// A node that settled one of these ran, committed, and stopped — so the branch
/// holds work, and anything that runs the node again has to continue it rather
/// than cut a fresh one beside it. `done` never reaches here, and `waiting` and
/// `skipped` never dispatched, so there is nothing to preserve.
fn preserves_its_branch(status: NodeStatus) -> bool {
    matches!(
        status,
        NodeStatus::Failed
            | NodeStatus::Cancelled
            | NodeStatus::Parked
            // A draft-complete node is the one of these that is *coming back*
            // rather than waiting to be sent back: the release it awaits lifts
            // the draft and puts a worker on the branch again to move the pin.
            // Unpinned, that worker would cut a fresh branch and republish it
            // beside the draft change request nobody would then ever lift — or,
            // for a held node, land a fresh branch and strand the held one.
            | NodeStatus::CompleteDraft
            | NodeStatus::CompleteHeld
    )
}

/// Pin a settled node to the branch its attempt left behind.
///
/// Without this a `requeue` cuts a fresh branch beside committed work nothing
/// points at any more: the publication that failed is retried against an empty
/// tree, and the branch that holds the work is left for a person to find. It is
/// folded rather than held in a process, because the graph a later driver reads
/// is this fold and nothing else.
///
/// A `branch` the *planner* wrote wins outright — naming one is a decision
/// somebody made after reading the result — and the `resume` follows it rather
/// than pointing somewhere else, which is the same agreement `retry` refuses to
/// break.
fn pin_preserved_branch(state: &mut RunState, id: &str, status: NodeStatus) {
    if !preserves_its_branch(status) {
        return;
    }
    let Some(preserved) = state.branches.get(id).cloned() else {
        return;
    };
    let completed = state.completed_steps.get(id).cloned().unwrap_or_default();
    let Some(node) = state.graph.get_mut(id) else {
        return;
    };
    let branch = node.branch.clone().unwrap_or(preserved);
    node.resume = Some(crate::plan::Resume {
        // The checkpoint is the sibling's to name; this crate records the branch
        // it was told about and nothing it was not.
        checkpoint: node.resume.as_ref().and_then(|r| r.checkpoint.clone()),
        branch: branch.clone(),
        // What the attempt actually finished, so a continuation re-runs only
        // what is left.
        completed_steps: completed,
    });
    node.branch = Some(branch);
}

/// Whether a node settling at this status ends the park it was under.
///
/// A park is the planner's own idle, and [`graph::derive`] reads it ahead of every
/// recorded status. The two outcomes a `settle` can name end it, whichever path
/// recorded them: a node whose outcome is recorded is idle by nobody's decision,
/// and one left parked reads unfinished for the rest of the run.
///
/// `cancelled` is **not** an outcome here, and deliberately. `cancel` exists to
/// park a node until its manager says otherwise, and `requeue` is that node's
/// only exit; the `cancelled` a stopped dispatch settles is the park's own
/// effect, not a decision anybody took about the node. Cleared on it, a parked
/// node would un-park itself — the one thing a park must never do — and the
/// cancel/requeue pair would be gone. The same holds one level up: a run holding
/// a cancelled node is waiting on a decision, and it does not report itself
/// complete until the manager requeues or drops the node. That is correct
/// rather than a gap, and [`graph::state_of`] reads a park as `waiting` for it.
/// A human step's `waiting` and a draft's `complete-but-draft` are not outcomes
/// either.
fn settlement_ends_the_park(status: NodeStatus) -> bool {
    matches!(status, NodeStatus::Done | NodeStatus::Failed)
}

/// Take a settled node out of its park, on the graph and in the record of who
/// parked it.
///
/// Both, because they are read by different questions: the graph's flag is what
/// [`graph::derive`] holds the node out of every later dispatch by, and the
/// park's record is what a later `cancel` or `requeue` of the same node is judged
/// against — a park nothing cleared would tell an observer that re-parks a settled
/// node it was undoing the planner's decision.
fn end_the_park(state: &mut RunState, node: &str) {
    if let Some(parked) = state.graph.get_mut(node) {
        parked.parked = false;
    }
    state.parks.remove(node);
}

/// Fold one committed command's operations into the run's state.
///
/// The single derivation of what an accepted command *did*, so the reconciler's
/// own view of the envelope it is halfway through compiling and a reader
/// replaying that envelope out of the journal cannot come to differ: the loop
/// stages each command against this before it compiles the next one, and the
/// fold above replays the record it eventually wrote through the same code.
///
/// `at` is when the record was stamped, which only the park needs — a cancel of
/// a *running* node leaves a dispatch out there, and how long it has been
/// converging is measured from here.
pub(crate) fn fold_operations(state: &mut RunState, operations: &[Operation], at: Option<u64>) {
    for operation in operations {
        edits::apply(&mut state.graph, operation);
        match operation {
            Operation::RunNodeSetsReplaced { sets } => {
                state.run_node_sets = Some(sets.clone());
            }
            Operation::HumanAttested { node } => {
                state.attestations.insert(node.clone());
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(NodeStatus::Done));
            }
            // A completion request is recorded as its own event by
            // whichever side took it, so folding it here too would
            // count one request twice.
            Operation::CompletionRequested { .. } => {}
            Operation::RetryRequested {
                node, replacement, ..
            } => {
                // What the supersession did to the node it replaced. The
                // node itself leaves the graph with the same edit, so
                // this is what the run's record says became of it.
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(NodeStatus::Cancelled));
                // And which node carries its work now, which is the half
                // no status word can say: `cancelled` is also what a
                // `drop` leaves, and the two take opposite actions.
                state.superseded.insert(node.clone(), replacement.clone());
            }
            // Superseded exactly as a retry supersedes — the lineage, the board
            // item and the notes follow it — but the node it replaced finished:
            // its record stays `done`, and what the rework asked is kept beside it.
            Operation::ReworkRequested {
                node,
                replacement,
                reason,
                instruction,
                comments,
                title,
            } => {
                state.superseded.insert(node.clone(), replacement.clone());
                state.reworks.insert(
                    node.clone(),
                    ReworkRecord {
                        replacement: replacement.clone(),
                        reason: reason.clone(),
                        instruction: instruction.clone(),
                        comments: comments.clone(),
                        title: title.clone(),
                    },
                );
            }
            Operation::Retitled { node, .. } => {
                state.titles_unverified.remove(node);
            }
            Operation::NodeParked { node, by, reason } => {
                // Who decided, and why. The park is what a later
                // `requeue` is judged against, so this is folded rather
                // than left in the record for a reader to go and find.
                state
                    .parks
                    .insert(node.clone(), edits::Park::of(by.clone(), reason.as_deref()));
                // What the node was *before* the park decides which park
                // this is: a cancel of a running node asks a dispatch to
                // stop and leaves it running, and one of a node that
                // never started stops nothing. Both become `parked`, and
                // the difference rides the same single write.
                let was = state.recorded.get(node).map(|recorded| recorded.status());
                let parked = match (was, at) {
                    (Some(NodeStatus::Running), Some(since)) => Recorded::Cancelling { since },
                    _ => Recorded::At(NodeStatus::Parked),
                };
                state.recorded.insert(node.clone(), parked);
            }
            Operation::NodeRequeued { node, .. } => {
                state.recorded.remove(node);
                // A new attempt, whose guard is asked again.
                state.guards_passed.remove(node);
                state.guards_answered.remove(node);
                // The park is over, so nothing is held by whoever made
                // it: a later park of the same node is judged on its own
                // author rather than on this one's.
                state.parks.remove(node);
            }
            // The one recorded node a reparent takes is a human approval
            // still waiting for its attestation, and the wait was derived
            // from the prerequisites it just replaced. Left standing, a
            // recorded `waiting` survives the derivation and the approval
            // stays attestable ahead of work it now comes after; cleared,
            // it re-derives from the new ones, and the scheduler records
            // the wait again once they are done.
            Operation::Reparent { node, .. } => {
                if state.recorded.get(node).map(|recorded| recorded.status())
                    == Some(NodeStatus::Waiting)
                {
                    state.recorded.remove(node);
                }
            }
            // The record moving without the graph moving, which is the
            // whole of what a settlement from evidence does. Its own
            // `node-settled` says the same thing to a reader that does
            // not fold operations; folding it here is what makes replay
            // of the edit alone reconstruct what the reconciler did.
            Operation::SettledFromEvidence {
                node,
                outcome,
                evidence: _,
            } => {
                state
                    .recorded
                    .insert(node.clone(), Recorded::At(edits::settled_status(*outcome)));
                state
                    .outcomes
                    .insert(node.clone(), journal::SETTLED_FROM_EVIDENCE.to_string());
                // Both outcomes a settle can name end the park; the graph's own
                // flag went with `edits::apply` above.
                end_the_park(state, node);
            }
            // The one interpretation of a stated landing: the node's work landed
            // there, on the tier the statement names. Held to the two spellings
            // here too, because a journal is a file another build wrote and a
            // person can edit; a value that is neither is folded as no statement.
            Operation::LandingFromEvidence { node, landing } => {
                if let Some(stated) = edits::StatedLanding::parse(landing) {
                    state.landings.insert(node.clone(), Landing::Landed);
                    // Kept past a later statement of a commit, which is the one the
                    // release question falls back from.
                    if let edits::StatedLanding::ChangeRequest(_) = &stated {
                        state
                            .stated_change_urls
                            .insert(node.clone(), stated.clone());
                    }
                    state.stated_landings.insert(node.clone(), stated);
                }
            }
            // Only a note that is still owed to a dispatch. One the
            // running turn already took has been read, and holding it
            // for the next dispatch would re-state a correction the
            // worker has acted on.
            Operation::ContextAdded {
                node,
                note,
                delivery: edits::Delivery::Deferred,
            } => {
                state.pending_context.insert(node.clone(), note.clone());
            }
            Operation::ContextAdded { .. } => {}
            // The same fact under the op that replaced `context`: a note
            // no turn took is owed to the node's next dispatch, and the
            // four dispositions beside it are notes a live conversation
            // read, which owe nothing forward.
            Operation::NoteDelivered {
                node,
                text,
                reached: crate::note::Reached::Carried { .. },
                envelope,
                index,
                provenance,
                ..
            } => {
                // Under its attribution, as the node's own context carries it.
                let carried = crate::note::with_carried(
                    state.pending_context.get(node).map(String::as_str),
                    &crate::ruling::Origin::of_record(*provenance, *envelope, *index)
                        .stored(text.as_str()),
                );
                state.pending_context.insert(node.clone(), carried);
            }
            // A carried note withdrawn before a dispatch took it is owed to
            // nobody, and every other note carried beside it still is.
            // A live one never was owed to a dispatch, so nothing comes off.
            // llmlint: ignore[changed_behavior_has_e2e] a live note goes only to a node a
            // dispatch already reached, for which `may_hold_a_note` answers from
            // `dispatched_at` whatever this holds, so no journey can observe it; the graph's
            // own fold beside it is driven by `tests/note`'s
            // `a_live_withdrawal_leaves_an_identical_carried_note_to_the_nodes_next_dispatch`,
            // and this one by the projection tests' live withdrawal beside a carried twin.
            Operation::NoteWithdrawn {
                node,
                text,
                alike_after,
                from: crate::note::WithdrawnFrom::Carried,
                ..
            } => {
                let left = state.pending_context.get(node).and_then(|context| {
                    crate::note::without_carried(context, text.as_str(), *alike_after)
                });
                match left {
                    Some(left) => {
                        state.pending_context.insert(node.clone(), left);
                    }
                    None => {
                        state.pending_context.remove(node);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Fold one relayed envelope into the node's live activity.
///
/// Every envelope [`evidences_progress`] admits counts. Two kinds of envelope
/// say what the node is **doing**: an `oneagentgraph` `turn-activity`, which
/// names the tool a turn reached for, and any of `onevcs`'s own, which are the
/// steps of a publication. A heartbeat is recorded as the separate fact it is:
/// the node still reads as one something is driving, without its arrival reading
/// as work. A file change is shown as the last thing seen and counted as nothing:
/// neither work, nor a tool call, nor a message, nor a sign of life.
///
/// The second of those is why this is not only about turns. A publication is the
/// driver's own subprocess and emits no `turn-activity`, so a node eleven
/// minutes into a push reported the last worker command from *before* it
/// settled — `now Bash git status --porcelain (67 event(s), 3m43s ago)`, which
/// is the exact shape a supervisor is taught to read as a stalled dispatch, and
/// an observer read it as one. The sibling's events were in the run's journal the
/// whole time, labelled with the node; nothing had to start emitting anything.
/// Publication is the longest and most failure-prone stretch of a lifecycle
/// node's life, because the whole gate runs inside that push.
///
/// The last envelope to name something wins, which is what makes the two
/// compose: a session opens, the worker's turns run and name their tools, the
/// publication steps follow, and the line names whichever came last. The session
/// *opening* is the one `onevcs` record that is not a step — a dispatch that has
/// opened one and named no tool has started and done nothing.
///
/// `at` is [`millis_of`] of the record's `ts`, which the caller has already read.
fn fold_activity(state: &mut RunState, event: &Envelope, at: Option<u64>) {
    let Some(node) = event.labels.node.as_deref() else {
        return;
    };
    if !state.activity.contains_key(node) {
        state
            .activity
            .insert(node.to_owned(), NodeActivity::default());
    }
    let activity = state
        .activity
        .get_mut(node)
        .expect("a node's activity was just made where it had none");
    if is_file_change(event) {
        if let Some(domain) = event.payload.get("domain").and_then(Value::as_str) {
            activity.domain = Some(domain.to_owned());
            let sealed = activity.sealed.get_or_insert_with(SealedActivity::default);
            sealed.chars += chars_of(event);
            activity.doing = None;
        } else if event.payload.contains_key("transcript") {
            fold_reference(activity, event);
        }
        return;
    }
    if !evidences_progress(event) {
        activity.last_heartbeat_at = at.or(activity.last_heartbeat_at);
        return;
    }
    activity.progress = match activity.progress {
        Some(progress) => Some(progress.and(at)),
        None => Progress::first(at),
    };
    // A sealed record is counted from its shape and read no further: `doing` never
    // holds a sealed node's text, nor a reference into its history.
    if let Some(domain) = event.payload.get("domain").and_then(Value::as_str) {
        activity.domain = Some(domain.to_owned());
        let sealed = activity.sealed.get_or_insert_with(SealedActivity::default);
        match event.kind.0.as_str() {
            "turn-started" => sealed.turns += 1,
            TURN_ACTIVITY
                if event.payload.get("kind").and_then(Value::as_str) == Some("tool_call") =>
            {
                sealed.tool_calls += 1;
            }
            TURN_ACTIVITY | "turn-message" => sealed.messages += 1,
            _ => {}
        }
        sealed.chars += chars_of(event);
        sealed.last_at = at.or(sealed.last_at);
        activity.doing = None;
        return;
    }
    if event.source == Source::Vcs {
        // The sibling's own word for the step, unrewritten — how a kind is
        // spelled is that library's to decide, and a table of this crate's own
        // words for them would keep naming a step after it was renamed. Said as
        // whose step it is, so `push` on this line is not read as a tool a turn
        // reached for.
        //
        // The session *opening* is the one record that is not a step: a dispatch
        // whose session has opened and whose worker has not yet named a tool has
        // started and done nothing, which is what its line has always said and is
        // not a readout worth inventing a "now" for. Everything after it — the
        // session closing included — is a step the publication reached.
        //
        // The step goes through the same boundary a branch name and a session
        // token go through, and for the same reason: the kind is a wire string a
        // **producer** chose — no vocabulary of this crate's — and it is rendered
        // into a line-oriented view, where a value carrying a newline or a
        // control character forges a line. A kind this build cannot render leaves
        // the line where it was rather than putting a forged one on it.
        //
        // llmlint: ignore-block[changed_behavior_has_e2e] that `None` half needs a kind
        // carrying a newline, a control character, or `MAX_PAYLOAD_TEXT_BYTES` of text —
        // an envelope no producer in this stack writes, reachable only from a store
        // something wearing a producer's clothes left behind. It is the same half this
        // module suppresses on `fold_refusal`, for the same reason, and it is held by this
        // module's own `a_publication_step_this_build_cannot_render_leaves_the_line_alone`.
        // What a user *can* reach — a real publication naming its real steps — is driven
        // end to end by `tests/e2e/views.rs`.
        if !crate::vcs::is_session_opened(&event.kind) {
            if let Some(step) = crate::vcs::usable(&event.kind.0) {
                activity.doing = Some(Doing::Said(format!("publication {step}")));
            }
        } // llmlint: ignore-end[changed_behavior_has_e2e]
        return;
    }
    if event.kind.0 != TURN_ACTIVITY {
        return;
    }
    let text = |key: &str| {
        event
            .payload
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    // A record referencing its history carries no copy to read, so what it is
    // doing is the reference itself, described when the readout is drawn. A
    // result answers the call already on the line, as below; a reference this
    // build cannot read says so rather than leaving the last line standing.
    if event.payload.contains_key("transcript") {
        if text("kind") == crate::report::TOOL_RESULT {
            return;
        }
        fold_reference(activity, event);
        return;
    }
    // The agent's own words name no tool, and are what it is doing all the
    // same: its text or its reasoning, on the line oneharness draws it on, so a
    // node thinking between two calls reads as thinking rather than as still
    // running the last one.
    if let Some(voice) = crate::report::Voice::of(text("kind")) {
        if let Some(said) = voice.line(text("output")) {
            activity.doing = Some(Doing::Said(said));
        }
        return;
    }
    // A result answers the call already on the line, and is not a new thing
    // the dispatch is doing: it carries the call's tool name and no detail, so
    // read as one it would cut `bash echo the turn ran` down to `bash`.
    if text("kind") == crate::report::TOOL_RESULT {
        return;
    }
    // The producer's own two fields, joined the way its own renderer joins
    // them. An activity naming neither leaves the last one that did standing
    // rather than blanking the line: the dispatch is still doing what it said.
    let summary = [text("name"), text("detail")]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !summary.is_empty() {
        activity.doing = Some(Doing::Said(summary));
    }
}

/// How many characters a sealed record carried, as its shape counts them.
fn chars_of(event: &Envelope) -> u64 {
    event
        .payload
        .get("chars")
        .and_then(Value::as_u64)
        .unwrap_or_default()
}

/// Keep the history reference of one `turn-activity` as what its node is doing.
fn fold_reference(activity: &mut NodeActivity, event: &Envelope) {
    // An activity's `transcript` reads as an activity reference or not at
    // all, so no other answer reaches the last arm.
    match crate::views::transcript::TranscriptRef::of(TURN_ACTIVITY, &event.payload) {
        Some(Ok(crate::views::transcript::TranscriptRef::Activity(reference))) => {
            activity.doing = Some(Doing::Referenced(ActivityReference::new(reference)));
        }
        // llmlint: ignore[changed_behavior_has_e2e] a `transcript` that is not a reference is a record no producer in this stack writes — the linked sibling serializes it from its own typed `ActivityTranscript` — so only a store something wearing a producer's clothes left behind reaches this, the ground `fold_refusal` suppresses its own `None` half on; the diagnostic it renders is the resolver's, held by `views::transcript`'s `unreadable_history_names_the_file_and_says_so`.
        Some(Err(unresolved)) => activity.doing = Some(Doing::Said(unresolved.to_string())),
        Some(Ok(_)) | None => {}
    }
}

/// Record one candidate a node's identity chain stepped past.
///
/// Only `oneagentgraph` publishes these: a `fallback-advanced` from any other
/// source is a kind this crate has no reading of, and attributing a provider
/// refusal to whatever wrote it would be the invented attribution this exists to
/// replace.
fn fold_refusal(state: &mut RunState, event: &Envelope) {
    // llmlint: ignore-block[changed_behavior_has_e2e] the three guards here are about
    // envelopes no producer in this stack writes: only `oneagentgraph` publishes this kind,
    // it labels a dispatch's envelopes with the node, and the payload is its own declared
    // type. Reaching any of them needs a store a *newer* build — or something wearing a
    // producer's clothes — wrote. Held by this module's and `src/views.rs`'s own tests;
    // what a user can reach is driven in `tests/e2e/views.rs`.
    if event.source != Source::Agentgraph || !is_fallback_advanced(&event.kind) {
        return;
    }
    let Some(node) = event.labels.node.as_deref() else {
        return;
    };
    // Read into `oneagentgraph`'s **own** declaration of an advance rather than
    // by field name, exactly as that library reads `oneharness`'s: the shape
    // this crate expects is then the shape the producer publishes, and a payload
    // that is not one is a record this build has no reading of. Dropping it is
    // the right direction — an attribution assembled out of whatever fields
    // happened to be present is the invented attribution this exists to replace.
    let Ok(advanced) = serde_json::from_value::<oneagentgraph::event::FallbackAdvanced>(
        Value::Object(event.payload.clone()),
    ) else {
        return;
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    let refusal = Refusal {
        advanced,
        member: member_label(event),
        records: std::num::NonZeroU64::MIN,
    };
    let recorded = state.refusals.entry(node.to_string()).or_default();
    // The turn **is** part of what makes two records the same, because it is
    // what pairs an advance with the invocation that went on to run that side's
    // turn: two turns of one chain can end differently — one recovered, one out
    // of candidates — and a record that had collapsed them could only be
    // rendered as one of the two. Collapsing what a *reader* sees is a
    // rendering, and `src/views.rs` does it there, after each record's ending is
    // known.
    if let Some(same) = recorded.iter_mut().find(|seen| {
        seen.advanced.identity == refusal.advanced.identity
            && seen.advanced.role == refusal.advanced.role
            && seen.advanced.reason == refusal.advanced.reason
            && seen.advanced.turn == refusal.advanced.turn
            && seen.member == refusal.member
    }) {
        same.records = same.records.saturating_add(1);
        return;
    }
    recorded.push(refusal);
}

/// Record one oneharness invocation a node's member actually ran.
///
/// The mirror of [`fold_refusal`], and read under the same rules: only
/// `oneagentgraph` publishes this kind, the envelope has to name the node it
/// belongs to, and the payload is that library's own declared type rather than
/// a set of field names read off whatever arrived. An invocation assembled out
/// of whatever fields happened to be present would name an identity as having
/// served a turn on no better evidence than that something used the word.
fn fold_invocation(state: &mut RunState, event: &Envelope) {
    // llmlint: ignore-block[changed_behavior_has_e2e] the three guards are the three
    // `fold_refusal` carries, about envelopes no producer in this stack writes: reaching
    // any of them needs a store a *newer* build — or something wearing a producer's
    // clothes — wrote. Held by this module's own tests; what a user can reach is driven
    // in `tests/e2e/views.rs`.
    if event.source != Source::Agentgraph || !is_oneharness_session(&event.kind) {
        return;
    }
    let Some(node) = event.labels.node.as_deref() else {
        return;
    };
    let Ok(session) = serde_json::from_value::<oneagentgraph::event::OneharnessSession>(
        Value::Object(event.payload.clone()),
    ) else {
        return;
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    let served = ServiceRecord {
        session,
        member: member_label(event),
    };
    // Appended rather than keyed: the producer publishes one invocation per
    // side per turn, and the first record of a side and a turn is the one a
    // reader pairs an advance on that turn with.
    state
        .served
        .entry(node.to_string())
        .or_default()
        .push(served);
}

/// The member an envelope's labels named.
///
/// [`crate::vocabulary`]'s `Labels` declares `member`, so a label that is not text
/// never reaches a fold: the bus reader refuses the line, and the store's
/// integrity report names it as one this build cannot read.
fn member_label(event: &Envelope) -> MemberLabel {
    match &event.labels.member {
        None => MemberLabel::Unstamped,
        Some(member) => MemberLabel::Named(member.clone()),
    }
}

fn plan_of(payload: &serde_json::Map<String, Value>) -> Option<Plan> {
    payload
        .get("plan")
        .and_then(|value| serde_json::from_value::<Plan>(value.clone()).ok())
}

/// Parse an envelope timestamp back to epoch milliseconds.
///
/// The envelope fixes one format, so this reads exactly that one: anything else
/// is `None` rather than a guess, and a caller treats an untimed event as
/// carrying no timing evidence.
pub fn millis_of(ts: &str) -> Option<u64> {
    let bytes = ts.as_bytes();
    // `YYYY-MM-DDThh:mm:ss.sssZ` exactly: every separator in its own place, and
    // every other position a digit. Without the separator check a string that
    // merely *starts* like a timestamp parses, and `str::parse` would take a
    // signed field like `+12` as well — either way a stranger's malformed clock
    // becomes this run's timing evidence. Every position is read in one pass against
    // the form: a digit where it has a `0`, and otherwise exactly its separator.
    const FORM: &[u8; 24] = b"0000-00-00T00:00:00.000Z";
    if bytes.len() != FORM.len() {
        return None;
    }
    let mut digits = [0_i64; 24];
    for ((byte, form), digit) in bytes.iter().zip(FORM).zip(&mut digits) {
        if *form == b'0' {
            if !byte.is_ascii_digit() {
                return None;
            }
            *digit = i64::from(byte - b'0');
        } else if byte != form {
            return None;
        }
    }
    let field = |from: usize, to: usize| -> Option<i64> {
        Some(
            digits
                .get(from..to)?
                .iter()
                .fold(0, |number, digit| number * 10 + digit),
        )
    };
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);
    // Three digits, so the millisecond field cannot leave its own range.
    let ms = field(20, 23)?;
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        // 60 is a leap second, which is a time a sibling may legitimately render.
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let total = days * 86_400 + hour * 3_600 + minute * 60 + second;
    u64::try_from(total.checked_mul(1_000)?.checked_add(ms)?).ok()
}

/// How many days that month of that year has.
///
/// A blanket 1..=31 would accept 31 February, and `days_from_civil` would
/// silently normalise it into early March — a timestamp that never existed,
/// carried forward as this run's timing evidence.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's `days_from_civil`, the inverse of the renderer's.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Labels, ENVELOPE_VERSION};
    use crate::journal::{labels, payload};
    use crate::plan::{Node, PLAN_SCHEMA_VERSION};
    use serde_json::json;

    fn agent(id: &str, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it\n\n## Acceptance criteria\n- it is done.".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Node::default()
        }
    }

    fn plan_of_nodes(nodes: Vec<Node>) -> Plan {
        Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: None,
            name: Some("demo".into()),
            concurrency: 4,
            tasks: nodes,
            export_edges: Vec::new(),
        }
    }

    fn provision_failed(seq: u64, node: &str, session: &str) -> Envelope {
        let mut event = pipeline(journal::PipelineKind::RunStarted, seq, Some(node), &[]);
        event.source = Source::Vcs;
        event.kind = crate::vcs::kind_of(onevcs::EventKind::WorktreeProvisionFailed);
        event.labels.extra.insert(
            crate::provisioning::SESSION_LABEL.to_owned(),
            json!(session),
        );
        event.payload = json!({
            "hook": "post-checkout", "trigger": "worktree-add", "worktree": "/w",
            "exit_status": 1, "signal": null, "timed_out": false, "duration_ms": 1,
            "output": "", "output_truncated": false, "rerun": "git hook run post-checkout",
        })
        .as_object()
        .expect("an object")
        .clone();
        event
    }

    /// A node re-dispatched onto new sessions keeps one entry per failed session in
    /// the order they failed, however often the journal replays a record and whatever a later session passes. A unit,
    /// because no journey makes one node id open two sessions that both fail without
    /// also driving a whole rework, which `tests/e2e/rework.rs` already pays for once.
    #[test]
    fn each_failed_session_is_kept_once_oldest_first() {
        let mut state = RunState::default();
        for event in [
            provision_failed(1, "a", "s-1"),
            provision_failed(2, "a", "s-2"),
            provision_failed(1, "a", "s-1"),
            {
                let mut passed = provision_failed(3, "a", "s-3");
                passed.kind = crate::vcs::kind_of(onevcs::EventKind::WorktreeProvisioned);
                passed
            },
        ] {
            fold_provisioning(&mut state, &event);
        }
        let sessions: Vec<&str> = state.provisioning_failures["a"]
            .iter()
            .map(|failure| failure.session.as_str())
            .collect();
        assert_eq!(sessions, ["s-1", "s-2"]);
    }

    fn pipeline(
        kind: journal::PipelineKind,
        seq: u64,
        node: Option<&str>,
        fields: &[(&str, Value)],
    ) -> Envelope {
        Envelope {
            v: ENVELOPE_VERSION,
            ts: crate::sys::rfc3339_from_millis(1_786_000_000_000 + seq * 1_000),
            stream: "s".into(),
            seq,
            source: Source::Pipeline,
            kind: kind.into(),
            dimensions: Default::default(),
            labels: Labels {
                node: node.map(str::to_string),
                ..labels("demo", None)
            },
            payload: payload(fields),
            artifacts: Vec::new(),
        }
    }

    #[test]
    fn a_timestamp_round_trips_through_the_envelope_format() {
        for millis in [0u64, 1_786_296_585_678, 1_709_164_800_000] {
            let rendered = crate::sys::rfc3339_from_millis(millis);
            assert_eq!(millis_of(&rendered), Some(millis), "{rendered}");
        }
        assert_eq!(millis_of("nope"), None);
        assert_eq!(millis_of("2026-08-08T13:29:45.678+00:00"), None);
        assert_eq!(millis_of("2026-13-08T13:29:45.678Z"), None);
        assert_eq!(millis_of("2026-08-00T13:29:45.678Z"), None);
        assert_eq!(millis_of("20x6-08-08T13:29:45.678Z"), None);
    }

    /// A timestamp is a *stranger's* clock — the two sibling libraries render
    /// it — and it is what the whole telemetry timeline is computed from. One
    /// that reads as a plausible number without being a time would put a run's
    /// wall clock somewhere in the wrong century, silently.
    #[test]
    fn a_timestamp_shaped_string_that_is_not_a_time_carries_no_timing_evidence() {
        // Right length, wrong separators: a stranger's format that merely
        // starts like this one.
        assert_eq!(millis_of("2026-08-08 13:29:45.678Z"), None);
        assert_eq!(millis_of("2026/08/08T13:29:45.678Z"), None);
        assert_eq!(millis_of("2026-08-08T13-29-45.678Z"), None);
        assert_eq!(millis_of("2026-08-08T13:29:45,678Z"), None);
        // Signed fields, which an integer parse would otherwise take.
        assert_eq!(millis_of("2026-08-08T+3:29:45.678Z"), None);
        assert_eq!(millis_of("+026-08-08T13:29:45.678Z"), None);
        // Out of range, digit by digit.
        assert_eq!(millis_of("2026-08-08T24:29:45.678Z"), None);
        assert_eq!(millis_of("2026-08-08T13:60:45.678Z"), None);
        assert_eq!(millis_of("2026-08-08T13:29:61.678Z"), None);
        // A leap second is a real time, and is read as one.
        assert!(millis_of("2026-08-08T23:59:60.000Z").is_some());
        // A day its month does not have would otherwise normalise into the next
        // month — a timestamp that never existed, read as timing evidence.
        assert_eq!(millis_of("2026-02-31T00:00:00.000Z"), None);
        assert_eq!(millis_of("2026-04-31T00:00:00.000Z"), None);
        assert_eq!(
            millis_of("2026-02-29T00:00:00.000Z"),
            None,
            "2026 is not a leap year"
        );
        assert!(millis_of("2024-02-29T00:00:00.000Z").is_some(), "2024 is");
        assert_eq!(millis_of("2100-02-29T00:00:00.000Z"), None, "2100 is not");
        assert!(millis_of("2000-02-29T00:00:00.000Z").is_some(), "2000 is");
    }

    /// A dispatch death's own two fields are folded where they are usable and
    /// dropped where they are not.
    ///
    /// The journal is a file on disk that another build wrote and a person can
    /// edit, and both of these are rendered onto an operator's line and written
    /// back into the run's result document. A classification that is a paragraph,
    /// or a commit carrying a newline, forges a row wherever it lands — so what
    /// this build cannot use it folds as nothing said, which is what a record
    /// written before either field existed already reads as.
    #[test]
    fn a_dispatch_deaths_cause_and_commit_are_folded_only_where_they_are_usable() {
        let plan = plan_of_nodes(vec![agent("good", &[]), agent("forged", &[])]);
        let settled = |seq: u64, node: &str, cause: Value, head: Value| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                seq,
                Some(node),
                &[
                    ("status", json!("failed")),
                    ("outcome", json!(crate::engine::DISPATCH_DIED)),
                    (journal::SETTLED_CAUSE, cause),
                    (journal::SETTLED_HEAD, head),
                ],
            )
        };
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            settled(1, "good", json!("rate_limit"), json!("abc123")),
            // A classification that is a sentence, and a commit carrying a line
            // of its own — the two ways a hand-edited record forges a row.
            settled(
                2,
                "forged",
                json!("the harness said a great many things about this"),
                json!("abc123\n  ship        done"),
            ),
        ]);

        assert_eq!(
            state.causes.get("good").map(String::as_str),
            Some("rate_limit")
        );
        assert_eq!(state.heads.get("good").map(String::as_str), Some("abc123"));
        assert_eq!(
            state.causes.get("forged"),
            None,
            "a classification this build cannot use was folded anyway"
        );
        assert_eq!(
            state.heads.get("forged"),
            None,
            "a commit carrying a line of its own was folded onto a view"
        );
        // The word itself is not conditional on either: what the dispatch was is
        // still what it was.
        assert_eq!(
            state.outcomes.get("forged").map(String::as_str),
            Some(crate::engine::DISPATCH_DIED)
        );
    }

    /// A landing outlives the dispatch that recorded it, only a re-settlement
    /// moves it, and an unreadable one records nothing.
    ///
    /// Execution is continuous, so the only thing that can change what this run
    /// says about a published change is the node settling again. An open change
    /// request that stopped being reported while the run carried on is precisely
    /// when a planner starts deciding there is nothing left to do, and a landing
    /// a *newer* build spelled a word this one cannot read has to fold as
    /// nothing observed rather than as a guess.
    #[test]
    fn a_landing_outlives_its_dispatch_moves_only_on_a_re_settlement_and_an_unreadable_one_records_nothing(
    ) {
        let plan = plan_of_nodes(vec![agent("open", &[]), agent("guessy", &[])]);
        let settled = |seq: u64, node: &str, landing: Value| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                seq,
                Some(node),
                &[
                    ("status", json!("done")),
                    ("outcome", json!("change-open")),
                    (journal::SETTLED_LANDING, landing),
                ],
            )
        };
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            settled(1, "open", json!("unlanded")),
            // A word a newer writer used and this build cannot interpret.
            settled(2, "guessy", json!("half-landed")),
            // Work the loop kept doing after both settled. None of it is about
            // either node's change, so neither claim may move.
            pipeline(journal::PipelineKind::NodeDispatched, 3, Some("later"), &[]),
            pipeline(
                journal::PipelineKind::NodeSettled,
                4,
                Some("later"),
                &[("status", json!("done"))],
            ),
        ];

        let state = fold(&events);
        assert_eq!(
            state.landings.get("open"),
            Some(&Landing::Unlanded),
            "the open change stopped being reported while the run carried on"
        );
        assert_eq!(
            state.landings.get("guessy"),
            None,
            "a landing this build cannot read was folded as one it could"
        );

        // The one thing that moves it: the node settling again, on a change the
        // host has since merged.
        let mut relanded = events;
        relanded.push(settled(5, "open", json!("landed")));
        assert_eq!(
            fold(&relanded).landings.get("open"),
            Some(&Landing::Landed),
            "a node that settled again did not overwrite its own landing"
        );
    }

    #[test]
    fn the_fold_reconstructs_the_graph_the_run_is_executing() {
        let plan = plan_of_nodes(vec![agent("build", &[]), agent("ship", &["build"])]);
        let retry = Operation::NodeAdded {
            node: Box::new(agent("build-2", &[])),
            retry_of: Some("build".into()),
        };
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeReady, 1, Some("build"), &[]),
            pipeline(journal::PipelineKind::NodeDispatched, 2, Some("build"), &[]),
            pipeline(
                journal::PipelineKind::NodeSettled,
                3,
                Some("build"),
                &[
                    ("status", json!("failed")),
                    ("outcome", json!("gate-failed")),
                ],
            ),
            pipeline(
                journal::PipelineKind::EditCommitted,
                4,
                None,
                &[
                    ("command", json!({"op": "retry"})),
                    (
                        "operations",
                        json!([
                            Operation::RetryRequested {
                                node: "build".into(),
                                replacement: "build-2".into(),
                                reset: vec!["ship".into()],
                            },
                            retry,
                        ]),
                    ),
                ],
            ),
        ];

        let state = fold(&events);
        assert!(state.strict);
        assert!(
            state.graph.contains("build-2"),
            "the replacement is not in the plan of record"
        );
        assert_eq!(state.recorded["build"].status(), NodeStatus::Cancelled);
        assert_eq!(state.outcomes["build"], "gate-failed");
        assert!(state.dispatched_at.contains_key("build"));
        assert!(state.settled_at.contains_key("build"));
    }

    /// The graph a run's journal replays is the graph the reconciler compiled —
    /// release targets included.
    ///
    /// `deps` is reconstructed here from `reparent`, `edge-added` and
    /// `edge-removed` rather than copied, so a `consumes` change the reconciler
    /// made and the operation stream did not carry would leave the projected
    /// graph disagreeing with the executing one about which artifact a node
    /// builds against. Each of the three ops that moves a node's `deps` is driven
    /// through the reconciler and then through this module's own fold, and the
    /// two maps are compared.
    #[test]
    fn a_replayed_journal_reconstructs_the_consumes_the_reconciler_compiled() {
        let target = |name: &str| {
            name.parse::<onevcs::releases::TargetName>()
                .expect("a release target name")
        };
        let consuming_plan = || {
            let mut ship = agent("ship", &["engine", "packager"]);
            ship.consumes.insert("engine".into(), target("crate"));
            ship.consumes.insert("packager".into(), target("wheel"));
            plan_of_nodes(vec![
                agent("engine", &[]),
                agent("packager", &[]),
                agent("docs", &[]),
                ship,
            ])
        };

        for (what, command, recorded) in [
            (
                "retry",
                crate::channel::Command::Retry {
                    id: "engine".into(),
                    node: agent("engine-2", &[]),
                },
                vec![("engine", NodeStatus::Failed)],
            ),
            (
                "drop",
                crate::channel::Command::Drop {
                    id: "engine".into(),
                    dependents: crate::channel::Dependents::Detach,
                    reason: None,
                    close_change_request: false,
                },
                Vec::new(),
            ),
            (
                "reparent",
                crate::channel::Command::Reparent {
                    consumes: Default::default(),
                    id: "ship".into(),
                    deps: vec!["packager".into(), "docs".into()],
                },
                Vec::new(),
            ),
        ] {
            let plan = consuming_plan();
            let mut live = Graph::from_plan(&plan);
            let frontier = Frontier {
                recorded: recorded
                    .iter()
                    .map(|(id, status)| ((*id).to_string(), *status))
                    .collect(),
                ..Frontier::default()
            };
            let operations = edits::compile(
                &mut live,
                &frontier,
                crate::channel::Author::planner(),
                &command,
            )
            .unwrap_or_else(|e| panic!("the {what} is accepted: {e}"));

            let mut events = vec![pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            )];
            for (seq, (id, _)) in recorded.iter().enumerate() {
                let seq = seq as u64 + 1;
                events.push(pipeline(
                    journal::PipelineKind::NodeDispatched,
                    seq,
                    Some(id),
                    &[],
                ));
                events.push(pipeline(
                    journal::PipelineKind::NodeSettled,
                    seq + 1,
                    Some(id),
                    &[
                        ("status", json!("failed")),
                        ("outcome", json!(crate::engine::DISPATCH_DIED)),
                    ],
                ));
            }
            events.push(pipeline(
                journal::PipelineKind::EditCommitted,
                9,
                None,
                &[("operations", json!(operations))],
            ));

            let replayed = fold(&events).graph;
            assert_eq!(
                replayed
                    .iter()
                    .map(|node| (node.id.clone(), node.consumes.clone()))
                    .collect::<BTreeMap<_, _>>(),
                live.iter()
                    .map(|node| (node.id.clone(), node.consumes.clone()))
                    .collect::<BTreeMap<_, _>>(),
                "the {what} the journal replays consumes different targets than the one \
                 the reconciler compiled"
            );
            // And the maps compared are not two empty ones: the edit moved a
            // target rather than leaving the graph without any.
            assert!(
                replayed.iter().any(|node| !node.consumes.is_empty()),
                "the {what} left no target for this comparison to be about"
            );
        }
    }

    #[test]
    fn an_edit_whose_operations_cannot_be_folded_ends_strict_replay() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::EditCommitted,
                1,
                None,
                &[("operations", json!([{"kind": "from-the-future"}]))],
            ),
        ];
        let state = fold(&events);
        assert!(!state.strict, "an unfoldable operation was folded anyway");
    }

    /// The frontier is continuous: what a node last recorded stands until it
    /// records something else, and a settled node stays settled without a round
    /// boundary to clear it.
    #[test]
    fn a_settled_node_keeps_its_status_and_its_dependent_becomes_ready() {
        let plan = plan_of_nodes(vec![agent("build", &[]), agent("ship", &["build"])]);
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
            pipeline(
                journal::PipelineKind::NodeSettled,
                2,
                Some("build"),
                &[("status", json!("done"))],
            ),
        ]);
        assert_eq!(state.recorded["build"].status(), NodeStatus::Done);
        assert_eq!(
            state.statuses()["ship"],
            NodeStatus::Ready,
            "a dependent did not become ready on its dependency's settlement"
        );
    }

    /// A note carries exactly one dispatch. The dispatch that takes it consumes
    /// it, so a later attempt is not handed a correction the worker has already
    /// acted on.
    #[test]
    fn a_carried_note_attaches_to_the_next_dispatch_and_is_consumed_by_it() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let note = pipeline(
            journal::PipelineKind::EditCommitted,
            1,
            None,
            &[(
                "operations",
                json!([Operation::ContextAdded {
                    node: "build".into(),
                    note: "the gate needs the lockfile".into(),
                    delivery: edits::Delivery::Deferred,
                }]),
            )],
        );
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let attached = fold(&[started.clone(), note.clone()]);
        assert_eq!(
            attached.pending_context["build"],
            "the gate needs the lockfile"
        );
        assert_eq!(
            attached
                .graph
                .get("build")
                .expect("build")
                .context
                .as_deref(),
            Some("the gate needs the lockfile"),
            "the note did not reach the node it is for"
        );

        let consumed = fold(&[
            started,
            note,
            pipeline(journal::PipelineKind::NodeDispatched, 2, Some("build"), &[]),
        ]);
        assert!(
            !consumed.pending_context.contains_key("build"),
            "a note outlived the dispatch that took it"
        );
        assert_eq!(
            consumed.graph.get("build").expect("build").context,
            None,
            "a note outlived the dispatch that took it"
        );
    }

    /// A live delivery is not also owed to the next dispatch.
    #[test]
    fn a_note_the_running_turn_took_is_never_owed_to_a_later_dispatch() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::EditCommitted,
                1,
                None,
                &[(
                    "operations",
                    json!([Operation::ContextAdded {
                        node: "build".into(),
                        note: "look at the lockfile".into(),
                        delivery: edits::Delivery::Live,
                    }]),
                )],
            ),
        ]);
        assert!(state.pending_context.is_empty());
        assert_eq!(state.graph.get("build").expect("build").context, None);
    }

    /// The same fact under the op that replaced `context`, in **both** directions.
    ///
    /// One direction alone would pass a fold that always composes forward, and
    /// what `persist` promises is a biconditional: the note no running turn took
    /// is owed to the node's next dispatch, and the note one did take is owed to
    /// no dispatch at all. The disposition is the only thing that says which, so
    /// it is what this arm reads.
    #[test]
    fn only_a_note_no_running_turn_took_is_owed_to_the_nodes_next_dispatch() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let delivered = |reached: crate::note::Reached| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                1,
                None,
                &[(
                    "operations",
                    json!([Operation::NoteDelivered {
                        node: "build".into(),
                        addressee: crate::note::Addressee::Worker,
                        text: "the fixture moved".parse().expect("a usable note"),
                        criterion: None,
                        shown_to: Vec::new(),
                        routed_to: Vec::new(),
                        reached,
                        envelope: None,
                        index: None,
                        provenance: crate::provenance::Provenance::Manager,
                        offer: None,
                        undelivered: None,
                    }]),
                )],
            )
        };

        let carried = fold(&[
            started.clone(),
            delivered(crate::note::Reached::Carried { reason: None }),
        ]);
        assert_eq!(carried.pending_context["build"], "the fixture moved");
        assert_eq!(
            carried
                .graph
                .get("build")
                .expect("build")
                .context
                .as_deref(),
            Some("the fixture moved"),
            "a note no turn took did not reach the node it is still owed to"
        );

        let taken = fold(&[
            started,
            delivered(crate::note::Reached::Worker { turn: None }),
        ]);
        assert!(
            taken.pending_context.is_empty(),
            "a note a running turn read was also owed to the dispatch after it"
        );
        assert_eq!(taken.graph.get("build").expect("build").context, None);
    }

    /// Replay reaches the planner context the live driver composed: two notes
    /// carried to one node are both owed to its next dispatch, and withdrawing
    /// either — the first or the last — leaves exactly the other, in the graph
    /// the dispatch renders and in what the run says is pending.
    #[test]
    fn a_withdrawn_carried_note_leaves_the_other_carried_note_owed_on_replay() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let carried = |seq: u64, text: &str| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                seq,
                None,
                &[(
                    "operations",
                    json!([Operation::NoteDelivered {
                        node: "build".into(),
                        addressee: crate::note::Addressee::Worker,
                        text: text.parse().expect("a usable note"),
                        criterion: None,
                        shown_to: Vec::new(),
                        routed_to: Vec::new(),
                        reached: crate::note::Reached::Carried { reason: None },
                        envelope: Some(seq),
                        index: Some(0),
                        provenance: crate::provenance::Provenance::Manager,
                        offer: None,
                        undelivered: None,
                    }]),
                )],
            )
        };
        let withdrawn_from = |envelope: u64, text: &str, from| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                3,
                None,
                &[(
                    "operations",
                    json!([Operation::NoteWithdrawn {
                        node: "build".into(),
                        envelope,
                        index: 0,
                        reason: crate::note::WithdrawalReason::try_from(
                            "the fixture moved back".to_string(),
                        )
                        .expect("a reason"),
                        from,
                        text: text.parse().expect("a usable note"),
                        alike_after: 0,
                    }]),
                )],
            )
        };
        let withdrawn = |envelope: u64, text: &str| {
            withdrawn_from(envelope, text, crate::note::WithdrawnFrom::Carried)
        };
        let both = [
            started.clone(),
            carried(1, "the fixture moved"),
            carried(2, "keep the loader"),
        ];
        let owed = fold(&both);
        // Each carried entry under its attribution, naming the envelope it came in.
        let entry = |envelope: u64, text: &str| {
            crate::ruling::Origin::of_record(
                crate::provenance::Provenance::Manager,
                Some(envelope),
                Some(0),
            )
            .stored(text)
        };
        let both_entries = format!(
            "{}\n\n{}",
            entry(1, "the fixture moved"),
            entry(2, "keep the loader")
        );
        // A live note of the same text, withdrawn, was carried onto nothing, so
        // both carried notes stay owed to the node's next dispatch.
        let mut beside_live = both.to_vec();
        beside_live.push(withdrawn_from(
            4,
            "the fixture moved",
            crate::note::WithdrawnFrom::Live,
        ));
        let kept = fold(&beside_live);
        assert_eq!(kept.pending_context["build"], both_entries);
        assert_eq!(
            kept.graph.get("build").expect("build").context.as_deref(),
            Some(both_entries.as_str())
        );
        assert_eq!(owed.pending_context["build"], both_entries);
        for (envelope, gone, left) in [
            (1, "the fixture moved", entry(2, "keep the loader")),
            (2, "keep the loader", entry(1, "the fixture moved")),
        ] {
            let mut journal = both.to_vec();
            journal.push(withdrawn(envelope, gone));
            let replayed = fold(&journal);
            assert_eq!(replayed.pending_context["build"], left);
            assert_eq!(
                replayed
                    .graph
                    .get("build")
                    .expect("build")
                    .context
                    .as_deref(),
                Some(left.as_str()),
                "replay did not leave the other carried note in the planner context"
            );
        }
        let mut alone = vec![started, carried(1, "the fixture moved")];
        alone.push(withdrawn(1, "the fixture moved"));
        let none = fold(&alone);
        assert!(none.pending_context.is_empty());
        assert_eq!(none.graph.get("build").expect("build").context, None);
    }

    /// An arrival note the running turn could not take is owed to the node's next
    /// dispatch, and is reconstructed from the versions the record names.
    ///
    /// The record is the only durable thing: nothing submitted this note, so
    /// there is no `edit-committed` and no author to attribute it to. What makes
    /// a replayed note the note that was sent is that both come out of
    /// `release::arrival_note`.
    #[test]
    fn an_arrival_note_that_did_not_reach_a_running_turn_is_owed_to_the_next_dispatch() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let versions = json!([{
            "identity": "github.com/nickderobertis/onevcs",
            "target": "crate",
            "version": "0.13.0"
        }]);
        let adopted = |seq: u64, delivery: &str| {
            pipeline(
                journal::PipelineKind::ReleaseAdopted,
                seq,
                Some("build"),
                &[
                    ("node", json!("build")),
                    ("delivery", json!(delivery)),
                    ("versions", versions.clone()),
                ],
            )
        };

        let owed = fold(&[started.clone(), adopted(1, "next")]);
        let note = owed
            .pending_context
            .get("build")
            .expect("the note is owed to the next dispatch");
        assert!(
            note.contains("github.com/nickderobertis/onevcs — crate 0.13.0"),
            "{note}"
        );
        assert_eq!(
            owed.graph.get("build").expect("build").context.as_deref(),
            Some(note.as_str()),
            "the note did not reach the node it is for"
        );

        // A record naming no release this build can read is skipped: a note that
        // told a worker its releases had arrived and named not one of them would
        // be worse than none.
        let unreadable = fold(&[
            started.clone(),
            pipeline(
                journal::PipelineKind::ReleaseAdopted,
                1,
                Some("build"),
                &[
                    ("node", json!("build")),
                    ("delivery", json!("next")),
                    ("versions", json!([{"identity": "", "target": "crate"}])),
                ],
            ),
        ]);
        assert!(unreadable.pending_context.is_empty());
        assert_eq!(unreadable.graph.get("build").expect("build").context, None);

        // A note the running turn took is not also owed to the next dispatch —
        // the same rule a planner's own live note is folded under.
        let taken = fold(&[started.clone(), adopted(1, "live")]);
        assert!(taken.pending_context.is_empty());
        assert_eq!(taken.graph.get("build").expect("build").context, None);

        // And the dispatch that takes it consumes it.
        let consumed = fold(&[
            started,
            adopted(1, "next"),
            pipeline(journal::PipelineKind::NodeDispatched, 2, Some("build"), &[]),
        ]);
        assert!(!consumed.pending_context.contains_key("build"));

        // The two reports beside it change nothing about the graph.
        for kind in [
            journal::PipelineKind::ReleaseWait,
            journal::PipelineKind::ReleaseArrived,
        ] {
            let reported = fold(&[
                pipeline(
                    journal::PipelineKind::RunStarted,
                    0,
                    None,
                    &[("plan", json!(plan_of_nodes(vec![agent("build", &[])])))],
                ),
                pipeline(kind, 1, Some("build"), &[("node", json!("build"))]),
            ]);
            assert!(
                reported.pending_context.is_empty(),
                "{kind} changed the graph"
            );
            assert_eq!(reported.graph.get("build").expect("build").context, None);
        }
    }

    /// A driver that takes a run over ends the dispatches the one before it left
    /// in flight: they were threads of a process that is gone.
    ///
    /// Left recorded as running, such a node is never ready — so nothing
    /// dispatches it again — and never terminal, so the loop that adopted the
    /// run spins on it for good. This is the boundary at which the frontier
    /// learns that.
    #[test]
    fn an_adoption_ends_the_dispatches_the_driver_before_it_left_running() {
        let plan = plan_of_nodes(vec![agent("build", &[]), agent("ship", &["build"])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
        ];
        let held = fold(&events);
        assert_eq!(held.recorded["build"].status(), NodeStatus::Running);
        assert_eq!(held.statuses()["build"], NodeStatus::Running);

        let mut adopted = events;
        adopted.push(pipeline(
            journal::PipelineKind::DriverAdopted,
            2,
            None,
            &[("adoption", json!(1))],
        ));
        let state = fold(&adopted);
        assert!(!state.recorded.contains_key("build"));
        assert_eq!(
            state.statuses()["build"],
            NodeStatus::Ready,
            "a node the dead driver left running was not offered to the fresh one"
        );
    }

    /// The `session-opened` a lifecycle dispatch's session produces, as it is
    /// relayed into the merged store.
    ///
    /// Built through [`crate::vcs::session_opened_event`] rather than by naming
    /// the kind and the fields here: what a session opening is spelled as, and
    /// which fields carry the token and the branch, is `onevcs`'s vocabulary —
    /// and a fixture that restated it would keep folding after the producer
    /// changed and prove nothing about what arrives.
    fn opened(seq: u64, node: &str, token: &str, branch: &str) -> Envelope {
        let session = onevcs::Session {
            sealed_bundle: None,
            token: onevcs::SessionToken(token.into()),
            worktree: std::path::PathBuf::from("/tmp/worktree"),
            branch: branch.into(),
            base: "main".into(),
            conflict: None,
            worktree_reuse: None,
        };
        Envelope {
            seq,
            ..crate::vcs::session_opened_event(
                &session,
                &Labels {
                    node: Some(node.to_string()),
                    ..labels("demo", None)
                },
            )
        }
    }

    /// The branch prefix a stack base is named under is the one `onevcs`'s own
    /// record of a cut reports; that record naming none is a cut under none, and
    /// the shorter relay of the same open this crate writes says nothing either way.
    #[test]
    fn the_branch_prefix_is_read_off_onevcs_s_own_record_of_a_cut() {
        // `onevcs`'s own record: the relay's fields and the `placement` it always writes.
        let sibling = |seq: u64, prefix: Option<&str>| {
            let mut event = opened(seq, "a", "s-1", "me/a");
            event
                .payload
                .insert("placement".into(), json!({"kind": "run-root"}));
            if let Some(prefix) = prefix {
                event.payload.insert(
                    "branch_prefix".into(),
                    json!({"prefix": prefix, "from": "the environment"}),
                );
            }
            event
        };
        let state = fold(&[sibling(1, Some("me/")), opened(2, "a", "s-1", "me/a")]);
        assert_eq!(state.branch_prefix.as_deref(), Some("me/"));
        let state = fold(&[sibling(1, None)]);
        assert_eq!(state.branch_prefix.as_deref(), Some(""));
        let state = fold(&[opened(1, "a", "s-1", "a")]);
        assert_eq!(state.branch_prefix, None, "the relay alone says nothing");

        // A session that cut nothing says nothing about the prefix, so a later one
        // of those leaves the reported prefix standing: continued, resumed, and one
        // opened on the node's own pinned `branch`.
        let mut continued = sibling(2, None);
        continued.payload.insert("continued".into(), json!(true));
        let mut resumed = sibling(3, None);
        resumed.payload.insert("reused".into(), json!(true));
        let state = fold(&[sibling(1, Some("me/")), continued, resumed]);
        assert_eq!(state.branch_prefix.as_deref(), Some("me/"));
        let mut pinned = agent("a", &[]);
        pinned.repo = Some("service".into());
        pinned.branch = Some("me/a".into());
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan_of_nodes(vec![pinned])))],
            ),
            sibling(1, Some("me/")),
            sibling(2, None),
        ]);
        assert_eq!(state.branch_prefix.as_deref(), Some("me/"));
    }

    /// A branch a pass retired stops being retired the moment a session opens on
    /// it again, because that session cut it fresh from the base — and a
    /// `branches-retired` this build cannot read retires nothing.
    #[test]
    fn a_retired_branch_a_session_opens_again_is_a_branch_once_more() {
        let plan = plan_of_nodes(vec![agent("service", &[])]);
        let retired = |seq: u64, retired: serde_json::Value| {
            pipeline(
                journal::PipelineKind::BranchesRetired,
                seq,
                None,
                &[("retired", retired), ("failed", json!([]))],
            )
        };
        let entry = |branch: &str| {
            json!({
                "identity": "github.com/owner/service",
                "branch": branch,
                "class": "retirable",
                "proof": {"kind": "content-identical", "base_commit": "f".repeat(40)},
                "trigger": "pass",
            })
        };
        let mut events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            retired(1, json!([entry("work/service"), entry("work/other")])),
            // Not a record of this build's shape, so it says nothing.
            retired(2, json!("work/unread")),
        ];
        let state = fold(&events);
        assert_eq!(
            state.retired_branches,
            BTreeSet::from(["work/other".to_owned(), "work/service".to_owned()])
        );

        events.push(opened(3, "service", "s-abc", "work/service"));
        let state = fold(&events);
        assert_eq!(
            state.retired_branches,
            BTreeSet::from(["work/other".to_owned()]),
            "a branch cut again was still read as retired"
        );
        assert_eq!(state.bases["service"], "main");
    }

    /// A driver dying does not end the *work* its dispatch was doing: the branch
    /// holds whatever the worker committed and the session still knows where.
    ///
    /// Both halves of what the adoption owes are held here — the session is
    /// named, so a manager can find the branch, and the node is pinned to it, so
    /// the re-dispatch continues that branch rather than cutting a second one
    /// beside committed work nothing points at.
    #[test]
    fn an_adoption_names_the_dispatch_it_cleared_and_pins_its_node_to_that_branch() {
        let plan = plan_of_nodes(vec![agent("service", &[]), agent("audit", &[])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeDispatched,
                1,
                Some("service"),
                &[],
            ),
            opened(2, "service", "s-abc", "onevcs/s-abc"),
            // A second node dispatched with no session of its own: a direct
            // agent node has no repository, so there is no branch to name.
            pipeline(journal::PipelineKind::NodeDispatched, 3, Some("audit"), &[]),
            pipeline(
                journal::PipelineKind::DriverAdopted,
                4,
                None,
                &[("adoption", json!(1))],
            ),
        ];
        let state = fold(&events);

        let left = &state.abandoned["service"];
        assert_eq!(left.token(), &onevcs::SessionToken("s-abc".into()));
        assert_eq!(left.branch().as_str(), "onevcs/s-abc");
        assert!(
            !state.abandoned.contains_key("audit"),
            "a dispatch that opened no session was reported as work left somewhere"
        );
        assert_eq!(
            state
                .graph
                .get("service")
                .and_then(|node| node.branch.clone()),
            Some("onevcs/s-abc".to_string()),
            "the cleared node was not pinned to the branch its dispatch committed on"
        );
        // And it is offered to the fresh driver exactly as it always was.
        assert_eq!(state.statuses()["service"], NodeStatus::Ready);
        assert!(state.sessions.is_empty());
    }

    /// The session an *earlier* attempt worked in is not where the current one
    /// is.
    ///
    /// A node dispatched again after settling has a new dispatch and no session
    /// yet, and an adoption that read the old one would send a manager to a
    /// branch this attempt never touched — and pin the node to it.
    #[test]
    fn a_session_an_earlier_attempt_finished_with_is_not_where_the_next_one_is_working() {
        let plan = plan_of_nodes(vec![agent("service", &[])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeDispatched,
                1,
                Some("service"),
                &[],
            ),
            opened(2, "service", "s-first", "onevcs/s-first"),
            pipeline(
                journal::PipelineKind::NodeSettled,
                3,
                Some("service"),
                &[("status", json!("failed"))],
            ),
            pipeline(
                journal::PipelineKind::NodeDispatched,
                4,
                Some("service"),
                &[],
            ),
            pipeline(
                journal::PipelineKind::DriverAdopted,
                5,
                None,
                &[("adoption", json!(1))],
            ),
        ];
        let state = fold(&events);
        assert!(
            state.abandoned.is_empty(),
            "an adoption named a session the current dispatch never opened: {:?}",
            state.abandoned
        );
    }

    /// A record this fold cannot place, or cannot read a whole session out of,
    /// names nothing.
    ///
    /// Which node a session belongs to is stamped by the *enricher* rather than
    /// by the producer that opened it, so a record naming none is not a dispatch
    /// of this run's. And half a session is worse than none: a branch with no
    /// token leaves a manager unable to find the worktree, and a token with no
    /// branch is a pin this crate would have to invent. What makes a *value*
    /// usable is decided where it is read, in
    /// [`DispatchSession::read_from`](crate::vcs::DispatchSession::read_from).
    #[test]
    fn a_session_record_this_run_cannot_place_is_left_out_of_the_fold() {
        let plan = plan_of_nodes(vec![agent("service", &[])]);
        let mut unlabelled = opened(2, "service", "s-abc", "onevcs/s-abc");
        unlabelled.labels.node = None;
        let mut branchless = opened(3, "service", "s-abc", "");
        branchless.payload.remove("branch");
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeDispatched,
                1,
                Some("service"),
                &[],
            ),
            unlabelled,
            branchless,
            pipeline(
                journal::PipelineKind::DriverAdopted,
                4,
                None,
                &[("adoption", json!(1))],
            ),
        ]);
        assert!(state.abandoned.is_empty(), "{:?}", state.abandoned);
        assert!(
            state
                .graph
                .get("service")
                .and_then(|node| node.branch.clone())
                .is_none(),
            "a node was pinned to a branch no record named"
        );
    }

    /// The same proof ends a cancellation the previous driver was waiting on:
    /// the dispatch it asked to stop was a thread of that process.
    ///
    /// The park stands, because a park is the planner's own idle and only a
    /// requeue clears it. What ends is the wait — left standing, the run reports
    /// a stop nothing is converging on for as long as it exists.
    #[test]
    fn an_adoption_ends_a_cancellation_the_driver_before_it_was_waiting_on() {
        let plan = plan_of_nodes(vec![agent("sweep", &[])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("sweep"), &[]),
            pipeline(
                journal::PipelineKind::EditCommitted,
                2,
                None,
                &[(
                    "operations",
                    json!([Operation::NodeParked {
                        node: "sweep".into(),
                        by: crate::channel::Author::planner(),
                        reason: None
                    }]),
                )],
            ),
        ];
        assert!(
            fold(&events).recorded["sweep"].cancelling_since().is_some(),
            "the cancel left nothing for the adoption to end"
        );

        let mut adopted = events;
        adopted.push(pipeline(
            journal::PipelineKind::DriverAdopted,
            3,
            None,
            &[("adoption", json!(1))],
        ));
        let state = fold(&adopted);
        assert_eq!(
            state.recorded["sweep"],
            Recorded::At(NodeStatus::Parked),
            "the run is still waiting on a dispatch that went with its driver"
        );
    }

    /// A node that failed with work on a branch is pinned to it, so whatever
    /// runs it again continues that branch rather than cutting a fresh one
    /// beside committed work nothing points at.
    #[test]
    fn a_settlement_that_preserved_a_branch_pins_the_node_to_it() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeSettled,
                1,
                Some("build"),
                &[
                    ("status", json!("failed")),
                    ("branch", json!("onepipeline/build")),
                    ("completed_steps", json!(["implement"])),
                ],
            ),
        ]);
        let node = state.graph.get("build").expect("build");
        assert_eq!(node.branch.as_deref(), Some("onepipeline/build"));
        let resume = node.resume.as_ref().expect("the node resumes its branch");
        assert_eq!(resume.branch, "onepipeline/build");
        assert_eq!(resume.completed_steps, vec!["implement".to_string()]);
    }

    /// A node that finished has nothing to preserve: pinning one would make
    /// every later reader believe there is work on a branch nobody wrote.
    #[test]
    fn a_node_that_completed_is_not_pinned_to_a_branch_to_continue() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeSettled,
                1,
                Some("build"),
                &[
                    ("status", json!("done")),
                    ("branch", json!("onepipeline/build")),
                ],
            ),
        ]);
        assert_eq!(state.graph.get("build").expect("build").resume, None);
    }

    #[test]
    fn attestations_completions_surfaces_and_stops_are_all_folded() {
        let plan = plan_of_nodes(vec![Node {
            id: "approve".into(),
            kind: crate::plan::NodeKind::Human,
            task: Some("approve it".into()),
            ..Node::default()
        }]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::PlannerSurfaceQueued, 1, None, &[]),
            pipeline(journal::PipelineKind::PlannerSurfaced, 2, None, &[]),
            pipeline(
                journal::PipelineKind::HumanAttested,
                3,
                None,
                &[("ref", json!("approve"))],
            ),
            pipeline(
                journal::PipelineKind::CompletionRequested,
                4,
                None,
                &[("reason", json!("verified"))],
            ),
            pipeline(
                journal::PipelineKind::UpstreamModified,
                5,
                Some("consumer"),
                &[("dependency", json!("run:o#n"))],
            ),
            pipeline(journal::PipelineKind::RunStopped, 6, None, &[]),
        ];
        let state = fold(&events);
        assert_eq!(state.surfaces_queued, 1);
        assert_eq!(state.surfaces_read, 1);
        assert!(state.last_surface_at.is_some());
        assert!(state.attestations.contains("approve"));
        assert_eq!(state.recorded["approve"].status(), NodeStatus::Done);
        assert_eq!(state.completion_requests, vec!["verified".to_string()]);
        assert_eq!(state.cross_dag_watches["run:o#n"], 1);
        assert!(state.stop_recorded());
    }

    #[test]
    fn an_identity_declined_stop_leaves_worker_state_undetermined() {
        let state = fold(&[pipeline(
            journal::PipelineKind::RunStopped,
            0,
            None,
            &[("teardown", json!("identity-declined"))],
        )]);

        assert_eq!(state.stop, StopState::WorkersUndetermined);
        assert!(state.stop_recorded());
    }

    /// A stop is evidence about the driver it ended, and an adoption after it is
    /// a driver driving the run: the record stays on the journal, and the run no
    /// longer reads as stopped.
    #[test]
    fn an_adoption_clears_the_stop_recorded_before_it() {
        let stopped = pipeline(
            journal::PipelineKind::RunStopped,
            0,
            None,
            &[("teardown", json!("signalled"))],
        );
        assert_eq!(
            fold(std::slice::from_ref(&stopped)).stop,
            StopState::WorkersSignalled
        );

        let adopted = fold(&[
            stopped,
            pipeline(
                journal::PipelineKind::DriverAdopted,
                1,
                None,
                &[("adoption", json!(1))],
            ),
        ]);
        assert_eq!(adopted.stop, StopState::NotStopped);
        assert!(!adopted.stop_recorded());
    }

    /// A `driver-exited` changes nothing the run is: folded with and without
    /// one — after a settlement, a pause, and a reported error alike — the state
    /// is the same, down to when the run last wrote, so every view and verdict
    /// read off the fold reads the same. The record itself is kept whole among
    /// [`RunState::recalled`] and nowhere else, for the one view that quotes it.
    #[test]
    fn a_driver_exit_folds_to_the_state_the_run_had_without_it() {
        let plan = plan_of_nodes(vec![agent("build", &[]), agent("ship", &["build"])]);
        let before = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeReady, 1, Some("build"), &[]),
            pipeline(journal::PipelineKind::NodeDispatched, 2, Some("build"), &[]),
            pipeline(
                journal::PipelineKind::NodeSettled,
                3,
                Some("build"),
                &[
                    ("status", json!("done")),
                    ("outcome", json!("task-completed")),
                ],
            ),
        ];
        let unchanged = serde_json::to_value(fold(&before)).expect("a state serializes");
        for (seq, settlement, reason) in [
            (40, "complete", Value::Null),
            (50, "awaiting-planner", Value::Null),
            (60, "error", json!("the queue could not be read")),
        ] {
            let mut with = before.clone();
            with.push(pipeline(
                journal::PipelineKind::DriverExited,
                seq,
                None,
                &[
                    ("pid", json!(7)),
                    ("settlement", json!(settlement)),
                    ("reason", reason),
                    ("last_answered_command", Value::Null),
                ],
            ));
            let mut folded = fold(&with);
            assert_eq!(
                folded.recalled.pop().map(|kept| kept.seq),
                Some(seq),
                "the {settlement} driver-exited is not kept for the view that quotes it"
            );
            assert_eq!(
                serde_json::to_value(folded).expect("a state serializes"),
                unchanged,
                "a {settlement} driver-exited changed the fold"
            );
        }
    }

    #[test]
    fn a_relayed_sibling_envelope_is_evidence_of_work_and_nothing_more() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let mut relayed = pipeline(
            journal::PipelineKind::NodeSettled,
            1,
            Some("build"),
            &[("status", json!("done"))],
        );
        relayed.source = Source::Agentgraph;
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            relayed,
        ]);
        assert!(
            state.recorded.is_empty(),
            "a sibling's envelope decided this crate's graph state"
        );
        assert!(state.last_write_at.is_some());
        assert_eq!(
            state.activity["build"]
                .progress
                .expect("the relay counted")
                .events(),
            1
        );
    }

    /// A dispatch's last activity is an activity reference or words, and a
    /// checkpoint naming anything else — a copy, or a turn's instruction — is
    /// refused rather than read back as a reference it cannot be.
    #[test]
    fn a_referenced_doing_holds_an_activity_reference_and_nothing_else() {
        let reference = json!({
            "history_dir": "/state/oneharness/history",
            "history_project": "project",
            "history_session": "session",
            "history_id": "01a12345-6789-7000-8000-0123456789ab",
            "index": 0,
            "tool_call_id": "call-1",
        });
        let doing = Doing::Referenced(ActivityReference::new(
            serde_json::from_value(reference.clone()).expect("a reference"),
        ));
        let written = serde_json::to_value(&doing).expect("a doing serializes");
        assert_eq!(written, json!({"activity": reference}));
        assert_eq!(
            serde_json::from_value::<Doing>(written).expect("an activity reference reads"),
            doing
        );
        for other in [
            json!({"copy": {"text": {"message": "copied"}, "cut": false}}),
            json!({"instruction": {
                "history_dir": "/state/oneharness/history",
                "history_project": "project",
                "history_session": "session",
                "history_id": "01a12345-6789-7000-8000-0123456789ab",
            }}),
        ] {
            assert!(
                serde_json::from_value::<Doing>(other.clone()).is_err(),
                "a checkpoint read {other} as what a dispatch was doing"
            );
        }
    }

    /// Where a note to a node is carried: the turn its latest relayed record addresses.
    /// A dispatch that moves to another graph run or member moves it, and a record
    /// naming no address this crate can carry leaves the last one standing.
    #[test]
    fn a_node_s_last_turn_follows_its_relayed_records_and_stays_where_none_is_read() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let start = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let addressed = |seq: u64, run: &str, member: &str| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[],
            );
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind(TURN_ACTIVITY.into());
            event.labels.run_id = Some(run.into());
            event.labels.member = Some(member.into());
            event
        };
        let last_turn = |events: &[Envelope]| {
            fold(events)
                .last_turns
                .get("build")
                .map(|turn| (turn.run().to_owned(), turn.member().to_owned()))
        };
        let first = || ("graph-a".to_owned(), "worker".to_owned());

        assert_eq!(
            last_turn(&[start.clone(), addressed(1, "graph-a", "worker")]),
            Some(first())
        );
        assert_eq!(
            last_turn(&[
                start.clone(),
                addressed(1, "graph-a", "worker"),
                addressed(2, " graph-b ", "reviewer"),
                addressed(3, "graph-b", "reviewer"),
            ]),
            Some(("graph-b".to_owned(), "reviewer".to_owned())),
            "the turn did not move with the dispatch"
        );
        assert_eq!(
            last_turn(&[
                start,
                addressed(1, "graph-a", "worker"),
                addressed(2, "graph-b", "not a member"),
                addressed(3, "  ", "reviewer"),
            ]),
            Some(first()),
            "a record naming no address moved the turn"
        );
    }

    /// The readout an operator decides between cancel, retry, and wait on. A
    /// node in flight for half an hour reads identically to a wedged one
    /// without it, and a healthy node has been reported dead on exactly that.
    #[test]
    fn a_relayed_turn_activity_says_what_the_node_is_doing_now() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let activity = |seq: u64, name: &str, detail: &str| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[("name", json!(name)), ("detail", json!(detail))],
            );
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind(TURN_ACTIVITY.into());
            event
        };
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
            activity(2, "Bash", "cargo llvm-cov --workspace"),
            activity(3, "Read", "src/engine.rs"),
        ]);

        let seen = &state.activity["build"];
        assert_eq!(
            seen.doing.as_ref().and_then(Doing::said),
            Some("Read src/engine.rs")
        );
        assert_eq!(
            seen.progress.expect("the activities counted").events(),
            2,
            "the node-dispatched was counted as activity"
        );
        assert_eq!(
            Some(seen.progress.expect("the activities counted").last_at()),
            millis_of(&activity(3, "Read", "x").ts)
        );
    }

    /// A record at an envelope version this build does not read is **reported**,
    /// not folded.
    ///
    /// Only a newer build writes one, and what its kinds and payload mean is that
    /// build's to say — so folding it would be this build deciding a run's graph
    /// from a shape it has never read. `strict` is what a driver says out loud
    /// before it converges, and what an operator reads as "the graph you are
    /// looking at may be missing a committed edit".
    ///
    /// The record before it is folded, and the run's own evidence that something
    /// wrote to it is still taken from it: what is refused is the *meaning*, not
    /// the record.
    #[test]
    fn a_record_written_at_an_envelope_version_this_build_does_not_read_is_reported() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let ahead = |seq: u64| {
            let mut event = pipeline(
                journal::PipelineKind::EditCommitted,
                seq,
                None,
                &[(
                    "operations",
                    json!([{"kind": "node-dropped", "node": "build", "dependents": "drop"}]),
                )],
            );
            event.v = crate::event::ENVELOPE_VERSION + 1;
            event
        };

        let read = fold(&[started.clone(), ahead(1)]);
        assert!(
            !read.strict,
            "a record at an unread envelope version was folded without saying so"
        );
        assert!(
            read.graph.contains("build"),
            "a drop this build could not read was applied anyway"
        );
        assert!(
            read.last_write_at.is_some(),
            "the record stopped counting as evidence that something wrote to the run"
        );

        // The control: the same record at a version this build reads is folded.
        let mut known = ahead(1);
        known.v = crate::event::ENVELOPE_VERSION;
        let folded = fold(&[started, known]);
        assert!(folded.strict);
        assert!(
            !folded.graph.contains("build"),
            "the case above passes for a reason other than the version"
        );
    }

    /// Every version this build says it reads folds a record the same way.
    ///
    /// The read set is a promise a runs root depends on: a journal at version 1
    /// is the ordinary contents of one, and a build that quietly stopped folding
    /// it would report those runs as graphs they are not.
    #[test]
    fn every_envelope_version_this_build_reads_folds_a_record_the_same_way() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        for version in crate::event::ENVELOPE_VERSIONS_READ {
            let mut started = pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan.clone()))],
            );
            started.v = *version;
            let mut dropped = pipeline(
                journal::PipelineKind::EditCommitted,
                1,
                None,
                &[(
                    "operations",
                    json!([{"kind": "node-dropped", "node": "build", "dependents": "drop"}]),
                )],
            );
            dropped.v = *version;

            let state = fold(&[started, dropped]);
            assert!(
                state.strict,
                "version {version} read as one this build cannot"
            );
            assert!(
                !state.graph.contains("build"),
                "version {version} did not fold the edit it carries"
            );
        }
    }

    /// A publication step this build cannot render leaves the activity line
    /// exactly where it was, rather than putting a forged one on it.
    ///
    /// The activity line is line-oriented and a kind is a wire string a
    /// **producer** chose, so a kind carrying a newline would put a second line
    /// under a node — a record that appears to be about work nobody did. No
    /// producer in this stack writes one, which is why this is here rather than
    /// in a journey: a store holding one was left by something wearing a
    /// producer's clothes.
    #[test]
    fn a_publication_step_this_build_cannot_render_leaves_the_line_alone() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let step = |seq: u64, kind: &str| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[],
            );
            event.source = Source::Vcs;
            event.kind = crate::event::EventKind(kind.into());
            event
        };
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
            step(2, "push"),
            step(3, "merge-queued\nnode-settled"),
        ]);

        let seen = &state.activity["build"];
        assert_eq!(
            seen.doing.as_ref().and_then(Doing::said),
            Some("publication push"),
            "a kind carrying a newline reached the line a supervisor reads"
        );
        // It still counted as progress: what the record could not say is what the
        // node is *doing*, not that the dispatch recorded something.
        assert_eq!(
            seen.progress.expect("the steps counted").events(),
            2,
            "a step this build could not render stopped counting as progress"
        );
    }

    /// A session opening is the one `onevcs` record that is not a step, and its
    /// closing is not exempt: a publication that reached its end says so.
    #[test]
    fn a_session_opening_names_no_step_and_everything_after_it_does() {
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let step = |seq: u64, kind: crate::event::EventKind| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[],
            );
            event.source = Source::Vcs;
            event.kind = kind;
            event
        };
        // The sibling's own spelling, off the same derivation the fold reads it
        // through, so this cannot be a test asserting against its own literal.
        let opened = crate::vcs::session_opened_kind();
        let closed = crate::event::EventKind("session-closed".into());
        let after_opening = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan.clone()))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
            step(2, opened.clone()),
        ]);
        assert_eq!(
            after_opening.activity["build"].doing, None,
            "a dispatch that has only opened a session was reported doing something"
        );

        let after_closing = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(journal::PipelineKind::NodeDispatched, 1, Some("build"), &[]),
            step(2, opened),
            step(3, closed),
        ]);
        assert_eq!(
            after_closing.activity["build"]
                .doing
                .as_ref()
                .and_then(Doing::said),
            Some("publication session-closed"),
            "the last step of a publication was read as the bracket around it"
        );
    }

    /// An invocation is recorded only where the whole of it reads: the
    /// producing library's own kind, an envelope naming the node it belongs to,
    /// and that library's own declared payload.
    ///
    /// An identity assembled out of whatever fields happened to be present would
    /// name something as having served a turn on no better evidence than that it
    /// used the word — which is the invented attribution this whole record
    /// exists to replace.
    #[test]
    fn an_invocation_is_recorded_only_where_the_whole_record_reads() {
        let published = |member: Option<Value>, node: Option<&str>, payload: Value| {
            let mut event = pipeline(journal::PipelineKind::NodeDispatched, 1, node, &[]);
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind("oneharness-session".into());
            event.payload = match payload {
                Value::Object(fields) => fields,
                other => panic!("a payload is not an object: {other:?}"),
            };
            event.labels.member = member.and_then(|member| member.as_str().map(str::to_string));
            event
        };
        let whole = || {
            json!({
                "role": "judge", "turn": 2, "identity": "codex:alternate",
                "history_id": "record-1", "history_dir": "/store",
                "history_project": "project", "history_session": "record-1",
            })
        };

        // A member the producer stamped and one it did not: two different facts
        // about the record, kept apart exactly as an advance's are.
        let state = fold(&[
            published(Some(json!("worker")), Some("build"), whole()),
            published(None, Some("build"), whole()),
        ]);
        assert_eq!(
            state.served["build"]
                .iter()
                .map(|served| served.member.clone())
                .collect::<Vec<_>>(),
            vec![MemberLabel::Named("worker".into()), MemberLabel::Unstamped,]
        );
        let first = &state.served["build"][0].session;
        assert_eq!(first.role, oneagentgraph::event::Role::Judge);
        assert_eq!(first.turn, 2);
        assert_eq!(first.identity, "codex:alternate");

        // A kind this build has no reading of, an envelope belonging to no
        // node, and a payload the producing library's own type refuses.
        let mut wrong_kind = published(None, Some("build"), whole());
        wrong_kind.kind = crate::event::EventKind("oneharness-sessions".into());
        let mut wrong_source = published(None, Some("build"), whole());
        wrong_source.source = Source::Vcs;
        assert!(fold(&[
            wrong_kind,
            wrong_source,
            published(None, None, whole()),
            published(None, Some("build"), json!({"identity": "codex"})),
        ])
        .served
        .is_empty());
    }

    /// A tool the producer named nothing for leaves the last thing it *did*
    /// name standing: a blanked line reads as a dispatch that stopped working.
    #[test]
    fn an_activity_naming_no_tool_does_not_erase_the_one_before_it() {
        let mut nameless = pipeline(journal::PipelineKind::NodeDispatched, 3, Some("build"), &[]);
        nameless.source = Source::Agentgraph;
        nameless.kind = crate::event::EventKind(TURN_ACTIVITY.into());
        let mut named = nameless.clone();
        named.seq = 2;
        named.payload = payload(&[("name", json!("Bash")), ("detail", json!("just check"))]);

        let state = fold(&[named, nameless]);
        assert_eq!(
            state.activity["build"].doing.as_ref().and_then(Doing::said),
            Some("Bash just check")
        );
        assert_eq!(
            state.activity["build"]
                .progress
                .expect("the relays counted")
                .events(),
            2
        );
    }

    /// Activity is the node's whole record, not one attempt's: a dispatch that
    /// starts again does not erase what the node has already been seen doing.
    #[test]
    fn a_nodes_activity_accumulates_across_the_attempts_it_was_dispatched_for() {
        let activity = |seq: u64| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[],
            );
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind(TURN_ACTIVITY.into());
            event
        };
        let state = fold(&[
            activity(1),
            pipeline(journal::PipelineKind::NodeDispatched, 2, Some("build"), &[]),
            activity(3),
        ]);
        assert_eq!(
            state.activity["build"]
                .progress
                .expect("the relays counted")
                .events(),
            2
        );
    }

    /// A sealed node's file change adds its size and nothing else: no tool call, no
    /// message, no progress and no later last record.
    #[test]
    fn a_sealed_file_change_is_no_tool_call_message_or_progress() {
        let relayed = |seq: u64, kind: &str, chars: u64| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[
                    ("domain", json!("vault")),
                    ("kind", json!(kind)),
                    ("chars", json!(chars)),
                ],
            );
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind(TURN_ACTIVITY.into());
            event
        };
        let called = fold(&[relayed(1, "tool_call", 5)]);
        let changed = fold(&[
            relayed(1, "tool_call", 5),
            relayed(2, oneharness_core::domain::file_changes::KIND, 7),
        ]);
        let (called, changed) = (&called.activity["build"], &changed.activity["build"]);
        assert_eq!(
            changed.sealed,
            called.sealed.map(|sealed| SealedActivity {
                chars: 12,
                ..sealed
            })
        );
        assert_eq!(changed.progress, called.progress);
        assert_eq!(changed.last_heartbeat_at, None);
    }

    /// A heartbeat is evidence the dispatch is *there*, and evidence of nothing
    /// else. Counted as work it makes every live node look busy: the producer
    /// publishes one every few seconds whether or not anything happened.
    #[test]
    fn a_heartbeat_is_folded_as_liveness_rather_than_as_work() {
        let relayed = |seq: u64, kind: &str| {
            let mut event = pipeline(
                journal::PipelineKind::NodeDispatched,
                seq,
                Some("build"),
                &[("name", json!("Bash")), ("detail", json!("just check"))],
            );
            event.source = Source::Agentgraph;
            event.kind = crate::event::EventKind(kind.into());
            event
        };
        let beat = oneagentgraph::event::EventKind::MemberHeartbeat.as_str();
        let state = fold(&[
            relayed(1, TURN_ACTIVITY),
            relayed(2, beat),
            relayed(3, beat),
        ]);

        let seen = &state.activity["build"];
        let progress = seen.progress.expect("the activity counted");
        assert_eq!(progress.events(), 1, "a heartbeat was counted as work");
        assert_eq!(
            Some(progress.last_at()),
            millis_of(&relayed(1, TURN_ACTIVITY).ts),
            "a heartbeat advanced the age of the work"
        );
        assert_eq!(
            seen.last_heartbeat_at,
            millis_of(&relayed(3, beat).ts),
            "the dispatch's liveness was dropped rather than recorded"
        );
        // And it does not overwrite what the node was last seen doing: a turn
        // that is wedged is still wedged doing something.
        assert_eq!(
            seen.doing.as_ref().and_then(Doing::said),
            Some("Bash just check")
        );
    }

    /// A cancel of a *running* node leaves a dispatch behind it; a cancel of one
    /// that never started leaves nothing. Both record `parked`, so the wait is
    /// the only thing that tells them apart.
    #[test]
    fn only_a_cancel_that_left_a_dispatch_behind_records_a_cancellation_in_flight() {
        let plan = plan_of_nodes(vec![agent("sweep", &[]), agent("later", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let park = |seq: u64, node: &str| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                seq,
                None,
                &[(
                    "operations",
                    json!([Operation::NodeParked {
                        node: node.into(),
                        by: crate::channel::Author::planner(),
                        reason: None
                    }]),
                )],
            )
        };
        let dispatched = pipeline(journal::PipelineKind::NodeDispatched, 1, Some("sweep"), &[]);
        let state = fold(&[
            started.clone(),
            dispatched.clone(),
            park(2, "sweep"),
            park(3, "later"),
        ]);
        assert_eq!(
            state.recorded["sweep"],
            Recorded::Cancelling {
                since: millis_of(&park(2, "sweep").ts).expect("the park is stamped")
            },
            "a cancel that left a dispatch running recorded no wait"
        );
        assert_eq!(
            state.recorded["later"],
            Recorded::At(NodeStatus::Parked),
            "a cancel of a node that never started reported a dispatch to wait for"
        );

        // The settlement is what ends the wait: the dispatch has let go, so the
        // node's state and what is running for it agree again.
        let settled = pipeline(
            journal::PipelineKind::NodeSettled,
            4,
            Some("sweep"),
            &[("status", json!("cancelled"))],
        );
        let state = fold(&[started, dispatched, park(2, "sweep"), settled]);
        assert_eq!(
            state.recorded["sweep"],
            Recorded::At(NodeStatus::Cancelled),
            "the settlement left the node still waiting on the dispatch that settled it"
        );
    }

    /// A settlement ends the park it was made under, whichever path recorded
    /// it, and the one settlement a park itself produces does not.
    ///
    /// Every branch of [`settlement_ends_the_park`] is driven here through the
    /// real fold, and both records it clears are read back — the graph's flag,
    /// which `graph::derive` holds a node out of every dispatch by, and the park's
    /// own record, which a later `cancel` or `requeue` is judged against.
    #[test]
    fn a_settlement_ends_the_park_and_a_cancellation_keeps_it() {
        let plan = plan_of_nodes(vec![agent("sweep", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let park = pipeline(
            journal::PipelineKind::EditCommitted,
            1,
            None,
            &[(
                "operations",
                json!([Operation::NodeParked {
                    node: "sweep".into(),
                    by: crate::channel::Author::from("watcher"),
                    reason: Some("taking the deliverable over by hand".into())
                }]),
            )],
        );
        let settled_by_the_run = |status: &str| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                2,
                Some("sweep"),
                &[("status", json!(status))],
            )
        };
        let parked_after = |state: &RunState| {
            (
                state.graph.get("sweep").expect("sweep").parked,
                state.parks.contains_key("sweep"),
                state.recorded["sweep"].status(),
            )
        };

        // The run's own settlement of a dispatch, at each outcome a `settle`
        // can name: the park is over on both records.
        for outcome in ["done", "failed"] {
            let state = fold(&[started.clone(), park.clone(), settled_by_the_run(outcome)]);
            assert_eq!(
                parked_after(&state),
                (false, false, NodeStatus::parse(outcome).expect("a status")),
                "a node that settled {outcome} is still parked"
            );
        }
        // The settlement a cancel of a running node produces is the park's own
        // effect, and the node goes on reading parked: `requeue` is the way back.
        let state = fold(&[
            started.clone(),
            park.clone(),
            settled_by_the_run("cancelled"),
        ]);
        assert_eq!(
            parked_after(&state),
            (true, true, NodeStatus::Cancelled),
            "a cancellation ended the park that made it"
        );
        // And the run holding it is waiting on the manager, not complete: the
        // derived status is the park, and a park is not a settled outcome.
        let derived = crate::graph::derive(&state.graph, &state.settled(), &|_| None);
        assert_eq!(derived["sweep"], NodeStatus::Parked);
        assert_eq!(
            crate::graph::state_of(&derived),
            crate::graph::GraphState::Waiting,
            "a run holding a deliberately parked node reported itself complete"
        );
        // Whereas the same run whose node settled done is complete.
        let state = fold(&[started.clone(), park.clone(), settled_by_the_run("done")]);
        let derived = crate::graph::derive(&state.graph, &state.settled(), &|_| None);
        assert_eq!(
            crate::graph::state_of(&derived),
            crate::graph::GraphState::Complete
        );
        // And a human step held at `waiting` is not an outcome.
        let state = fold(&[started.clone(), park.clone(), settled_by_the_run("waiting")]);
        assert!(parked_after(&state).0, "a wait ended a park");

        // A manager's settlement from evidence, folded through the edit rather
        // than through the run's record: the same two records clear.
        let settled_from_evidence = pipeline(
            journal::PipelineKind::EditCommitted,
            2,
            None,
            &[(
                "operations",
                json!([Operation::SettledFromEvidence {
                    node: "sweep".into(),
                    outcome: crate::channel::SettleOutcome::Done,
                    evidence: "the comment is on the issue".into()
                }]),
            )],
        );
        let state = fold(&[started, park, settled_from_evidence]);
        assert_eq!(
            parked_after(&state),
            (false, false, NodeStatus::Done),
            "a node settled from evidence is still parked"
        );
        assert_eq!(
            crate::graph::derive(&state.graph, &state.settled(), &|_| None)["sweep"],
            NodeStatus::Done,
            "the derived status still reads the park ahead of the settlement"
        );
    }

    /// A restack folds the node running until its settlement, and a driver that
    /// adopts the run after the one running it died reads the node `done` again —
    /// what its restack started from — rather than dispatching its work afresh.
    #[test]
    fn a_restack_its_driver_died_in_leaves_the_node_done_for_the_adopter() {
        let settled = pipeline(
            journal::PipelineKind::NodeSettled,
            1,
            Some("b"),
            &[
                ("status", json!("done")),
                ("outcome", json!("change-review-draft")),
                ("branch", json!("me/b")),
                ("head", json!("1f2e3d")),
            ],
        );
        let started = pipeline(
            journal::PipelineKind::NodeRestackStarted,
            2,
            Some("b"),
            &[
                ("node", json!("b")),
                ("onto", json!([{"branch": "me/a", "head": "9f8e7d"}])),
                ("cause", json!("rework")),
            ],
        );
        let restacking = fold(&[settled.clone(), started.clone()]);
        assert_eq!(restacking.recorded["b"], Recorded::At(NodeStatus::Running));
        assert_eq!(restacking.restacking["b"].as_slice()[0].head, "9f8e7d");
        assert_eq!(restacking.branch_heads["me/b"], "1f2e3d");
        let adopted = pipeline(journal::PipelineKind::DriverAdopted, 3, None, &[]);
        let state = fold(&[settled, started, adopted]);
        assert_eq!(state.recorded["b"], Recorded::At(NodeStatus::Done));
        assert!(state.restacking.is_empty(), "{:?}", state.restacking);
    }

    /// A settlement's `base` and `stack` are folded per node, and the node's newer
    /// settlement naming a base and no stack drops the stack its older one named.
    #[test]
    fn a_settlement_s_base_and_stack_are_folded_and_a_later_unstacked_one_drops_the_stack() {
        let settled = |seq: u64, fields: &[(&str, Value)]| {
            pipeline(journal::PipelineKind::NodeSettled, seq, Some("e"), fields)
        };
        let stack = json!({
            "parents": [
                {"node": "a", "branch": "me/a", "head": "1f2e3d"},
                {"node": "c", "branch": "me/c", "head": "2a3b4c"},
            ],
            "stack_base": "me/stack-base/p/e",
        });
        let stacked = settled(
            1,
            &[
                ("status", json!("done")),
                ("outcome", json!("change-review-draft")),
                ("head", json!("9f8e7d")),
                ("base", json!("me/stack-base/p/e")),
                ("stack", stack.clone()),
            ],
        );
        let state = fold(std::slice::from_ref(&stacked));
        assert_eq!(state.bases["e"], "me/stack-base/p/e");
        assert_eq!(state.heads["e"], "9f8e7d");
        assert_eq!(
            serde_json::to_value(&state.stacks["e"]).expect("serializes"),
            stack,
            "the stack is folded as it was written"
        );
        // A retry placed on the root: its settlement names a base and no stack.
        let unstacked = settled(
            2,
            &[
                ("status", json!("done")),
                ("outcome", json!("change-review-draft")),
                ("base", json!("main")),
            ],
        );
        let state = fold(&[stacked, unstacked]);
        assert_eq!(state.bases["e"], "main");
        assert!(!state.stacks.contains_key("e"), "{:?}", state.stacks);
    }

    /// A stated landing is folded as the node's landing, on its own tier; the
    /// newest statement wins; one that is neither spelling is no statement; and a
    /// later settlement the run records itself supersedes it, taking the `landed`
    /// the statement wrote with it.
    #[test]
    fn a_stated_landing_is_the_nodes_landing_until_the_run_settles_it_again() {
        let stated = |seq: u64, landing: &str| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                seq,
                None,
                &[(
                    "operations",
                    json!([Operation::LandingFromEvidence {
                        node: "publish".into(),
                        landing: landing.into(),
                    }]),
                )],
            )
        };
        let settled = |seq: u64, fields: &[(&str, Value)]| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                seq,
                Some("publish"),
                fields,
            )
        };
        let url = "https://example.invalid/owner/engine/pull/12";

        let state = fold(&[stated(1, "3f9a1c2ab"), stated(2, url)]);
        assert_eq!(state.landings.get("publish"), Some(&Landing::Landed));
        assert_eq!(
            state.stated_landings.get("publish"),
            Some(&edits::StatedLanding::ChangeRequest(url.into())),
            "the newest statement is not the one that stands"
        );
        assert_eq!(
            state.stated_landings["publish"].tier(),
            "stated-change-request"
        );

        // The settle's own `node-settled` is the statement's, and moves nothing.
        let own = settled(
            3,
            &[
                ("status", json!("done")),
                ("outcome", json!(journal::SETTLED_FROM_EVIDENCE)),
            ],
        );
        let state = fold(&[stated(1, "3f9a1c2ab"), own]);
        assert_eq!(
            state.stated_landings.get("publish"),
            Some(&edits::StatedLanding::Commit("3f9a1c2ab".into()))
        );
        assert_eq!(state.landings.get("publish"), Some(&Landing::Landed));

        // A later settlement the run recorded itself supersedes it: with no landing
        // of its own it leaves none, and with one it leaves that one.
        let state = fold(&[
            stated(1, "3f9a1c2ab"),
            settled(3, &[("status", json!("failed"))]),
        ]);
        assert!(state.stated_landings.is_empty());
        assert_eq!(state.landings.get("publish"), None);
        let state = fold(&[
            stated(1, "3f9a1c2ab"),
            settled(
                3,
                &[("status", json!("done")), ("landing", json!("unlanded"))],
            ),
        ]);
        assert!(state.stated_landings.is_empty());
        assert_eq!(state.landings.get("publish"), Some(&Landing::Unlanded));

        // Neither spelling is no statement at all.
        for unusable in ["the-change-that-merged", "3f9a1c", "3f9a1c2 and more", ""] {
            let state = fold(&[stated(1, unusable)]);
            assert!(state.stated_landings.is_empty(), "{unusable:?} was folded");
            assert_eq!(state.landings.get("publish"), None, "{unusable:?} landed");
        }
    }

    /// The change request a node's work is known by: one an operator stated
    /// survives a later statement of a commit, stands ahead of the one the run's
    /// own settlement opened, and goes when the run settles the node again.
    #[test]
    fn a_stated_change_request_is_kept_past_a_later_stated_commit() {
        let stated = |seq: u64, landing: &str| {
            pipeline(
                journal::PipelineKind::EditCommitted,
                seq,
                None,
                &[(
                    "operations",
                    json!([Operation::LandingFromEvidence {
                        node: "publish".into(),
                        landing: landing.into(),
                    }]),
                )],
            )
        };
        let settled = |seq: u64, fields: &[(&str, Value)]| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                seq,
                Some("publish"),
                fields,
            )
        };
        let opened = "https://example.invalid/owner/engine/pull/11";
        let url = "https://example.invalid/owner/engine/pull/12";

        // Nothing stated and nothing opened: nothing known.
        assert_eq!(
            fold(&[stated(1, "3f9a1c2ab")]).known_change_url("publish"),
            None
        );

        // The run's own settlement opened one, and a stated commit keeps it known.
        let published = settled(
            1,
            &[("status", json!("done")), ("change_url", json!(opened))],
        );
        let state = fold(&[published.clone(), stated(2, "3f9a1c2ab")]);
        assert_eq!(
            state.stated_landings.get("publish"),
            Some(&edits::StatedLanding::Commit("3f9a1c2ab".into()))
        );
        assert_eq!(state.known_change_url("publish").as_deref(), Some(opened));

        // One an operator stated outlives a later stated commit, ahead of the opened one.
        let state = fold(&[published, stated(2, url), stated(3, "3f9a1c2ab")]);
        assert_eq!(
            state.stated_landings.get("publish"),
            Some(&edits::StatedLanding::Commit("3f9a1c2ab".into()))
        );
        assert_eq!(state.known_change_url("publish").as_deref(), Some(url));

        // A later settlement the run records itself supersedes the statement's URL too.
        let state = fold(&[stated(1, url), settled(3, &[("status", json!("failed"))])]);
        assert!(state.stated_change_urls.is_empty());
        assert_eq!(state.known_change_url("publish"), None);

        // A settlement's own value is held to the spelling a settle may state: one
        // that is no URL — a line a journal edit forged — is known as nothing.
        for unusable in [
            "3f9a1c2ab",
            "not a change request",
            "https://x.invalid/1\nforged",
        ] {
            let forged = settled(
                1,
                &[("status", json!("done")), ("change_url", json!(unusable))],
            );
            let state = fold(&[forged, stated(2, "0a1b2c3d4")]);
            assert_eq!(
                state.known_change_url("publish"),
                None,
                "{unusable:?} was known"
            );
        }

        // And a checkpoint is held to it too: a stated change request that is no
        // URL is refused where the cached fold is read, rather than asked about.
        let mut cached = serde_json::to_value(RunState::default()).expect("it serialises");
        for unusable in ["not a change request", "3f9a1c2ab"] {
            cached["stated_change_urls"] = json!({"publish": unusable});
            assert!(
                serde_json::from_value::<RunState>(cached.clone()).is_err(),
                "{unusable:?} was read as a stated change request"
            );
        }
        cached["stated_change_urls"] = json!({"publish": url});
        let read = serde_json::from_value::<RunState>(cached).expect("a URL is read");
        assert_eq!(read.known_change_url("publish").as_deref(), Some(url));
    }

    #[test]
    fn parking_and_requeueing_move_the_node_in_and_out_of_the_frontier() {
        let plan = plan_of_nodes(vec![agent("sweep", &[])]);
        let park = pipeline(
            journal::PipelineKind::EditCommitted,
            1,
            None,
            &[(
                "operations",
                json!([Operation::NodeParked {
                    node: "sweep".into(),
                    by: crate::channel::Author::planner(),
                    reason: None
                }]),
            )],
        );
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            park.clone(),
        ]);
        assert_eq!(state.recorded["sweep"].status(), NodeStatus::Parked);
        assert!(state.graph.get("sweep").expect("sweep").parked);

        let requeue = pipeline(
            journal::PipelineKind::EditCommitted,
            2,
            None,
            &[(
                "operations",
                json!([Operation::NodeRequeued {
                    node: "sweep".into(),
                    amend: None
                }]),
            )],
        );
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            park,
            requeue,
        ]);
        assert!(!state.recorded.contains_key("sweep"));
        assert!(!state.graph.get("sweep").expect("sweep").parked);
    }

    /// A reparent of a waiting approval takes its recorded wait off, so it
    /// re-derives from its new prerequisites: gated behind unfinished work, and
    /// skipped behind a failed one, exactly as a human node that never waited.
    #[test]
    fn a_reparented_approval_re_derives_its_wait_from_its_new_prerequisites() {
        let approval = Node {
            id: "approve".into(),
            kind: crate::plan::NodeKind::Human,
            task: Some("approve it".into()),
            deps: vec!["build".into()],
            ..Node::default()
        };
        let plan = plan_of_nodes(vec![
            agent("build", &[]),
            agent("docs", &[]),
            approval,
            agent("ship", &["approve"]),
        ]);
        let settled = |seq: u64, node: &str, status: &str| {
            pipeline(
                journal::PipelineKind::NodeSettled,
                seq,
                Some(node),
                &[("status", json!(status))],
            )
        };
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            settled(1, "build", "done"),
            settled(2, "approve", "waiting"),
            pipeline(
                journal::PipelineKind::EditCommitted,
                3,
                None,
                &[(
                    "operations",
                    json!([Operation::Reparent {
                        consumes: Default::default(),
                        node: "approve".into(),
                        from: vec!["build".into()],
                        to: vec!["build".into(), "docs".into()],
                    }]),
                )],
            ),
        ];
        let state = fold(&events);
        assert!(!state.recorded.contains_key("approve"));
        let statuses = state.statuses();
        assert_eq!(statuses["approve"], NodeStatus::Pending);
        assert_eq!(statuses["ship"], NodeStatus::Pending);
        assert!(!state.frontier().recorded.contains_key("approve"));

        let mut done = events.clone();
        done.push(settled(4, "docs", "done"));
        assert_eq!(fold(&done).statuses()["approve"], NodeStatus::Waiting);

        let mut failed = events;
        failed.push(settled(4, "docs", "failed"));
        let statuses = fold(&failed).statuses();
        assert_eq!(statuses["approve"], NodeStatus::Skipped);
        assert_eq!(statuses["ship"], NodeStatus::Skipped);
    }

    /// A park's own account of itself reaches the frontier a later `requeue` is
    /// judged against, and the requeue ends it.
    #[test]
    fn a_parks_author_and_reason_fold_onto_the_frontier_and_a_requeue_clears_them() {
        let disk = "a third very large build would fill the disk this host has 8G left on";
        let plan = plan_of_nodes(vec![agent("build", &[])]);
        let started = pipeline(
            journal::PipelineKind::RunStarted,
            0,
            None,
            &[("plan", json!(plan))],
        );
        let park = pipeline(
            journal::PipelineKind::EditCommitted,
            1,
            None,
            &[(
                "operations",
                json!([Operation::NodeParked {
                    node: "build".into(),
                    by: crate::channel::Author::from("watcher"),
                    reason: Some(disk.into())
                }]),
            )],
        );
        let state = fold(&[started.clone(), park.clone()]);
        assert_eq!(
            state.frontier().parks.get("build"),
            Some(&edits::Park::of(
                crate::channel::Author::from("watcher"),
                Some(disk)
            )),
            "the park's own account of itself did not reach the frontier"
        );

        // A record written before the park carried either field reads back as
        // the planner's, with no reason — and replays into the same graph.
        let old = pipeline(
            journal::PipelineKind::EditCommitted,
            1,
            None,
            &[(
                "operations",
                json!([{"kind": "node-parked", "node": "build"}]),
            )],
        );
        let before = fold(&[started.clone(), old]);
        assert_eq!(
            before.frontier().parks.get("build"),
            Some(&edits::Park::default())
        );
        assert_eq!(
            before.graph, state.graph,
            "a park written before those fields existed replays into another graph"
        );

        let requeue = pipeline(
            journal::PipelineKind::EditCommitted,
            2,
            None,
            &[(
                "operations",
                json!([Operation::NodeRequeued {
                    node: "build".into(),
                    amend: None
                }]),
            )],
        );
        let state = fold(&[started, park, requeue]);
        assert!(
            state.frontier().parks.is_empty(),
            "a requeued node is still held by the park it returned from"
        );
    }

    /// A node settled from evidence carries that word and that reason, and its
    /// dependents start on it.
    #[test]
    fn a_settlement_from_evidence_moves_the_record_and_releases_the_dependents() {
        let evidence = "the change merged at 3f9a1c2 while the dispatch was dying";
        let plan = plan_of_nodes(vec![agent("publish", &[]), agent("announce", &["publish"])]);
        let events = vec![
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeSettled,
                1,
                Some("publish"),
                &[
                    ("status", json!("failed")),
                    ("outcome", json!("task-failed")),
                ],
            ),
            pipeline(
                journal::PipelineKind::EditCommitted,
                2,
                None,
                &[(
                    "operations",
                    json!([Operation::SettledFromEvidence {
                        node: "publish".into(),
                        outcome: crate::channel::SettleOutcome::Done,
                        evidence: evidence.into()
                    }]),
                )],
            ),
        ];
        let state = fold(&events);
        assert_eq!(state.recorded["publish"].status(), NodeStatus::Done);
        assert_eq!(
            state.outcomes["publish"],
            journal::SETTLED_FROM_EVIDENCE,
            "the settlement reads as one a dispatch reported"
        );
        assert_eq!(
            state.statuses()["announce"],
            NodeStatus::Ready,
            "the dependent is still held by a settlement that has been corrected"
        );
        // And the node itself is untouched: its id, its lineage, and its
        // dependent's edge are all exactly what the plan stated.
        assert_eq!(
            state.graph.get("announce").map(|node| node.deps.clone()),
            Some(vec!["publish".to_string()])
        );
    }

    #[test]
    fn the_frontier_and_derived_statuses_come_off_the_same_fold() {
        let plan = plan_of_nodes(vec![agent("build", &[]), agent("ship", &["build"])]);
        let state = fold(&[
            pipeline(
                journal::PipelineKind::RunStarted,
                0,
                None,
                &[("plan", json!(plan))],
            ),
            pipeline(
                journal::PipelineKind::NodeSettled,
                1,
                Some("build"),
                &[("status", json!("done"))],
            ),
        ]);
        assert_eq!(state.frontier().recorded["build"], NodeStatus::Done);
        assert_eq!(state.statuses()["ship"], NodeStatus::Ready);
        let upstream = |_: &str| Some(NodeStatus::Done);
        assert_eq!(state.statuses_with(&upstream)["ship"], NodeStatus::Ready);
    }
}
