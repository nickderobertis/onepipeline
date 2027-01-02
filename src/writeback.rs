//! Best-effort projection of the journal-owned graph into its onetaskgraph project.
//!
//! The reconcile loop remains the only author of graph state: it hands immutable folded
//! snapshots to this worker, and the worker only projects them. Store reads never feed back
//! into scheduling, and a failed or slow write is reported and retried off the engine thread
//! — unless the store *refused* it, which no retry changes: that is reported once and
//! attempted again only when the run's graph does. See [`FailureClass`]. A rate limit that
//! names how long to wait is waited out in full, with no call of any kind before it passes.
//!
//! A store call that outlasts its deadline is a failure of its own: each consecutive overrun
//! of one call doubles that call's next deadline, to at most eight times its [`Deadline`], and
//! the fourth in a row is recorded as a refusal of kind `deadline-overrun`, raised with the
//! planner once and attempted again only when the run's graph changes. The driver's stderr
//! states every overrun, every other failing streak at each power of two, and how many
//! attempts failed before the one that lands. See [`Overruns`].
//!
//! # Ownership: the write-back owns exactly what the plan document declares
//!
//! One rule decides every field of a destination item, and it is the plan document: what a
//! plan declares, this worker owns and writes; what a plan does not model, it never sends. A
//! change to an item that already exists is one targeted update naming only the owned fields
//! whose projection differs from what the run last landed, so a field it does not name is
//! neither read nor rewritten; an item that does not exist yet is created by a copy, which
//! writes it whole and so starts it with nothing the plan does not declare. The consequences
//! are enumerated here rather than rediscovered per field, so the next field a destination
//! item grows is decided by the rule instead of by whichever neighbour it was copied from.
//!
//! * **A task's title, body, status, `delivers`, dependency edges and engine metadata are
//!   declared** — by the node the plan holds and the graph the run folded — so the projection
//!   writes them. That is the whole point of the projection. A node carrying no title is
//!   written under its **id**: a destination that requires one refuses an item with none.
//!   Untitled nodes are ordinary — see `graph::check_declared_version` for why an edited graph
//!   carries them.
//! * **A task's identity is its lineage root's, not the node's.** A `retry`'s replacement
//!   is projected onto the item the superseded node already holds, keyed by the lineage
//!   root and saying what the lineage head says. Entry 80 of `docs/contract-divergences.md`
//!   is the rule; [`Lineages`] computes it, [`task_document`] renders it, and `taskgraph`'s
//!   reader reads past the two lineage keys the way it reads past the settlement.
//! * **A project's title and description are not declared.** A plan's `name` is reserved
//!   project metadata, never the board's own heading, so neither is ever sent. The one copy
//!   the write-back makes — a creation — lands the project item beside what it creates, so the
//!   shadow project restates the destination's own, read for that attempt alone, and the copy
//!   finds nothing to write.
//! * **Labels, repositories and project membership are not modelled for an existing item** —
//!   a targeted update cannot name them — so a person's labels stand, and an item is never
//!   moved.
//! * **Metadata a plan does not name is not declared**, so the destination's own keys are never
//!   sent; only the reserved `onepipeline.*` keys this worker owns are set or removed, one key
//!   at a time for the project and all of one item's in one update.
//!
//! What the destination alone owns — its native id, URL and timestamps — is never written
//! by anybody. And because an update names only what moved since the run last landed it, a
//! person's edit to any field — an owned one included — stands until the run next changes
//! that same field.
//!
//! # The status a node is projected under is the settlement's own word
//!
//! A settled run is read as the record of what happened, so the word on the board is the
//! word the settlement used: `done` for a node that is done, `failed` for a task failure,
//! `provider-failed` for the provider death that is not the work's fault, `cancelled` for a
//! cancel, `parked` for a planner's own idle, and `skipped` for a node a failed dependency
//! made unsafe. See [`ProjectedStatus`] for why that is a *name* rather than one of
//! onetaskgraph's seven normalised categories.
//!
//! Beside it, the **change that closed the node**: the commit its change landed at, or the
//! change request a person reads it in. A status alone cannot say which of those happened,
//! and a reader closing work on the status would close it on a change that reached nobody.
//! Both are absent for a node with no change of its own, which is most of them.
//!
//! # A projection carries what changed since it landed
//!
//! Against a hosted destination every read and write spends the same allowance every other
//! reader of the token needs, so an attempt carries only the lineages whose projection differs
//! from what the run last put on the board, each as one targeted update of its item naming only
//! the fields that differ — never a copy of an item that exists, and never the whole project.
//! What landed is the run's **landed baseline** ([`LandedBaseline`], `writeback-landed.json`
//! beside the record): seeded from the launch's own read before the first projection, advanced
//! per item as each write lands, and read by every later driver, an adopting one included. It
//! also says where each lineage's item is, so no attempt reads the project or its page of tasks;
//! a lineage it does not hold — a run an older build started — is read once by its own id. An
//! engine-owned project key whose value moved is written by itself. After a failure the next
//! attempt carries what has still not landed and nothing more. Every attempt is appended to the
//! run's projection record; see [`ProjectionRecord`].
//!
//! # One store for the worker's lifetime
//!
//! Every read and write goes through the linked [`Engine`]. The worker retains its sources
//! across attempts and ends each command through the engine's plugin-agnostic boundary, so
//! command snapshots are cleared while resolution caches survive. Cancelled calls and
//! unreadable configuration discard the store before the next attempt; valid configuration
//! changes rebuild it before writing.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use onetaskgraph_core::config::{Layer, Origin as SettingOrigin, Setting, SettingPath};
use onetaskgraph_core::{
    classify, ConfigError, CopyAction, CopyItems, CopyReport, CopyRequest, CopyScope, Delivered,
    DeliveryOutcome, Engine, EngineError, Failure, GlobalId, Qualified, QueryResponse,
    SourceFailure, SourceState, StatusPolicy,
};
use onetaskgraph_plugin_api::{
    DependencyEdge, DependencyEndpoint, DependencyKind, ItemKind, MetadataKey, NativeId, Project,
    SourceError, SourceName, Status, StatusCategory, Task, TaskRef, TaskUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::cli::{
    WRITEBACK_CLASSIFIED_COMMANDS, WRITEBACK_COMMAND_FLOOR_SECONDS, WRITEBACK_LANDED_FILE,
    WRITEBACK_LANDED_SCHEMA_VERSION, WRITEBACK_MEMBER_READ, WRITEBACK_PROJECTIONS_FILE,
    WRITEBACK_PROJECTIONS_SCHEMA_VERSION, WRITEBACK_REFUSED_CLASS, WRITEBACK_TARGETED_WRITES,
    WRITEBACK_WAIT_FILE, WRITEBACK_WAIT_SCHEMA_VERSION,
};
use crate::graph::{Landing, NodeStatus};
use crate::ledger::{LaunchRecord, RunPaths};
use crate::plan::Node;
use crate::projection::RunState;
use crate::taskgraph::{
    QualifiedId, Store, CHANGE_URL_KEY, DRIVER_KEY, LANDING_COMMIT_KEY, LANDING_EVIDENCE_KEY,
    LANDING_KEY, NODE_KEY, SUPERSEDES_KEY,
};

const SHADOW_SOURCE: &str = "onepipeline-writeback";
/// The reserved key naming the plan node a destination item is the shadow of: the
/// **lineage root's** id, which is what the store's `task list` is read back by.
const ID_KEY: &str = "onepipeline.id";
// The two lineage keys, [`NODE_KEY`] and [`SUPERSEDES_KEY`], live beside the settlement
// key in `taskgraph`, because the plan reader has to skip them exactly as it skips that
// one; [`tests::every_word_and_key_this_projection_writes_is_named_by_the_divergence`]
// holds them to entry 80 of `docs/contract-divergences.md`.
// The landing keys — whether the change a node published reached its base, the commit it
// reached it at, where a person reads the change, and the evidence tier a stated landing rests
// on (see [`StatedLanding::tier`](crate::edits::StatedLanding::tier)) — live beside the
// settlement key in `taskgraph` too, for the same reason the lineage keys do: the plan reader
// skips them. Each is held against the document that records them by
// [`tests::every_word_and_key_this_projection_writes_is_named_by_the_divergence`]:
// `docs/contract.md` fixes a narrower vocabulary than this projection writes, so what they and
// the words below are reconciled against is `docs/contract-divergences.md`.
/// The shadow task's own top-level field carrying the tickets a node delivers, held against
/// the same document as the words and keys above.
const DELIVERS_FIELD: &str = "delivers";
// Cross-platform runners have measured real store calls taking longer than ten seconds
// under suite-wide contention. This remains a backstop for an unreachable store, not a
// latency target: projection stays off the reconcile loop while the call runs. It is the
// whole deadline for the reads, and the floor under the copy's — see [`Deadline`].
// The shipped floor, which the unit tests hold the arithmetic to; the binary applies
// [`command_floor`].
#[cfg(test)]
const COMMAND_FLOOR: Duration = Duration::from_secs(WRITEBACK_COMMAND_FLOOR_SECONDS);
/// [`WRITEBACK_COMMAND_FLOOR_SECONDS`] as this process applies it: at the debug build's time scale, in whole
/// seconds, because a refusal states it as arithmetic. Shipped, exactly the constant.
fn command_floor() -> Duration {
    Duration::from_secs(crate::timescale::scaled_secs(
        WRITEBACK_COMMAND_FLOOR_SECONDS,
    ))
}
// The retry schedule, chosen from the refusal that produces it in practice: a hosted
// destination's rate limiter, which every further attempt extends. It starts where a fixed
// quarter-second schedule did, so a projection that fails once still lands unnoticeably
// fast, and quadruples so that five attempts reach the ceiling inside twenty seconds rather
// than spending a limiter's whole minutes-long window asking several times a minute. The
// ceiling is what GitHub's secondary limit — reported by no endpoint a caller can poll —
// documents as the wait to take: at least one minute. It is a ceiling and not a give-up,
// because a board nobody projects to stays wrong for the rest of the run. A call that keeps
// outlasting its deadline is the exception: it is retried on this schedule under a doubled
// deadline, and its fourth overrun in a row stops the timer — see [`Overruns`].
const FIRST_RETRY_AFTER: Duration = Duration::from_millis(250);
const RETRY_GROWTH: u32 = 4;
const RETRY_CEILING: Duration = Duration::from_secs(60);
// Closeout never inherits the duration of a store call. A slow store may keep working in
// the worker, but it still cannot turn a completed graph into run settlement.
const CLOSEOUT_WAIT: Duration = Duration::from_millis(2_250);
// How long a settled run's close-out waits for the closures of its landings still owed: past
// the projection's window because a GitHub board spaces its writes (`onetaskgraph`'s
// `MIN_MUTATION_INTERVAL_MS`, 750 ms), and two of them close each issue, so ten issues are
// fifteen seconds of pacing alone; bounded because a board that never answers holds the run's
// settlement no longer than this.
const CLOSURES_CLOSEOUT_WAIT: Duration = Duration::from_secs(30);
// The store calls an attempt makes, by the name each one's refusals carry. Each one's failure
// is classified by its own type.
const PROJECT_SHOW: &str = WRITEBACK_CLASSIFIED_COMMANDS[0];
const PROJECT_COPY: &str = WRITEBACK_CLASSIFIED_COMMANDS[2];
const TASK_UPDATE: &str = WRITEBACK_TARGETED_WRITES[0];
const PROJECT_METADATA_SET: &str = WRITEBACK_TARGETED_WRITES[1];
// What a projection reads an item the landed baseline does not hold with, by its own id.
const TASK_SHOW: &str = WRITEBACK_MEMBER_READ;
// What building an attempt's store is called where it outlasts the floor.
const STORE_OPEN: &str = "store-open";

/// How long one store call may run, and the account a refusal gives of the figure.
///
/// A call that outlasts it is **cancelled**: the future is dropped where it waits, and the
/// engine that was driving it — a hosted plugin's child process with it — is dropped before
/// the attempt is recorded, so nothing the cancelled call started lands after the record says
/// it was refused.
///
/// The reads and a project key's write are the same size whatever the plan, so
/// [`command_floor`] alone bounds them. A copy writes one item per lineage it creates, so its
/// deadline is the floor **plus** the launch's per-item budget multiplied by those items; a
/// targeted update writes one item, so its deadline is the floor plus one item's budget. Added
/// rather than the larger of the two, because every write also spends the fixed round trips a
/// read does: a seven-item copy onto the `plans` board measured 71 to 72 seconds against the 70
/// the larger of the two allowed it (#521). The account is derived from the figure rather than
/// stored beside it. A driven worker gives a call that overran its last attempts a multiple of
/// it — 2, 4, then at most 8 — which [`Overruns`] keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deadline {
    /// The fixed floor, which is the whole deadline for a read.
    Floor,
    /// A write's: `floor + per_item × items`, with the budget in seconds — the items a copy
    /// creates, or the one item a targeted update writes.
    Write { per_item: NonZeroU64, items: usize },
}

impl Deadline {
    /// The budget multiplied through, in seconds, before the floor is added.
    ///
    /// Exact for every product that fits in a `u64` of seconds, and `u64::MAX` seconds for
    /// one that does not — saturating rather than wrapping, because a product that wrapped
    /// to nothing would leave the floor alone governing exactly the plan the budget exists
    /// to accommodate.
    fn product(per_item: NonZeroU64, items: usize) -> Duration {
        // llmlint: ignore[changed_behavior_has_e2e] a product past `u64::MAX` seconds is
        // more items than any store holds and more seconds than any host runs, so no
        // journey can reach the saturated arm; the unit test holds the exact product on
        // both sides of that line, and the e2e journeys drive the deadline it produces.
        let items = u64::try_from(items).unwrap_or(u64::MAX);
        Duration::from_secs(per_item.get().saturating_mul(items))
    }

    /// How long the command is allowed.
    fn within(self) -> Duration {
        match self {
            Self::Floor => command_floor(),
            Self::Write { per_item, items } => {
                command_floor().saturating_add(Self::product(per_item, items))
            }
        }
    }

    /// How long the command is allowed, stretched `factor` times over by the overruns before
    /// it: see [`Overruns`].
    fn stretched(self, factor: Stretched) -> Duration {
        self.within().saturating_mul(factor.times())
    }

    /// The one line a call that outlasted this, `factor` times over, is refused with: the
    /// deadline's own account where nothing stretched it, and the multiple of that account
    /// where earlier overruns did.
    fn refused_at(self, name: &str, factor: Stretched) -> String {
        if factor == Stretched::Once {
            return self.refusal(name);
        }
        let account = self.refusal(name);
        let account = account
            .strip_prefix(&format!("{name} exceeded "))
            .unwrap_or(&account);
        format!(
            "{name} exceeded {} seconds, {} × its {account}",
            self.stretched(factor).as_secs(),
            factor.times()
        )
    }

    /// The one line a call that outlasted this is refused with.
    fn refusal(self, name: &str) -> String {
        let seconds = self.within().as_secs();
        match self {
            Self::Floor => format!("{name} exceeded {seconds} seconds"),
            Self::Write { per_item, items } => format!(
                "{name} exceeded {seconds} seconds (the {} second floor + {items} {} × {} {} \
                 per item)",
                command_floor().as_secs(),
                if items == 1 { "item" } else { "items" },
                per_item,
                if per_item.get() == 1 {
                    "second"
                } else {
                    "seconds"
                }
            ),
        }
    }
}

/// The refusal for a per-item budget of zero, wherever one is named.
///
/// One sentence for the flag, the variable and the config key, each naming the spelling
/// that carried it: zero is no budget at all, and leaves the floor as the whole deadline.
pub(crate) fn refused_zero_budget(spelling: &str) -> String {
    format!(
        "{spelling} names a write-back budget of zero seconds per item, which is no budget \
         at all — give it a positive whole number of seconds, or leave it out to take \
         {} seconds per item",
        crate::cli::default_writeback_item_budget()
    )
}

#[derive(Clone, PartialEq)]
struct Snapshot {
    previous: Option<crate::payload::DriverClaim>,
    project: QualifiedId,
    dir: PathBuf,
    nodes: BTreeMap<String, Node>,
    statuses: BTreeMap<String, NodeStatus>,
    // llmlint: ignore-block[invalid_states_unrepresentable] the string-keyed maps below are
    // copies of `RunState`'s own fields, each of which records there why its value is the
    // plain string every identifier in this crate is: an outcome is the *harness's* open
    // vocabulary and a set declared here would refuse a classification that layer added, a
    // landing commit is checked where it enters by `vcs::landing_commit_of`, and a change
    // URL is the sibling's own and never minted here. Narrowing a copy of a field the crate
    // holds unnarrowed would put a type on this side of a boundary the other side does not
    // have.
    /// The named outcome each settled node carries, which is what tells a
    /// provider death from a task the agent failed. Both settle `failed`.
    outcomes: BTreeMap<String, String>,
    /// Whether each published node's change reached its base branch.
    landings: BTreeMap<String, Landing>,
    /// The commit each landed change reached its base at.
    landing_commits: BTreeMap<String, String>,
    /// Where a person reads the change a node published.
    change_urls: BTreeMap<String, String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Where an operator settling a node from evidence stated its work landed.
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every neighbouring map of this struct keys by — `landings`, `branches`, `change_urls` — and it was validated where the graph took the node; a node-id newtype on this one field would disagree with each of them and convert at every read, which `src/AGENTS.md` names as drift. The value is the typed half: `StatedLanding` holds only a spelling its own parser accepted.
    stated_landings: BTreeMap<String, crate::edits::StatedLanding>,
    settlements: BTreeMap<String, Value>,
    // llmlint: ignore[invalid_states_unrepresentable] both sides are node ids, the plain
    // `String` every map here keys by, copied from `RunState::superseded`, which records the
    // same reason and where each side was validated.
    /// The replacement each superseded node was retried under — what a lineage is read off,
    /// and nothing else: never a title, never an id's suffix.
    superseded: BTreeMap<String, String>,
    /// What each rework's replacement answers, keyed by the replacement: the record
    /// `onepipeline.rework` carries on its item.
    reworks: BTreeMap<String, ReworkProjected>,
    /// Existing store provenance of continued reworks, preserved until a live rework
    /// supersedes them. A missing baseline refuses projection rather than erasing it.
    // llmlint: ignore[invalid_states_unrepresentable] src/AGENTS.md’s interface policy and Snapshot’s adjacent stated_landings/superseded/dispatches suppressions keep graph node keys in the existing String form. These keys are graph-validated ids copied from RunState, and this snapshot joins them to its existing String-keyed graph and lineage maps.
    continued_metadata: Result<BTreeMap<String, BTreeMap<String, Value>>, String>,
    project_metadata: BTreeMap<String, Value>,
    /// Whether a node the run has not started is written as claimed or released.
    claim: Claim,
    /// What a node that stopped for review is written as.
    review: Review,
    /// Each node whose dispatch has a session open and has not settled, with the
    /// `onepipeline.dispatch` its item carries: the branch, the base and when it opened.
    // llmlint: ignore[invalid_states_unrepresentable] a node id is the plain `String` every neighbouring map of this struct keys by — `settlements`, `stated_landings`, `superseded` — taken from `RunState::sessions_in_flight`, whose nodes the graph validated; the value is the typed half, the `StoredDispatch` boundary type a launch reads back.
    dispatches: BTreeMap<String, crate::continuation::StoredDispatch>,
    /// What this projection does with the project's `onepipeline.driver` claim.
    driver: DriverWrite,
    /// The run's term scope: the private repositories its plan names, which every
    /// public boundary check a write of this snapshot asks derives its terms from.
    // llmlint: ignore[invalid_states_unrepresentable] the shape the store takes a scope in —
    // `Engine::with_term_scope(Option<Vec<String>>)` — of identities `onevcs` checks where it
    // derives terms from them; `boundary::Identity` says why no newtype here could hold more.
    term_scope: Vec<String>,
    /// Each node's values the launch resolved from what its plan authored, by the JSON
    /// pointer into the node's plan form: the authored spelling is what its task is written
    /// with wherever the node still holds the resolved one.
    authored: crate::ledger::Authored,
    /// Each node's dependencies as its last `done` settlement before this run consumed them,
    /// as the launch read them: what its task keeps under `onepipeline.inputs` until the node
    /// settles in this run.
    // llmlint: ignore[invalid_states_unrepresentable] the plan's node ids, as every map of this snapshot keys by, copied from `LaunchRecord::inputs`.
    inputs: BTreeMap<String, crate::payload::Inputs>,
    /// The digest of each lineage head's body a live edit wrote, in this run or an earlier
    /// one: what its item carries under `onepipeline.body_digest`.
    // llmlint: ignore[invalid_states_unrepresentable] the graph's node ids, as every map of this snapshot keys by; the value is the typed half.
    engine_bodies: BTreeMap<String, onetaskgraph_core::Sha256Digest>,
}

/// What one projection does with the project's driver claim.
///
/// Not a project key like the plan's own: those are written only where they moved from a
/// value the store held, and this one is written where the store holds none, and released
/// only after the store is asked whether it still names this run.
#[derive(Clone, Debug, PartialEq)]
enum DriverWrite {
    /// Write this claim wherever what landed is not it: a driver's every projection.
    Hold(crate::payload::DriverClaim),
    /// The run is letting go: where what landed is this run's claim, read the store's, and
    /// write it `null` if it still names `run` on `host` — or, where it names another run,
    /// write **nothing** at all, because that run drives the project now.
    // llmlint: ignore[invalid_states_unrepresentable] the run is `RunPaths::run`'s `String` and the host `sys::hostname`'s or a launch record's, compared only against a claim's own strings; `src/error.rs` records why this crate carries no `RunId` newtype the contract does not name.
    Release { run: String, host: String },
    /// Touch no claim: a driver that has none to write.
    Leave,
}

/// What a node the run has not started says about the work it names.
///
/// While a driver drives the run, the run has claimed its whole plan, and an unstarted node
/// is written `queued`, which the store counts as a claim on every ticket it delivers. At
/// closeout — settled or stopped — a node that never started is written `todo`, which the
/// store counts as a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Claim {
    Held,
    Released,
}

impl Snapshot {
    /// The lineages this snapshot projects, one shadow task apiece.
    fn lineages(&self) -> Lineages {
        Lineages::of(self)
    }

    /// The word one node's state is written under in this snapshot.
    fn word_of(&self, node: &str) -> ProjectedStatus {
        projected(
            self.statuses
                .get(node)
                .copied()
                .unwrap_or(NodeStatus::Cancelled),
            self.outcomes.get(node).map(String::as_str),
            self.landings.get(node).copied(),
            self.claim,
            self.review,
        )
    }

    /// Whether some node's word turns on the board having a review column, so the store has to
    /// be asked before this snapshot's renderings can be trusted.
    fn asks_for_the_review_column(&self) -> bool {
        self.statuses.iter().any(|(node, status)| {
            *status == NodeStatus::Done
                && match review_stop(
                    self.outcomes.get(node).map(String::as_str),
                    self.landings.get(node).copied(),
                ) {
                    None => false,
                    Some(ReviewStop::Open) => true,
                    Some(ReviewStop::AuthorDraft) => {
                        self.review.author_draft == crate::filter::AuthorDraft::InReview
                    }
                }
        })
    }

    /// This snapshot as a board whose review column is known to be `column`.
    fn with_review_column(&self, column: ReviewColumn) -> Self {
        Self {
            review: Review {
                column,
                ..self.review
            },
            ..self.clone()
        }
    }
}

/// A node and every retry replacement of it, in order — read off the snapshot's
/// `superseded` map and nothing else.
///
/// Its **root** is the id the plan authored or an `add` stated; its **head** is the one node
/// in it nothing superseded. One shadow task is written per lineage, under the root's file
/// and member id, saying what the head says. Superseded nodes are projected as no shadow task
/// of their own, which is what stops a retry minting a new destination item beside a closed
/// one. Entry 80 of `docs/contract-divergences.md` states the rule.
struct Lineages {
    // llmlint: ignore-block[invalid_states_unrepresentable] node ids, the plain `String` the
    // snapshot's own maps key by, for the reason `Snapshot::superseded` records.
    /// Every node's root, itself for a node nothing superseded and nothing replaced.
    roots: BTreeMap<String, String>,
    /// Each root's chain, root first and head last.
    chains: BTreeMap<String, Vec<String>>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

impl Lineages {
    fn of(snapshot: &Snapshot) -> Self {
        let replacements: BTreeSet<&String> = snapshot.superseded.values().collect();
        let mut lineages = Self {
            roots: BTreeMap::new(),
            chains: BTreeMap::new(),
        };
        // Every node that is nobody's replacement roots a lineage, and every node the walk
        // from a root does not reach — a replacement whose predecessor the snapshot no longer
        // holds — roots one of its own, so no node the snapshot holds is left unprojected.
        let rooted: Vec<&String> = snapshot
            .nodes
            .keys()
            .filter(|id| !replacements.contains(id))
            .collect();
        for root in rooted {
            lineages.walk(snapshot, root);
        }
        let unreached: Vec<String> = snapshot
            .nodes
            .keys()
            .filter(|id| !lineages.roots.contains_key(*id))
            .cloned()
            .collect();
        for root in &unreached {
            if !lineages.roots.contains_key(root) {
                lineages.walk(snapshot, root);
            }
        }
        lineages
    }

    /// Walk the supersessions forward from `root`, stopping at a node the snapshot does not
    /// hold or one already placed — the reconciler refuses a replacement id already taken, so
    /// the second is defence rather than a case.
    fn walk(&mut self, snapshot: &Snapshot, root: &str) {
        let mut chain = vec![root.to_owned()];
        let mut at = root;
        while let Some(next) = snapshot.superseded.get(at) {
            if !snapshot.nodes.contains_key(next)
                || self.roots.contains_key(next)
                || chain.contains(next)
            {
                break;
            }
            chain.push(next.clone());
            at = next;
        }
        for id in &chain {
            self.roots.insert(id.clone(), root.to_owned());
        }
        self.chains.insert(root.to_owned(), chain);
    }

    /// The root of the lineage `id` belongs to, or `id` itself where the snapshot never held
    /// it — an item of the destination this run did not write.
    fn root_of<'a>(&'a self, id: &'a str) -> &'a str {
        self.roots.get(id).map_or(id, String::as_str)
    }

    /// Each root's chain, root first and head last.
    fn chain(&self, root: &str) -> Option<&[String]> {
        self.chains.get(root).map(Vec::as_slice)
    }

    /// Every root, in order.
    fn roots(&self) -> impl Iterator<Item = &String> {
        self.chains.keys()
    }

    fn len(&self) -> usize {
        self.chains.len()
    }
}

/// One projection that failed, as the planner is told about it.
///
/// Carried out of the worker rather than raised there: the worker runs on a
/// thread of its own and the journal has one writer, so what it produces is this
/// record and the reconcile loop raises the surface.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Unprojected {
    pub work: UnprojectedWork,
    /// The onetaskgraph project the projection could not reach.
    pub project: QualifiedId,
    /// The items it was carrying, by the plan node id each is the shadow of — a lineage's
    /// root, where the node was retried.
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id is the plain string
    // every identifier in this crate is, for the reason `NodeResult::superseded_by` records:
    // these are the ids of the plan this run is executing, read straight off the snapshot
    // the worker was projecting, and the only thing done with them is naming them on a
    // surface.
    pub items: Vec<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// What the sibling, or this worker, said went wrong.
    pub reason: String,
    /// What the store classed the failure as, where it wrote a class this worker reads.
    pub classified: Option<Classified>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnprojectedWork {
    Projection,
    StatusRepair,
}

/// Whether asking the store again, unchanged, could change its answer — the store's own
/// word, and the one thing this worker branches on.
///
/// `refused` is a failure no retry can change: a projection the store refused never reaches
/// the board however often it is asked, and each attempt against a hosted destination spends
/// its allowance for nothing. `transient` is everything a wait can change, a rate limit
/// included. The mapping from a failure to its class is the store's —
/// [`onetaskgraph_core::classify`] — and is never restated here, and no message is ever read
/// to decide. This is the record's own vocabulary, which [`ProjectionRecord`] writes and a
/// reader of it names, so it is converted from the store's by an exhaustive match: a class
/// the store adds is a compile error here rather than a line this build writes and cannot
/// read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FailureClass {
    /// A failure no retry can change.
    Refused,
    /// A failure a wait can change.
    Transient,
}

impl FailureClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::Refused => WRITEBACK_REFUSED_CLASS,
            Self::Transient => "transient",
        }
    }
}

impl From<onetaskgraph_core::FailureClass> for FailureClass {
    fn from(class: onetaskgraph_core::FailureClass) -> Self {
        match class {
            onetaskgraph_core::FailureClass::Refused => Self::Refused,
            onetaskgraph_core::FailureClass::Transient => Self::Transient,
        }
    }
}

/// What the store said about one failed attempt: its class, and the kind of failure it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Classified {
    pub class: FailureClass,
    // llmlint: ignore[invalid_states_unrepresentable] the store's `kind` is open by its own
    // contract — a source error's kind is its own wire tag, and a plugin a release newer than
    // this build speaks kinds this one has never seen — and it is only ever named to a reader.
    // `class` is the closed half this worker acts on.
    pub kind: String,
}

impl Classified {
    /// The class and kind, as the line and the surface each name them.
    pub(crate) fn said(&self) -> String {
        format!("class: {}, kind: {}", self.class.as_str(), self.kind)
    }

    fn refused(&self) -> bool {
        self.class == FailureClass::Refused
    }

    /// An engine error, classed by the source error it wraps — or, where it wraps none, as
    /// the failure the engine decided on its own, which no retry changes. A create another
    /// attempt holds is the one decided failure a later retry does change: the store's own next
    /// step is to copy again once that attempt's lease has run out, which [`engine_wait`] waits
    /// for.
    fn of_engine(error: &EngineError) -> Self {
        let (kind, cause) = cause_of(error);
        // llmlint: ignore[changed_behavior_has_e2e] the held-under-a-lease case is driven end to end by `writeback_budget::a_creating_copy_held_past_a_tiny_budget_is_cancelled_and_the_next_attempt_creates_it`; the linked and released holders need a second copy of the same shadow running at once, which the run's `writeback-landing.lock` rules out for every process that projects a run, so no journey can reach them and `writeback::tests::a_create_held_under_a_lease_waits_for_the_lease_to_end` holds their class.
        let class = if matches!(error, EngineError::CreateInProgress { .. }) {
            FailureClass::Transient
        } else {
            classify(cause).into()
        };
        Self { class, kind }
    }

    /// A configuration the store will not run on, which no retry changes.
    fn of_config(error: &ConfigError) -> Self {
        Self {
            class: classify(None).into(),
            kind: match error {
                ConfigError::Read { .. } => "config-read",
                ConfigError::Syntax { .. } => "config-syntax",
                ConfigError::Setting { .. } => "config-setting",
            }
            .to_owned(),
        }
    }

    /// An answer that is missing the one item a `show` addressed and reports no failure:
    /// an item that is not there, which the store's own CLI decided and which no retry
    /// changes.
    fn no_such_item() -> Self {
        Self {
            class: classify(None).into(),
            kind: "no-such-item".to_owned(),
        }
    }

    /// Several failures of one answer, refused only where **every** one is: a source that
    /// could not be reached beside one that refused could still answer next time. Each kind
    /// named once, in the order the failures arrived.
    fn of_all(failures: impl IntoIterator<Item = Self>) -> Option<Self> {
        let failures: Vec<Self> = failures.into_iter().collect();
        if failures.is_empty() {
            return None;
        }
        let class = if failures.iter().all(Self::refused) {
            FailureClass::Refused
        } else {
            FailureClass::Transient
        };
        let mut kinds: Vec<String> = Vec::new();
        for failure in failures {
            if !kinds.contains(&failure.kind) {
                kinds.push(failure.kind);
            }
        }
        Some(Self {
            class,
            kind: kinds.join(", "),
        })
    }

    /// One source's failure in a partial answer.
    fn of_source(error: &SourceError) -> Self {
        Self {
            class: classify(Some(error)).into(),
            kind: source_kind(error).to_owned(),
        }
    }

    /// The store's failure for one delivered ticket it could not keep in step: the one
    /// failure that arrives as a [`Failure`] with no [`EngineError`] behind it, so its class
    /// and kind are the ones the store decided, read through the failure's own accessors.
    fn of_delivery(failure: &Failure) -> Self {
        Self {
            class: failure.class().into(),
            kind: failure.kind().to_owned(),
        }
    }
}

/// The class of an engine error, as every failure this worker reports is classed: by the
/// source error it wraps, or refused where the engine decided it on its own.
pub(crate) fn class_of_engine(error: &EngineError) -> FailureClass {
    Classified::of_engine(error).class
}

/// The kind an engine error amounts to, and the source error that caused it, if one did.
///
/// A failure that wraps another — a destination that could not be built, a source that
/// refused part of a copy, a copy that could not be undone — takes the kind and cause of the
/// failure it wraps, because that is what a caller has to act on; the rest are failures the
/// engine decided on its own. The words are the store's own kinds for each, so the record
/// names a failure as the store's failure document did. Exhaustive, so a failure the store
/// adds is a compile error here rather than one this worker silently misclasses.
fn cause_of(error: &EngineError) -> (String, Option<&SourceError>) {
    let decided = |kind: &str| (kind.to_owned(), None);
    match error {
        EngineError::UnknownSource { .. } => decided("unknown-source"),
        EngineError::Token { .. } => decided("page-token"),
        EngineError::NoSources => decided("no-sources"),
        // llmlint: ignore[changed_behavior_has_e2e] reached only by a write-back whose launch directory's layers stop declaring the plan source's plugin between the launch's read and an attempt; the classification is the store's own word, which `writeback::tests::every_engine_failure_is_named_as_the_store_names_it` holds against `onetaskgraph_core::Failure`.
        EngineError::IncompleteSource { .. } => decided("incomplete-source"),
        // A copy whose item's body is larger than its destination holds: the store sizes every
        // item before the first write and writes nothing, and asking again sends the same body.
        // llmlint: ignore[changed_behavior_has_e2e] no backend an offline journey writes through states a body limit — `local-md` holds any body and the loopback Linear stores what it is sent — so only a hosted board reaches it; the word is the store's own, which `writeback::tests::every_engine_failure_is_named_as_the_store_names_it` holds against `onetaskgraph_core::Failure`.
        EngineError::Oversize { .. } => decided("oversize"),
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: the
        // first refuses a file asset a GitHub Projects destination cannot store, and a
        // write-back's shadow assets are the images its local copy holds; the rest refuse
        // `project copy --into`, which no write-back's copy names. `writeback::tests` holds
        // each word.
        EngineError::FileAssetsUnsupported { .. } => decided("file-assets-unsupported"),
        EngineError::IntoWith { .. } => decided("into-with"),
        EngineError::IntoNeedsOneProject => decided("into-needs-one-project"),
        EngineError::IntoSource { .. } => decided("into-source"),
        EngineError::IntoUnsupported { .. } => decided("into-unsupported"),
        EngineError::IntoMissing { .. } => decided("into-missing"),
        EngineError::IntoHeld { .. } => decided("into-held"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: these
        // refuse a batch document, an unnarrowed `task find`, a listing narrowed by a projected
        // match on a location holding several values, a `task comments --item` outside its
        // source, a listing whose source repeats a cursor, an `--if-version` beyond one task,
        // and a member of a plan graph created from a template — none of which a write-back
        // sends. `writeback::tests` holds each word.
        EngineError::BatchDocument { .. } => decided("invalid-batch"),
        EngineError::UnnarrowedQuery { .. } => decided("unnarrowed-query"),
        EngineError::ProjectedSeveral { .. } => decided("projected-several"),
        EngineError::ItemOutsideSource { .. } => decided("item-outside-source"),
        EngineError::RepeatedPage { .. } => decided("repeated-page"),
        EngineError::IfVersionOneTask => decided("if-version-one-task"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: the
        // first refuses `task relations --complete`, which it never reads, and the other two
        // refuse writing an assignee, which none of its copies or targeted updates carries;
        // `writeback::tests` holds each word.
        EngineError::RelationsIncomplete { .. } => decided("relations-incomplete"),
        EngineError::NoAssignees { .. } => decided("no-assignees"),
        EngineError::SeveralAssignees { .. } => decided("several-assignees"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // A plan member that failed after others landed is the failure it wraps, as the store
        // classes it.
        EngineError::PlanMember { error, .. } => cause_of(error),
        // llmlint: ignore-block[changed_behavior_has_e2e] These store refusals are
        // unreachable from settlement writes: copies use project members, carry no
        // comments, set no expected version, and read immutable local shadow tasks.
        // `every_engine_failure_is_named_as_the_store_names_it` verifies their mapping.
        EngineError::ExpectOneTask => decided("expect-one-task"),
        EngineError::VersionMoved { .. } => decided("version-moved"),
        EngineError::NotCached { .. } => decided("not-cached"),
        EngineError::CommentlessDestination { .. } => decided("no-comments"),
        EngineError::QueryNotTasks => decided("query-not-tasks"),
        EngineError::CommentsNotDocuments => decided("comments-not-documents"),
        EngineError::StatusesNotTasks => decided("statuses-not-tasks"),
        EngineError::ChangedWhileCopied { .. } => decided("changed-while-copied"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: its
        // copies set no condition on the counterpart they update, which is what each of these
        // refuses or guards, and a write-back's GitHub Projects destination names no
        // `creation_owners`; `writeback::tests` holds each word.
        EngineError::ConditionsNotTasks => decided("conditions-not-tasks"),
        EngineError::OtherwiseWithoutStatus => decided("otherwise-without-status"),
        EngineError::StatusConditionPreserved => decided("status-condition-preserved"),
        EngineError::DestinationStatus { .. } => decided("destination-status"),
        EngineError::CreationOwner { .. } => decided("creation-owner"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // A create another attempt holds under a live lease, or settled — a write-back's copy
        // cancelled at its deadline leaves its lease standing — and one whose key more than one
        // destination item carries: the store wrote nothing more for either, and the words are
        // its own kinds, which `writeback::tests` holds. [`Classified::of_engine`] retries the
        // first once its lease ends (`writeback_budget::a_creating_copy_held_past_a_tiny_budget_is_cancelled_and_the_next_attempt_creates_it`).
        EngineError::CreateInProgress { .. } => decided("create-in-progress"),
        // llmlint: ignore[changed_behavior_has_e2e] the store reports a duplicate only when two attempts created under one key, and two attempts at one shadow's create never run at once under the run's `writeback-landing.lock`; it is refused as the store refuses it, since only a person can say which item to keep, and `writeback::tests::every_engine_failure_is_named_as_the_store_names_it` holds the word and the class.
        EngineError::CreateDuplicated { .. } => decided("create-duplicated"),
        EngineError::NotWritable { .. }
        | EngineError::CommentsNotWritable { .. }
        | EngineError::StatusNotWritable { .. }
        | EngineError::MetadataNotWritable { .. }
        | EngineError::PriorityNotWritable { .. }
        | EngineError::ContentNotWritable { .. }
        | EngineError::UpdateNotWritable { .. }
        | EngineError::NotCreatable { .. }
        | EngineError::RenderingNotWritable { .. } => decided("not-writable"),
        EngineError::MissingAnswers { .. } => decided("template-missing-required"),
        EngineError::Template { error } => decided(error.kind()),
        EngineError::NoStoredAnswers { .. } => decided("no-stored-answers"),
        EngineError::NoTemplate { .. } => decided("no-template"),
        EngineError::TemplateNotAFile { .. } => decided("template-not-a-file"),
        EngineError::MalformedProvenance { .. } => decided("malformed-provenance"),
        EngineError::NoDocuments { .. } => decided("no-documents"),
        EngineError::NoPriority { .. } => decided("no-priority"),
        EngineError::NoComments { .. } => decided("no-comments"),
        EngineError::NoSuchItem { .. }
        | EngineError::NoSuchTask { .. }
        | EngineError::NoSuchProject { .. }
        | EngineError::NoSuchDocument { .. } => decided("no-such-item"),
        EngineError::NoSuchComment { .. } => decided("no-such-comment"),
        EngineError::StaleOrigin { .. } => decided("stale-origin"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: the only link a copy here records is on a shadow task, and `write_shadow` rewrites those before every copy; `writeback::tests` holds the word.
        EngineError::StaleLink { .. } => decided("stale-link"),
        EngineError::NoProjectCounterpart { .. } => decided("no-project-counterpart"),
        EngineError::NotAMember { .. } => decided("not-a-member"),
        EngineError::UnrecordedMember { .. } => decided("unrecorded-member"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back, whose copy never sets `create`; `writeback::tests` holds the word.
        EngineError::CreateWith { .. } => decided("create-with"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back, as above.
        EngineError::CreateCarried { .. } => decided("create-carried"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: its copy only creates lineages that have no item yet, so none has a counterpart to be misrouted from, and an item that exists is changed by a targeted update; `writeback::tests` holds the word.
        EngineError::Misrouted { .. } => decided("misrouted"),
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back,
        // whose copy never names a `target_task`; `writeback::tests` holds each word.
        EngineError::TargetTaskWith { .. } => decided("target-task-with"),
        EngineError::TargetTaskNeedsOne => decided("target-task-needs-one"),
        EngineError::TargetTaskSource { .. } => decided("target-task-source"),
        EngineError::TargetTaskMissing { .. } => decided("target-task-missing"),
        EngineError::TargetTaskOrigin { .. } => decided("target-task-origin"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: only
        // `task locate` raises these, and a write-back copies and updates but never locates a
        // counterpart; `writeback::tests` holds each word.
        EngineError::TargetNativeNeedsOne { .. } => decided("target-native-needs-one"),
        EngineError::NotATask { .. } => decided("not-a-task"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        EngineError::AssetNotReferenced { .. } => decided("asset-not-referenced"),
        EngineError::AssetNotGiven { .. } => decided("asset-not-given"),
        EngineError::AssetGivenTwice { .. } => decided("asset-given-twice"),
        EngineError::AssetNotHeld { .. } => decided("asset-not-held"),
        EngineError::AssetsUnsupported { .. } => decided("assets-unsupported"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: only `project graph` raises these, and a write-back reads and copies but never draws a graph; `writeback::tests` holds each word.
        EngineError::GraphGroupNotText { .. } => decided("graph-group"),
        EngineError::DependencyCycle { .. } => decided("dependency-cycle"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: only `Engine::screen` raises it, which a write-back never calls — it copies and updates; `writeback::tests` holds the word.
        EngineError::ScreenReadsRemote { .. } => decided("screen-reads-remote"),
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back: its copies
        // carry no review and no document, which the first two refuse, and the other two refuse
        // recording documents by title, which only `onetaskgraph sources migrate` does.
        // `writeback::tests` holds each word.
        EngineError::LinkTitlesDropped { .. } => decided("link-titles-dropped"),
        EngineError::DocumentUnrecorded { .. } => decided("document-unrecorded"),
        EngineError::TitleTemplateAddsNothing { .. } => decided("title-template-adds-nothing"),
        EngineError::ExceptElsewhere { .. } => decided("except-elsewhere"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: only a hosted document's approval verbs raise it, and a write-back approves no document; `writeback::tests` holds the word.
        EngineError::ApprovalAmbiguous { .. } => decided("approval-ambiguous"),
        // A destination that did not hold its own stored content stable: the follow-up write
        // that sent back exactly what the first write's answer said it stores was answered with
        // other content again. The item was written, so asking again writes the same text and
        // is refused the same way. `writeback::tests` holds the word.
        // llmlint: ignore[changed_behavior_has_e2e] no backend a journey drives reaches it: the linked store (`onetaskgraph-core` 0.12.5, `engine/stored.rs`) raises it only when a destination rewrites the very content its own answer reported storing, which spike `spike-linear-stored-content` measured Linear never doing, and the loopback Linear stores every follow-up write as it was sent; this mapping is unchanged and `writeback::tests` holds the word.
        EngineError::StoredContentDiverged { .. } => decided("stored-content-diverged"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: only a routed copy of a whole plan chooses a home, and a write-back copies into the one project the run was launched from; `writeback::tests` holds the word.
        EngineError::SplitPrivateHome { .. } => decided("split-private-home"),
        // llmlint: ignore[changed_behavior_has_e2e] unreachable from a write-back: only `Engine::project_human` raises it, which the human-item projection calls and a settlement's copy never does; `writeback::tests` holds the word.
        EngineError::ProjectionRefused { .. } => decided("projection-refused"),
        // The public boundary's refusals, in the store's own words for each: every one of
        // them is decided before the write's first mutation, so none is worth asking again.
        // The settlement write-back journey edits an existing public-board item to name a
        // private repository, and asserts the Predates guidance, this kind and no mutation.
        EngineError::NotPrivateDestination { .. }
        | EngineError::NotPrivateDestinationPredates { .. } => decided("not-private-destination"),
        // A repository the item names whose visibility the write policy could not confirm
        // public: refused before the first mutation, as the store words it, and asked again
        // only once that repository's visibility answers.
        // llmlint: ignore[changed_behavior_has_e2e] every offline journey's boundary answers each repository it asks, from a rule or the GitHub double, so none reaches an unconfirmed answer; `writeback::tests::every_engine_failure_is_named_as_the_store_names_it` holds the word against `onetaskgraph_core::Failure`.
        EngineError::RepositoryVisibilityUnconfirmed { .. } => {
            decided("repository-visibility-unconfirmed")
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] a source declared private whose
        // backend answers, at the write, that it is not — or cannot answer — is a hosted
        // backend's own visibility read (GitHub Projects, Linear); `local-md`, the backend
        // every offline journey writes through, answers from its declaration alone.
        EngineError::DestinationNotPrivate { .. } => decided("destination-not-private"),
        EngineError::VisibilityUnreadable { error, .. } => {
            ("visibility-unreadable".to_owned(), Some(error))
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // The Predates variant answers a term already stored on the item, which the linked
        // store reaches only under `sanitize_stored_on_write`. The engine does not set it, so
        // a settlement leaves that term for `sources sanitize`, as publication_boundary's
        // settlement journey holds, and the variant is named for this match's exhaustiveness.
        EngineError::BoundaryRefused { .. } | EngineError::BoundaryRefusedPredates { .. } => {
            decided("boundary-refused")
        }
        EngineError::BoundaryUnavailable { .. } => decided("boundary-unavailable"),
        // llmlint: ignore[changed_behavior_has_e2e] this exhaustive adapter only names the released store's kind, held against Failure::from_engine by every_engine_failure_is_named_as_the_store_names_it. A real SanitizeConflict requires an external writer to move the item twice between the store's reads and conditional writes; the engine serializes its own projections, and local-md has no rendezvous in those windows, so an offline journey would race rather than prove this classification.
        EngineError::SanitizeConflict { .. } => decided("sanitize-conflict"),
        // llmlint: ignore-block[changed_behavior_has_e2e] the engine never requests a dry run or a source sweep; these released store variants must still be classified exhaustively, and the mapping test holds their kinds to the store's own Failure.
        EngineError::SanitizeDryRun { .. } => decided("sanitize-dry-run"),
        EngineError::TermsUnlisted { .. } => decided("terms-unlisted"),
        EngineError::TermsUndecided { .. } => decided("boundary-unavailable"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // llmlint: ignore-block[changed_behavior_has_e2e] unreachable from a write-back, and
        // named here because the match is exhaustive: the store raises these for a write that
        // *states* a reference or files an item, and a write-back's copy withholds a private
        // reference rather than stating it
        // (`publication_boundary::a_ticket_of_a_private_source_is_never_named_on_a_plan_store_that_is_not_private`),
        // its targeted updates never restate one, and every item it writes is filed under
        // the one project the run was launched from, which it read before the run began.
        // A source declared private whose backend says otherwise, or cannot say, is a hosted
        // backend's answer (GitHub Projects, Linear), which no offline journey reaches; the
        // words are the store's own kinds, which `writeback::tests` hold.
        EngineError::PrivateReference { .. } | EngineError::PrivateItemReference { .. } => {
            decided("private-reference")
        }
        EngineError::PrivateReferenceContent { .. } => decided("private-reference-content"),
        // A dependency read asked for every edge and one is recorded under a designator no
        // configured source is; a write-back reads no dependencies.
        EngineError::DesignatorNotConfigured { .. } => decided("designator-not-configured"),
        EngineError::ReferenceUnclassified { .. } => decided("reference-unclassified"),
        EngineError::ProjectUnclassified { .. } => decided("project-unclassified"),
        EngineError::PrivateMemberOfPublicProject { .. } => decided("private-member"),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // A public projection is the store's own view of a canonical task in a private home.
        // A status write the canonical task took and its view did not, and a created task whose
        // view the store refuses to write, are each refused as the store classes them: the
        // canonical side is already right, and the store's own next step is the planner's next
        // project copy (`publication_boundary::a_projection_the_store_refuses_is_a_write_back_failure_and_the_run_goes_on`).
        // So is a creation under a projection map the store cannot read
        // (`publication_boundary::a_projection_map_of_an_unsupported_version_refuses_the_next_creation`).
        EngineError::ProjectionReference { .. } => decided("projection-reference"),
        EngineError::ProjectionNotMirrored { .. } => decided("projection-not-mirrored"),
        EngineError::ProjectionsMalformed { .. } => decided("projections-malformed"),
        EngineError::DestinationUnavailable { error, .. }
        | EngineError::SourceRefused { error, .. }
        | EngineError::SourceUnavailable { error, .. }
        | EngineError::SourceFailed { error, .. } => (source_kind(error).to_owned(), Some(error)),
        // A create the destination answered malformed may have stored an item the copy has no
        // id for. The store classes it by the malformed answer it wraps — refused, so no timer
        // asks again and lands a second item beside the first — and its own words, which the
        // reason carries, name the destination, the operation and the possible residue.
        EngineError::CopyNotUndone { error, .. }
        | EngineError::CopyDestinationUncertain { error, .. } => cause_of(error),
    }
}

/// A source error's kind, as its own wire tag spells it.
///
/// Exhaustive, for the reason [`cause_of`] is; `writeback::tests` holds each word to the tag
/// the store's own serialiser writes.
fn source_kind(error: &SourceError) -> &'static str {
    match error {
        SourceError::Config { .. } => "config",
        SourceError::Auth { .. } => "auth",
        SourceError::Refused { .. } => "refused",
        SourceError::RateLimited { .. } => "rate-limited",
        SourceError::Unavailable { .. } => "unavailable",
        SourceError::Malformed { .. } => "malformed",
    }
}

struct Failed {
    reason: String,
    classified: Option<Classified>,
    /// The copy report's `delivered` entries, where a copy that landed in part wrote one.
    delivered: Vec<Map<String, Value>>,
    /// How long the store asked to be left alone: the `retry_after_seconds` a rate-limited
    /// failure carried, read off the store's own typed value. `None` where it gave none, and
    /// then the retry schedule decides.
    wait: Option<Duration>,
    /// The store call that outlasted its deadline and was cancelled, where that is how the
    /// attempt ended: what [`Overruns`] counts. Boxed, because it is rare and every other
    /// failure carries it.
    overran: Option<Box<Overran>>,
}

/// One store call cancelled at its deadline: which call, and what it was allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Overran {
    call: Deadlined,
    /// Its deadline before any overrun stretched it.
    base: Duration,
    /// The deadline it was given and outlasted.
    within: Duration,
}

/// How long one source error asked the caller to wait before asking again: the rate limit's
/// own `retry_after_seconds`, where it gave one, and nothing for every other failure.
fn asked_to_wait(error: &SourceError) -> Option<Duration> {
    match error {
        SourceError::RateLimited {
            retry_after_seconds,
            ..
        } => retry_after_seconds.map(Duration::from_secs),
        SourceError::Config { .. }
        | SourceError::Auth { .. }
        | SourceError::Refused { .. }
        | SourceError::Unavailable { .. }
        | SourceError::Malformed { .. } => None,
    }
}

impl Failed {
    /// A failure the store classed.
    fn classed(reason: String, classified: Classified) -> Self {
        Self {
            reason,
            classified: Some(classified),
            delivered: Vec::new(),
            wait: None,
            overran: None,
        }
    }

    /// A store call cancelled at its deadline, stretched `factor` times over by the overruns of
    /// it before this one.
    fn overran(call: Deadlined, deadline: Deadline, factor: Stretched) -> Self {
        Self {
            overran: Some(Box::new(Overran {
                call,
                base: deadline.within(),
                within: deadline.stretched(factor),
            })),
            ..Self::from(deadline.refused_at(call.as_str(), factor))
        }
    }

    /// One store call the engine refused to run, with the wait its source asked for.
    fn engine(call: &str, error: &EngineError) -> Self {
        Self {
            wait: engine_wait(error),
            ..Self::classed(
                format!("{call} failed: {error}"),
                Classified::of_engine(error),
            )
        }
    }

    /// One store call answered in part, naming every source that could not contribute.
    // llmlint: ignore[changed_behavior_has_e2e] every read that reaches this is addressed to one source — `shown`'s `show` of a qualified id — so a write-back answer carries at most one source's failure and no journey can mix a refused source with a transient one here. Each single-source class is driven end to end (`store::a_refusal_of_any_call_an_attempt_makes_stops_the_retry_timer`, `store::a_failure_the_store_does_not_refuse_is_retried_on_the_schedule`), the every-or-transient rule `Classified::of_all` applies is driven mixed by `delivers::a_partial_write_mixing_refused_and_transient_tickets_is_classed_transient`, and the mixed source case is held by `the_divergence_records_refusal_rule_is_the_one_the_worker_classifies_by`.
    fn partial(call: &str, errors: &[SourceFailure]) -> Self {
        let named: Vec<String> = errors
            .iter()
            .map(|failure| {
                format!(
                    "source {} could not answer: {}",
                    failure.source, failure.error
                )
            })
            .collect();
        Self {
            reason: format!("{call} answered in part: {}", named.join("; ")),
            classified: Classified::of_all(
                errors
                    .iter()
                    .map(|failure| Classified::of_source(&failure.error)),
            ),
            delivered: Vec::new(),
            overran: None,
            // The longest any of them asked for: asking sooner asks one that said not yet.
            // llmlint: ignore[changed_behavior_has_e2e] every read that reaches `partial` is
            // addressed to one source, for the reason recorded on this function, so the longest
            // of its waits is that source's own — the wait `store::a_rate_limit_naming_a_wait_is_waited_out_with_no_store_call_inside_it`
            // drives end to end; `writeback::tests::a_rate_limited_failure_carries_the_wait_its_source_asked_for`
            // holds the longest of several.
            wait: failures_wait(errors),
        }
    }

    fn refused(&self) -> bool {
        self.classified.as_ref().is_some_and(Classified::refused)
    }

    /// The reason, with the store's class and kind beside it where it gave them.
    ///
    /// A classified reason is the store's own words, which are several lines ending in its
    /// `next:` — so it is closed up onto one, or the class, the kind and what the worker does
    /// next would land on a line nobody scanning the log for the failure reads. An
    /// unclassified reason is carried exactly as it always was.
    fn said(&self) -> String {
        match &self.classified {
            Some(classified) => format!(
                "{} ({})",
                self.reason.split_whitespace().collect::<Vec<_>>().join(" "),
                classified.said()
            ),
            None => self.reason.clone(),
        }
    }
}

/// A failure the store said nothing about: this worker's own, or a call that never
/// answered inside its deadline.
impl From<String> for Failed {
    fn from(reason: String) -> Self {
        Self {
            reason,
            classified: None,
            delivered: Vec::new(),
            wait: None,
            overran: None,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum WorkerState {
    #[default]
    Idle,
    Working,
}

/// Where the run holding this worker has got to.
///
/// One value rather than a flag beside the worker's own, because these are phases of one
/// run and it only ever moves forward through them: what a worker between snapshots and a
/// worker waiting out a retry interval each do next is decided by the same value.
#[derive(Default, PartialEq, Eq)]
enum RunPhase {
    #[default]
    Running,
    /// The graph has converged and the run is inside its bounded closeout window, which
    /// suspends the retry schedule: a terminal snapshot left sitting out a minute's
    /// interval inside a two-second window would never be projected at all.
    ClosingOut,
    Stopping,
}

#[derive(Default)]
struct Pending {
    replacement: Option<crate::payload::DriverClaim>,
    latest: Option<Snapshot>,
    last_success: Option<Snapshot>,
    /// The snapshot the store last refused, until the worker takes another.
    ///
    /// Remembered so that publishing it again attempts nothing: the store would refuse the
    /// same projection the same way, and only a graph that changed is worth asking about.
    refused: Option<Snapshot>,
    /// The store's words for the refusal of the latest snapshot the worker attempted, until a
    /// projection of that snapshot or a newer one lands: what holds the run's home off `done`,
    /// because a board that refused the run's last projection does not show every node's
    /// settlement. Unlike [`Pending::refused`], taking another snapshot does not clear it.
    standing_refusal: Option<String>,
    /// How many attempts this worker has ended, landed or not: what a driver's launch wait
    /// ends on.
    attempts: u64,
    /// How many nodes the snapshot most recently queued carries, kept when the worker takes it:
    /// what a driver's launch wait is bounded by, however soon the worker picks that snapshot up.
    queued_items: usize,
    worker: WorkerState,
    /// Whether the worker is waiting on the store — its last attempt failed in a way a wait can
    /// change and none has landed since, or it is honouring a wait the store asked for — which
    /// nothing that waits on its projection to land at closeout, the run's home, waits for.
    waiting_on_store: bool,
    phase: RunPhase,
    /// Projections that failed and have not yet been raised with the planner.
    ///
    /// One entry per outage rather than one per retry: the worker retries until
    /// the store returns, and a surface for every attempt would bury the first.
    unprojected: Vec<Unprojected>,
    /// The landings whose closures are owed and not yet taken up, oldest first.
    closures: std::collections::VecDeque<crate::closures::Landing>,
    /// The landing the closure thread took up and is calling the store for, or waiting out the
    /// retry of — until its call has finished.
    closing: Option<crate::closures::Landing>,
    /// The records of closure calls that finished, for the reconcile loop to journal.
    closed: Vec<crate::payload::LandingClosures>,
    /// Where the run's home stands on the closure thread: entry 134.
    home: HomeWork,
}

/// Where the run's home stands on the closure thread: entry 134.
#[derive(Default)]
enum HomeWork {
    /// Nothing owed: never, or its record has been handed to the reconcile loop, or this
    /// driver made no call.
    #[default]
    Idle,
    /// Owed its `done`, and not yet taken up.
    Owed(QualifiedId),
    /// Taken up: waiting on the close-out's projection, calling the store, or waiting out a
    /// retry — until the call has finished or the driver makes none.
    Asking,
    /// The call finished, and this is its record, for the reconcile loop to journal.
    Answered(crate::payload::HomeStatus),
}

impl Pending {
    /// Whether anything the run published has yet to land: a snapshot the worker has not
    /// taken, or the attempt it is making.
    fn unlanded(&self) -> bool {
        self.latest.is_some() || self.worker == WorkerState::Working
    }

    /// Whether a landing's closures, or the run's home, are still owed: queued, or being called.
    fn closing_owed(&self) -> bool {
        !self.closures.is_empty()
            || self.closing.is_some()
            || matches!(self.home, HomeWork::Owed(_) | HomeWork::Asking)
    }

    fn queue(&mut self, snapshot: Snapshot) -> bool {
        if self.replacement.is_some() {
            return false;
        }
        if self.latest.as_ref() == Some(&snapshot) {
            return false;
        }
        if self.worker == WorkerState::Idle
            && self.latest.is_none()
            && (self.last_success.as_ref() == Some(&snapshot)
                || self.refused.as_ref() == Some(&snapshot))
        {
            return false;
        }
        self.queued_items = snapshot.lineages().len();
        self.latest = Some(snapshot);
        true
    }
}

/// A non-blocking handle owned by the one reconcile loop.
pub struct Writeback {
    pending: Arc<(Mutex<Pending>, Condvar)>,
    /// The copy's per-item budget, which bounds the launch wait as it bounds the copy.
    per_item: NonZeroU64,
    /// The claim this driver writes on the project, once it has made one.
    held: Mutex<Option<crate::payload::DriverClaim>>,
    /// Whose board the project is: this driver's, or — once another run has taken it over —
    /// that run's, while this one hands it over and then for good.
    board: Mutex<Board>,
    /// Every landing commit this driver has handed the closure thread, so one landing —
    /// a `change-merged` and the `merge-completed` beside it, or a landing a catch-up finds
    /// again — is one call.
    closures_owed: Mutex<BTreeSet<String>>,
    /// Whether this driver has handed the closure thread the run's home: once per driver.
    home_owed: std::sync::atomic::AtomicBool,
}

/// Whose board a driver's projections write to.
#[derive(Debug, Clone, PartialEq)]
enum Board {
    /// This driver's: it writes its claim and, at closeout, its release.
    Driving,
    /// The run that took the project over, by its claim: this driver writes nothing more to
    /// it. Never left.
    Retired(crate::payload::DriverClaim),
}

impl Writeback {
    /// Start the worker for one driver of a run.
    ///
    /// Its store is the one the launch record's directory configures — discovered there,
    /// exactly as the launch's own plan read discovered it from the directory it ran in —
    /// and it is built lazily on the first attempt, so nothing here reads the store yet.
    pub fn start(paths: &RunPaths, launch: &LaunchRecord) -> Option<Self> {
        let pending = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let worker_pending = Arc::clone(&pending);
        let run_dir = paths.dir.clone();
        let closer_run_dir = paths.dir.clone();
        let store = Store::at(launch_dir(launch));
        let per_item = per_item_budget(launch);
        let closer_pending = Arc::clone(&pending);
        let closer_store = store.clone();
        // llmlint: ignore-block[changed_behavior_has_e2e] A host refusing one thread while
        // continuing to run this process is resource exhaustion no real CLI journey can
        // arrange at this boundary. Every reachable worker failure is covered against the
        // real sibling and real store; this compatibility edge deliberately disables only
        // the projection and leaves the run unchanged.
        std::thread::Builder::new()
            .name(format!("writeback-{}", paths.run))
            .spawn(move || worker(store, run_dir, per_item, worker_pending))
            .ok()?;
        // The landings' closures on a thread of their own, so a closure the store is slow to
        // take holds no projection back, and a projection holds back no closure.
        std::thread::Builder::new()
            .name(format!("closures-{}", paths.run))
            .spawn(move || closer(&closer_store, &closer_run_dir, per_item, &closer_pending))
            .ok()?;
        // llmlint: ignore-end[changed_behavior_has_e2e]
        let writer = Self {
            pending,
            per_item,
            held: Mutex::new(None),
            board: Mutex::new(Board::Driving),
            closures_owed: Mutex::new(BTreeSet::new()),
            home_owed: std::sync::atomic::AtomicBool::new(false),
        };
        // The project is retained in each snapshot rather than in the worker so a malformed
        // old launch record disables projection without weakening LaunchRecord's compatibility.
        Some(writer)
    }

    /// Replace any queued projection with the newest journal fold.
    ///
    /// Called once per change to what the snapshot is made of rather than once
    /// per reconcile pass: the loop used to hand over two identical snapshots forty
    /// times a second on a run where nothing was happening. Built from `state`
    /// alone — the sessions, added nodes and settlements it projects are folded
    /// into it as they arrive — so a publish reads none of the run's history. The
    /// statuses are handed in for the same reason — the caller has already
    /// derived them.
    pub fn publish(
        &self,
        paths: &RunPaths,
        launch: &LaunchRecord,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
    ) {
        if self.is_retired() {
            return;
        }
        let driver = self
            .held
            .lock()
            .ok()
            .and_then(|held| held.clone())
            .map_or(DriverWrite::Leave, DriverWrite::Hold);
        if let Some(snapshot) = snapshot_of(paths, launch, state, statuses, Claim::Held, driver) {
            self.queue(snapshot);
        }
    }

    /// Write `claim` on the project from this driver's next projection on, wherever what
    /// landed is not it.
    pub(crate) fn hold(&self, claim: &crate::payload::DriverClaim) {
        if let Ok(mut held) = self.held.lock() {
            *held = Some(claim.clone());
        }
    }

    /// Write nothing more to the project: another run has taken it over, and what this
    /// driver projected after that would be written over that run's own.
    pub(crate) fn retire(&self, by: &crate::payload::DriverClaim) {
        if let Ok(mut board) = self.board.lock() {
            if !matches!(*board, Board::Retired(_)) {
                *board = Board::Retired(by.clone());
            }
        }
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            pending.latest = None;
            pending.replacement = Some(by.clone());
            pending.phase = RunPhase::Stopping;
            pending.closures.clear();
            pending.home = HomeWork::Idle;
            ready.notify_all();
        }
    }

    /// Whether a projection this driver handed the worker has yet to land — taken, and still
    /// being attempted, or queued behind one: what a closeout that has spent its window asks.
    pub(crate) fn still_landing(&self) -> bool {
        let (lock, _) = &*self.pending;
        lock.lock().is_ok_and(|pending| pending.unlanded())
    }

    /// Whether a projection carrying `node`'s settlement has landed on the store: every later
    /// one carries it too, so the newest that landed answers.
    pub(crate) fn has_landed_settlement(&self, node: &str) -> bool {
        let (lock, _) = &*self.pending;
        lock.lock().is_ok_and(|pending| {
            pending
                .last_success
                .as_ref()
                .is_some_and(|landed| landed.settlements.contains_key(node))
        })
    }

    /// Whether another run took the project over, so this driver writes nothing more to it.
    pub(crate) fn replacement(&self) -> Option<crate::payload::DriverClaim> {
        self.pending
            .0
            .lock()
            .ok()
            .and_then(|pending| pending.replacement.clone())
    }

    /// A replacement first observed by the projection thread, before the driver reported it.
    pub(crate) fn unreported_replacement(&self) -> Option<crate::payload::DriverClaim> {
        if self
            .board
            .lock()
            .is_ok_and(|board| matches!(*board, Board::Driving))
        {
            self.replacement()
        } else {
            None
        }
    }

    pub(crate) fn is_retired(&self) -> bool {
        self.replacement().is_some()
            || self
                .board
                .lock()
                .is_ok_and(|board| matches!(*board, Board::Retired(_)))
    }

    /// The same, for the snapshot a closeout projects: a node that never started is written
    /// `todo`, releasing the claim on every ticket it delivers.
    fn publish_closeout(
        &self,
        paths: &RunPaths,
        launch: &LaunchRecord,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
    ) {
        if self.is_retired() {
            return;
        }
        let driver = DriverWrite::Release {
            run: crate::publicid::on_store(launch),
            host: crate::sys::hostname(),
        };
        if let Some(snapshot) = snapshot_of(paths, launch, state, statuses, Claim::Released, driver)
        {
            self.queue(snapshot);
        }
    }

    /// Wait for this worker to end one attempt, bounded by the store call deadline for a
    /// whole copy of what is queued.
    ///
    /// What a driver asks before its first dispatch, so the run's claim — and the store's
    /// propagation of it to every delivered ticket — reaches the board before any of the work
    /// it claims starts. An attempt that fails or outlasts the bound ends the wait all the
    /// same: the dispatch goes ahead, and the failure reaches the planner as every failed
    /// projection does.
    pub fn wait_for_first_attempt(&self) {
        let _waiting = crate::spans::span("wait:write-back-first-attempt");
        let (lock, ready) = &*self.pending;
        let Ok(mut pending) = lock.lock() else { return };
        let bound = launch_wait(self.per_item, &pending);
        crate::timescale::scheduled("deadline:write-back-first-attempt", bound);
        let deadline = crate::timescale::deadline_now() + bound;
        while pending.attempts == 0 && crate::timescale::deadline_now() < deadline {
            let wait = deadline.saturating_duration_since(crate::timescale::deadline_now());
            let Ok((next, _)) = ready.wait_timeout(pending, crate::timescale::deadline_slice(wait))
            else {
                return;
            };
            pending = next;
        }
    }

    fn queue(&self, snapshot: Snapshot) {
        crate::loopstats::published();
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            if pending.queue(snapshot) {
                // Every waiter: the closure thread waits on this condition too, and a
                // snapshot it was woken for instead of the worker would sit unprojected.
                ready.notify_all();
            }
        }
    }
}

/// The two existing metadata values a continued rework keeps byte-for-byte.
/// Read from the launch's seeded baseline, never from a fresh store query.
fn continued_metadata(
    paths: &RunPaths,
    launch: &LaunchRecord,
    state: &RunState,
    // llmlint: ignore[invalid_states_unrepresentable] src/AGENTS.md’s interface policy and Snapshot’s neighbouring node-map suppressions retain graph-validated node ids as String keys. This private helper only copies those existing keys from RunState into Snapshot’s matching maps; introducing a distinct node-key type here would disagree with the maps this return joins.
) -> Result<BTreeMap<String, BTreeMap<String, Value>>, String> {
    let continued: Vec<_> = state
        .continued_reworks
        .iter()
        .filter(|(node, _)| !state.superseded.contains_key(*node))
        .collect();
    // A task put back after its draft was closed as withdrawn keeps the records that say so —
    // its stale settlement and its withdrawal — until its new dispatch settles: a run ending
    // before then leaves the next launch reading it as restored again.
    let restoring: Vec<&str> = launch
        .restored
        .iter()
        .map(|restored| restored.node.as_str())
        .filter(|node| {
            !state.superseded.contains_key(*node) && !state.board_settlements.contains_key(*node)
        })
        .collect();
    if continued.is_empty() && restoring.is_empty() {
        return Ok(BTreeMap::new());
    }
    let baseline: LandedBaseline = crate::ledger::read_json(&paths.dir.join(WRITEBACK_LANDED_FILE))
        .map_err(|error| format!("cannot preserve continued rework provenance: {error}"))?;
    if baseline.schema_version != WRITEBACK_LANDED_SCHEMA_VERSION
        || baseline.project != launch.project
    {
        return Err("cannot preserve continued rework provenance: baseline is not this project's current schema".to_owned());
    }
    let mut found = BTreeMap::new();
    for node in restoring {
        let Some(item) = baseline.items.get(node) else {
            continue;
        };
        let kept: BTreeMap<String, Value> = [
            crate::taskgraph::SETTLEMENT_KEY,
            crate::taskgraph::WITHDRAWAL_KEY,
        ]
        .into_iter()
        .filter_map(|key| {
            item.metadata
                .get(key)
                .map(|value| (key.to_owned(), value.clone()))
        })
        .collect();
        if !kept.is_empty() {
            found.insert(node.to_owned(), kept);
        }
    }
    for (node, provenance) in continued {
        let metadata = baseline
            .items
            .get(node)
            .map(|item| &item.metadata)
            .ok_or_else(|| {
                format!("continued rework '{node}' is absent from the seeded baseline")
            })?;
        let mut kept = BTreeMap::new();
        for key in [crate::taskgraph::REWORK_KEY, crate::taskgraph::NODE_KEY] {
            let value = metadata
                .get(key)
                .ok_or_else(|| format!("continued rework '{node}' has no {key} in its baseline"))?;
            kept.insert(key.to_owned(), value.clone());
        }
        let stored = crate::continuation::rework_provenance(&kept[crate::taskgraph::REWORK_KEY])
            .map_err(|error| format!("continued rework '{node}': {error}"))?;
        if stored.replaces != provenance.replaces || stored.comments != provenance.comments {
            return Err(format!(
                "continued rework '{node}' disagrees with its baseline's provenance"
            ));
        }
        if kept[crate::taskgraph::NODE_KEY] != json!(provenance.replacement) {
            return Err(format!(
                "continued rework '{node}' disagrees with its baseline's replacement"
            ));
        }
        found.insert(node.clone(), kept);
    }
    Ok(found)
}

/// The digest of each lineage head's body a live edit wrote.
///
/// A head saying what its lineage's root said at launch keeps what the launch read of that
/// body: its digest where an earlier run's edit wrote it, none where the plan's author did.
/// Any other text reached this run through an edit of its own.
fn engine_bodies(
    launch: &LaunchRecord,
    state: &RunState,
    // llmlint: ignore[invalid_states_unrepresentable] the graph's node ids, as every map `snapshot_of` joins this to keys by.
) -> BTreeMap<String, onetaskgraph_core::Sha256Digest> {
    let launched: BTreeMap<&String, &Node> = state
        .plan
        .iter()
        .flat_map(|plan| &plan.tasks)
        .map(|node| (&node.id, node))
        .collect();
    let replaced: BTreeMap<&String, &String> = state
        .superseded
        .iter()
        .map(|(replaced, by)| (by, replaced))
        .collect();
    state
        .graph
        .iter()
        .filter(|node| !state.superseded.contains_key(&node.id))
        .filter_map(|node| {
            let mut root = &node.id;
            while let Some(earlier) = replaced.get(root) {
                root = earlier;
            }
            let digest = match launched.get(root) {
                Some(launched) if launched.task == node.task => {
                    launch.engine_bodies.get(root).cloned()?
                }
                _ => onetaskgraph_core::Sha256Digest::of(node.task.as_deref()?.as_bytes()),
            };
            Some((node.id.clone(), digest))
        })
        .collect()
}

/// The snapshot one publish hands the worker, or `None` for a launch naming no project.
fn snapshot_of(
    paths: &RunPaths,
    launch: &LaunchRecord,
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    claim: Claim,
    driver: DriverWrite,
) -> Option<Snapshot> {
    let Ok(project) = launch.project.parse::<QualifiedId>() else {
        return None;
    };
    // A draft being restacked or readjusted is projected as the settlement it started
    // from, and a deferred verdict as the review draft it will read as: neither its
    // merge's head, its session nor its unread verdict is the board's to hold, so a
    // clean restack, a clean readjustment and a verdict read write no task.
    let mut statuses = statuses.clone();
    for node in state.restacking.keys() {
        statuses.insert(node.clone(), NodeStatus::Done);
    }
    let mut outcomes = state.outcomes.clone();
    for outcome in outcomes.values_mut() {
        if outcome == crate::vcs::REVIEW_DRAFTED_UNCHECKED {
            crate::vcs::REVIEW_DRAFTED.clone_into(outcome);
        }
    }
    let mut dispatches = dispatches(state);
    dispatches.retain(|node, _| !state.restacking.contains_key(node));
    let review = Review {
        author_draft: launch.writeback.author_draft_for(project.source()),
        column: ReviewColumn::Unasked,
    };
    Some(Snapshot {
        previous: state
            .recalled
            .iter()
            .rev()
            .filter(|event| {
                event.source == crate::event::Source::Pipeline
                    && event.kind.0 == crate::journal::PipelineKind::DriverTakenOver.as_str()
            })
            .find_map(|event| {
                serde_json::from_value::<crate::payload::DriverTakenOver>(Value::Object(
                    event.payload.clone(),
                ))
                .ok()
            })
            .map(|taken| taken.previous),
        project,
        dir: paths.dir.join("writeback"),
        nodes: all_nodes(state),
        statuses,
        outcomes,
        landings: state.landings.clone(),
        landing_commits: state.landing_commits.clone(),
        change_urls: state.change_urls.clone(),
        stated_landings: state.stated_landings.clone(),
        settlements: state
            .board_settlements
            .iter()
            .map(|(node, settled)| (node.clone(), Value::Object(settled.clone())))
            .collect(),
        superseded: state.superseded.clone(),
        reworks: reworks_of(state),
        continued_metadata: continued_metadata(paths, launch, state),
        authored: launch.authored.clone(),
        inputs: launch.inputs.clone(),
        engine_bodies: engine_bodies(launch, state),
        project_metadata: state
            .plan
            .as_ref()
            .map(|plan| {
                let mut metadata = BTreeMap::from([
                    (
                        "onepipeline.schema_version".into(),
                        json!(plan.schema_version),
                    ),
                    ("onepipeline.concurrency".into(), json!(plan.concurrency)),
                ]);
                if let Some(goal) = &plan.goal {
                    metadata.insert("onepipeline.goal".into(), json!(goal));
                }
                if let Some(name) = &plan.name {
                    metadata.insert(
                        "onepipeline.name".into(),
                        json!(crate::publicid::name_on_store(launch, name)),
                    );
                }
                // As launched: each end names its lineage's root, which is the id the
                // store's own item for that lineage carries whatever retried it.
                if !plan.export_edges.is_empty() {
                    metadata.insert("onepipeline.export_edges".into(), json!(plan.export_edges));
                }
                metadata
            })
            .unwrap_or_default(),
        claim,
        review,
        dispatches,
        driver,
        term_scope: crate::boundary::of_run(&crate::boundary::plan_now(state)).scope,
    })
}

/// Each node whose dispatch has a session open and has not settled, with what its item's
/// `onepipeline.dispatch` says: the branch the session works on, the base it opened against
/// and when it opened — off the session's own `session-opened`, the last session for the node,
/// and the first record of that session the journal holds: one open is journalled twice, as
/// the dispatch relays it and as `onevcs` streams it, each with its own stamp, and taking the
/// later record would move `opened_at` — and write the item again — for a session that never
/// changed.
///
/// A session that named no base, or a record carrying no time, is left out rather than
/// written half: a host that pins the node needs the branch and the base together.
fn dispatches(state: &RunState) -> BTreeMap<String, crate::continuation::StoredDispatch> {
    let open = state.sessions_in_flight();
    if open.is_empty() {
        return BTreeMap::new();
    }
    // Folded as each `session-opened` arrives — `RunState::sessions_opened` — rather
    // than read out of the run's history on every publish.
    open.into_iter()
        .filter_map(|(node, session)| {
            let opened = state.sessions_opened.get(&node)?;
            let dispatch = crate::continuation::StoredDispatch {
                branch: session.branch().as_str().to_owned(),
                base: opened.base.as_str().to_owned(),
                opened_at: opened.at.clone(),
            };
            Some((node, dispatch))
        })
        .collect()
}

impl Writeback {
    /// Whether the worker has a failed projection the planner has not been told
    /// about.
    ///
    /// What the reconcile loop waits on. The worker runs on a thread of its own,
    /// so a projection fails without anything about this run changing — and a
    /// loop that only woke for its own state would leave a board reported behind
    /// until something else happened to it.
    pub fn has_unprojected(&self) -> bool {
        let (lock, _) = &*self.pending;
        lock.lock()
            .is_ok_and(|pending| !pending.unprojected.is_empty())
    }

    /// Take the projections that failed since this was last asked, clearing them.
    ///
    /// Draining rather than reading: each failure is the planner's to hear once,
    /// and the caller raises it. A worker that recovers does not withdraw one —
    /// what it says is that the board was behind, which stays true.
    pub fn take_unprojected(&self) -> Vec<Unprojected> {
        let (lock, _) = &*self.pending;
        lock.lock()
            .map(|mut pending| std::mem::take(&mut pending.unprojected))
            .unwrap_or_default()
    }

    /// Close the run out on the board: let the worker take what the run published last, hand
    /// it the closeout snapshot, and give it one bounded window to land it.
    ///
    /// The pass that settles a run's last node publishes that settlement and then, a few
    /// records later, the closeout. An idle worker that had not yet been scheduled to take the
    /// first when the second was queued carried both as one attempt, and one that had, as two
    /// — so what a run's ending cost the store, and what its projection record says of it,
    /// turned on which of two threads the host ran first. So an idle worker takes what is
    /// pending before the closeout snapshot is queued, and it is always two.
    ///
    /// Only an idle one: a worker inside an attempt, or waiting out a failed one's retry
    /// interval, has what it is pending superseded by the closeout as it always had, since
    /// waiting on it is waiting on the store. And inside the one window the landing has, so
    /// nothing here holds the run's settlement longer than it ever could be held.
    pub fn close_out(
        &self,
        paths: &RunPaths,
        launch: &LaunchRecord,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
    ) {
        if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_STATUS_REPAIR_CLOSEOUT_GATE") {
            eprintln!("{error}");
        }
        crate::timescale::scheduled("deadline:close-out", CLOSEOUT_WAIT);
        let deadline = crate::timescale::deadline_now() + CLOSEOUT_WAIT;
        if !self.is_retired() {
            self.closing_out_until(deadline, |pending| {
                pending.latest.is_some() && pending.worker == WorkerState::Idle
            });
            self.publish_closeout(paths, launch, state, statuses);
            // Let one already-running real copy reach its own deadline before the process
            // exits. This keeps a completed run from racing a person's next store call,
            // while the hard call limit preserves write-back's latency boundary.
            self.closing_out_until(deadline, Pending::unlanded);
            // The run's home, marked `done` once the run has reached the success ending and
            // never again once its journal records the call: entry 134. The closure thread
            // makes the call once this projection has landed, inside the closures' window below.
            if crate::hooks::succeeded(statuses) && !crate::home::recorded(paths) {
                if let Ok(home) = launch.project.parse() {
                    self.settle_home(home);
                }
            }
        }
        // And the closures still owed — whoever holds the project's board, the issues this
        // run's own landings closed are this run's. A run every node of which has settled has
        // nothing to adopt it again, so its closures get a window of their own, bounded by
        // [`CLOSURES_CLOSEOUT_WAIT`]: a board paces its writes, and a landing closing a few
        // issues outlasts the projection's window by that alone. A run stopped before it
        // settled gets the shared window; one still being called when its window ends has no
        // record, so the next adoption makes it.
        let closures = if crate::graph::is_terminal(statuses) {
            crate::timescale::scheduled("deadline:closures-close-out", CLOSURES_CLOSEOUT_WAIT);
            deadline.max(crate::timescale::deadline_now() + CLOSURES_CLOSEOUT_WAIT)
        } else {
            deadline
        };
        self.closing_out_until(closures, Pending::closing_owed);
    }

    /// Owe the closures of one landing, unless this driver already owes or has made them.
    ///
    /// Answers whether it was queued. Never waits: the call is the closure thread's.
    pub(crate) fn close_landing(&self, landing: crate::closures::Landing) -> bool {
        let fresh = self
            .closures_owed
            .lock()
            .is_ok_and(|mut owed| owed.insert(landing.commit().to_owned()));
        if !fresh {
            return false;
        }
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            pending.closures.push_back(landing);
            ready.notify_all();
        }
        true
    }

    /// Owe the run's home its `done`, unless this driver already owes or has made it.
    ///
    /// Answers whether it was queued. Never waits: the call is the closure thread's.
    pub(crate) fn settle_home(&self, home: QualifiedId) -> bool {
        if self
            .home_owed
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return false;
        }
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            pending.home = HomeWork::Owed(home);
            ready.notify_all();
        }
        true
    }

    /// Whether a closure call, or the home's, has finished whose record the loop has not
    /// journalled: what the reconcile loop's wait is woken by, as it is by a failed projection.
    pub(crate) fn has_closed(&self) -> bool {
        let (lock, _) = &*self.pending;
        lock.lock().is_ok_and(|pending| {
            !pending.closed.is_empty() || matches!(pending.home, HomeWork::Answered(_))
        })
    }

    /// Take the record of the home's call, once it has finished.
    pub(crate) fn take_homed(&self) -> Option<crate::payload::HomeStatus> {
        let (lock, _) = &*self.pending;
        lock.lock()
            .ok()
            .and_then(|mut pending| match std::mem::take(&mut pending.home) {
                HomeWork::Answered(record) => Some(record),
                other => {
                    pending.home = other;
                    None
                }
            })
    }

    /// Take the records of the closure calls that finished since this was last asked.
    pub(crate) fn take_closed(&self) -> Vec<crate::payload::LandingClosures> {
        let (lock, _) = &*self.pending;
        lock.lock()
            .map(|mut pending| std::mem::take(&mut pending.closed))
            .unwrap_or_default()
    }

    /// Enter the closeout phase, and wait until `busy` no longer holds or `deadline` passes.
    fn closing_out_until(&self, deadline: Instant, busy: impl Fn(&Pending) -> bool) {
        let (lock, ready) = &*self.pending;
        let Ok(mut pending) = lock.lock() else { return };
        pending.phase = RunPhase::ClosingOut;
        ready.notify_all();
        while busy(&pending) && crate::timescale::deadline_now() < deadline {
            let wait = deadline.saturating_duration_since(crate::timescale::deadline_now());
            let Ok((next, _)) = ready.wait_timeout(pending, crate::timescale::deadline_slice(wait))
            else {
                return;
            };
            pending = next;
        }
    }

    /// The run is being driven again after a close-out, so the retry schedule the
    /// close-out suspends goes back on.
    ///
    /// A driver that finds a queued edit on its way out applies it and goes on
    /// driving the run, which puts it back in the phase where a failed projection
    /// waits out its growing interval rather than being retried inside a bounded
    /// window that has ended.
    pub fn driving_again(&self) {
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            pending.phase = RunPhase::Running;
            ready.notify_all();
        }
    }
}

impl Drop for Writeback {
    fn drop(&mut self) {
        let (lock, ready) = &*self.pending;
        if let Ok(mut pending) = lock.lock() {
            pending.phase = RunPhase::Stopping;
            // Every waiter, because two of them wait on this one condition: the worker
            // idle between snapshots, and the worker waiting out a retry interval that
            // grows into the tens of seconds. Waking one of the two would leave whichever
            // it was not sitting on a stop it has already been told about.
            ready.notify_all();
        }
        // Deliberately no join: a store call is outside the run's failure and latency
        // boundary, and waiting for it here would turn write-back into run settlement.
    }
}

/// How long the copy is allowed per item, as the run's launch record names.
///
/// Off the launch record rather than this process's environment, so a driver a fresh
/// `adopt` starts uses the recorded budget, including an explicit adoption override.
/// A record written before the field existed names none and uses the shipped default.
fn per_item_budget(launch: &LaunchRecord) -> NonZeroU64 {
    launch
        .item_budget()
        .unwrap_or_else(crate::cli::default_writeback_item_budget)
}

/// The directory the run's store is configured from: the launch record's own, which is
/// where `onepipeline start` read its plan, and this process's where a record written before
/// the field existed names none.
fn launch_dir(launch: &LaunchRecord) -> PathBuf {
    if launch.dir.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        launch.dir.clone()
    }
}

/// How long a driver waits for its first projection before it dispatches: the copy deadline of
/// the snapshot it queued for that projection.
///
/// Counted off what was queued rather than off the queue itself, because the worker may already
/// have taken that snapshot to project it by the time the driver asks. Read off the queue then,
/// the count would be zero and the wait the floor, dispatching inside the deadline a large plan's
/// copy still runs under.
fn launch_wait(per_item: NonZeroU64, pending: &Pending) -> Duration {
    Deadline::Write {
        per_item,
        items: pending.queued_items,
    }
    .within()
}

/// The file in the run's directory a driver's worker holds locked for the whole of each
/// attempt, from its first store call to its record.
///
/// An attempt's writes land in the store before the landed baseline says so, and a stop's
/// release reads only the baseline: an item the worker created for a live `add` and had not
/// yet recorded is one no id the run holds can find again. A driver ended inside that window
/// left the item `queued` on the board, released by nothing. A stop therefore takes this lock
/// before it signals the driver — see [`hold_landing`] — so the attempt in flight lands whole
/// first, and the next one cannot start.
const LANDING_LOCK_FILE: &str = "writeback-landing.lock";

/// How often a stop looks again at a lock an attempt in flight holds.
const LANDING_POLL: Duration = Duration::from_millis(50);

fn landing_lock(run_dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(run_dir.join(LANDING_LOCK_FILE))
}

/// Hold the run's write-back still for a `stop`: wait for the driver's attempt in flight to
/// land and be recorded, and keep the next from starting for as long as the answer is held.
///
/// Taken before the driver is signalled and held across [`release_stopped`], so the release
/// reads a baseline naming every item the driver wrote. The wait is bounded by what one
/// attempt carrying every lineage of the run is allowed, and said on standard error while it
/// lasts; past it, or where the lock cannot be taken at all, the stop goes on unheld, as a
/// stop did before the lock existed, and says so. `None` is that: nothing is held.
pub(crate) fn hold_landing(paths: &RunPaths, launch: &LaunchRecord) -> Option<std::fs::File> {
    // A launch naming no project has no write-back to wait for.
    if launch.project.parse::<QualifiedId>().is_err() {
        return None;
    }
    let file = match landing_lock(&paths.dir) {
        Ok(file) => file,
        // llmlint: ignore-block[changed_behavior_has_e2e] a run directory the stopping process
        // cannot open a file in is one whose `run-stopped` it cannot journal either, so the
        // stop fails a moment later whatever this arm does; no journey arranges it.
        Err(error) => {
            eprintln!(
                "onepipeline: run '{}': the write-back's {LANDING_LOCK_FILE} cannot be opened \
                 ({error}); the driver is stopped without waiting for a projection it may be \
                 landing",
                paths.run
            );
            return None;
        } // llmlint: ignore-end[changed_behavior_has_e2e]
    };
    // The bound is sized only once an attempt is found holding the lock. Sizing it folds the
    // run's journal, and a stop of a run nothing is landing for — every run a teardown of a
    // host-sized root stops — takes the lock at once and must read nothing more than it did
    // before the lock existed.
    let mut waiting: Option<(Duration, Instant)> = None;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock)
                if waiting.is_none_or(|(_, until)| Instant::now() < until) =>
            {
                if waiting.is_none() {
                    let bound = Deadline::Write {
                        per_item: per_item_budget(launch),
                        items: crate::checkpoint::Projected::open(paths).statuses().len(),
                    }
                    .within();
                    eprintln!(
                        "onepipeline: run '{}': waiting up to {} seconds for the write-back's \
                         projection in flight to land before its driver is stopped",
                        paths.run,
                        bound.as_secs()
                    );
                    waiting = Some((bound, Instant::now() + bound));
                }
                let _waiting = crate::spans::span("wait:write-back-landing");
                std::thread::sleep(LANDING_POLL);
            }
            // llmlint: ignore-block[changed_behavior_has_e2e] an attempt holds the lock no longer
            // than its own store deadlines, each of which cancels the call it bounds, so a
            // journey reaching this arm would have to hold one store call past the sixty-second
            // floor: the cancellation `writeback_budget` already drives.
            Err(error) => {
                eprintln!(
                    "onepipeline: run '{}': the write-back's projection in flight could not be \
                     waited out ({error}); its driver is stopped anyway, and an item it was \
                     creating may be left claimed",
                    paths.run
                );
                return None;
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        }
    }
}

/// Release what a run a `stop` ended had claimed and never started: one projection, in the
/// stopping process, carrying exactly the unstarted nodes the landed baseline says are
/// `queued` and writing each of them `todo`.
///
/// A stopped driver takes no closeout of its own — the stop's signal ends it where it stands —
/// so this is the closeout's release, made by the verb that ended it. Best effort like every
/// projection: bounded by the same command deadlines, appended to the same record, and a
/// failure is said on this process's standard error and changes nothing about the stop. A
/// driver that adopts the run claims those nodes again before its first dispatch.
pub(crate) fn release_stopped(paths: &RunPaths, launch: &LaunchRecord) {
    // A launch naming no project has nothing on any store to release.
    if launch.project.parse::<QualifiedId>().is_err() {
        return;
    }
    // The stopping process asks the store for the release, so what it asks is the run's.
    crate::storeops::attach(&paths.dir);
    let store = Store::at(launch_dir(launch));
    let state = crate::checkpoint::Projected::open(paths);
    let statuses = state.statuses();
    let driver = DriverWrite::Release {
        run: crate::publicid::on_store(launch),
        host: launch.host.clone(),
    };
    let Some(snapshot) = snapshot_of(paths, launch, &state, &statuses, Claim::Released, driver)
    else {
        return;
    };
    // A rate limit the driver was waiting out binds this process too: the release asks the store
    // nothing before the wait the store named has passed. It waits that out where the wait ends
    // inside the release's own deadline, and otherwise leaves the claim standing and says so,
    // rather than holding a stop for as long as a limiter likes.
    // llmlint: ignore-block[changed_behavior_has_e2e] both sides of the bound are driven end to
    // end by `store::a_stop_inside_a_rate_limit_wait_releases_only_once_the_wait_has_passed` —
    // a wait served and then released, and one past the bound left standing. The bound decides
    // only whether the rest of the wait is served before the release; the release after it is
    // the attempt the block below covers, under its own copy deadline, so a wait that fits and a
    // release that then runs long take no line those journeys and that block do not reach.
    let kept = AskedWait::kept(&paths.dir);
    if let Kept::Unreadable(why) = &kept {
        eprintln!(
            "onetaskgraph write-back did not release the nodes this stopped run never started \
             for '{}': {why}; it may hold a wait the store asked for that has not passed, so no \
             store call is made until it can be read or is repaired",
            snapshot.project
        );
        return;
    }
    if let Kept::Left(left) = kept {
        let bound = Deadline::Write {
            per_item: per_item_budget(launch),
            items: snapshot.lineages().len(),
        }
        .within();
        if left > bound {
            eprintln!(
                "onetaskgraph write-back did not release the nodes this stopped run never started \
                 for '{}': the store asked to be left alone for {} seconds more, longer than the \
                 release may wait; a driver that adopts the run projects them",
                snapshot.project,
                left.as_secs()
            );
            return;
        }
        // Named for the profile like every wait here; the wait itself is driven by the journey
        // the block above names, and the naming is the one `spans::span` call `profiling`
        // drives for the other waits, so a profiled run of that journey would prove a label and
        // nothing more.
        let _waiting = crate::spans::span("wait:store-asked");
        crate::timescale::sleep("wait:store-asked", left);
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // Read once the wait is served, because reading it can ask the store for the home's members.
    let mut baseline = Baseline::load(
        &paths.dir,
        &snapshot.project,
        &plan_sources(&snapshot),
        || member_sources(&store, &snapshot.project),
    );
    // A stop after natural closeout is the same release boundary. An unreadable
    // local claim grants no reuse; the normal ownership read still validates the store.
    if let DriverWrite::Release { run, host } = &snapshot.driver {
        if crate::continuation::claim_of(
            snapshot.project.as_str(),
            &baseline.landed.project_metadata,
        )
        .is_ok_and(|claim| claim.is_some_and(|claim| claim.is_released() && claim.names(run, host)))
        {
            baseline.repaired.extend(
                plan_sources(&snapshot)
                    .into_iter()
                    .map(|source| (Claim::Released, source)),
            );
        }
    }
    let at = crate::sys::now_rfc3339();
    // On the clock its deadlines are measured on, so a record's duration agrees with them.
    let started = crate::timescale::deadline_now();
    // llmlint: ignore-block[changed_behavior_has_e2e] a stop whose release outlasts its deadline
    // takes exactly the lines below that a refused release takes: the deadline cancels the copy
    // and answers `Err`, and the attempt is recorded and said on stderr as any failure is. Those
    // lines are driven end to end by
    // `delivers::a_stop_whose_release_the_store_refuses_still_stops_and_says_so`, which asserts
    // the stop's answer, its stderr and the failed record line. The one timeout-specific branch
    // is the deadline's cancellation, driven by
    // `writeback_budget::an_update_held_past_a_tiny_budget_is_cancelled_and_the_refusal_names_the_arithmetic`
    // and `delivers::a_first_projection_held_past_its_deadline_does_not_hold_back_the_first_dispatch`.
    // A journey holding a `stop` past the sixty-second floor would spend that minute on no line
    // those three do not already reach.
    let attempted = crate::storeops::about(
        crate::storeops::Scope::Release { projection_at: &at },
        || {
            project(
                &store,
                &mut None,
                per_item_budget(launch),
                &snapshot,
                &mut baseline,
                Scope::Release,
            )
        },
    );
    append_record(
        &paths.dir,
        &ProjectionRecord::of(
            at,
            &snapshot.project,
            crate::timescale::deadline_since(started),
            &attempted,
        ),
    );
    if let Err(failed) = attempted.result {
        if let Some(wait) = failed.wait {
            AskedWait::record(&paths.dir, wait);
        }
        eprintln!(
            "onetaskgraph write-back could not release the nodes this stopped run never started \
             for '{}': {}",
            snapshot.project,
            failed.said()
        );
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// How many consecutive overruns of one store call stop the projection's timer: the attempt
/// whose call overruns this many times in a row is recorded as a `deadline-overrun` refusal.
const OVERRUNS_TO_STOP: u32 = 4;
/// The kind the refusal that stops an overrun streak is recorded under, beside class `refused`.
pub(crate) const DEADLINE_OVERRUN: &str = "deadline-overrun";

/// A call an attempt waits on under a deadline, whose overruns [`Overruns`] counts: one of the
/// store's operations, or opening the store itself, which no record line counts as a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Deadlined {
    Store(StoreCall),
    /// Building the attempt's store, or checking that a retained one still reads as it did.
    Open,
}

impl Deadlined {
    /// The name its refusal carries.
    fn as_str(self) -> &'static str {
        match self {
            Self::Store(call) => call.as_str(),
            Self::Open => STORE_OPEN,
        }
    }
}

impl std::fmt::Display for Deadlined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How many times over its [`Deadline`] a call is allowed: the deadline itself, then doubled by
/// each consecutive overrun of it, and capped at eight times — what the fourth attempt gets, and
/// every attempt after the stop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stretched {
    #[default]
    Once,
    Twice,
    Fourfold,
    Eightfold,
}

impl Stretched {
    /// What a call that has overrun `overruns` times in a row is given next.
    fn after(overruns: u32) -> Self {
        match overruns {
            0 => Self::Once,
            1 => Self::Twice,
            2 => Self::Fourfold,
            _ => Self::Eightfold,
        }
    }

    fn times(self) -> u32 {
        match self {
            Self::Once => 1,
            Self::Twice => 2,
            Self::Fourfold => 4,
            Self::Eightfold => 8,
        }
    }
}

/// How far over its deadline each call is allowed this attempt: [`Stretched::Once`] for every
/// call [`Overruns`] does not name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stretch(BTreeMap<Deadlined, Stretched>);

impl Stretch {
    fn factor(&self, call: Deadlined) -> Stretched {
        self.0.get(&call).copied().unwrap_or_default()
    }
}

/// One store call's run of consecutive overruns.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OverrunStreak {
    /// How many in a row, the first being 1.
    count: u32,
    /// When the attempt holding the first of them started, as its record stamps it.
    began: String,
    /// The deadlines they outlasted, summed: how long the store was asked for in vain.
    elapsed: Duration,
}

/// What one overrun came to, for the driver's log and the stop's refusal.
struct Overrun {
    call: Deadlined,
    streak: OverrunStreak,
    /// The deadline the next attempt's call gets.
    next: Duration,
}

impl Overrun {
    /// Whether this one stops the timer: the [`OVERRUNS_TO_STOP`]th in a row, or any after it.
    fn stopped(&self) -> bool {
        self.streak.count >= OVERRUNS_TO_STOP
    }
}

/// The overrun streak of every store call a driven worker makes, which turns a call that never
/// finishes inside its deadline from a retry every interval for ever into a failure of its own.
///
/// Each consecutive overrun of one call doubles that call's next deadline — 2, 4, then 8 times
/// the [`Deadline`] it would get — and the [`OVERRUNS_TO_STOP`]th is recorded as a refusal of
/// kind [`DEADLINE_OVERRUN`], which nothing asks again on a timer: the projection is attempted
/// again when the run's graph changes, at the capped deadline, and an overrun there is refused
/// again at once. A call that answers inside its deadline, landed or failed for another reason,
/// ends its streak and its stretch. A failure that is no overrun is retried as it always was.
#[derive(Default)]
struct Overruns {
    streaks: BTreeMap<Deadlined, OverrunStreak>,
    /// The calls whose stop has been raised with the planner: a later overrun of one is a
    /// refusal of the projection it already stopped — nothing it carried has landed since — so
    /// it raises nothing more until that call answers inside its deadline.
    raised: BTreeSet<Deadlined>,
}

impl Overruns {
    fn stretch(&self) -> Stretch {
        Stretch(
            self.streaks
                .iter()
                .map(|(call, streak)| (*call, Stretched::after(streak.count)))
                .collect(),
        )
    }

    /// Fold one attempt in: end the streak of every call that answered, and count the one that
    /// overran — recording the stopping overrun as the refusal it is, before its line is written.
    fn observe(&mut self, at: &str, attempted: &mut Attempted) -> Option<Overrun> {
        for call in &attempted.returned {
            self.streaks.remove(call);
            self.raised.remove(call);
        }
        let Err(failed) = &mut attempted.result else {
            return None;
        };
        let overran = failed.overran.as_deref().copied()?;
        let streak = self
            .streaks
            .entry(overran.call)
            .or_insert_with(|| OverrunStreak {
                count: 0,
                began: at.to_owned(),
                elapsed: Duration::ZERO,
            });
        streak.count = streak.count.saturating_add(1);
        streak.elapsed = streak.elapsed.saturating_add(overran.within);
        let stopped = streak.count >= OVERRUNS_TO_STOP;
        let next = overran
            .base
            .saturating_mul(Stretched::after(streak.count).times());
        if stopped {
            failed.reason = format!(
                "{}; {} overran its deadline {} consecutive times, {} seconds in all since {}, \
                 so it is not attempted again until the run's graph changes, and then within \
                 {} seconds — give the copy more room with `--writeback-item-budget <seconds>` \
                 on `onepipeline start` or `onepipeline adopt`",
                failed.reason,
                overran.call,
                streak.count,
                streak.elapsed.as_secs(),
                streak.began,
                next.as_secs()
            );
            failed.classified = Some(Classified {
                class: FailureClass::Refused,
                kind: DEADLINE_OVERRUN.to_owned(),
            });
            failed.wait = None;
        }
        Some(Overrun {
            call: overran.call,
            streak: streak.clone(),
            next,
        })
    }

    /// Whether the planner is to hear of this stop: not where it already heard of `call`
    /// stopping and the call has not answered since.
    fn raise(&mut self, call: Deadlined) -> bool {
        self.raised.insert(call)
    }
}

/// The run of consecutive failed attempts in progress, of any kind: how many, and when the
/// first started.
struct FailingStreak {
    count: NonZeroU32,
    began: String,
}

/// Where the worker's attempts stand, which decides what the next outcome prints.
///
/// One value, because these are mutually exclusive: a projection is landing, or it is part-way
/// through a streak of failures the schedule retries, or the store refused its last attempt.
/// A landing after either of the other two is a recovery, and a retried failure after a
/// refusal starts a streak of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    Landing,
    /// The consecutive failures of the retried streak in progress, the first being 1.
    Failing(NonZeroU32),
    Refused,
}

fn worker(
    store: Store,
    run_dir: PathBuf,
    per_item: NonZeroU64,
    pending: Arc<(Mutex<Pending>, Condvar)>,
) {
    let mut standing = Standing::Landing;
    let mut overruns = Overruns::default();
    let mut failing: Option<FailingStreak> = None;
    let mut retained = None;
    // What this run has already put on the board, which every attempt carries the difference
    // from — read once, off the file the launch seeded or the driver before this one left.
    let mut baseline: Option<Baseline> = None;
    let mut repair_snapshot: Option<Snapshot> = None;
    loop {
        let snapshot = {
            let (lock, ready) = &*pending;
            let mut state = match lock.lock() {
                Ok(state) => state,
                Err(_) => return,
            };
            // At rest: every snapshot handed it has been attempted. Said on a journey's clock,
            // as a wait with no length of its own, so a journey reads the worker coming to rest
            // rather than guessing it from a quiet stretch.
            if state.latest.is_none() {
                crate::timescale::scheduled("wait:write-back-idle", Duration::ZERO);
            }
            while state.latest.is_none() && state.phase != RunPhase::Stopping {
                if let (Some(due), Some(snapshot)) = (
                    baseline.as_ref().and_then(|baseline| baseline.repair_retry),
                    repair_snapshot.as_ref(),
                ) {
                    let left = due.saturating_duration_since(crate::timescale::now());
                    if left.is_zero() {
                        state.latest = Some(snapshot.clone());
                        break;
                    }
                    state = match ready.wait_timeout(state, crate::timescale::slice(left)) {
                        Ok((state, _)) => state,
                        Err(_) => return,
                    };
                } else {
                    state = match ready.wait(state) {
                        Ok(state) => state,
                        Err(_) => return,
                    };
                }
            }
            if state.phase == RunPhase::Stopping && state.latest.is_none() {
                return;
            }
            state.worker = WorkerState::Working;
            state.refused = None;
            let taken = state
                .latest
                .take()
                .expect("the worker was woken by a snapshot");
            // A closeout waits for this take before it queues its own snapshot.
            ready.notify_all();
            taken
        };
        // Every attempt honours a wait the run's directory keeps — one an earlier process
        // recorded, the driver an adoption displaced or a stop's release, as well as its own —
        // and asks the store nothing on a kept wait it cannot read, which may be one that has
        // not passed: it says so once, and looks again until the file reads or is repaired.
        let mut said_unreadable = false;
        loop {
            let interval = match AskedWait::kept(&run_dir) {
                Kept::Nothing => break,
                Kept::Left(left) => left,
                Kept::Unreadable(why) => {
                    if !said_unreadable {
                        eprintln!(
                            "onetaskgraph write-back for '{}': {why}; it may hold a wait the \
                             store asked for that has not passed, so no store call is made \
                             until it can be read or is repaired",
                            snapshot.project
                        );
                        said_unreadable = true;
                    }
                    UNREADABLE_WAIT_RECHECK
                }
            };
            {
                let (lock, ready) = &*pending;
                if let Ok(mut state) = lock.lock() {
                    state.waiting_on_store = true;
                    ready.notify_all();
                }
            }
            if !should_retry_after(&pending, Interval::Asked(interval)) {
                return;
            }
        }
        let baseline = baseline.get_or_insert_with(|| {
            Baseline::load(
                &run_dir,
                &snapshot.project,
                &plan_sources(&snapshot),
                || member_sources(&store, &snapshot.project),
            )
        });
        // A failpoint, so a journey can hold one settlement off the store.
        if let Err(error) = crate::ordering::settlement_projecting(snapshot.settlements.keys()) {
            eprintln!("{error}");
        }
        // And one, so a journey can hold one dispatch's projection until its node has settled.
        if let Err(error) = crate::ordering::dispatch_projecting(
            snapshot
                .statuses
                .iter()
                .filter(|(node, status)| {
                    **status == NodeStatus::Running && !snapshot.settlements.contains_key(*node)
                })
                .map(|(node, _)| node),
        ) {
            eprintln!("{error}");
        }
        let landing = landing_lock(&run_dir).and_then(|file| {
            let _waiting = crate::lockwaits::waiting(&run_dir.join(LANDING_LOCK_FILE));
            file.lock().map(|()| file)
        });
        // llmlint: ignore-block[changed_behavior_has_e2e] a run directory the driver cannot open a
        // file in is one it cannot write this attempt's record into either, a line below; the
        // arm only says so and lands the attempt as one did before the lock existed, and no
        // journey arranges a run directory its own driver cannot write.
        if let Err(error) = &landing {
            eprintln!(
                "onetaskgraph write-back for '{}' could not hold {LANDING_LOCK_FILE}: {error}; \
                 a stop made while this attempt lands may not release what it writes",
                snapshot.project
            );
        } // llmlint: ignore-end[changed_behavior_has_e2e]
        let at = crate::sys::now_rfc3339();
        // On the clock its deadlines are measured on, so a record's duration agrees with them.
        let started = crate::timescale::deadline_now();
        // Each operation this attempt asks for is counted against it, by the stamp its
        // projection record carries.
        let stretch = overruns.stretch();
        let mut attempted = crate::storeops::about(
            crate::storeops::Scope::WriteBack { projection_at: &at },
            || {
                project_guarded(
                    &store,
                    &mut retained,
                    per_item,
                    &snapshot,
                    baseline,
                    Scope::Driven,
                    ProjectionControl {
                        stretch: &stretch,
                        retirement: Some(&pending),
                    },
                )
            },
        );
        repair_snapshot = baseline.repair_retry.map(|_| snapshot.clone());
        // Before the line is written, so the overrun that stops the timer is recorded as the
        // refusal it is.
        let overrun = overruns.observe(&at, &mut attempted);
        let ended = failing.take();
        if attempted.result.is_err() {
            failing = Some(match &ended {
                Some(streak) => FailingStreak {
                    count: streak.count.saturating_add(1),
                    began: streak.began.clone(),
                },
                None => FailingStreak {
                    count: NonZeroU32::MIN,
                    began: at.clone(),
                },
            });
        }
        append_record(
            &run_dir,
            &ProjectionRecord::of(
                at,
                &snapshot.project,
                crate::timescale::deadline_since(started),
                &attempted,
            ),
        );
        drop(landing);
        let Attempted {
            items,
            result: attempt,
            ..
        } = attempted;
        {
            let (lock, ready) = &*pending;
            if let Ok(mut state) = lock.lock() {
                state.attempts = state.attempts.saturating_add(1);
                ready.notify_all();
            }
        }
        if let Some(streak) = &failing {
            say_streak(&snapshot.project, streak, overrun.as_ref());
        }
        match attempt {
            Ok(_) => {
                if let Some(ended) = ended {
                    eprintln!(
                        "onetaskgraph write-back recovered for '{}' after {} failed {} since {}",
                        snapshot.project,
                        ended.count,
                        if ended.count == NonZeroU32::MIN {
                            "attempt"
                        } else {
                            "attempts"
                        },
                        ended.began
                    );
                }
                standing = Standing::Landing;
                let (lock, _) = &*pending;
                if let Ok(mut state) = lock.lock() {
                    state.waiting_on_store = false;
                    state.standing_refusal = None;
                    state.last_success = Some(snapshot.clone());
                    if state.phase == RunPhase::Stopping && state.latest.is_none() {
                        return;
                    }
                }
            }
            Err(failed) if failed.refused() => {
                // Reported on every refused attempt, which is at most once per graph the run
                // publishes: nothing here asks again on a timer, so there is no streak of
                // retries for a line per attempt to bury. The line says so, because whether
                // to expect another attempt is an operator's next question. An overrun that
                // stopped the timer has already said so, in its own line.
                let stopped = overrun.as_ref().filter(|overrun| overrun.stopped());
                if stopped.is_none() {
                    eprintln!(
                        "onetaskgraph write-back failed for '{}': {}; the store refused it, so \
                         it is not attempted again on a timer — the projection will be \
                         attempted again when the run's graph next changes",
                        snapshot.project,
                        failed.said()
                    );
                }
                // A stop is raised with the planner once for the projection it stopped, not
                // again for each later graph that changes nothing the stopped call carries.
                let raise = stopped.is_none_or(|stopped| overruns.raise(stopped.call));
                standing = Standing::Refused;
                let (lock, _) = &*pending;
                if let Ok(mut state) = lock.lock() {
                    state.waiting_on_store = false;
                    state.standing_refusal = Some(failed.said());
                    if raise {
                        state.unprojected.push(Unprojected {
                            work: UnprojectedWork::Projection,
                            project: snapshot.project.clone(),
                            items,
                            reason: failed.reason,
                            classified: failed.classified,
                        });
                    }
                    // The same graph published while it was being refused is the same refusal.
                    if state.latest.as_ref() == Some(&snapshot) {
                        state.latest = None;
                    }
                    state.refused = Some(snapshot);
                    if state.phase == RunPhase::Stopping && state.latest.is_none() {
                        return;
                    }
                }
            }
            Err(failed) => {
                let failures = match standing {
                    Standing::Failing(failures) => failures.saturating_add(1),
                    Standing::Landing | Standing::Refused => NonZeroU32::MIN,
                };
                let first = failures == NonZeroU32::MIN;
                standing = Standing::Failing(failures);
                // A store that said how long to leave it alone is left alone that long: no
                // call of any kind reaches it before then — not on the schedule, not for a
                // snapshot published meanwhile, and not at closeout. One that said nothing is
                // asked again on the schedule.
                let asked = failed.wait;
                if let Some(wait) = asked {
                    AskedWait::record(&run_dir, wait);
                }
                if first {
                    // The one line on the driver's stderr that ever says a projection is in
                    // trouble, so it says what an operator's next question is: whether to
                    // expect another attempt in a moment or in a minute.
                    match asked {
                        Some(wait) => eprintln!(
                            "onetaskgraph write-back failed for '{}': {}; the store asked to \
                             be left alone for {} seconds, so nothing is asked of it before \
                             then, and further attempts are spaced out to {} seconds apart \
                             while it keeps failing",
                            snapshot.project,
                            failed.said(),
                            wait.as_secs(),
                            crate::timescale::scaled(RETRY_CEILING).as_secs()
                        ),
                        None => eprintln!(
                            "onetaskgraph write-back failed for '{}': {}; retrying, spacing \
                             further attempts out to {} seconds apart while it keeps failing",
                            snapshot.project,
                            failed.said(),
                            crate::timescale::scaled(RETRY_CEILING).as_secs()
                        ),
                    }
                }
                // How soon the planner hears of it, which is this sum and no deadline: the
                // surface is recorded one [`FIRST_RETRY_AFTER`] after the call that failed, and
                // the reconcile loop asks for it every `engine::CHANNEL_POLL`. A store that is
                // not there fails the first call outright — `onetaskgraph` cannot resolve a
                // root that is gone, and answers so in milliseconds — so [`command_floor`] is
                // no part of it: that is spent only by a call that has not returned, which is a
                // store answering slowly.
                let interval = match asked {
                    Some(wait) => Interval::Asked(wait),
                    None => Interval::Scheduled(retry_after(failures.get())),
                };
                {
                    let (lock, ready) = &*pending;
                    if let Ok(mut state) = lock.lock() {
                        state.waiting_on_store = true;
                        ready.notify_all();
                    }
                }
                if !should_retry_after(&pending, interval) {
                    return;
                }
                let (lock, ready) = &*pending;
                let Ok(mut state) = lock.lock() else { return };
                if first {
                    state.unprojected.push(Unprojected {
                        work: UnprojectedWork::Projection,
                        project: snapshot.project.clone(),
                        items,
                        reason: failed.reason,
                        classified: failed.classified,
                    });
                }
                if state.phase == RunPhase::Stopping {
                    return;
                }
                if state.latest.is_none() {
                    state.latest = Some(snapshot);
                    ready.notify_all();
                }
            }
        }
        let (lock, ready) = &*pending;
        if let Ok(mut state) = lock.lock() {
            state.worker = WorkerState::Idle;
            // The peer observes the completed record and idle worker together,
            // before the next snapshot or close-out can take this lock.
            if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_PROJECTION_IDLE_GATE") {
                eprintln!("{error}");
            }
            ready.notify_all();
        }
    }
}

/// Say how long the failing streak `streak` has run, on the driver's stderr: every overrun of
/// one call, with the deadline its next attempt gets, and every other failure whose count is a
/// power of two — so a streak of any length is stated, in a number of lines that grows only with
/// its logarithm.
fn say_streak(project: &QualifiedId, streak: &FailingStreak, overrun: Option<&Overrun>) {
    match overrun {
        Some(
            stopping @ Overrun {
                call,
                streak: overruns,
                next,
            },
        ) => {
            let count = overruns.count;
            let times = if count == 1 { "time" } else { "times" };
            if stopping.stopped() {
                eprintln!(
                    "onetaskgraph write-back for '{project}': {call} overran its deadline {count} \
                     consecutive {times} since {}, {} seconds in all; it is not retried until \
                     the run's graph changes, and then gets {} seconds",
                    overruns.began,
                    overruns.elapsed.as_secs(),
                    next.as_secs()
                );
            } else {
                eprintln!(
                    "onetaskgraph write-back for '{project}': {call} overran its deadline {count} \
                     consecutive {times} since {}; the next attempt gives it {} seconds",
                    overruns.began,
                    next.as_secs()
                );
            }
        }
        None if streak.count.is_power_of_two() => {
            let count = streak.count;
            eprintln!(
                "onetaskgraph write-back for '{project}': {count} consecutive {} since {}",
                if count == NonZeroU32::MIN {
                    "attempt has failed"
                } else {
                    "attempts have failed"
                },
                streak.began
            );
        }
        None => {}
    }
}

/// The closure thread: each owed landing's closures, oldest first, through
/// [`crate::closures::complete`], a transient failure asked again on the projection worker's
/// own retry schedule — [`retry_after`], kept through a close-out and ended by a stop. A
/// refusal, and a call that finished with an item failed, are records like any other, which
/// the reconcile loop journals and raises.
///
/// A landing still being asked about when the run stops is left with no record, so the next
/// adoption's catch-up makes its call.
///
/// The run's home, once owed, is asked about on the same terms: a transient failure again on that schedule, a refusal a record, and
/// a call still being asked about when the run stops no record, so the next driver to close the
/// run out makes it — entry 134.
fn closer(
    store: &Store,
    run_dir: &Path,
    per_item: NonZeroU64,
    pending: &(Mutex<Pending>, Condvar),
) {
    loop {
        let landing = {
            let (lock, ready) = pending;
            let Ok(mut state) = lock.lock() else { return };
            while state.closures.is_empty()
                && !matches!(state.home, HomeWork::Owed(_))
                && state.phase != RunPhase::Stopping
            {
                state = match ready.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            }
            // llmlint: ignore[changed_behavior_has_e2e] which of a landing and the home this
            // thread takes first when both are queued is no promise: each is its own store call
            // over its own items, recorded in its own record, and neither reads the other's
            // outcome — the order exists only because one thread serves both. What each call
            // does is driven by the closure and home journeys of `tests/e2e/closures.rs`.
            match state.closures.pop_front() {
                Some(landing) => {
                    state.closing = Some(landing.clone());
                    landing
                }
                None => {
                    let HomeWork::Owed(home) = std::mem::replace(&mut state.home, HomeWork::Asking)
                    else {
                        return;
                    };
                    drop(state);
                    let record = settle_home(store, run_dir, per_item, pending, &home);
                    let Ok(mut state) = lock.lock() else { return };
                    state.home = record.map_or(HomeWork::Idle, HomeWork::Answered);
                    ready.notify_all();
                    continue;
                }
            }
        };
        let mut failures: u32 = 0;
        // The attempt that carried a delivered ticket's failure, which a retry cannot answer.
        let mut carried: Option<crate::payload::LandingClosures> = None;
        let finished = loop {
            let within = Deadline::Write {
                per_item,
                items: landing.issue_count(),
            }
            .within();
            match crate::closures::complete(store, &landing, within) {
                // llmlint: ignore-block[changed_behavior_has_e2e] unreachable in a run: a run's
                // launch directory configures at least the source its plan was read from, so the
                // store a run's closures load always declares one. A landing verb run from a
                // directory declaring none is where this answer is reached, and
                // `tests/e2e/closures.rs`'s landing-verb journeys drive it there.
                crate::closures::Answer::Unconfigured => {
                    eprintln!(
                        "onetaskgraph closures for the landing at {}: no store configuration \
                         declares a source, so nothing was asked about {}",
                        landing.commit(),
                        landing.closes().join(", ")
                    );
                    break None;
                }
                // llmlint: ignore-end[changed_behavior_has_e2e]
                crate::closures::Answer::Finished(record) => {
                    break Some(crate::closures::kept_after_retry(carried.take(), record))
                }
                crate::closures::Answer::Transient(record) => {
                    if crate::closures::carries_delivered_failure(&record) {
                        carried = Some(record.clone());
                    }
                    failures = failures.saturating_add(1);
                    if failures == 1 {
                        eprintln!(
                            "onetaskgraph closures for the landing at {} failed: {}; retrying, \
                             spacing further attempts out to {} seconds apart while it keeps \
                             failing",
                            landing.commit(),
                            record.reason.as_deref().unwrap_or_default(),
                            crate::timescale::scaled(RETRY_CEILING).as_secs()
                        );
                    }
                    // Binding, so a close-out does not lift it: a closure has a window of its
                    // own there, which a board failing at once would otherwise spend asked as
                    // fast as it can refuse.
                    if !should_retry_after(pending, Interval::Asked(retry_after(failures))) {
                        return;
                    }
                }
            }
        };
        let (lock, ready) = pending;
        let Ok(mut state) = lock.lock() else { return };
        state.closing = None;
        if let Some(record) = finished {
            state.closed.push(record);
        }
        ready.notify_all();
    }
}

/// The run's home marked `done` through [`crate::home::set_done`], once what the run projected
/// last has landed, a transient failure asked again on the closures' schedule: the record the
/// call finished in, or `None` where no call is made by this driver — the run stopped, the
/// projection is waiting on a store that is failing, or the store asked to be left alone — or
/// where the run stopped while it was still being asked. No record is what has the next driver
/// to close the run out make the call.
///
/// A run whose last projection the store refused — which no retry changes — has its home asked
/// nothing and left as it was, in a failed record saying why: a board that does not show every
/// node's settlement would otherwise say the plan is complete over work it still shows open.
fn settle_home(
    store: &Store,
    run_dir: &Path,
    per_item: NonZeroU64,
    pending: &(Mutex<Pending>, Condvar),
    home: &QualifiedId,
) -> Option<crate::payload::HomeStatus> {
    // After the close-out's projection, which a board pacing its writes can keep landing past
    // its own window: the two never write the run's items at once, and the close-out's wait for
    // the home is time that projection lands in. A projection waiting on the store is not
    // waited for, so a store that is failing holds no run's ending any longer than it did.
    {
        let (lock, ready) = pending;
        let mut state = lock.lock().ok()?;
        while state.unlanded() && !state.waiting_on_store && state.phase != RunPhase::Stopping {
            state = ready.wait(state).ok()?;
        }
        if state.waiting_on_store
            || state.phase == RunPhase::Stopping
            || store_asked_to_wait(run_dir)
        {
            return None;
        }
        if let Some(refusal) = &state.standing_refusal {
            let withheld = crate::home::withheld(home, refusal);
            eprintln!(
                "onetaskgraph write-back of {home} as done was not asked for: {}",
                withheld.reason.as_deref().unwrap_or_default()
            );
            return Some(withheld);
        }
    }
    let within = Deadline::Write { per_item, items: 1 }.within();
    let mut failures: u32 = 0;
    // A failpoint, so a journey can read the home as it stood before the write.
    if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_HOME_GATE") {
        eprintln!("onepipeline: {error}");
    }
    loop {
        match crate::home::set_done(store, home, within) {
            crate::home::Answer::Finished(record) => return Some(record),
            crate::home::Answer::Transient(reason) => {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    eprintln!(
                        "onetaskgraph write-back of {home} as done failed: {reason}; retrying, \
                         spacing further attempts out to {} seconds apart while it keeps failing",
                        crate::timescale::scaled(RETRY_CEILING).as_secs()
                    );
                }
                // Binding, as a closure's is, so a close-out does not lift it.
                if !should_retry_after(pending, Interval::Asked(retry_after(failures))) {
                    return None;
                }
            }
        }
    }
}

/// How long to wait before retrying the `failures`-th consecutive failure of a streak.
///
/// `failures` counts the failures of the streak in progress, the first being 1, so the
/// interval is [`FIRST_RETRY_AFTER`] after an isolated failure however long an earlier outage
/// lasted, and never longer than [`RETRY_CEILING`] however long this one does.
fn retry_after(failures: u32) -> Duration {
    crate::timescale::scaled(FIRST_RETRY_AFTER)
        .saturating_mul(RETRY_GROWTH.saturating_pow(failures.saturating_sub(1)))
        .min(crate::timescale::scaled(RETRY_CEILING))
}

/// The wait the source behind an engine failure asked for, where it named one.
pub(crate) fn engine_wait(error: &EngineError) -> Option<Duration> {
    if let EngineError::CreateInProgress {
        by: onetaskgraph_core::CreateHolder::Lease { until },
        ..
    } = error
    {
        // Asked sooner, the store answers the same: the other attempt still holds the create.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            });
        let left = until.timestamp_millis().saturating_sub(now);
        return Some(Duration::from_millis(u64::try_from(left).unwrap_or(0)));
    }
    cause_of(error).1.and_then(asked_to_wait)
}

/// Whether the source behind an engine failure refused it for a rate limit: the one failure
/// the store reports as its own kind that says asking anything more of it now is wasted.
pub(crate) fn engine_rate_limited(error: &EngineError) -> bool {
    matches!(cause_of(error).1, Some(SourceError::RateLimited { .. }))
}

/// The longest wait any source of a partial answer asked for: asking sooner asks one that
/// said not yet.
pub(crate) fn failures_wait(errors: &[SourceFailure]) -> Option<Duration> {
    errors
        .iter()
        .filter_map(|failure| asked_to_wait(&failure.error))
        .max()
}

/// Keep a wait the store asked a read outside write-back for, so that neither this driver's
/// next read nor its write-back asks the store anything before it has passed.
pub(crate) fn record_store_wait(run_dir: &Path, wait: Duration) {
    AskedWait::record(run_dir, wait);
}

/// A wait the store asked for, kept in the run's directory so every process that projects the
/// run honours it: the driver that met it, a stop's release in the stopping process, and the
/// driver an adoption starts. `writeback-wait.json` — entry 72 states it — holds the instant,
/// as Unix milliseconds, before which the store is asked nothing. It is neither the landed
/// baseline nor the projection record, and changes neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedWait {
    schema_version: u32,
    not_before_unix_ms: u64,
}

impl AskedWait {
    /// Now, on the clock a run's records are stamped on (`crate::sys::now_millis`).
    fn now_unix_ms() -> u64 {
        crate::sys::now_millis()
    }

    /// Record that the store is to be asked nothing for `wait` from now. Best effort: a file
    /// that cannot be written is said, and the process that met the wait still serves it.
    fn record(run_dir: &Path, wait: Duration) {
        let not_before_unix_ms =
            Self::now_unix_ms().saturating_add(u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
        let path = run_dir.join(WRITEBACK_WAIT_FILE);
        // llmlint: ignore-block[changed_behavior_has_e2e] writing a file in the run's own
        // directory fails only on a host whose run directory has been made unwritable, which no
        // CLI journey arranges; every journey about a wait drives the write that lands.
        let written = serde_json::to_vec(&Self {
            schema_version: WRITEBACK_WAIT_SCHEMA_VERSION,
            not_before_unix_ms,
        })
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            crate::ledger::write_atomic(&path, &bytes, crate::ledger::Durability::Record)
                .map_err(|error| error.to_string())
        });
        if let Err(error) = written {
            eprintln!(
                "onetaskgraph write-back could not record the store's wait at {}: {error}",
                path.display()
            );
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }

    /// What the run's directory says about a wait the store asked for. A file this build cannot
    /// read is **not** read as no wait — it may hold one that has not passed — so it is answered
    /// as [`Kept::Unreadable`], and every caller asks the store nothing on it.
    fn kept(run_dir: &Path) -> Kept {
        let path = run_dir.join(WRITEBACK_WAIT_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Kept::Nothing,
            Err(error) => {
                return Kept::Unreadable(format!("cannot read {}: {error}", path.display()))
            }
        };
        let wait = serde_json::from_str::<Self>(&text)
            .map_err(|error| error.to_string())
            .and_then(|wait| {
                (wait.schema_version == WRITEBACK_WAIT_SCHEMA_VERSION)
                    .then_some(wait)
                    .ok_or_else(|| {
                        format!(
                            "`schema_version` {} is not one this build reads \
                             ({WRITEBACK_WAIT_SCHEMA_VERSION})",
                            wait.schema_version
                        )
                    })
            });
        match wait {
            Ok(wait) => {
                let left = wait.not_before_unix_ms.saturating_sub(Self::now_unix_ms());
                if left > 0 {
                    Kept::Left(Duration::from_millis(left))
                } else {
                    Kept::Nothing
                }
            }
            Err(why) => Kept::Unreadable(format!("cannot read {}: {why}", path.display())),
        }
    }
}

/// What a run's directory says about a wait the store asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kept {
    /// None is recorded, or the one recorded has passed.
    Nothing,
    /// A wait is recorded, and this much of it is left.
    Left(Duration),
    /// A file is there that cannot be read as a wait — it may hold one that has not passed —
    /// with why, naming the file.
    Unreadable(String),
}

/// Project metadata from the existing launch baseline, including a publication fence inherited
/// by a takeover. Reading it adds no store request or second handoff agreement.
pub(crate) fn landed_project_metadata(
    run_dir: &Path,
) -> crate::error::Result<BTreeMap<String, Value>> {
    let path = run_dir.join(WRITEBACK_LANDED_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let baseline: LandedBaseline = crate::ledger::read_json(&path)?;
    Ok(baseline.project_metadata)
}

/// The driver claim this run last landed on its project, off its landed baseline: `None`
/// where the baseline cannot be read or holds none.
pub(crate) fn landed_claim(run_dir: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(run_dir.join(WRITEBACK_LANDED_FILE)).ok()?;
    serde_json::from_str::<LandedBaseline>(&text)
        .ok()?
        .project_metadata
        .remove(DRIVER_KEY)
}

/// Whether the run's store has asked to be left alone for a while yet — or holds a wait this
/// build cannot read, which may be one — so a read of it would be asked inside the wait.
pub(crate) fn store_asked_to_wait(run_dir: &Path) -> bool {
    !matches!(AskedWait::kept(run_dir), Kept::Nothing)
}

/// How long the wait the run's store asked for has left: `None` where it asked for none, and
/// the recheck of a kept wait this build cannot read where that is what is kept.
pub(crate) fn store_wait_left(run_dir: &Path) -> Option<Duration> {
    match AskedWait::kept(run_dir) {
        Kept::Nothing => None,
        Kept::Left(left) => Some(left),
        Kept::Unreadable(_) => Some(UNREADABLE_WAIT_RECHECK),
    }
}

/// How often a driver looks again at a kept wait it could not read, while it asks the store
/// nothing on it: soon enough that repairing the file puts the board back in step promptly.
const UNREADABLE_WAIT_RECHECK: Duration = Duration::from_secs(2);

/// How long one failure is waited out before the projection is attempted again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interval {
    /// The retry schedule's own, which a closeout suspends.
    Scheduled(Duration),
    /// What the store asked for, which nothing shortens: asking a limiter inside the window
    /// it named is asking one that has already said no.
    Asked(Duration),
}

/// Wait out at most one retry interval, answering whether to attempt again at all.
///
/// `false` is [`RunPhase::Stopping`] and the caller returns on it; `true` is the wait
/// having been served, or — for a scheduled interval alone — [`RunPhase::ClosingOut`]. Both
/// phases are read on entry as well as on every wake, so one the run reached while this
/// worker was projecting is honoured rather than missed. A snapshot published meanwhile
/// deliberately does *not* shorten the wait: what the interval spaces is the destination's
/// refusal, and a run that keeps folding new graph state would otherwise retry as fast as it
/// publishes. An interval the store asked for is not shortened by a closeout either, so a
/// closeout inside it projects nothing and ends when its own bounded window does.
fn should_retry_after(pending: &(Mutex<Pending>, Condvar), interval: Interval) -> bool {
    let (lock, ready) = pending;
    let Ok(mut state) = lock.lock() else {
        return false;
    };
    let (wait, binding) = match interval {
        Interval::Scheduled(wait) => (wait, false),
        Interval::Asked(wait) => (wait, true),
    };
    // Sat out on the worker's thread rather than the verb's, so recorded from here.
    let _waiting = crate::spans::waiting_elsewhere("wait:write-back-retry");
    // A wait past what the clock can name is waited out until the run stops: a store asking
    // for longer than a host runs is not asked again, rather than the sum overflowing.
    crate::timescale::scheduled(
        if binding {
            "wait:store-asked"
        } else {
            "wait:write-back-retry"
        },
        wait,
    );
    let due = crate::timescale::now().checked_add(wait);
    loop {
        match state.phase {
            RunPhase::Stopping => return false,
            RunPhase::ClosingOut if !binding => return true,
            RunPhase::ClosingOut | RunPhase::Running => {}
        }
        let left = due.map_or(crate::timescale::scaled(RETRY_CEILING), |due| {
            due.saturating_duration_since(crate::timescale::now())
        });
        if due.is_some() && left.is_zero() {
            return true;
        }
        let Ok((next, _)) = ready.wait_timeout(state, crate::timescale::slice(left)) else {
            return false;
        };
        state = next;
    }
}

/// One attempt that landed: what its writes said they did and spent — no counts at all for an
/// attempt that wrote no task, and so had nothing to count.
struct Landed {
    actions: Option<ProjectionActions>,
    spent: Option<Map<String, Value>>,
    delivered: Vec<Map<String, Value>>,
}

/// One attempt, landed or not: the lineages it carried, the store calls it made, and how it
/// ended — everything its record line says.
struct Attempted {
    /// The lineage roots the attempt carried, which the record and a surface name.
    // llmlint: ignore[invalid_states_unrepresentable] node ids, the plain `String` the
    // snapshot's own maps key by, for the reason `Snapshot::superseded` records.
    items: Vec<String>,
    /// How many times each store operation was called, the one that failed included.
    calls: BTreeMap<StoreCall, u64>,
    /// How many items each field was written on by the attempt's targeted updates.
    written: BTreeMap<UpdatedField, u64>,
    /// The calls that answered inside their deadline — landed or failed for another reason —
    /// which ends an overrun streak of each.
    returned: BTreeSet<Deadlined>,
    result: Result<Landed, Failed>,
}

type PendingProjection = (Mutex<Pending>, Condvar);

struct OwnerCheck {
    project: QualifiedId,
    // llmlint: ignore[invalid_states_unrepresentable] an in-memory run/host identity, copied from the validated DriverClaim or DriverWrite::Release; no new serialized agreement or public identifier type is introduced.
    mine: (String, String),
    previous: Option<crate::payload::DriverClaim>,
}

/// The worker's store and runtime, with counters reset for each attempt.
struct Attempt {
    owner: Option<OwnerCheck>,
    retirement: std::cell::RefCell<Option<std::sync::Weak<PendingProjection>>>,
    last_call: std::cell::Cell<Option<StoreCall>>,
    runtime: tokio::runtime::Runtime,
    engine: Engine,
    config: onetaskgraph_core::Config,
    flags: Layer,
    cancelled: std::cell::Cell<bool>,
    calls: std::cell::RefCell<BTreeMap<StoreCall, u64>>,
    written: std::cell::RefCell<BTreeMap<UpdatedField, u64>>,
    /// The term scope this attempt's store checks its writes over.
    // llmlint: ignore[invalid_states_unrepresentable] the snapshot's own scope, kept to tell
    // whether a retained store still checks over it; the reason is at `Snapshot::term_scope`.
    term_scope: Vec<String>,
    /// What the store answered when asked whether the home's source has a review column for a
    /// task, or that it has not been asked: asked once per store, since only its configuration
    /// decides it.
    review_column: std::cell::Cell<ReviewColumn>,
    /// How many times over each call's deadline this attempt allows it: the doubling the
    /// worker's [`Overruns`] gives a call that overran before. Set for every attempt, since
    /// the store outlives the attempt that opened it.
    stretch: std::cell::RefCell<Stretch>,
}

impl Attempt {
    /// [`Attempt::open_stretched`], with no call's deadline stretched.
    #[cfg(test)]
    fn open(store: &Store, snapshot: &Snapshot) -> Result<Self, Failed> {
        Self::open_stretched(store, snapshot, &Stretch::default())
    }

    /// The store the launch directory configures, plus the shadow source this snapshot is
    /// written into — declared as a layer above every other, which is what the store's
    /// `--set` was — opened within `store-open`'s deadline as `stretch` allows it.
    fn open_stretched(
        store: &Store,
        snapshot: &Snapshot,
        stretch: &Stretch,
    ) -> Result<Self, Failed> {
        let setting = |key: &str, value: Value| -> Result<Setting, Failed> {
            Ok(Setting {
                key: SettingPath::parse(key).map_err(|error| {
                    Failed::classed(error.to_string(), Classified::of_config(&error))
                })?,
                value,
                origin: SettingOrigin::Flag {
                    flag: "the write-back's shadow source".to_owned(),
                },
            })
        };
        // A setting is text, so a shadow root that is not is refused by name rather than
        // handed over lossily — which would point the store at a folder nobody wrote.
        let root = snapshot.dir.to_str().ok_or_else(|| {
            format!(
                "the shadow store {} is not a UTF-8 path, so no store setting can name it",
                snapshot.dir.display()
            )
        })?;
        let mut settings = vec![
            setting(
                &format!("sources.{SHADOW_SOURCE}.plugin"),
                json!(onetaskgraph_core::PluginKind::LocalMd.as_str()),
            )?,
            setting(&format!("sources.{SHADOW_SOURCE}.config.root"), json!(root))?,
        ];
        if let Some(seconds) = crate::timescale::shadow_create_seconds() {
            for key in ["create_lease_seconds", "create_quiescence_seconds"] {
                settings.push(setting(
                    &format!("sources.{SHADOW_SOURCE}.{key}"),
                    json!(seconds),
                )?);
            }
        }
        let flags = Layer::new(settings);
        // The shadow root exists before the source over it is built, so the store never
        // reads it as a folder that is not there.
        std::fs::create_dir_all(&snapshot.dir)
            .map_err(|error| format!("cannot create the shadow store: {error}"))?;
        let built = opened_within(
            store,
            flags.clone(),
            Deadline::Floor,
            stretch.factor(Deadlined::Open),
        )?
        .map_err(|error| {
            Failed::classed(
                format!("the store's configuration cannot be read: {error}"),
                Classified::of_config(&error),
            )
        })?;
        // A store whose configuration opted into the public boundary has its writes
        // checked by the linked `onevcs` rather than by the commands it names — the same
        // check, answered in process — over the run's own term scope. It stays off
        // `with_sanitize_stored_on_write`: screening adds no GitHub request to a small board
        // edit, so a term already stored on the item is left for `sources sanitize`.
        let engine = if built.engine.boundary_active() {
            built
                .engine
                .with_write_policy(std::sync::Arc::new(crate::boundary::WritePolicy))
                .with_term_scope(Some(snapshot.term_scope.clone()))
        } else {
            built.engine
        };
        let mine = match &snapshot.driver {
            DriverWrite::Hold(claim) => Some((claim.run.clone(), claim.host.clone())),
            DriverWrite::Release { run, host } => Some((run.clone(), host.clone())),
            DriverWrite::Leave => None,
        };
        Ok(Self {
            owner: mine.map(|mine| OwnerCheck {
                project: snapshot.project.clone(),
                mine,
                previous: snapshot.previous.clone(),
            }),
            retirement: std::cell::RefCell::new(None),
            last_call: std::cell::Cell::new(None),
            runtime: crate::taskgraph::runtime()
                .map_err(|error| format!("the store cannot be called: {error}"))?,
            engine,
            config: built.config,
            flags,
            cancelled: std::cell::Cell::new(false),
            calls: std::cell::RefCell::default(),
            written: std::cell::RefCell::default(),
            term_scope: snapshot.term_scope.clone(),
            review_column: std::cell::Cell::new(ReviewColumn::Unasked),
            stretch: std::cell::RefCell::new(stretch.clone()),
        })
    }

    /// Whether the board `snapshot` projects onto has a review column for a task — the
    /// store's own answer, by `Engine::maps_status`, asked once per store and reused.
    ///
    /// Asked before the settlement's one write rather than learned from a refused one, so a
    /// board without the column takes `done` in that same write and never a second.
    fn review_column(&self, snapshot: &Snapshot) -> Result<ReviewColumn, Failed> {
        let known = self.review_column.get();
        if known != ReviewColumn::Unasked {
            return Ok(known);
        }
        // llmlint: ignore[changed_behavior_has_e2e] the store refuses this only for a source it does not configure or could not build, and an attempt reaches it only after opening that same store, whose unbuilt home already fails the attempt before any write; reaching it would take a store whose home disappears between open and this call. It fails the attempt like every other store refusal, through the `Failed::engine` path `linear_writeback`'s failure journeys drive.
        let column = self
            .engine
            .maps_status(
                &snapshot.project.global().source,
                ItemKind::Task,
                StatusCategory::InReview,
            )
            .map(ReviewColumn::answered)
            .map_err(|error| Failed::engine("maps-status", &error))?;
        self.review_column.set(column);
        Ok(column)
    }

    fn replacement(&self) -> Option<crate::payload::DriverClaim> {
        self.retirement
            .borrow()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .and_then(|pending| {
                pending
                    .0
                    .lock()
                    .ok()
                    .and_then(|pending| pending.replacement.clone())
            })
    }

    fn retire_with(&self, claim: &crate::payload::DriverClaim) {
        if let Some(pending) = self
            .retirement
            .borrow()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            if let Ok(mut state) = pending.0.lock() {
                state.replacement = Some(claim.clone());
                state.latest = None;
                state.phase = RunPhase::Stopping;
                state.closures.clear();
                state.home = HomeWork::Idle;
                pending.1.notify_all();
            }
        }
    }

    fn owner_read(&self) -> Result<(), Failed> {
        let Some(owner) = &self.owner else {
            return Ok(());
        };
        let global = owner.project.global();
        let answer = self
            .call(
                StoreCall::ProjectShow,
                Deadline::Floor,
                self.engine.project(&global),
            )?
            .map_err(|why| Failed::engine(PROJECT_SHOW, &why))?;
        let metadata = shown(PROJECT_SHOW, &global, answer)?
            .item
            .metadata
            .into_iter()
            .collect();
        let claim = crate::continuation::claim_of(owner.project.as_str(), &metadata)
            .map_err(|why| Failed::from(why.to_string()))?;
        if let Some(claim) = claim.filter(|claim| {
            !claim.names(&owner.mine.0, &owner.mine.1) && owner.previous.as_ref() != Some(claim)
        }) {
            self.retire_with(&claim);
            crate::sys::ownership_checked();
            return Err(Failed::from(format!(
                "ownership replaced by run '{}' on host '{}'; no guarded board write was sent",
                claim.run, claim.host
            )));
        }
        crate::sys::ownership_checked();
        Ok(())
    }

    /// Drive one store call to its end, or cancel it at its deadline — stretched by the
    /// overruns of that call before this attempt.
    ///
    /// Cancellation drops the future where it waits and marks the store for rebuilding
    /// before the next attempt. The cancelled engine is dropped before this attempt is recorded.
    fn call<T>(
        &self,
        call: StoreCall,
        deadline: Deadline,
        future: impl Future<Output = T>,
    ) -> Result<T, Failed> {
        if call.writes() {
            if self.replacement().is_some() {
                return Err(Failed::from(
                    "the driver was replaced; no board write was sent".to_owned(),
                ));
            }
            if crate::sys::ownership_check_due() {
                crate::storeops::about(crate::storeops::Scope::OwnershipGuard, || {
                    self.owner_read()
                })?;
            }
        }
        self.control_call(call, deadline, future)
    }

    /// Acknowledgement updates the successor's claim under the existing takeover
    /// protocol; retirement forbids this driver's projections, not that reply.
    fn control_call<T>(
        &self,
        call: StoreCall,
        deadline: Deadline,
        future: impl Future<Output = T>,
    ) -> Result<T, Failed> {
        self.last_call.set(Some(call));
        *self.calls.borrow_mut().entry(call).or_default() += 1;
        crate::storeops::record(call.operation());
        let factor = self.stretch.borrow().factor(Deadlined::Store(call));
        self.runtime
            .block_on(crate::timescale::within(
                "deadline:store-call",
                deadline.stretched(factor),
                future,
            ))
            .map_err(|_| {
                self.cancelled.set(true);
                Failed::overran(Deadlined::Store(call), deadline, factor)
            })
    }

    /// Count the fields one targeted update says it wrote, one item apiece.
    fn wrote(&self, fields: &BTreeSet<onetaskgraph_plugin_api::UpdatedField>) {
        let mut written = self.written.borrow_mut();
        for field in fields
            .iter()
            .filter_map(|field| UpdatedField::try_from(*field).ok())
        {
            *written.entry(field).or_default() += 1;
        }
    }

    /// Read one destination task by its own id: the one read an attempt makes of an item.
    fn task(&self, id: &GlobalId) -> Result<Qualified<Task>, Failed> {
        let answer = self
            .call(StoreCall::TaskShow, Deadline::Floor, self.engine.task(id))?
            .map_err(|error| Failed::engine(TASK_SHOW, &error))?;
        shown(TASK_SHOW, id, answer)
    }
}

/// Build the attempt's store — its configuration read, each source constructed and a
/// hosted source's handshake answered — within `deadline`, as every call after it is.
///
/// Building runs no future the deadline could cancel, so it runs on a thread of its own and
/// is waited on for as long as the deadline allows. A build that outlasts it is left to
/// finish on that thread and then dropped with whatever it built: constructing a source
/// writes nothing, so nothing it does after the attempt is recorded reaches the board.
fn opened_within(
    store: &Store,
    flags: Layer,
    deadline: Deadline,
    factor: Stretched,
) -> Result<Result<crate::taskgraph::Built, ConfigError>, Failed> {
    let (built, arrived) = std::sync::mpsc::channel();
    let store = store.clone();
    std::thread::Builder::new()
        .name("writeback-store".to_owned())
        .spawn(move || {
            // The receiver is gone once the deadline has passed, and the build goes with it.
            let _ = built.send(store.engine(&flags));
        })
        .map_err(|error| format!("the store cannot be opened: {error}"))?;
    opened_by(&arrived, deadline, factor)
}

/// Re-read configuration within the same bound as opening the store, without rebuilding sources.
///
/// Never stretched: a store is retained only after an opening that answered inside its
/// deadline, which ended any `store-open` streak, so this check is always the first of one.
fn validated_within(
    store: &Store,
    flags: &Layer,
) -> Result<Result<onetaskgraph_core::Config, ConfigError>, Failed> {
    let (sent, arrived) = std::sync::mpsc::channel();
    let store = store.clone();
    let flags = flags.clone();
    std::thread::Builder::new()
        .name("writeback-config".to_owned())
        .spawn(move || {
            let _ = sent.send(store.validate(&flags));
        })
        // llmlint: ignore[changed_behavior_has_e2e] forcing this OS thread-creation failure requires exhausting the host's threads, which also prevents launching the driver and its real plugins. The error reaches the same `prepared` failure arm as unreadable configuration; the Linear configuration-repair journey proves that arm discards the retained store and rebuilds it.
        .map_err(|error| format!("the store configuration cannot be checked: {error}"))?;
    // llmlint: ignore[changed_behavior_has_e2e] the FIFO configuration journey proves this wait's deadline and rebuild end to end. Disconnection requires a panic in the linked configuration loader, which has no input-triggered panic seam; `a_store_build_that_ends_without_an_answer_is_not_a_timeout` drives this exact channel wait with a real panicking thread, proving immediate failure rather than timeout. The configuration-repair journey proves the shared failure arm discards the store.
    opened_by(&arrived, Deadline::Floor, Stretched::Once)
}

/// What the thread building an attempt's store sent, or why nothing arrived: the deadline
/// passed, or the thread ended without an answer, which only a panic in the build does and
/// which is not the store being slow.
fn opened_by<T>(
    arrived: &std::sync::mpsc::Receiver<T>,
    deadline: Deadline,
    factor: Stretched,
) -> Result<T, Failed> {
    crate::timescale::recv_within("deadline:store-open", arrived, deadline.stretched(factor))
        .map_err(|error| match error {
            std::sync::mpsc::RecvTimeoutError::Timeout => {
                Failed::overran(Deadlined::Open, deadline, factor)
            }
            std::sync::mpsc::RecvTimeoutError::Disconnected => Failed::from(format!(
                "{STORE_OPEN} ended without an answer: building the store stopped short"
            )),
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// A driver's: every lineage whose projection differs from what landed.
    Driven,
    /// A stop's release: only the unstarted lineages the baseline says are `queued`.
    Release,
}

/// Project one snapshot, carrying exactly the lineages whose projection differs from what the
/// baseline says landed, and advance the baseline by every item that landed.
///
/// Nothing is read that the baseline already answers: the destination id of every lineage it
/// holds is its own, so no attempt reads the project's page of tasks, nor any item it holds. A
/// lineage it does not hold — a run an older build started, whose directory holds no baseline —
/// is read once by its own id and compared against that read. The project is read by an
/// attempt creating an item, and by no other: see [`carry_the_difference`].
fn project(
    store: &Store,
    retained: &mut Option<Attempt>,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    baseline: &mut Baseline,
    scope: Scope,
) -> Attempted {
    project_within(
        store,
        retained,
        per_item,
        snapshot,
        baseline,
        scope,
        &Stretch::default(),
    )
}

/// [`project`], with each store call's deadline stretched as `stretch` says: the driven
/// worker's, whose [`Overruns`] doubles the deadline of a call that keeps overrunning.
fn project_within(
    store: &Store,
    retained: &mut Option<Attempt>,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    baseline: &mut Baseline,
    scope: Scope,
    stretch: &Stretch,
) -> Attempted {
    project_guarded(
        store,
        retained,
        per_item,
        snapshot,
        baseline,
        scope,
        ProjectionControl {
            stretch,
            retirement: None,
        },
    )
}

struct ProjectionControl<'a> {
    stretch: &'a Stretch,
    retirement: Option<&'a Arc<PendingProjection>>,
}

fn project_guarded(
    store: &Store,
    retained: &mut Option<Attempt>,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    baseline: &mut Baseline,
    scope: Scope,
    control: ProjectionControl<'_>,
) -> Attempted {
    let ProjectionControl {
        stretch,
        retirement,
    } = control;
    let mut items = Vec::new();
    // A review stop's word turns on whether the board has a review column, which only the
    // store can say: a store that already said is believed, and one that has not is asked
    // once it is open, below, before anything is written.
    let answered;
    let snapshot = match retained
        .as_ref()
        .map(|attempt| attempt.review_column.get())
        .filter(|column| *column != ReviewColumn::Unasked)
    {
        Some(column) if snapshot.asks_for_the_review_column() => {
            answered = snapshot.with_review_column(column);
            &answered
        }
        _ => snapshot,
    };
    let (renderings, decided) = rendered_and_decided(snapshot, baseline, scope);
    // Nothing differs from what landed and nothing is unknown: the board already says all of
    // it, so the store is not opened, let alone asked.
    if !baseline.repair_due(snapshot)
        && decided.carried.is_empty()
        && decided.unread.is_empty()
        && !baseline.project_differs(snapshot)
    {
        return Attempted {
            items,
            calls: BTreeMap::new(),
            written: BTreeMap::new(),
            returned: BTreeSet::new(),
            result: Ok(Landed {
                actions: None,
                spent: None,
                delivered: Vec::new(),
            }),
        };
    }
    // Named before the store is opened, so an attempt whose store never opens still names what
    // it set out to carry; the reads below settle which of the unknown ones it does.
    items.extend(
        decided
            .carried
            .iter()
            .chain(decided.unread.keys())
            .cloned()
            .collect::<BTreeSet<_>>(),
    );
    let checked = if let Some(attempt) = retained.as_ref() {
        validated_within(store, &attempt.flags).map(|loaded| {
            loaded
                .map(|config| config == attempt.config && attempt.term_scope == snapshot.term_scope)
        })
    } else {
        Ok(Ok(true))
    };
    let prepared = checked
        .and_then(|result| {
            result.map_err(|error| {
                Failed::classed(
                    format!("the store's configuration cannot be read: {error}"),
                    Classified::of_config(&error),
                )
            })
        })
        .and_then(|unchanged| {
            if !unchanged {
                *retained = None;
            }
            if retained.is_none() {
                *retained = Some(Attempt::open_stretched(store, snapshot, stretch)?);
            }
            Ok(())
        });
    // Opening the store — or checking the one kept still reads as it did — answered inside
    // its deadline unless it is what overran.
    let mut returned: BTreeSet<Deadlined> = BTreeSet::new();
    if !matches!(&prepared, Err(failed) if failed.overran.is_some()) {
        returned.insert(Deadlined::Open);
    }
    let (result, calls, written) = match prepared {
        Err(failed) => {
            *retained = None;
            (Err(failed), BTreeMap::new(), BTreeMap::new())
        }
        Ok(()) => {
            let attempt = retained.as_ref().expect("the store was prepared");
            attempt.last_call.set(None);
            *attempt.stretch.borrow_mut() = stretch.clone();
            *attempt.retirement.borrow_mut() = retirement.map(Arc::downgrade);
            // The first projection a store makes of a review stop asks it for the column, and
            // where the answer is not what was assumed, renders again under it: the board's
            // one write for the settlement is then the word it takes, never a refused one.
            let corrected = if snapshot.asks_for_the_review_column() {
                attempt.review_column(snapshot).map(|column| {
                    let answered = snapshot.with_review_column(column);
                    (answered.review.column_word() != snapshot.review.column_word())
                        .then_some(answered)
                })
            } else {
                Ok(None)
            };
            let (corrected, asked) = match corrected {
                Ok(corrected) => (corrected, Ok(())),
                Err(failed) => (None, Err(failed)),
            };
            let (snapshot, renderings, decided) = match &corrected {
                Some(corrected) => {
                    let (renderings, decided) = rendered_and_decided(corrected, baseline, scope);
                    (corrected, renderings, decided)
                }
                None => (snapshot, renderings, decided),
            };
            // Persist the current shadow before writing, so a filesystem failure cannot
            // turn an already landed destination write into a failed projection record.
            let result = asked
                .and_then(|()| {
                    refresh_shadow(snapshot, baseline).map_err(|error| {
                        Failed::from(format!("cannot refresh the shadow store: {error}"))
                    })
                })
                .and_then(|()| {
                    carry_the_difference(
                        attempt,
                        per_item,
                        snapshot,
                        (&renderings, decided),
                        baseline,
                        &mut items,
                    )
                });
            if result.is_err() && attempt.last_call.get().is_some_and(StoreCall::writes) {
                crate::sys::require_ownership_check();
            }
            // A cancelled call leaves an unknown store with an outstanding RPC. Destroy
            // it immediately: awaiting command-end would spend another deadline on it.
            let ended = if attempt.cancelled.get() {
                Ok(Ok(()))
            } else {
                crate::storeops::record(crate::storeops::Operation::EndCommand);
                attempt.runtime.block_on(async {
                    crate::timescale::within(
                        "deadline:end-command",
                        Deadline::Floor.within(),
                        attempt.engine.end_command(),
                    )
                    .await
                })
            };
            // The engine holds a source it could not build as unavailable for as long as it
            // lives, so a store with one is rebuilt, which gives that source its next build:
            // `linear_writeback::a_store_holding_a_source_it_could_not_build_is_rebuilt_once_the_source_returns`.
            let unbuilt = attempt
                .engine
                .listing()
                .iter()
                .any(|source| matches!(source.state, SourceState::Unavailable { .. }));
            let rebuild = attempt.cancelled.get() || unbuilt || !matches!(ended, Ok(Ok(())));
            let end_failure = match ended {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(Failed::engine("end-command", &error)),
                Err(_) => Some(Failed::from(Deadline::Floor.refusal("end-command"))),
            };
            if let Some(failed) = end_failure {
                eprintln!(
                    "onetaskgraph write-back failed for '{}': {}; the store will be rebuilt \
                     before the next projection",
                    snapshot.project,
                    failed.said()
                );
            }
            let calls = attempt.calls.take();
            let written = attempt.written.take();
            if rebuild {
                *retained = None;
            }
            (result, calls, written)
        }
    };
    // Every call this attempt made answered inside its deadline, but the one that overran.
    let overran = result
        .as_ref()
        .err()
        .and_then(|failed| failed.overran.as_deref())
        .map(|overran| overran.call);
    returned.extend(
        calls
            .keys()
            .map(|call| Deadlined::Store(*call))
            .filter(|call| Some(*call) != overran),
    );
    Attempted {
        items,
        calls,
        written,
        returned,
        result,
    }
}

/// Every lineage's rendering under `snapshot`, and what of it differs from what landed.
fn rendered_and_decided(
    snapshot: &Snapshot,
    baseline: &Baseline,
    scope: Scope,
) -> (BTreeMap<String, Rendering>, Decided) {
    let lineages = snapshot.lineages();
    let renderings: BTreeMap<String, Rendering> = lineages
        .roots()
        .filter_map(|root| {
            Rendering::of(snapshot, &lineages, root)
                .ok()
                .map(|rendering| (root.clone(), rendering))
        })
        .collect();
    let decided = decide(snapshot, &lineages, &renderings, baseline, scope);
    (renderings, decided)
}

/// Carry what one attempt decided: create the lineages the board holds no item for, send each
/// existing item one targeted update naming exactly the fields whose projection differs from
/// what landed, and write each engine-owned project key whose value moved — advancing the
/// baseline by every write as it lands, so a failure part-way leaves only what did not land for
/// the next attempt to carry.
///
/// Creation uses a members-only copy, leaving existing destination projects unread and
/// unwritten. Only a missing routed member project needs a full copy, with the home
/// restated from its destination so that initial creation preserves the existing home.
fn carry_the_difference(
    attempt: &Attempt,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    (renderings, decided): (&BTreeMap<String, Rendering>, Decided),
    baseline: &mut Baseline,
    items: &mut Vec<String>,
) -> Result<Landed, Failed> {
    let scope = decided.scope;
    // A run letting go of a project another run has since claimed writes nothing to it: the
    // board is that run's, and a release written over it would hand back the tickets that
    // run is working. So the store's claim is read first, once, wherever this run's own is
    // what last landed — and only then.
    if let DriverWrite::Release { run, host } = &snapshot.driver {
        {
            let metadata = destination_project(attempt, snapshot)?.metadata;
            baseline.repair_projects = vec![snapshot.project.global()];
            baseline.repair_projects.extend(
                crate::taskgraph::members_of(&snapshot.project.global(), &metadata)
                    .map_err(Failed::from)?,
            );
            crate::sys::ownership_checked();
            let stored = metadata.get(DRIVER_KEY).cloned().unwrap_or(Value::Null);
            // Read as the launch reads it: a claim that is not one is nobody's this run may
            // release, so it is left as it stands.
            let read = crate::continuation::claim_of(snapshot.project.as_str(), &metadata);
            let ours = match &read {
                Ok(Some(claim)) if claim.names(run, host) => Some(claim.clone()),
                _ => None,
            };
            if let Some(claim) = ours {
                if !claim.is_released() {
                    // Released at once, beside the read that found it still this run's: the
                    // window between the two is the one a successor's claim could fall into, and
                    // a status the store refuses further down must not leave the claim standing.
                    // The record keeps this driver's whole identity, marked released.
                    let released = serde_json::to_value(claim.released()).map_err(|why| {
                        Failed::from(format!("project key '{DRIVER_KEY}': {why}"))
                    })?;
                    let named = MetadataKey::new(DRIVER_KEY.to_owned()).map_err(|why| {
                        Failed::from(format!("project key '{DRIVER_KEY}': {why}"))
                    })?;
                    attempt
                        .call(
                            StoreCall::ProjectMetadataSet,
                            Deadline::Floor,
                            attempt.engine.set_project_metadata(
                                &snapshot.project.global(),
                                &named,
                                &released,
                            ),
                        )?
                        .map_err(|error| Failed::engine(PROJECT_METADATA_SET, &error))?;
                    baseline
                        .landed
                        .project_metadata
                        .insert(DRIVER_KEY.into(), released);
                    baseline.save();
                }
            } else {
                let successor = !matches!(read, Ok(None));
                if let Ok(Some(claim)) = &read {
                    attempt.retire_with(claim);
                }
                if let Err(why) = &read {
                    items.clear();
                    return Err(Failed::from(why.to_string()));
                }

                // A run letting go has nothing of its own in progress, so it acknowledges the
                // claim that took the project over where nothing has yet: a takeover waiting on
                // a driver that never read it starts now, rather than waiting it out — or, over
                // a claim stating no lease, waiting for good. Written before the baseline moves
                // past this run's claim, so an attempt the store fails asks again.
                let stored = match crate::continuation::acknowledgement_over(
                    snapshot.project.as_str(),
                    &metadata,
                    run,
                    host,
                ) {
                    Some(acknowledged) => {
                        let named = MetadataKey::new(DRIVER_KEY.to_owned()).map_err(|why| {
                            Failed::from(format!("project key '{DRIVER_KEY}': {why}"))
                        })?;
                        attempt
                            .control_call(
                                StoreCall::ProjectMetadataSet,
                                Deadline::Floor,
                                attempt.engine.set_project_metadata(
                                    &snapshot.project.global(),
                                    &named,
                                    &acknowledged,
                                ),
                            )?
                            .map_err(|error| Failed::engine(PROJECT_METADATA_SET, &error))?;
                        eprintln!(
                            "onepipeline: run '{run}' let go of {} and acknowledged the run that \
                             took it over",
                            snapshot.project.as_str()
                        );
                        acknowledged
                    }
                    None => stored,
                };
                baseline
                    .landed
                    .project_metadata
                    .insert(DRIVER_KEY.into(), stored);
                baseline.save();
                if successor {
                    items.clear();
                    return Ok(Landed {
                        actions: None,
                        spent: None,
                        delivered: Vec::new(),
                    });
                }
            }
        }
    }
    if let Err(failed) = repair_statuses(attempt, per_item, snapshot, renderings, baseline) {
        let wait = failed
            .wait
            .unwrap_or_default()
            .max(crate::timescale::scaled(RETRY_CEILING));
        baseline.repair_retry = crate::timescale::now().checked_add(wait);
        crate::timescale::scheduled("wait:status-repair", wait);
        eprintln!("onetaskgraph status repair for '{}': {}; outstanding discrepancies will be retried in {}s or repaired by the next launch", snapshot.project, failed.reason, wait.as_secs());
        if let Some(pending) = attempt
            .retirement
            .borrow()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            if let Ok(mut state) = pending.0.lock() {
                state.unprojected.push(Unprojected {
                    work: UnprojectedWork::StatusRepair,
                    project: snapshot.project.clone(),
                    items: snapshot.settlements.keys().cloned().collect(),
                    reason: failed.reason,
                    classified: failed.classified,
                });
            }
        }
    }
    let (_, decided) = rendered_and_decided(snapshot, baseline, scope);
    // Where each lineage's item is and what it says as far as the run knows: the baseline's
    // entry, or — for a lineage it does not hold — one read of the item by its own id.
    let mut held: BTreeMap<String, Held> = decided
        .carried
        .iter()
        .filter_map(|root| {
            let item = baseline.landed.items.get(root)?;
            let id = item.destination.parse::<GlobalId>().ok()?;
            Some((
                root.clone(),
                Held {
                    id,
                    item: item.clone(),
                    edges: Edges::Landed,
                },
            ))
        })
        .collect();
    let mut carried = decided.carried;
    let mut seeded = false;
    for (root, id) in &decided.unread {
        let task = attempt.task(id)?;
        let depends_on = renderings
            .get(root)
            .map(|now| now.item.depends_on.clone())
            .unwrap_or_default();
        let read = LandedItem::read(&task, depends_on);
        // A read of one task does not answer its edges, so a lineage that has any is carried —
        // its update names them, and the store sends only their difference — rather than
        // trusted to hold them; one with none is compared on everything the read did answer.
        let differs = match scope {
            Scope::Driven => !renderings
                .get(root)
                .is_some_and(|now| now.item.depends_on.is_empty() && read.says_what(&now.item)),
            Scope::Release => read.status == Some(ProjectedStatus::Queued),
        };
        if differs {
            carried.insert(root.clone());
            held.insert(
                root.clone(),
                Held {
                    id: task.id,
                    item: read,
                    edges: Edges::Unread,
                },
            );
        } else {
            baseline.landed.items.insert(root.clone(), read);
            seeded = true;
        }
    }
    if seeded {
        baseline.save();
    }
    *items = carried.iter().cloned().collect();
    let mut carrying = Carrying::default();
    // Where each lineage's item is, for the edges an update or a creation names.
    let mut ends: BTreeMap<String, GlobalId> = baseline
        .landed
        .items
        .iter()
        .filter_map(|(root, item)| {
            item.destination
                .parse::<GlobalId>()
                .ok()
                .map(|id| (root.clone(), id))
        })
        .collect();
    ends.extend(
        held.iter()
            .map(|(root, held)| (root.clone(), held.id.clone())),
    );
    // A lineage that does not render is carried, so the attempt fails saying why.
    for root in &carried {
        if !renderings.contains_key(root) {
            let lineages = snapshot.lineages();
            let why = Rendering::of(snapshot, &lineages, root)
                .err()
                .unwrap_or_else(|| format!("the lineage rooted at '{root}' does not render"));
            return Err(Failed::from(why));
        }
    }
    let created: BTreeSet<String> = carried
        .iter()
        .filter(|root| !held.contains_key(*root))
        .cloned()
        .collect();
    if !created.is_empty() {
        create(
            attempt,
            per_item,
            snapshot,
            (renderings, &created),
            baseline,
            &mut ends,
            &mut carrying,
        )?;
    }
    let lineages = snapshot.lineages();
    for (root, held) in &held {
        let now = &renderings[root];
        // Whether this attempt writes the settlement of the node the item stands for, which
        // its operations' lines say: a dispatch's write-back can land after its node settled.
        let settled = lineages
            .chain(root)
            .and_then(<[String]>::last)
            .is_some_and(|head| snapshot.settlements.contains_key(head));
        update(
            attempt,
            per_item,
            (root, held, now, settled),
            &ends,
            baseline,
            &mut carrying,
        )?;
    }
    let project = snapshot.project.global();
    // llmlint: ignore-block[changed_behavior_has_e2e] no verb a CLI accepts changes an
    // engine-owned project key mid-run, and the baseline is seeded from the very read the plan
    // was loaded from — whose reader refuses a key spelled otherwise than the projection restates
    // it — so no run a journey can launch reaches a key that moved. `writeback::tests::only_an_engine_owned_project_key_that_moved_is_written`
    // holds which keys are written; the write itself is the store's `set_project_metadata`, under
    // the same deadline, record and classification every other call here is driven end to end
    // through.
    for (key, value) in moved_project_keys(snapshot, &baseline.landed) {
        let named = MetadataKey::new(key.clone())
            .map_err(|why| carrying.failed(format!("project key '{key}': {why}").into()))?;
        attempt
            .call(
                StoreCall::ProjectMetadataSet,
                Deadline::Floor,
                attempt.engine.set_project_metadata(&project, &named, value),
            )
            .map_err(|failed| carrying.failed(failed))?
            .map_err(|error| carrying.failed(Failed::engine(PROJECT_METADATA_SET, &error)))?;
        baseline
            .landed
            .project_metadata
            .insert(key.clone(), value.clone());
        baseline.save();
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // A claim to hold, last, after the work it claims has landed, wherever what landed is not
    // this driver's claim. A release was made at the attempt's start, beside its read; what
    // is left of one here is only a baseline that still holds this run's claim, marked released.
    let claimed = match &snapshot.driver {
        DriverWrite::Hold(claim) => serde_json::to_value(claim)
            .ok()
            .filter(|claim| baseline.landed.project_metadata.get(DRIVER_KEY) != Some(claim)),
        DriverWrite::Release { run, host } => baseline
            .held_claim_of(run, host)
            .and_then(|claim| serde_json::to_value(claim.released()).ok()),
        DriverWrite::Leave => None,
    };
    if let Some(value) = claimed {
        let named = MetadataKey::new(DRIVER_KEY.to_owned())
            .map_err(|why| carrying.failed(format!("project key '{DRIVER_KEY}': {why}").into()))?;
        attempt
            .call(
                StoreCall::ProjectMetadataSet,
                Deadline::Floor,
                attempt
                    .engine
                    .set_project_metadata(&project, &named, &value),
            )
            .map_err(|failed| carrying.failed(failed))?
            .map_err(|error| carrying.failed(Failed::engine(PROJECT_METADATA_SET, &error)))?;
        baseline
            .landed
            .project_metadata
            .insert(DRIVER_KEY.into(), value);
        baseline.save();
    }
    carrying.finish()
}

/// Boundary reads catch admitted writes that arrived after our own baseline was saved.
/// Only statuses are corrected: authored fields and review attestations remain untouched.
fn repair_statuses(
    attempt: &Attempt,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    renderings: &BTreeMap<String, Rendering>,
    baseline: &mut Baseline,
) -> Result<(), Failed> {
    if !baseline.repair_due(snapshot) {
        return Ok(());
    }
    if baseline.repair_boundary != Some(snapshot.claim) {
        baseline.repair_current.clear();
        baseline.repair_deferred.clear();
        baseline.repair_boundary = Some(snapshot.claim);
        if snapshot.claim == Claim::Held {
            for item in baseline.landed.items.values() {
                if let (Ok(id), Some(status)) = (item.destination.parse::<GlobalId>(), item.status)
                {
                    baseline
                        .repair_current
                        .entry(id.source.clone())
                        .or_default()
                        .insert(id, status.status());
                }
            }
        }
    }
    baseline.repair_retry = None;
    let closed = snapshot.claim == Claim::Released;
    let boundary = if closed {
        "status-repair-closeout"
    } else {
        "status-repair-launch"
    };
    crate::storeops::about(
        crate::storeops::Scope::Item {
            item: boundary,
            settled: true,
        },
        || {
            let mut errors = Vec::new();
            if closed {
                for project in &baseline.repair_projects {
                    if !plan_sources(snapshot).contains(&project.source) {
                        continue;
                    }
                    if baseline.repair_current.contains_key(&project.source) {
                        continue;
                    }
                    let request = onetaskgraph_core::TaskRequest {
                        sources: vec![project.source.clone()],
                        filters: Default::default(),
                        priorities: Vec::new(),
                        metadata: Vec::new(),
                        origin: None,
                        projected: Vec::new(),
                        project: onetaskgraph_core::ProjectSelector::Qualified(project.clone()),
                        commented_since: None,
                        include_members: false,
                        paging: onetaskgraph_core::Paging {
                            limit: NonZeroU32::new(1000).expect("positive page"),
                            token: None,
                        },
                    };
                    let read = attempt
                        .call(
                            StoreCall::TaskList,
                            Deadline::Floor,
                            attempt.engine.tasks_all(&request),
                        )?
                        .map_err(|why| Failed::engine("status repair read", &why))?;
                    if read.errors.is_empty() {
                        baseline.repair_current.insert(
                            project.source.clone(),
                            read.items
                                .into_iter()
                                .map(|task| (task.id, task.item.status))
                                .collect(),
                        );
                    }
                    errors.extend(read.errors);
                }
            }
            let current: BTreeMap<_, _> = baseline
                .repair_current
                .values()
                .flat_map(|items| {
                    items
                        .iter()
                        .map(|(id, status)| (id.clone(), status.clone()))
                })
                .collect();
            let mut failures = Vec::new();
            for source in plan_sources(snapshot) {
                if baseline
                    .repaired
                    .contains(&(snapshot.claim, source.clone()))
                {
                    continue;
                }
                if let Some(error) = errors.iter().find(|error| error.source == source) {
                    failures.push(format!("source '{source}': {}", error.error));
                    continue;
                }
                let mut updates = Vec::new();
                let mut confirmed = Vec::new();
                let mut source_failed = false;
                let lineages = snapshot.lineages();
                for (root, item) in &baseline.landed.items {
                    let id: GlobalId = item
                        .destination
                        .parse()
                        .map_err(|why| Failed::from(format!("status repair destination: {why}")))?;
                    if id.source != source {
                        continue;
                    }
                    let Some(head) = lineages.chain(root).and_then(<[String]>::last) else {
                        continue;
                    };
                    if snapshot
                        .settlements
                        .get(head)
                        .and_then(|settled| settled["status"].as_str())
                        != Some("done")
                    {
                        baseline.repair_pending.remove(&id);
                        continue;
                    }
                    let Some(wanted) = renderings
                        .get(root)
                        .and_then(|rendering| rendering.item.status)
                    else {
                        continue;
                    };
                    let Some(actual) = current.get(&id) else {
                        if !closed {
                            continue;
                        }
                        source_failed = true;
                        baseline.repair_current.remove(&source);
                        failures.push(format!("source '{source}' did not answer task '{id}'; status discrepancy remains"));
                        continue;
                    };
                    // A person's terminal decision is never stale engine progress.
                    let repairable = match actual.category {
                        StatusCategory::Todo
                        | StatusCategory::Queued
                        | StatusCategory::InProgress
                        | StatusCategory::InReview => true,
                        StatusCategory::Unknown => [
                            ProjectedStatus::Failed,
                            ProjectedStatus::ProviderFailed,
                            ProjectedStatus::Parked,
                            ProjectedStatus::Skipped,
                        ]
                        .iter()
                        .any(|status| actual.name == status.word()),
                        StatusCategory::Draft
                        | StatusCategory::Backlog
                        | StatusCategory::Done
                        | StatusCategory::Cancelled => false,
                    };
                    if !repairable {
                        baseline.repair_pending.remove(&id);
                        continue;
                    }
                    confirmed.push((root.clone(), id.clone(), wanted));
                    if actual.category != wanted.status().category {
                        baseline.repair_pending.insert(id.clone());
                    }
                    if actual.category != wanted.status().category
                        && !baseline.repair_deferred.contains(&id)
                    {
                        updates.push(onetaskgraph_core::UpdateBatchItem {
                            item: id.to_string(),
                            status: Some(wanted.status().category),
                            ..Default::default()
                        });
                    }
                }
                if !updates.is_empty() {
                    let batch = onetaskgraph_core::UpdateBatch {
                        schema_version: 1,
                        updates,
                    };
                    let answer = attempt.call(
                        StoreCall::TaskUpdate,
                        Deadline::Write {
                            per_item,
                            items: batch.updates.len(),
                        },
                        attempt.engine.update_tasks(&source, &batch),
                    );
                    match answer {
                        Ok(Ok(answer))
                            if answer.results.len() == batch.updates.len()
                                && answer
                                    .results
                                    .iter()
                                    .zip(&batch.updates)
                                    .all(|(entry, requested)| entry.item == requested.item) =>
                        {
                            for (entry, requested) in answer.results.into_iter().zip(&batch.updates)
                            {
                                match entry.outcome {
                                    onetaskgraph_core::BatchOutcome::Written => {
                                        let id =
                                            requested.item.parse::<GlobalId>().map_err(|why| {
                                                Failed::from(format!("status repair id: {why}"))
                                            })?;
                                        if let Some(actual) = baseline
                                            .repair_current
                                            .get_mut(&source)
                                            .and_then(|items| items.get_mut(&id))
                                        {
                                            actual.category =
                                                requested.status.expect("status correction");
                                        }
                                    }
                                    outcome => {
                                        source_failed = true;
                                        crate::sys::require_ownership_check();
                                        // llmlint: ignore-block[changed_behavior_has_e2e] a14 requires deferring a moved version. These status-only corrections send no version/priority/assignee guard, so the released local-md and scripted transport cannot produce VersionMoved; simulating the linked engine would mock the layer under test.
                                        if outcome == onetaskgraph_core::BatchOutcome::VersionMoved
                                        {
                                            baseline.repair_deferred.insert(
                                                requested.item.parse::<GlobalId>().map_err(
                                                    |why| {
                                                        Failed::from(format!(
                                                            "status repair id: {why}"
                                                        ))
                                                    },
                                                )?,
                                            );
                                        }
                                        // llmlint: ignore-end[changed_behavior_has_e2e]
                                        failures.push(format!(
                                            "source '{source}' task '{}': {:?}: {}",
                                            entry.item,
                                            outcome,
                                            entry
                                                .reason
                                                .as_deref()
                                                .unwrap_or("status correction was not accepted")
                                        ));
                                    }
                                }
                            }
                        }
                        // llmlint: ignore-block[changed_behavior_has_e2e] onetaskgraph Engine::update_tasks returns one ordered result for every request and one_each converts malformed external batches into per-item errors, exercised by the partial-refusal journey. This defensive dependency-contract guard cannot be reached through external transport without mocking that engine.
                        Ok(Ok(answer)) => {
                            source_failed = true;
                            crate::sys::require_ownership_check();
                            failures.push(format!("source '{source}' returned an incomplete status correction batch: {:?}", answer.results));
                        }
                        // llmlint: ignore-end[changed_behavior_has_e2e]
                        Ok(Err(why)) => {
                            source_failed = true;
                            crate::sys::require_ownership_check();
                            failures.push(format!(
                                "source '{source}' status discrepancies remain: {why}"
                            ));
                        }
                        Err(why) => {
                            crate::sys::require_ownership_check();
                            return Err(why);
                        }
                    }
                }
                for (root, id, wanted) in confirmed {
                    if baseline
                        .repair_current
                        .get(&source)
                        .and_then(|items| items.get(&id))
                        .is_some_and(|actual| actual.category == wanted.status().category)
                        && wanted.status().category != StatusCategory::Unknown
                    {
                        if let Some(item) = baseline.landed.items.get_mut(&root) {
                            item.status = Some(wanted);
                        }
                        baseline.repair_pending.remove(&id);
                    }
                }
                baseline.save();
                if !source_failed
                    && !baseline
                        .repair_deferred
                        .iter()
                        .any(|id| id.source == source)
                {
                    baseline.repaired.insert((snapshot.claim, source));
                }
            }
            if failures.is_empty() {
                if !closed {
                    crate::ordering::meet("ONEPIPELINE_TEST_STATUS_REPAIR_LAUNCH_GATE")
                        .map_err(|why| Failed::from(why.to_string()))?;
                }
                Ok(())
            } else {
                let mut failed = Failed::from(failures.join("; "));
                failed.wait = failures_wait(&errors);
                Err(failed)
            }
        },
    )
}

/// The engine-owned project keys the snapshot restates with another value than the one last
/// landed, each with the value to write. A key the baseline does not hold — one the destination
/// never held — is never written.
fn moved_project_keys<'a>(
    snapshot: &'a Snapshot,
    landed: &LandedBaseline,
) -> Vec<(&'a String, &'a Value)> {
    snapshot
        .project_metadata
        .iter()
        .filter(|(key, value)| {
            landed
                .project_metadata
                .get(*key)
                .is_some_and(|held| held != *value)
        })
        .collect()
}

/// One lineage an attempt sends a targeted update to: its item, and what that item says as far
/// as the run knows.
struct Held {
    id: GlobalId,
    item: LandedItem,
    edges: Edges,
}

/// Where what the run knows of one item's dependency edges came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edges {
    /// The baseline's: what the run itself last landed, so an update names them only where they
    /// moved.
    Landed,
    /// None: the item was read by its own id, and a read of one task does not answer its edges,
    /// so an update names every edge the lineage declares and the store sends the difference.
    Unread,
}

/// What an attempt's writes have come to so far: the counts, the spend and the tickets each
/// write reported, and the tickets it could not keep in step.
#[derive(Default)]
struct Carrying {
    actions: Option<ProjectionActions>,
    spent: Vec<onetaskgraph_core::Spent>,
    delivered: Vec<Delivered>,
}

impl Carrying {
    fn actions(&mut self) -> &mut ProjectionActions {
        self.actions.get_or_insert_with(ProjectionActions::default)
    }

    /// A failure part-way, carrying every ticket the writes before it reported.
    fn failed(&self, mut failed: Failed) -> Failed {
        let mut delivered: Vec<Map<String, Value>> = self.delivered.iter().map(verbatim).collect();
        delivered.append(&mut failed.delivered);
        failed.delivered = delivered;
        failed
    }

    /// The attempt as it ended once every write landed: refused or retried where a ticket could
    /// not be kept in step — its deliverer stays unlanded, so the next attempt carries it again —
    /// and otherwise landed.
    fn finish(self) -> Result<Landed, Failed> {
        let delivered: Vec<Map<String, Value>> = self.delivered.iter().map(verbatim).collect();
        if let Some(tickets) = failed_deliveries(&self.delivered) {
            let mut failed = Failed::from(format!(
                "the write landed, but the store could not keep every delivered ticket in step: \
                 {tickets}"
            ));
            let failures = || {
                self.delivered
                    .iter()
                    .filter_map(|entry| match &entry.outcome {
                        DeliveryOutcome::Failed { failure, .. } => Some(failure),
                        DeliveryOutcome::Written { .. }
                        | DeliveryOutcome::Unchanged { .. }
                        | DeliveryOutcome::Left { .. } => None,
                    })
            };
            failed.classified = Classified::of_all(failures().map(Classified::of_delivery));
            failed.wait = failures()
                .filter_map(Failure::retry_after_seconds)
                .max()
                .map(Duration::from_secs);
            failed.delivered = delivered;
            return Err(failed);
        }
        Ok(Landed {
            actions: self.actions,
            spent: summed(self.spent.iter()),
            delivered,
        })
    }
}

/// Whether any ticket a write reported could not be kept in step with its deliverer.
fn any_failed(delivered: &[Delivered]) -> bool {
    delivered.iter().any(|entry| match &entry.outcome {
        DeliveryOutcome::Failed { .. } => true,
        DeliveryOutcome::Written { .. }
        | DeliveryOutcome::Unchanged { .. }
        | DeliveryOutcome::Left { .. } => false,
    })
}

/// Create the lineages the board holds no item for: one member copy naming exactly them, over
/// a shadow store holding their documents and a project origin used only to find its counterpart.
/// The baseline records where each landed.
fn create(
    attempt: &Attempt,
    per_item: NonZeroU64,
    snapshot: &Snapshot,
    (renderings, created): (&BTreeMap<String, Rendering>, &BTreeSet<String>),
    baseline: &mut Baseline,
    ends: &mut BTreeMap<String, GlobalId>,
    carrying: &mut Carrying,
) -> Result<(), Failed> {
    // A shadow store this worker cannot write is its own failure, classed by nobody and so
    // retried: `store::an_unwritable_shadow_store_is_reported_retried_and_recovered`.
    write_shadow(snapshot, created, ends).map_err(|why| carrying.failed(why.into()))?;
    if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_PROJECTION_AUTHOR_GATE") {
        eprintln!("{error}");
    }
    write_shadow_assets(attempt, snapshot, created).map_err(|failed| carrying.failed(failed))?;
    let members = CopyItems::new(
        created
            .iter()
            .map(|root| member_id(snapshot, root))
            .collect(),
    )
    .expect("a creation names at least one lineage");
    let mut request = CopyRequest {
        items: CopyItems::new(vec![shadow_id(&project_file(&snapshot.project))])
            .expect("one item is not none"),
        scope: CopyScope::MembersOnly(members.clone()),
        destination: snapshot.project.global().source,
        status_policy: StatusPolicy::Source,
        target_task: None,
        into: None,
        match_by: None,
        recreate: false,
        create: false,
        dry_run: false,
        comments: false,
        no_link: false,
        expect: None,
        // No narrowing: every member is copied whatever its status, as before the store
        // could narrow a copy by it.
        statuses: Vec::new(),
        // No condition on the counterpart: every member is written as before the store could
        // guard a write by what its counterpart holds.
        conditions: onetaskgraph_core::CopyConditions::default(),
    };
    // The one call that is linear in what it carries, so the one whose deadline is.
    let deadline = Deadline::Write {
        per_item,
        items: created.len(),
    };
    let copied = attempt
        .call(
            StoreCall::ProjectCopy,
            deadline,
            attempt.engine.copy(&request),
        )
        .map_err(|failed| carrying.failed(failed))?;
    let copied = match copied {
        // A routed destination with no member project is its initial creation. The store
        // refuses MembersOnly before writing anything, so only this typed refusal permits
        // the full copy that creates the project. Every other error propagates unchanged.
        Err(EngineError::NoProjectCounterpart { missing, .. })
            // llmlint: ignore[changed_behavior_has_e2e] the home is always the shadow's explicit origin, so a normal request cannot lack its home counterpart; the guard keeps such a malformed request from falling back. The routed missing-counterpart path is driven in multi_source's live-add journey.
            if missing != request.destination =>
        {
            let project =
                destination_project(attempt, snapshot).map_err(|failed| carrying.failed(failed))?;
            restate_shadow_project(snapshot, &project)
                .map_err(|why| carrying.failed(why.into()))?;
            request.scope = CopyScope::Members(members);
            attempt
                .call(
                    StoreCall::ProjectCopy,
                    deadline,
                    attempt.engine.copy(&request),
                )
                .map_err(|failed| carrying.failed(failed))?
        }
        answer => answer,
    };
    let report = copied.map_err(|error| carrying.failed(Failed::engine(PROJECT_COPY, &error)))?;
    // The items are on the board and the baseline does not say so yet: the window a stop
    // waits out through [`hold_landing`].
    if let Err(error) = crate::ordering::meet("ONEPIPELINE_TEST_PROJECTION_LANDED_GATE") {
        eprintln!("{error}");
    }
    let counted = actions(&report);
    let into = carrying.actions();
    into.created = into.created.saturating_add(counted.created);
    into.updated = into.updated.saturating_add(counted.updated);
    into.unchanged = into.unchanged.saturating_add(counted.unchanged);
    into.orphaned = into.orphaned.saturating_add(counted.orphaned);
    // A deliverer whose tickets the store could not keep in step stays unlanded, so the next
    // attempt carries it again.
    let behind: std::collections::HashSet<&GlobalId> = report
        .delivered
        .iter()
        .filter(|entry| any_failed(std::slice::from_ref(*entry)))
        .map(|entry| &entry.deliverer)
        .collect();
    let landed = learn(&report, snapshot, created);
    let mut unconfirmed = Vec::new();
    for (root, destination) in &landed {
        ends.insert(root.clone(), destination.clone());
        if behind.contains(destination) {
            continue;
        }
        if let Some(now) = renderings.get(root) {
            let mut item = now.item.landed_at(destination);
            if item
                .metadata
                .contains_key(crate::taskgraph::BODY_DIGEST_KEY)
            {
                // Unconfirmed until it is read back below: an attempt ending before then
                // leaves the next one to send the body and its digest again.
                item.content_sha256 = sha256("");
                item.metadata.remove(crate::taskgraph::BODY_DIGEST_KEY);
                unconfirmed.push((root, destination, now));
            }
            baseline.landed.items.insert(root.clone(), item);
        }
    }
    baseline.save();
    carrying.spent.extend(report.spent.iter().cloned());
    carrying.delivered.extend(report.delivered.iter().cloned());
    // A copy's report says nothing of the body a destination stored, so it is read back once.
    for (root, destination, now) in unconfirmed {
        let task = attempt
            .task(destination)
            .map_err(|failed| carrying.failed(failed))?;
        mark_stored_body(attempt, per_item, destination, now, &task.item, carrying)?;
        baseline
            .landed
            .items
            .insert(root.clone(), now.item.landed_at(destination));
        baseline.save();
    }
    Ok(())
}

/// Make the digest `now` marks its engine-written body with the one of the body `stored`
/// holds, where the store kept other Markdown than it was sent.
///
/// `stored` is what the write that sent the body answered, or the read straight after it: a
/// later read may hold a person's edit, which this would vouch for.
fn mark_stored_body(
    attempt: &Attempt,
    per_item: NonZeroU64,
    id: &GlobalId,
    now: &Rendering,
    stored: &Task,
    carrying: &mut Carrying,
) -> Result<(), Failed> {
    let key = crate::taskgraph::BODY_DIGEST_KEY;
    let digest = json!(onetaskgraph_core::Sha256Digest::of(
        stored.content.as_deref().unwrap_or_default().as_bytes()
    ));
    if now
        .item
        .metadata
        .get(key)
        .is_none_or(|sent| *sent == digest)
    {
        return Ok(());
    }
    let named = MetadataKey::new(key.to_owned())
        .map_err(|why| carrying.failed(format!("key '{key}': {why}").into()))?;
    let mut update = TaskUpdate::default();
    update.metadata_set.insert(named, digest);
    let answer = attempt
        .call(
            StoreCall::TaskUpdate,
            Deadline::Write { per_item, items: 1 },
            attempt.engine.update_task(id, &update),
        )
        .map_err(|failed| carrying.failed(failed))?
        .map_err(|error| carrying.failed(Failed::engine(TASK_UPDATE, &error)))?;
    attempt.wrote(&answer.written);
    carrying.spent.extend(answer.spent.iter().cloned());
    Ok(())
}

/// Send one existing item the targeted update that makes it say what its lineage now renders:
/// every field that differs from what the run knows it holds, and nothing else. The baseline
/// advances the moment it lands.
fn update(
    attempt: &Attempt,
    per_item: NonZeroU64,
    (root, held, now, settled): (&str, &Held, &Rendering, bool),
    ends: &BTreeMap<String, GlobalId>,
    baseline: &mut Baseline,
    carrying: &mut Carrying,
) -> Result<(), Failed> {
    let mut update =
        difference(held, now, ends).map_err(|why| carrying.failed(Failed::from(why)))?;
    if baseline.repair_pending.contains(&held.id) {
        update.status = None;
    }
    let landed = || {
        let mut item = now.item.landed_at(&held.id);
        if baseline.repair_pending.contains(&held.id) {
            item.status = held.item.status;
        }
        item
    };
    if update.is_empty() {
        // The run knew the item to say what it renders in every field it writes; only where the
        // item is had to be learned.
        let item = landed();
        baseline.landed.items.insert(root.to_owned(), item);
        baseline.save();
        return Ok(());
    }
    let item = crate::storeops::Scope::Item {
        item: root,
        settled,
    };
    let answer = crate::storeops::about(item, || {
        attempt.call(
            StoreCall::TaskUpdate,
            Deadline::Write { per_item, items: 1 },
            attempt.engine.update_task(&held.id, &update),
        )
    })
    .map_err(|failed| carrying.failed(failed))?
    .map_err(|error| carrying.failed(Failed::engine(TASK_UPDATE, &error)))?;
    attempt.wrote(&answer.written);
    let counted = carrying.actions();
    if answer.written.is_empty() {
        counted.unchanged = counted.unchanged.saturating_add(1);
    } else {
        counted.updated = counted.updated.saturating_add(1);
    }
    // A reopen is the word moving off a closed one the item held — the run's own landing, or
    // what a cold adoption read off the item by its id — onto an open one: a retry or a requeue
    // of a cancelled node, which the store pairs with reopening the item.
    let closed = |word: Option<ProjectedStatus>| {
        matches!(
            word,
            Some(ProjectedStatus::Done | ProjectedStatus::Cancelled)
        )
    };
    if answer
        .written
        .contains(&onetaskgraph_plugin_api::UpdatedField::Status)
        && closed(held.item.status)
        && !closed(now.item.status)
    {
        counted.reopened = counted.reopened.saturating_add(1);
    }
    carrying.spent.extend(answer.spent.iter().cloned());
    let behind = any_failed(&answer.delivered);
    carrying.delivered.extend(answer.delivered);
    if update.content.is_some() {
        crate::storeops::about(item, || {
            mark_stored_body(attempt, per_item, &held.id, now, &answer.task, carrying)
        })?;
    }
    if !behind {
        let item = landed();
        baseline.landed.items.insert(root.to_owned(), item);
        baseline.save();
    }
    Ok(())
}

/// The targeted update that makes an item holding `held` say what `now` renders: each field that
/// differs, and nothing else. `task_document`'s rendering is what `now` is, so this is a
/// difference of one rendering against what landed, never a second rendering beside it.
fn difference(
    held: &Held,
    now: &Rendering,
    ends: &BTreeMap<String, GlobalId>,
) -> Result<TaskUpdate, String> {
    let (was, is) = (&held.item, &now.item);
    let mut update = TaskUpdate::default();
    if was.title != is.title {
        update.title = Some(is.title.clone());
    }
    if was.content_sha256 != is.content_sha256 {
        update.content = Some(now.content.clone());
    }
    if was.status != is.status {
        update.status = is.status.map(ProjectedStatus::status);
    }
    for (key, value) in &is.metadata {
        if was.metadata.get(key) != Some(value) {
            let named =
                MetadataKey::new(key.clone()).map_err(|why| format!("key '{key}': {why}"))?;
            update.metadata_set.insert(named, value.clone());
        }
    }
    for key in was.metadata.keys() {
        if !is.metadata.contains_key(key) {
            let named =
                MetadataKey::new(key.clone()).map_err(|why| format!("key '{key}': {why}"))?;
            update.metadata_remove.insert(named);
        }
    }
    if was.delivers != is.delivers {
        update.delivers = Some(
            is.delivers
                .iter()
                .map(|ticket| {
                    TaskRef::new(ticket.clone()).map_err(|why| format!("ticket '{ticket}': {why}"))
                })
                .collect::<Result<_, _>>()?,
        );
    }
    // The edges as a set: a plan edit that reorders a node's `deps` leaves the board's
    // blocking edges exactly as they stand, so it writes none.
    // llmlint: ignore[changed_behavior_has_e2e] driven end to end: each rework in
    // `review_round::the_busy_review_round_ends_answered_and_true_and_records_what_it_spent`
    // reorders the two-parent draft's `deps` (its reworked parent's replacement moves to the
    // end) with the same parents, and that journey fails naming the write the store answered
    // as unchanged when this compares the edges in order.
    let set = |edges: &[String]| edges.iter().cloned().collect::<BTreeSet<String>>();
    let edges_moved = match held.edges {
        Edges::Landed => set(&was.depends_on) != set(&is.depends_on),
        Edges::Unread => !is.depends_on.is_empty(),
    };
    if edges_moved {
        update.depends_on = Some(
            is.depends_on
                .iter()
                .map(|far| {
                    let end = ends.get(far).ok_or_else(|| {
                        format!(
                            "the edge onto '{far}' names a lineage with no item on the board yet"
                        )
                    })?;
                    Ok(DependencyEdge {
                        from: DependencyEndpoint::from_native(
                            held.id.native.clone(),
                            ItemKind::Task,
                        ),
                        to: DependencyEndpoint::new(end.to_string(), ItemKind::Task)?,
                        kind: DependencyKind::Blocks,
                    })
                })
                .collect::<Result<_, String>>()?,
        );
    }
    Ok(update)
}

/// Every call's reported spend, summed into the one object the record carries: requests
/// added, and each budget added to the one of the same name and unit, a lower bound wherever
/// any summand was. `None` where no call reported any.
// llmlint: ignore[changed_behavior_has_e2e] every metered journey drives this end to end — one
// update's spend recorded exactly by
// `writeback_projections::the_record_carries_exactly_what_the_update_said_it_wrote_and_spent`,
// and attempts of several updates by the comparable plan's `writeback_cost` — but no journey
// reads a record summing several against the meter's own figures, which the source can only
// report as its running total;
// `writeback::tests::spent_is_summed_across_every_call_that_reports_one` holds that sum, budget
// by budget.
fn summed<'a>(
    spends: impl Iterator<Item = &'a onetaskgraph_core::Spent>,
) -> Option<Map<String, Value>> {
    let mut total: Option<onetaskgraph_core::Spent> = None;
    for spent in spends {
        let Some(sum) = total.as_mut() else {
            total = Some(spent.clone());
            continue;
        };
        sum.requests = sum.requests.saturating_add(spent.requests);
        for budget in &spent.budgets {
            match sum
                .budgets
                .iter_mut()
                .find(|held| held.budget == budget.budget && held.unit == budget.unit)
            {
                Some(held) => {
                    held.amount = held.amount.saturating_add(budget.amount);
                    held.lower_bound |= budget.lower_bound;
                }
                None => sum.budgets.push(budget.clone()),
            }
        }
        sum.budgets
            .sort_by(|left, right| (&left.budget, &left.unit).cmp(&(&right.budget, &right.unit)));
    }
    total.as_ref().map(verbatim)
}

/// Which lineages one attempt carries, decided off the baseline before anything is read.
struct Decided {
    /// What the decision was made for.
    scope: Scope,
    /// Roots whose projection differs from what the baseline says landed: the copy's members.
    carried: BTreeSet<String>,
    /// Roots the baseline does not hold whose item the run knows an id for: each read once by
    /// that id, and carried only where the read differs.
    unread: BTreeMap<String, GlobalId>,
}

/// Decide what one attempt carries.
///
/// A lineage the baseline holds is carried when its projection, rendered from the snapshot
/// alone, differs from what the baseline says landed. The one field a copy writes that the
/// baseline does not keep is a node's GitHub repository, and no edit changes that alone: a
/// `retry` moves the lineage's head, so `onepipeline.node` differs, and a `requeue` moves its
/// word — so a lineage whose repository moved differs from the baseline in a field it does
/// keep, whichever driver asks. A lineage the baseline does not hold is read by the id the run
/// knows for it, or, where it knows none, carried: the copy creates it. A stop's release
/// carries only the unstarted lineages the baseline says are `queued`, and creates nothing.
fn decide(
    snapshot: &Snapshot,
    lineages: &Lineages,
    renderings: &BTreeMap<String, Rendering>,
    baseline: &Baseline,
    scope: Scope,
) -> Decided {
    let mut decided = Decided {
        scope,
        carried: BTreeSet::new(),
        unread: BTreeMap::new(),
    };
    for root in lineages.roots() {
        let held = baseline.landed.items.get(root);
        let Some(now) = renderings.get(root) else {
            // A lineage that does not render is carried, so the attempt fails saying why.
            if scope == Scope::Driven {
                decided.carried.insert(root.clone());
            }
            continue;
        };
        match scope {
            Scope::Driven => match held {
                Some(held) => {
                    if !held.says_what(&now.item) {
                        decided.carried.insert(root.clone());
                    }
                }
                None => match known_id(snapshot, lineages, root) {
                    Some(id) => {
                        decided.unread.insert(root.clone(), id);
                    }
                    None => {
                        decided.carried.insert(root.clone());
                    }
                },
            },
            Scope::Release => {
                if now.item.status != Some(ProjectedStatus::Todo) {
                    continue;
                }
                match held {
                    Some(held) => {
                        if held.status == Some(ProjectedStatus::Queued) {
                            decided.carried.insert(root.clone());
                        }
                    }
                    None => {
                        if let Some(id) = known_id(snapshot, lineages, root) {
                            decided.unread.insert(root.clone(), id);
                        }
                    }
                }
            }
        }
    }
    decided
}

/// The destination id the run knows for a lineage the baseline does not hold, furthest along
/// first: the origin the previous driver's shadow document recorded for the head or any
/// attempt before it — which is where a board an older build wrote keeps one item per attempt
/// — and otherwise the task the root was read out of at launch, in that task's own source: the
/// one its record names for a member's task, and the home's for the home's own.
fn known_id(snapshot: &Snapshot, lineages: &Lineages, root: &str) -> Option<GlobalId> {
    let home = snapshot.project.global().source;
    let folder = snapshot
        .dir
        .join("tasks")
        .join(project_file(&snapshot.project));
    let recorded = lineages.chain(root).and_then(|chain| {
        chain.iter().rev().find_map(|node| {
            shadow_origin(&folder.join(format!("{}.md", task_file(node))))
                .filter(|id| id.source == home)
        })
    });
    recorded.or_else(|| {
        let record = snapshot.nodes.get(root)?.task_record.as_ref()?;
        let source = match &record.source {
            Some(source) => source.clone(),
            None => home,
        };
        Some(GlobalId::new(source, NativeId::from(record.id.as_str())))
    })
}

/// The sources the run itself knows its items are in: the home project's, and each member
/// task's own as the launch read it. A member project created after the launch — the one a
/// routed live `add` lands in — is the store's to name; see [`member_sources`].
fn plan_sources(snapshot: &Snapshot) -> BTreeSet<SourceName> {
    let mut sources = BTreeSet::from([snapshot.project.global().source]);
    sources.extend(
        snapshot
            .nodes
            .values()
            .filter_map(|node| node.task_record.as_ref()?.source.clone()),
    );
    sources
}

/// The sources of the member projects the home records at `onetaskgraph.members` — the store's
/// own list of the members it has created for this plan — read by one `project show` of the
/// home under the floor deadline. A source a route merely could send an item to is not one of
/// them until the store has created a member there. Empty, and said on standard error, where
/// the home cannot be read: the items it would have vouched for are then read by their ids.
fn member_sources(store: &Store, project: &QualifiedId) -> Vec<SourceName> {
    let home = project.global();
    let read = || -> Result<Vec<SourceName>, Failed> {
        let built = opened_within(store, Layer::default(), Deadline::Floor, Stretched::Once)?
            .map_err(|error| {
                Failed::classed(
                    format!("the store's configuration cannot be read: {error}"),
                    Classified::of_config(&error),
                )
            })?;
        let runtime = crate::taskgraph::runtime()
            .map_err(|error| format!("the store cannot be called: {error}"))?;
        crate::storeops::record(crate::storeops::Operation::Project);
        let answer = runtime
            .block_on(async {
                tokio::time::timeout(Deadline::Floor.within(), built.engine.project(&home)).await
            })
            .map_err(|_| Failed::from(Deadline::Floor.refusal(PROJECT_SHOW)))?
            .map_err(|error| Failed::engine(PROJECT_SHOW, &error))?;
        let held = shown(PROJECT_SHOW, &home, answer)?;
        let metadata = held.item.metadata.into_iter().collect();
        Ok(crate::taskgraph::members_of(&home, &metadata)?
            .into_iter()
            .map(|member| member.source)
            .collect())
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] a home that cannot be read here is a store
    // that fails a `project show` between two drivers of one run; what follows is the same empty
    // baseline any refused file takes, which `writeback_projections` drives end to end, and
    // `multi_source` drives this read answering.
    read().unwrap_or_else(|failed| {
        eprintln!(
            "onetaskgraph write-back could not read the members of '{project}': {}; an item the \
             landed baseline names outside the run's own sources is not taken as the run's",
            failed.said()
        );
        Vec::new()
    })
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// The destination item a shadow document names as its origin: `None` where there is no such
/// document or it names none, and — said on standard error, naming the document and why —
/// where it cannot be read as one, so the id the run falls back to is never chosen silently.
fn shadow_origin(path: &Path) -> Option<GlobalId> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        // llmlint: ignore-block[changed_behavior_has_e2e] a shadow document that is there and
        // cannot be read is a run directory whose permissions were taken away underneath the
        // run, which no CLI journey arranges; it is said and passed over exactly as a malformed
        // one is below.
        Err(error) => {
            eprintln!(
                "onetaskgraph write-back cannot read {}: {error}; the item it names is not \
                 taken as the lineage's",
                path.display()
            );
            return None;
        } // llmlint: ignore-end[changed_behavior_has_e2e]
    };
    let origin = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .ok_or_else(|| "it opens and closes no front matter".to_owned())
        .and_then(|(front, _)| crate::yaml::from_str::<Value>(front))
        .and_then(|front| match &front["metadata"][GlobalId::ORIGIN_KEY] {
            Value::Null => Ok(None),
            Value::String(origin) => origin
                .parse::<GlobalId>()
                .map(Some)
                .map_err(|why| format!("its origin '{origin}' {why}")),
            other => Err(format!("its origin is {other}, not an id")),
        });
    origin.unwrap_or_else(|why| {
        eprintln!(
            "onetaskgraph write-back cannot read {} as a shadow document: {why}; the item it \
             names is not taken as the lineage's",
            path.display()
        );
        None
    })
}

/// The store's records a rewrite of a shadow document that a creating copy reads next keeps:
/// its record of a create in flight.
///
/// A create an earlier attempt began and never saw answered is recorded on this shadow, and
/// only there (`onetaskgraph.creating`): the store finds the item that create made by the key it
/// records. So every rewrite of the shadow keeps it, and the retried create reaches that item
/// rather than filing a second; the store removes it in the write that links the item.
const CREATING: &[&str] = &[MetadataKey::CREATING_KEY];

/// The store's records the rewrite before each attempt keeps: a create in flight, and the link
/// the store recorded to the item a copy landed (`onetaskgraph.copies`, with the
/// `onetaskgraph.copy_locations` that means something only beside it).
///
/// No copy reads that rewrite: a copy reads only the documents [`write_shadow`] rewrites for
/// the lineages it creates, which keep only [`CREATING`], and it takes every other document
/// out. So a link this rewrite dropped is one nothing writes back, and the shadow of an item
/// already on the board would forget it the first time any lineage of the plan moved.
const REFRESHED: &[&str] = &[
    MetadataKey::CREATING_KEY,
    MetadataKey::COPIES_KEY,
    MetadataKey::COPY_LOCATIONS_KEY,
];

/// Everything else on the document is the snapshot's to say: the store's records survive a
/// rewrite only where `kept` names them, which is [`CREATING`] or [`REFRESHED`].
fn task_shadow(path: &Path, mut front: Value, content: &str, kept: &[&str]) -> Result<(), String> {
    for (key, record) in shadow_records(path, kept) {
        front["metadata"][key] = record;
    }
    document(path, &front, content)
}

/// The store's records `keys` names on the shadow document at `path` — a create in flight from
/// it (`onetaskgraph.creating`), the link to what a copy of it landed — each that the document
/// holds. A document that is not there, or that cannot be read as a shadow, records none:
/// [`shadow_origin`] says why on its read of the same document, and the rewrite then writes
/// exactly what it did before.
fn shadow_records<'k>(path: &Path, keys: &[&'k str]) -> Vec<(&'k str, Value)> {
    let Some(mut metadata) = shadow_front_metadata(path) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|key| {
            metadata
                .remove(*key)
                .filter(|record| !record.is_null())
                .map(|record| (*key, record))
        })
        .collect()
}

fn shadow_front_metadata(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    let (front, _) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    match crate::yaml::from_str::<Value>(front)
        .ok()?
        .get_mut("metadata")?
        .take()
    {
        Value::Object(metadata) => Some(metadata),
        _ => None,
    }
}

/// One lineage as the snapshot alone renders it: the half of its shadow task the landed
/// baseline keeps, and the body a targeted update sends where its digest moved.
struct Rendering {
    /// What the baseline would record were this to land, its destination not yet known.
    item: LandedItem,
    /// The body, which the baseline keeps only as a digest.
    content: String,
}

impl Rendering {
    fn of(snapshot: &Snapshot, lineages: &Lineages, root: &str) -> Result<Self, String> {
        let (front, content) = task_document(snapshot, lineages, root, &BTreeMap::new())?;
        let head = lineages
            .chain(root)
            .and_then(<[String]>::last)
            .ok_or_else(|| format!("no lineage is rooted at '{root}'"))?;
        let node = snapshot
            .nodes
            .get(head)
            .ok_or_else(|| format!("the snapshot holds no node '{head}'"))?;
        let item = LandedItem {
            destination: String::new(),
            title: front["title"].as_str().unwrap_or_default().to_owned(),
            content_sha256: sha256(&content),
            status: Some(snapshot.word_of(head)),
            metadata: owned(
                &front["metadata"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
            ),
            delivers: node.delivers.clone(),
            depends_on: node
                .deps
                .iter()
                .filter(|dep| !crate::graph::is_cross_dag(dep))
                .map(|dep| lineages.root_of(dep).to_owned())
                .collect(),
        };
        Ok(Self { item, content })
    }
}

fn sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The keys of a metadata map this engine owns — `onepipeline.*` — and no other.
fn owned(metadata: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    metadata
        .iter()
        .filter(|(key, _)| key.starts_with(OWNED_PREFIX))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

const OWNED_PREFIX: &str = "onepipeline.";

/// What this run has put on the board: the landed baseline, and the file it is kept in.
struct Baseline {
    repaired: BTreeSet<(Claim, SourceName)>,
    repair_projects: Vec<GlobalId>,
    repair_current: BTreeMap<SourceName, BTreeMap<GlobalId, Status>>,
    repair_boundary: Option<Claim>,
    repair_retry: Option<Instant>,
    repair_deferred: BTreeSet<GlobalId>,
    repair_pending: BTreeSet<GlobalId>,
    path: PathBuf,
    landed: LandedBaseline,
}

impl Baseline {
    /// The run's baseline, read as one whose items are in `known` — see [`plan_sources`] — or
    /// in a source `members` names, which is asked only where an item is in none of `known` —
    /// or an empty one where its directory holds none — a run an older
    /// build started — or holds one this build cannot read, which is said on standard error:
    /// either way every lineage is then read once by its own id rather than trusted.
    fn load(
        run_dir: &Path,
        project: &QualifiedId,
        known: &BTreeSet<SourceName>,
        members: impl FnOnce() -> Vec<SourceName>,
    ) -> Self {
        let path = run_dir.join(WRITEBACK_LANDED_FILE);
        let landed = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<LandedBaseline>(&text)
                .map_err(|error| error.to_string())
                .and_then(|landed| {
                    let mut sources = known.clone();
                    if landed.items.values().any(|item| {
                        item.destination
                            .parse::<GlobalId>()
                            .is_ok_and(|id| !known.contains(&id.source))
                    }) {
                        sources.extend(members());
                    }
                    landed.checked(project, &sources).map(|()| landed)
                }) {
                Ok(landed) => landed,
                Err(why) => {
                    eprintln!(
                        "onetaskgraph write-back cannot read {}: {why}; each item it would have \
                         named is read from the store once instead",
                        path.display()
                    );
                    LandedBaseline::empty(project)
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                LandedBaseline::empty(project)
            }
            // llmlint: ignore-block[changed_behavior_has_e2e] a baseline file that is there and
            // cannot be read is a run directory whose permissions were taken away underneath
            // the run, which no CLI journey arranges; it takes the same empty baseline a
            // missing file does, which `writeback_projections` drives end to end.
            Err(error) => {
                eprintln!(
                    "onetaskgraph write-back cannot read {}: {error}; each item it would have \
                     named is read from the store once instead",
                    path.display()
                );
                LandedBaseline::empty(project)
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        };
        Self {
            path,
            landed,
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
        }
    }

    fn repair_due(&self, snapshot: &Snapshot) -> bool {
        if self
            .repair_retry
            .is_some_and(|due| due > crate::timescale::now())
        {
            return false;
        }
        plan_sources(snapshot)
            .iter()
            .any(|source| !self.repaired.contains(&(snapshot.claim, source.clone())))
    }

    /// Whether the snapshot restates a project key the destination holds with another value
    /// than the one last projected — the one project-level change a copy carries. A key the
    /// destination does not hold is never written, so it is no change.
    fn project_differs(&self, snapshot: &Snapshot) -> bool {
        snapshot.project_metadata.iter().any(|(key, value)| {
            self.landed
                .project_metadata
                .get(key)
                .is_some_and(|held| held != value)
        }) || self.driver_differs(&snapshot.driver)
    }

    /// Whether the projection's driver claim asks the store anything: a claim to hold that is
    /// not what landed, or a release of a claim that landed naming this run.
    fn driver_differs(&self, driver: &DriverWrite) -> bool {
        match driver {
            DriverWrite::Hold(claim) => {
                self.landed.project_metadata.get(DRIVER_KEY)
                    != serde_json::to_value(claim).ok().as_ref()
            }
            DriverWrite::Release { run, host } => self.holds_claim_of(run, host),
            DriverWrite::Leave => false,
        }
    }

    /// Whether what landed of the project's claim names `run` on `host`, still held.
    fn holds_claim_of(&self, run: &str, host: &str) -> bool {
        self.held_claim_of(run, host).is_some()
    }

    /// What landed of the project's claim, where it names `run` on `host` and is still held.
    fn held_claim_of(&self, run: &str, host: &str) -> Option<crate::payload::DriverClaim> {
        self.landed
            .project_metadata
            .get(DRIVER_KEY)
            .and_then(|claim| {
                serde_json::from_value::<crate::payload::DriverClaim>(claim.clone()).ok()
            })
            .filter(|claim| claim.names(run, host) && !claim.is_released())
    }

    /// Rewrite the file atomically. Best effort, like the projection it records: a file that
    /// cannot be written is said on standard error, and the next driver reads each item once.
    fn save(&self) {
        // llmlint: ignore-block[changed_behavior_has_e2e] writing a file in the run's own
        // directory fails only on a host whose run directory has been made unwritable, which
        // no CLI journey arranges; every journey reading the baseline drives the write that
        // lands.
        let written = serde_json::to_vec_pretty(&self.landed)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                crate::ledger::write_atomic(&self.path, &bytes, crate::ledger::Durability::Record)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = written {
            eprintln!(
                "onetaskgraph write-back could not record what landed at {}: {error}",
                self.path.display()
            );
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
}

/// Seed the run's landed baseline from the launch's own read of its project, before the
/// first projection: every task's destination id, title, content, engine-owned metadata,
/// `delivers` and edges, as the store answered them. A settled task retains its read
/// status for the launch repair; an unsettled task is claimed by its first projection.
pub(crate) fn seed_landed(run_dir: &Path, project: &QualifiedId, read: &crate::taskgraph::Read) {
    let mut landed = LandedBaseline::empty(project);
    landed.project_metadata = owned(&read.project_metadata);
    for node in &read.plan.tasks {
        let Some(task) = read.tasks.get(&node.id) else {
            continue;
        };
        let depends_on = node
            .deps
            .iter()
            .filter(|dep| !crate::graph::is_cross_dag(dep))
            .cloned()
            .collect();
        let mut item = LandedItem::read(task, depends_on);
        if !read
            .metadata
            .get(&node.id)
            .is_some_and(|metadata| metadata.contains_key(crate::taskgraph::SETTLEMENT_KEY))
        {
            item.status = None;
        } else {
            // Sources may spell a known category differently, such as in-progress.
            // Keep that loaded category available to repair without reading it again.
            item.status = match task.item.status.category {
                StatusCategory::Todo => Some(ProjectedStatus::Todo),
                StatusCategory::Queued => Some(ProjectedStatus::Queued),
                StatusCategory::InProgress => Some(ProjectedStatus::InProgress),
                StatusCategory::InReview => Some(ProjectedStatus::InReview),
                StatusCategory::Done => Some(ProjectedStatus::Done),
                StatusCategory::Cancelled => Some(ProjectedStatus::Cancelled),
                StatusCategory::Draft | StatusCategory::Backlog | StatusCategory::Unknown => {
                    item.status
                }
            };
        }
        landed.items.insert(node.id.clone(), item);
    }
    Baseline {
        repaired: Default::default(),
        repair_projects: Vec::new(),
        repair_current: Default::default(),
        repair_boundary: None,
        repair_retry: None,
        repair_deferred: Default::default(),
        repair_pending: Default::default(),
        path: run_dir.join(WRITEBACK_LANDED_FILE),
        landed,
    }
    .save();
}

/// The write-back's landed baseline, `writeback-landed.json` in the run's directory: what
/// this run last put on the board, per lineage — the engine's own run state, written from its
/// own writes and the launch's own read, and never a cache of the store. It never feeds
/// scheduling. Entry 93 of `docs/contract-divergences.md` states the shape and is the one
/// source for it; only engine-owned `onepipeline.*` keys are kept, and no labels, no foreign
/// metadata and no project title or description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LandedBaseline {
    pub schema_version: u32,
    // llmlint: ignore-block[invalid_states_unrepresentable] the stored shape is JSON strings
    // by contract — a qualified project id, and node ids keying the items — each checked where
    // the file is read by `LandedBaseline::checked`, which refuses a project other than the
    // run's and an item naming no node.
    pub project: String,
    pub project_metadata: BTreeMap<String, Value>,
    pub items: BTreeMap<String, LandedItem>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// One lineage as it last landed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LandedItem {
    // llmlint: ignore-block[invalid_states_unrepresentable] the stored shape is JSON strings by
    // contract; `LandedBaseline::checked` refuses a destination that is not a qualified id and
    // a digest that is not lowercase SHA-256 hex, and node ids are the plain string every
    // identifier in this crate is.
    /// The qualified id of the destination item.
    pub destination: String,
    pub title: String,
    /// The lowercase hex SHA-256 of the content's UTF-8 bytes.
    pub content_sha256: String,
    /// The word last landed, or `None` for an item seeded from a read.
    pub status: Option<ProjectedStatus>,
    /// Engine-owned keys only.
    pub metadata: BTreeMap<String, Value>,
    /// The qualified tickets the item delivers.
    pub delivers: Vec<String>,
    /// The lineage roots the item depends on.
    pub depends_on: Vec<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

impl LandedBaseline {
    fn empty(project: &QualifiedId) -> Self {
        Self {
            schema_version: WRITEBACK_LANDED_SCHEMA_VERSION,
            project: project.as_str().to_owned(),
            project_metadata: BTreeMap::new(),
            items: BTreeMap::new(),
        }
    }

    /// Refuse a file this build did not write for this run: another version, another project,
    /// a destination that is not a qualified id or is in none of `sources` — the home's and its
    /// members', see [`plan_sources`] and [`member_sources`] — a digest that is not one, or a key the engine does not
    /// own.
    // llmlint: ignore-block[changed_behavior_has_e2e] every refusal below is one arm of this one
    // function, and they share one consequence, which is the only behaviour a driver shows: the
    // file is said on standard error with the arm's reason and the baseline is taken as empty,
    // each lineage then read once by its own id. That consequence is driven end to end by
    // `writeback_projections::a_landed_baseline_the_driver_cannot_read_is_said_and_each_item_read_by_its_id`
    // through the foreign-key arm, and
    // `writeback::tests::entry_93s_example_is_the_landed_baseline_the_worker_writes_and_reads`
    // holds every arm's refusal against the entry's own example. A journey per arm would drive
    // the same lines with a different sentence in the log.
    fn checked(&self, project: &QualifiedId, sources: &BTreeSet<SourceName>) -> Result<(), String> {
        if self.schema_version != WRITEBACK_LANDED_SCHEMA_VERSION {
            return Err(format!(
                "`schema_version` {} is not one this build reads \
                 ({WRITEBACK_LANDED_SCHEMA_VERSION})",
                self.schema_version
            ));
        }
        if self.project != project.as_str() {
            return Err(format!(
                "it records project '{}', and this run projects onto '{project}'",
                self.project
            ));
        }
        let foreign = |metadata: &BTreeMap<String, Value>| {
            metadata
                .keys()
                .find(|key| !key.starts_with(OWNED_PREFIX))
                .cloned()
        };
        if let Some(key) = foreign(&self.project_metadata) {
            return Err(format!(
                "`project_metadata` holds `{key}`, which is not the engine's"
            ));
        }
        for (root, item) in &self.items {
            if root.is_empty() {
                return Err("`items` holds an item under no node id".to_owned());
            }
            let destination = item
                .destination
                .parse::<GlobalId>()
                .map_err(|why| format!("item '{root}': `destination` {why}"))?;
            // llmlint: ignore[boundary_inputs_validated] the destination's source is what an id's
            // spelling decides on every store and is refused here; its project is not — a GitHub
            // issue's id names no project, and a `local-md` one is a file path — so no check of
            // the file alone could hold that line without refusing every hosted board's
            // baseline. The file is this engine's own record of its own writes, written only by
            // `Baseline::save`, and everything its spelling can refuse is refused in this function.
            if destination.source != project.global().source
                && !sources.contains(&destination.source)
            {
                return Err(format!(
                    "item '{root}': `destination` '{}' is not an item of this run's destination \
                     '{}' nor of a source its members are in",
                    item.destination,
                    project.global().source
                ));
            }
            let digest = &item.content_sha256;
            if digest.len() != 64
                || !digest
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
            {
                return Err(format!(
                    "item '{root}': `content_sha256` is not lowercase SHA-256 hex"
                ));
            }
            if let Some(key) = foreign(&item.metadata) {
                return Err(format!(
                    "item '{root}': `metadata` holds `{key}`, which is not the engine's"
                ));
            }
            for ticket in &item.delivers {
                ticket.parse::<GlobalId>().map_err(|why| {
                    format!("item '{root}': `delivers` names '{ticket}', which {why}")
                })?;
            }
            if item.depends_on.iter().any(String::is_empty) {
                return Err(format!(
                    "item '{root}': `depends_on` names an empty node id"
                ));
            }
        }
        Ok(())
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

impl LandedItem {
    /// One destination task as the store answered it: its content trimmed as the plan reader
    /// trims a body, its engine-owned keys, its tickets qualified in its own source, and the
    /// word it holds where it is one this engine writes. The edges are the caller's, because a
    /// read of one task does not answer them.
    fn read(task: &Qualified<Task>, depends_on: Vec<String>) -> Self {
        Self {
            destination: task.id.to_string(),
            title: task.item.title.clone(),
            content_sha256: sha256(task.item.content.as_deref().unwrap_or_default().trim()),
            // A word this engine never writes — a person's own, or a board's mapped option — is
            // no word it landed, so it reads as not known, which differs from every word a
            // rendering has and so is carried rather than trusted.
            status: serde_json::from_value(json!(task.item.status.name)).ok(),
            metadata: owned(&task.item.metadata.clone().into_iter().collect()),
            delivers: task
                .item
                .delivers
                .iter()
                .map(|entry| entry.in_source(&task.id.source).to_string())
                .collect(),
            depends_on,
        }
    }

    /// Whether this says on the board what `other` would: every field but where it is.
    fn says_what(&self, other: &Self) -> bool {
        self.title == other.title
            && self.content_sha256 == other.content_sha256
            && self.status == other.status
            && self.metadata == other.metadata
            && self.delivers == other.delivers
            && self.depends_on == other.depends_on
    }

    /// This rendering, landed on the item at `destination`.
    fn landed_at(&self, destination: &GlobalId) -> Self {
        Self {
            destination: destination.to_string(),
            ..self.clone()
        }
    }
}

/// One of the store's values, as the object the projection record carries it as: the
/// store's own serialisation, verbatim, so a reader of the record is told what the store
/// said.
fn verbatim(value: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(object)) => object,
        // Every value handed here is a struct the store serialises as an object.
        _ => Map::new(),
    }
}

/// Each ticket a copy report says the store failed to keep in step, named with its deliverer
/// and the store's own words about it — or `None` where it failed none.
fn failed_deliveries(delivered: &[Delivered]) -> Option<String> {
    let failed: Vec<String> = delivered
        .iter()
        .filter_map(|entry| match &entry.outcome {
            DeliveryOutcome::Failed { failure, .. } => Some(format!(
                "ticket {} (delivered by {}): {}",
                entry.ticket,
                entry.deliverer,
                failure
                    .message()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
            DeliveryOutcome::Written { .. }
            | DeliveryOutcome::Unchanged { .. }
            | DeliveryOutcome::Left { .. } => None,
        })
        .collect();
    (!failed.is_empty()).then(|| failed.join("; "))
}

/// The one item a `show` of `id` answered with, under the rules its answer is held to.
///
/// Nothing, with no failure beside it, is the item not being there — the store's own reading
/// of an empty `show`, which no retry changes. Nothing because a source failed is that
/// failure, classed by the sources that could not answer.
fn shown<T>(
    call: &str,
    id: &GlobalId,
    answer: QueryResponse<Qualified<T>>,
) -> Result<Qualified<T>, Failed> {
    if !answer.errors.is_empty() {
        return Err(Failed::partial(call, &answer.errors));
    }
    // llmlint: ignore-block[changed_behavior_has_e2e] These refusals defend the linked
    // store's own answer: `Engine::project` and `Engine::task` answer one page holding at most
    // one item, under the id asked for, by construction, so no configuration a journey can
    // write reaches them.
    if answer.next.is_some() {
        return Err(format!("{call} of '{id}' claims another page").into());
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    let mut items = answer.items.into_iter();
    let Some(found) = items.next() else {
        return Err(Failed::classed(
            format!("{call} of '{id}' found nothing: it is not in the configured sources"),
            Classified::no_such_item(),
        ));
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] as above.
    if items.next().is_some() || found.id != *id {
        return Err(format!("{call} returned the wrong item for '{id}'").into());
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    Ok(found)
}

fn destination_project(attempt: &Attempt, snapshot: &Snapshot) -> Result<Project, Failed> {
    let id = snapshot.project.global();
    let answer = attempt
        .call(
            StoreCall::ProjectShow,
            Deadline::Floor,
            attempt.engine.project(&id),
        )?
        .map_err(|error| Failed::engine(PROJECT_SHOW, &error))?;
    Ok(shown(PROJECT_SHOW, &id, answer)?.item)
}

/// Build the shadow project the copy creating `created` projects onto the destination: the
/// project's origin, so MembersOnly finds its counterpart without reading or writing it,
/// and one task document per lineage created — and no other. Every edge onto a lineage whose
/// item exists names that item, so the copy resolves it without the far end's document.
///
/// Every field of a created document is decided by the module's ownership rule: the plan's own
/// fields are restated from the snapshot, and an item nobody has seen yet has no labels, no
/// repository but the plan's and no metadata but the engine's.
fn write_shadow(
    snapshot: &Snapshot,
    created: &BTreeSet<String>,
    ends: &BTreeMap<String, GlobalId>,
) -> Result<(), String> {
    let projects = snapshot.dir.join("projects");
    let tasks = snapshot
        .dir
        .join("tasks")
        .join(project_file(&snapshot.project));
    std::fs::create_dir_all(&projects).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&tasks).map_err(|e| e.to_string())?;
    document(
        &projects.join(format!("{}.md", project_file(&snapshot.project))),
        &json!({
            "title": snapshot.project.native(),
            "metadata": {GlobalId::ORIGIN_KEY: snapshot.project.as_str()}
        }),
        "",
    )?;
    let lineages = snapshot.lineages();
    let mut written: BTreeSet<PathBuf> = BTreeSet::new();
    for root in created {
        let (front, content) = task_document(snapshot, &lineages, root, ends)?;
        let path = tasks.join(format!("{}.md", task_file(root)));
        task_shadow(&path, front, &content, CREATING)?;
        written.insert(path);
    }
    // Only what this copy creates is a member: a document anything earlier left here — an
    // earlier creation, a superseded attempt, an older build's whole shadow, each read by
    // `known_id` before this runs — is taken out rather than left to stand as a task the copy
    // lists beside its members.
    for entry in std::fs::read_dir(&tasks).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_file() && !written.contains(&path) {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Preserve the existing home while a full copy creates its first routed member project.
///
/// Its classification too: a private coordinating plan's home is classified private, and the
/// store lands every task of such a plan canonically in that home — a public one with the
/// neutral view it makes of it — where a home restated as public would have each public task
/// routed by its repositories into a public source as a full item of the plan.
fn restate_shadow_project(snapshot: &Snapshot, project: &Project) -> Result<(), String> {
    let mut metadata = project.metadata.clone();
    metadata.insert(
        GlobalId::ORIGIN_KEY.into(),
        json!(snapshot.project.as_str()),
    );
    let mut front = json!({
        "title": project.title,
        "labels": project.labels,
        "metadata": metadata
    });
    if !project.repositories.is_empty() {
        front["repositories"] = json!(project.repositories);
    }
    if !project.classification.is_public() {
        front["classification"] = json!(project.classification.as_str());
    }
    document(
        &snapshot
            .dir
            .join("projects")
            .join(format!("{}.md", project_file(&snapshot.project))),
        &front,
        project.content.as_deref().unwrap_or_default(),
    )
}

/// Carry held images through the source APIs, before the creating copy reads the shadow.
fn write_shadow_assets(
    attempt: &Attempt,
    snapshot: &Snapshot,
    created: &BTreeSet<String>,
) -> Result<(), Failed> {
    use onetaskgraph_plugin_api::{AssetPayload, AssetWrite, ItemWrite, TaskSource};

    let config = serde_json::from_value(json!({"root": snapshot.dir}))
        .map_err(|why| Failed::from(format!("shadow configuration: {why}")))?;
    let shadow = onetaskgraph_local_md::LocalMdSource::new(config)
        .map_err(|why| Failed::from(why.to_string()))?
        .named(SourceName::new(SHADOW_SOURCE).expect("the shadow source name"));
    let lineages = snapshot.lineages();
    for root in created {
        let chain = lineages
            .chain(root)
            .ok_or_else(|| Failed::from("missing lineage".to_owned()))?;
        let mut sources = Vec::new();
        if let Some(record) = snapshot.nodes[root].task_record.as_ref() {
            let source = record
                .source
                .as_ref()
                .map_or(snapshot.project.source(), |s| s.as_str());
            sources.push(
                format!("{source}:{}", record.id)
                    .parse::<GlobalId>()
                    .map_err(|why| Failed::from(format!("root task: {why}")))?,
            );
        }
        let head = chain.last().expect("a lineage has a head");
        // A stated author supplies the replacement's bytes; the stored root is its fallback.
        let mut assets = BTreeMap::new();
        for id in sources
            .iter()
            .chain(snapshot.nodes[head].assets_from.iter())
        {
            crate::storeops::record(crate::storeops::Operation::TaskAssets);
            let held = attempt
                .runtime
                .block_on(async {
                    crate::timescale::within(
                        "deadline:task-assets",
                        Deadline::Floor.within(),
                        attempt.engine.task_assets(id),
                    )
                    .await
                })
                .map_err(|_| {
                    attempt.cancelled.set(true);
                    Failed::from(format!("reading assets_from {id} timed out"))
                })?
                .map_err(|why| {
                    Failed::classed(why.to_string(), Classified::of_engine(&why.error))
                })?;
            for asset in held {
                assets.insert(
                    asset.name.clone(),
                    AssetPayload::of(asset.name, asset.bytes),
                );
            }
        }
        let target = member_id(snapshot, root).native;
        attempt
            .runtime
            .block_on(async {
                let item = shadow
                    .get_task(&target)
                    .await?
                    .ok_or_else(|| SourceError::Refused {
                        message: format!("shadow task {target} is missing"),
                    })?;
                let mut depends_on = Vec::new();
                let mut cursor = None;
                loop {
                    let page = shadow
                        .task_dependencies(
                            &target,
                            onetaskgraph_plugin_api::Direction::DependsOn,
                            &onetaskgraph_plugin_api::PageRequest {
                                cursor,
                                limit: onetaskgraph_local_md::MAX_PAGE_SIZE,
                            },
                        )
                        .await?;
                    depends_on.extend(page.items);
                    match page.next {
                        Some(next) => cursor = Some(next),
                        None => break,
                    }
                }
                shadow
                    .write_task_with_assets(
                        &ItemWrite {
                            target: Some(target),
                            item,
                            depends_on,
                        },
                        None,
                        &AssetWrite {
                            assets: assets.into_values().collect(),
                            recorded_assets: None,
                        },
                    )
                    .await
            })
            .map_err(|why| Failed::from(why.to_string()))?;
    }
    Ok(())
}

/// What `onepipeline.rework` says on a rework's replacement: the node it replaces,
/// the reason, the instruction and each review comment it answers — the record
/// the fold kept off the `rework-requested` the reconciler judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ReworkProjected {
    // llmlint: ignore-block[invalid_states_unrepresentable] the `rework-requested` operation's
    // own fields, as `projection::ReworkRecord` folds them: a node id and prose the op's
    // compile refused blank, carried as the `String`s that record holds them as.
    replaces: String,
    reason: String,
    instruction: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    comments: Vec<crate::channel::ReworkComment>,
    /// The superseded node's settled head, so a host continuing the lineage can tell
    /// the commits the rework added from the ones before it (entry 130). Omitted where
    /// the run's record holds none.
    // llmlint: ignore[invalid_states_unrepresentable] copied from the run's own record, whose `heads` hold every node's settled head as the `String` the settlement carries — the crate has no commit-id type to hold it as — and the one reader of it, `continuation::rework_provenance`, refuses anything but a full commit id at the store's boundary.
    #[serde(skip_serializing_if = "Option::is_none")]
    replaces_head: Option<String>,
}

/// The `onepipeline.rework` record of each rework's replacement, keyed by the
/// replacement.
fn reworks_of(state: &RunState) -> BTreeMap<String, ReworkProjected> {
    state
        .reworks
        .iter()
        .map(|(replaces, rework)| {
            (
                rework.replacement.clone(),
                ReworkProjected {
                    replaces: replaces.clone(),
                    reason: rework.reason.clone(),
                    instruction: rework.instruction.clone(),
                    comments: rework.comments.clone(),
                    replaces_head: crate::reply::replaces_head(state, replaces),
                },
            )
        })
        .collect()
}

/// Targeted updates bypass the copy, so they must also replace the shadow's old documents.
fn refresh_shadow(snapshot: &Snapshot, baseline: &Baseline) -> Result<(), String> {
    let tasks = snapshot
        .dir
        .join("tasks")
        .join(project_file(&snapshot.project));
    std::fs::create_dir_all(&tasks).map_err(|error| error.to_string())?;
    let ends = baseline
        .landed
        .items
        .iter()
        .filter_map(|(root, item)| {
            item.destination
                .parse::<GlobalId>()
                .ok()
                .map(|id| (root.clone(), id))
        })
        .collect();
    let lineages = snapshot.lineages();
    for root in lineages.roots() {
        let (front, content) = task_document(snapshot, &lineages, root, &ends)?;
        task_shadow(
            &tasks.join(format!("{}.md", task_file(root))),
            front,
            &content,
            REFRESHED,
        )?;
    }
    Ok(())
}

/// The node fields only a live edit sets, which [`task_document`] renders onto a task under
/// [`node_field_key`] like every node field, and which no plan authors: a ruling's
/// `amendment`, a note's `context`, a park's `parked`, a retry's `resume`, and the `branch`
/// a continuation or an adoption pins a node to. The one statement of them that
/// `plan writeback-keys` reads.
pub(crate) const LIVE_EDIT_FIELDS: [&str; 5] =
    ["amendment", "branch", "context", "parked", "resume"];

/// The store key a node field is rendered onto a task under: `onepipeline.<field>`.
pub(crate) fn node_field_key(field: &str) -> String {
    format!("{}{field}", crate::taskgraph::RESERVED)
}

/// Every plan-store metadata key the write-back writes and no plan authors, by scope, each
/// sorted and once: what `plan writeback-keys` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct WritebackKeys {
    /// On a task: the projection-only keys, and each live-edit field's key.
    pub(crate) task: BTreeSet<String>,
    /// On the project: the projection-only project keys.
    pub(crate) project: BTreeSet<String>,
}

/// The keys the write-back owns, read off the constants that decide what it writes.
pub(crate) fn writeback_keys() -> WritebackKeys {
    WritebackKeys {
        task: crate::taskgraph::PROJECTION_ONLY
            .iter()
            .map(|key| (*key).to_owned())
            .chain(LIVE_EDIT_FIELDS.iter().map(|field| node_field_key(field)))
            .collect(),
        project: crate::taskgraph::PROJECT_PROJECTION_ONLY
            .iter()
            .map(|key| (*key).to_owned())
            .collect(),
    }
}

/// One lineage's shadow task document — its front matter and its body — as the snapshot
/// renders it: the one statement of what each field of a lineage's projection is.
///
/// Keyed by the lineage's `root` and saying what its head says: the head's title (the root
/// id where it carries none), word, body, edges, `delivers` and fields, with `onepipeline.id`
/// the root's, `onepipeline.node` the head's and `onepipeline.supersedes` the ids between. It
/// is the half the run alone decides, which is what tells a lineage whose projection changed
/// from what landed from one whose did not — see [`decide`] — and what a targeted update is the
/// difference of: see [`difference`]. An edge onto a lineage `ends` names an item for is
/// written as that item's id; any other names the far lineage's shadow task.
fn task_document(
    snapshot: &Snapshot,
    lineages: &Lineages,
    root: &str,
    ends: &BTreeMap<String, GlobalId>,
) -> Result<(Value, String), String> {
    let chain = lineages
        .chain(root)
        .ok_or_else(|| format!("no lineage is rooted at '{root}'"))?;
    let (head, superseded) = chain
        .split_last()
        .ok_or_else(|| format!("the lineage rooted at '{root}' holds no node"))?;
    let node = snapshot
        .nodes
        .get(head)
        .ok_or_else(|| format!("the snapshot holds no node '{head}'"))?;
    let mut wire = serde_json::to_value(node).map_err(|e| e.to_string())?;
    // A value the launch resolved is written as the plan authored it, wherever the node still
    // holds what it was resolved to: a path of this checkout is not the task's, and writing it
    // would change the task's content digest with nobody having edited it. A replacement
    // carries its lineage root's values, so the root's record answers for the head too.
    if let Some(authored) = snapshot
        .authored
        .get(head.as_str())
        .or_else(|| snapshot.authored.get(root))
    {
        for (pointer, value) in authored {
            if let Some(held) = wire
                .pointer_mut(pointer)
                .filter(|held| held.as_str() == Some(value.resolved.as_str()))
            {
                *held = Value::String(value.authored.clone());
            }
        }
    }
    let mut wire = wire
        .as_object()
        .cloned()
        .ok_or_else(|| "node did not serialize as a mapping".to_owned())?;
    // The rulings' own words, never the attribution this run renders them under:
    // whose ruling one is, and the reference that declines it, are this run's, and
    // a run launched from the board later is a different run.
    for (key, unattributed) in [
        (
            "context",
            crate::note::without_attributions as fn(&str) -> String,
        ),
        ("amendment", |text: &str| {
            crate::ruling::split_attribution(text).1.to_owned()
        }),
    ] {
        if let Some(Value::String(text)) = wire.get(key) {
            let text = unattributed(text);
            wire.insert(key.to_owned(), Value::String(text));
        }
    }
    let title = wire
        .remove("title")
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| root.to_owned());
    let content = wire
        .remove("task")
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let deps = wire
        .remove("deps")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let repo = wire
        .remove("repo")
        .and_then(|v| v.as_str().map(str::to_owned));
    // The store's own field, never a reserved key.
    let delivers = wire
        .remove(DELIVERS_FIELD)
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    // `consumes` is keyed by dependency id, and the dependencies are written as their lineage
    // roots below, so its keys are too: the live graph rekeys a retried producer's dependent
    // onto the replacement, and a stored key naming `<id>-r2` beside a dependency naming `<id>`
    // is one the loader refuses.
    if let Some(Value::Object(consumes)) = wire.get("consumes") {
        let rooted: Map<String, Value> = consumes
            .iter()
            .map(|(dep, target)| (lineages.root_of(dep).to_owned(), target.clone()))
            .collect();
        wire.insert("consumes".to_owned(), Value::Object(rooted));
    }
    wire.remove("id");
    wire.remove("assets_from");
    // What the node was read out of rather than anything it says: the destination task's
    // own id, key and title are that task's, and a relaunch of a project this run projected
    // onto refuses `onepipeline.task_record` as a key no plan may state.
    let record_repositories = wire
        .remove("task_record")
        .and_then(|record| {
            record
                .get("repositories")
                .and_then(Value::as_array)
                .cloned()
        })
        .unwrap_or_default();
    // The store's own field, as `delivers` is: a private node is a private task.
    let classification = wire.remove("classification");
    let mut metadata = Map::new();
    metadata.insert(ID_KEY.into(), json!(root));
    metadata.insert(NODE_KEY.into(), json!(head));
    if !superseded.is_empty() {
        metadata.insert(SUPERSEDES_KEY.into(), json!(superseded));
    }
    if let Some(rework) = snapshot.reworks.get(head.as_str()) {
        metadata.insert(crate::taskgraph::REWORK_KEY.into(), json!(rework));
    }
    for (key, value) in wire {
        metadata.insert(node_field_key(&key), value);
    }
    if let Some(kept) = snapshot
        .continued_metadata
        .as_ref()
        .map_err(Clone::clone)?
        .get(root)
    {
        metadata.extend(kept.iter().map(|(key, value)| (key.clone(), value.clone())));
    }
    // The settlement, the landing and the change keys are the head's own, absent where the
    // head recorded none: what a superseded attempt closed on is the run journal's to say.
    let id = head.as_str();
    if let Some(settlement) = snapshot.settlements.get(id) {
        metadata.insert(crate::taskgraph::SETTLEMENT_KEY.into(), settlement.clone());
        // Beside it, the word it is projected as: a park and a stop both settle `cancelled`,
        // and a launch reads this to tell the engine's close of a task from a person's.
        // llmlint: ignore-block[changed_behavior_has_e2e] This private projection has no CLI
        // path that writes a current cancelled board word: stop ends the driver without
        // projecting, channel cancel parks, and retry replaces the lineage head. The manager
        // approved the stored cancellation fixture in withdrawn.rs; real park/person-close
        // and retry cleanup journeys exercise this projection through the binary.
        metadata.insert(
            crate::taskgraph::PROJECTED_STATUS_KEY.into(),
            json!(snapshot.word_of(id).word()),
        );
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
    // The record of what the node's last `done` settlement consumed: its settlement's in this
    // run, else the one the launch read, kept while the node is redone and its settlement is
    // not, so a run ending before it settles `done` again leaves the next launch that record.
    if let Some(inputs) = snapshot
        .settlements
        .get(id)
        .and_then(|settlement| settlement.get(crate::payload::SETTLED_INPUTS))
        .cloned()
        .or_else(|| snapshot.inputs.get(root).map(|inputs| json!(inputs)))
    {
        metadata.insert(crate::taskgraph::INPUTS_KEY.into(), inputs);
    }
    if let Some(digest) = snapshot.engine_bodies.get(id) {
        metadata.insert(crate::taskgraph::BODY_DIGEST_KEY.into(), json!(digest));
    }
    // Written while the head's session is open and gone once it settles, so a host holding
    // none of this run's state pins the node to the branch it was working on.
    if let Some(dispatch) = snapshot
        .dispatches
        .get(id)
        .and_then(|dispatch| serde_json::to_value(dispatch).ok())
    {
        metadata.insert(crate::taskgraph::DISPATCH_KEY.into(), dispatch);
    }
    // What closed the node, beside the word that says it closed. Each is
    // written only where the run *observed* one, so a node with no change of
    // its own — a direct agent node, a human action, a branch its base
    // already carried — carries none of these keys at all rather than an
    // empty value a reader would have to interpret.
    if let Some(landing) = snapshot.landings.get(id) {
        metadata.insert(LANDING_KEY.into(), json!(landing.as_str()));
    }
    // A landing an operator stated is the node's landing, and the reference it was
    // stated at is the one written: the commit or the change request the run
    // recorded for the dispatch it corrected is exactly what the statement
    // superseded, so an item carrying both would say two things about one landing.
    match snapshot.stated_landings.get(id) {
        Some(stated) => {
            metadata.insert(LANDING_EVIDENCE_KEY.into(), json!(stated.tier()));
            let key = match stated {
                crate::edits::StatedLanding::Commit(_) => LANDING_COMMIT_KEY,
                crate::edits::StatedLanding::ChangeRequest(_) => CHANGE_URL_KEY,
            };
            metadata.insert(key.into(), json!(stated.reference()));
        }
        None => {
            if let Some(commit) = snapshot.landing_commits.get(id) {
                metadata.insert(LANDING_COMMIT_KEY.into(), json!(commit));
            }
            if let Some(url) = snapshot.change_urls.get(id) {
                metadata.insert(CHANGE_URL_KEY.into(), json!(url));
            }
        }
    }
    // Each edge names the far shadow task the way that shadow store names its
    // own — `<project>/<task>` — and not by its file alone. What a copy does with
    // an edge is decided by whether its far end is a member of the copied set: a
    // far end that is one is rewritten to the destination's own id for that node,
    // and one that is not is carried through as the source's own qualified id. A
    // bare file name resolves to `<shadow-source>:<file>`, which is a member of
    // nothing, so every edge between two nodes of this plan reached the
    // destination naming the run's scratch store — and a plan whose edges name a
    // source the store does not contain cannot be read back at all. Each far end
    // is the shadow task of *its* lineage's root: a dependency may itself have
    // been retried, and its item is the one its root keys. A far end whose item already exists
    // is named by that item's own id, which the copy writes unqualified at the destination
    // without needing the far end among its members.
    let local_deps: Vec<String> = deps
        .iter()
        .filter_map(Value::as_str)
        .filter(|dep| !crate::graph::is_cross_dag(dep))
        .map(|dep| {
            let far = lineages.root_of(dep);
            ends.get(far).map_or_else(
                || format!("{}/{}", project_file(&snapshot.project), task_file(far)),
                ToString::to_string,
            )
        })
        .collect();
    let cross: Vec<String> = deps
        .iter()
        .filter_map(Value::as_str)
        .filter(|dep| crate::graph::is_cross_dag(dep))
        .map(str::to_owned)
        .collect();
    if !cross.is_empty() {
        metadata.insert("onepipeline.deps".into(), json!(cross));
    }
    let mut front = Map::new();
    front.insert("title".into(), json!(title));
    front.insert("project".into(), json!(project_file(&snapshot.project)));
    front.insert("status".into(), json!(snapshot.word_of(id)));
    // Plan-declared, so owned: the copy is a total replacement, and a node delivering
    // nothing writes none, which is the plan saying so. Every entry is already qualified —
    // `graph::check_node` refused any that was not — so the store carries each one through
    // as the ticket it names rather than as an id of the shadow source.
    if !delivers.is_empty() {
        front.insert(DELIVERS_FIELD.into(), json!(delivers));
    }
    // Labels are no plan's: a created item starts with none, and a targeted update never
    // names them.
    front.insert("labels".into(), json!([]));
    front.insert("depends_on".into(), json!(local_deps));
    front.insert("metadata".into(), Value::Object(metadata));
    if let Some(classification) = classification {
        front.insert("classification".into(), classification);
    }
    if let Some(repo) = repo {
        if !record_repositories.is_empty() && repo.starts_with("github.com/") {
            front.insert("repositories".into(), Value::Array(record_repositories));
        } else if repo.starts_with("github.com/") {
            front.insert("repositories".into(), json!([repo]));
        } else if let Some(Value::Object(metadata)) = front.get_mut("metadata") {
            metadata.insert("onepipeline.repo".into(), json!(repo));
        }
    }
    Ok((Value::Object(front), content))
}

/// Atomic because the shadow store is a directory a reader *lists* while this writes it:
/// the copy reads it as a `local-md` source, and a document replaced in
/// place is truncated first, so a listing arriving in that window parses an empty file and
/// reports the run's own board as malformed.
fn document(path: &Path, front: &Value, body: &str) -> Result<(), String> {
    let yaml = crate::yaml::to_string(front)?;
    crate::ledger::write_atomic(
        path,
        format!("---\n{yaml}---\n{body}").as_bytes(),
        crate::ledger::Durability::Projection,
    )
    .map_err(|e| e.to_string())
}

/// The word one node's state is written onto its destination item's status.
///
/// A onetaskgraph status is a **name** and a normalised **category**, and this is
/// the name — four of these are a category's own word and the rest are words that
/// vocabulary has none of. `docs/contract-divergences.md` records what that costs
/// and why it is the cheaper of the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ProjectedStatus {
    #[serde(rename = "in progress")]
    InProgress,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "provider-failed")]
    ProviderFailed,
    #[serde(rename = "cancelled")]
    Cancelled,
    #[serde(rename = "parked")]
    Parked,
    #[serde(rename = "skipped")]
    Skipped,
    #[serde(rename = "todo")]
    Todo,
    #[serde(rename = "queued")]
    Queued,
    /// A node that stopped for review, on a board with a review column: see [`review_stop`].
    #[serde(rename = "in review")]
    InReview,
}

impl ProjectedStatus {
    /// The word itself, as the record and the board spell it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::InProgress => "in progress",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::ProviderFailed => "provider-failed",
            Self::Cancelled => "cancelled",
            Self::Parked => "parked",
            Self::Skipped => "skipped",
            Self::Todo => "todo",
            Self::Queued => "queued",
            Self::InReview => "in review",
        }
    }

    /// The status a targeted update writes the word as: the word itself, with the category a
    /// `local-md` store reads it as by default — which is the one the shadow store gave it when
    /// a copy wrote it — so five of these are their category's own word and the four settlement
    /// words that have none are `unknown`, reaching a destination that keeps names by name.
    fn status(self) -> Status {
        let category = match self {
            Self::InProgress => StatusCategory::InProgress,
            Self::Done => StatusCategory::Done,
            Self::Cancelled => StatusCategory::Cancelled,
            Self::Todo => StatusCategory::Todo,
            Self::Queued => StatusCategory::Queued,
            Self::InReview => StatusCategory::InReview,
            Self::Failed | Self::ProviderFailed | Self::Parked | Self::Skipped => {
                StatusCategory::Unknown
            }
        };
        Status {
            category,
            name: self.word().to_owned(),
        }
    }
}

/// Mirror one node's settlement onto the word its destination item reads under.
///
/// The outcome is read for one distinction alone, and it is the one no status
/// carries: a dispatch its provider killed and a task its agent failed both
/// settle [`NodeStatus::Failed`], and a reader who cannot tell them apart goes
/// looking for what the work got wrong when nothing was wrong with the work.
fn projected(
    status: NodeStatus,
    outcome: Option<&str>,
    landing: Option<Landing>,
    claim: Claim,
    review: Review,
) -> ProjectedStatus {
    match status {
        // The one node here projected under a word that is not its own: a draft
        // has not settled, so `done` and `cancelled` would both be false, and
        // the run is still on it.
        NodeStatus::Running | NodeStatus::CompleteDraft | NodeStatus::CompleteHeld => {
            ProjectedStatus::InProgress
        }
        NodeStatus::Done => match review_stop(outcome, landing) {
            None => ProjectedStatus::Done,
            Some(ReviewStop::Open) => review.column_word(),
            Some(ReviewStop::AuthorDraft) => match review.author_draft {
                crate::filter::AuthorDraft::InReview => review.column_word(),
                crate::filter::AuthorDraft::InProgress => ProjectedStatus::InProgress,
            },
        },
        NodeStatus::Failed if outcome == Some(crate::engine::PROVIDER_FAILED) => {
            ProjectedStatus::ProviderFailed
        }
        NodeStatus::Failed => ProjectedStatus::Failed,
        NodeStatus::Cancelled => ProjectedStatus::Cancelled,
        NodeStatus::Parked => ProjectedStatus::Parked,
        NodeStatus::Skipped => ProjectedStatus::Skipped,
        NodeStatus::Pending | NodeStatus::Ready | NodeStatus::Waiting | NodeStatus::Blocked => {
            match claim {
                Claim::Held => ProjectedStatus::Queued,
                Claim::Released => ProjectedStatus::Todo,
            }
        }
    }
}

/// Which kind of review a `done` node stopped for, if it stopped for one: its change is not
/// landed, and its outcome says a person reads it before it can land.
///
/// `change-open` is a change request lifted for someone to merge. `change-draft`,
/// `change-review-draft` and `change-review-draft-unchecked` are drafts waiting on their
/// author. Every other outcome — `merged`, `queued`, `no-changes`, `preserved` — and every
/// landed node is not a review stop. Only the landing the run recorded is read: nothing polls
/// the host for a merge, so a review stop reads `done` once a `node-landed` record or a
/// `settle` naming a landing says the change landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewStop {
    /// Lifted, and waiting for anyone to review and merge it.
    Open,
    /// Kept as a draft for its author.
    AuthorDraft,
}

fn review_stop(outcome: Option<&str>, landing: Option<Landing>) -> Option<ReviewStop> {
    if landing != Some(Landing::Unlanded) {
        return None;
    }
    match outcome? {
        "change-open" => Some(ReviewStop::Open),
        crate::vcs::DRAFTED | crate::vcs::REVIEW_DRAFTED | crate::vcs::REVIEW_DRAFTED_UNCHECKED => {
            Some(ReviewStop::AuthorDraft)
        }
        _ => None,
    }
}

/// What a review stop is projected as on this run's board: the launch's setting for a draft
/// waiting on its author, and whether the destination has a review column at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Review {
    author_draft: crate::filter::AuthorDraft,
    /// What is known of the destination's review column.
    column: ReviewColumn,
}

/// What is known of whether the home's board has a review column for a task: what
/// `Engine::maps_status` answered for `in-review` on a task of the home's source, or that the
/// store has not been asked yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewColumn {
    /// The store has not been asked: a review stop is rendered as if the board had the
    /// column, and the worker asks, and renders again where the answer moves a word, before
    /// it writes anything.
    Unasked,
    /// The store answered that the board maps `in-review`.
    Mapped,
    /// The store answered that the board has no `in-review`.
    Unmapped,
}

impl ReviewColumn {
    /// What the store's answer to `maps_status` says.
    fn answered(mapped: bool) -> Self {
        if mapped {
            Self::Mapped
        } else {
            Self::Unmapped
        }
    }
}

impl Review {
    /// The word a review stop shown in the review column takes: `in review` where the board
    /// has one — or is assumed to, until the store is asked — and `done`, what it read before
    /// the column existed, where it has none.
    fn column_word(self) -> ProjectedStatus {
        match self.column {
            ReviewColumn::Unasked | ReviewColumn::Mapped => ProjectedStatus::InReview,
            ReviewColumn::Unmapped => ProjectedStatus::Done,
        }
    }
}

/// Every node the run ever held: the plan's, each an edit added — as the newest
/// addition wrote it, `RunState::nodes_added`, a removed one included — and the
/// graph's as it stands.
fn all_nodes(state: &RunState) -> BTreeMap<String, Node> {
    let mut nodes: BTreeMap<String, Node> = state
        .plan
        .as_ref()
        .into_iter()
        .flat_map(|plan| plan.tasks.iter())
        .map(|node| (node.id.clone(), node.clone()))
        .collect();
    for (id, node) in &state.nodes_added {
        nodes.insert(id.clone(), node.clone());
    }
    for node in state.graph.iter() {
        nodes.insert(node.id.clone(), node.clone());
    }
    nodes
}

fn project_file(project: &QualifiedId) -> String {
    encoded(project.as_str())
}
fn task_file(id: &str) -> String {
    encoded(id)
}
fn encoded(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The shadow store's own qualified id for one node's task, which is what a member copy
/// names.
fn member_id(snapshot: &Snapshot, id: &str) -> GlobalId {
    shadow_id(&format!(
        "{}/{}",
        project_file(&snapshot.project),
        task_file(id)
    ))
}

fn shadow_id(native: &str) -> GlobalId {
    GlobalId::new(
        SourceName::new(SHADOW_SOURCE).expect("the shadow source's name is a source name"),
        NativeId::from(native),
    )
}

/// How many items a copy report says the copy did each thing to, the project item included.
///
/// A destination the copy `updated` is never also counted `orphaned`. An item an older build
/// wrote can still carry that build's origin after an adoption reuses it for a lineage, so the
/// store reports it once as the lineage it rewrote and again as a counterpart the source no
/// longer holds — one item, and the second report is not true of it: it was rewritten, not
/// left as it was. A copy only creates, so it reopens nothing: `reopened` is the targeted
/// updates' to count.
fn actions(report: &CopyReport) -> ProjectionActions {
    let rewritten: std::collections::HashSet<&GlobalId> = report
        .items
        .iter()
        .filter_map(|item| match &item.action {
            CopyAction::Updated { destination, .. } => Some(destination),
            CopyAction::Created { .. }
            | CopyAction::Unchanged { .. }
            | CopyAction::Orphaned { .. }
            | CopyAction::Failed { .. }
            | CopyAction::Skipped { .. }
            | CopyAction::Oversize { .. } => None,
        })
        .collect();
    let mut actions = ProjectionActions::default();
    for item in &report.items {
        let count = match &item.action {
            CopyAction::Orphaned { destination } if rewritten.contains(destination) => continue,
            // Failed items made no mutation and are not successful projections, and a copy
            // that narrows by no status skips none. Only a dry run reports an oversize item —
            // a real copy refuses whole, as `oversize`, before writing — and a write-back's
            // copy is never a dry run.
            CopyAction::Failed { .. }
            | CopyAction::Skipped { .. }
            | CopyAction::Oversize { .. } => {
                continue;
            }
            CopyAction::Created { .. } => &mut actions.created,
            CopyAction::Updated { .. } => &mut actions.updated,
            CopyAction::Unchanged { .. } => &mut actions.unchanged,
            CopyAction::Orphaned { .. } => &mut actions.orphaned,
        };
        *count = count.saturating_add(1);
    }
    actions
}

/// Where the copy says each lineage it created landed, by root: what the baseline records it
/// under, without which the next attempt would create it again. An item that is no created
/// lineage's shadow task says nothing about one.
fn learn(
    report: &CopyReport,
    snapshot: &Snapshot,
    created: &BTreeSet<String>,
) -> BTreeMap<String, GlobalId> {
    let members: std::collections::HashMap<GlobalId, &String> = created
        .iter()
        .map(|root| (member_id(snapshot, root), root))
        .collect();
    report
        .items
        .iter()
        .filter_map(|item| {
            let destination = match &item.action {
                CopyAction::Orphaned { .. } => None,
                action => action.destination(),
            }?;
            members
                .get(&item.source)
                .map(|root| ((*root).clone(), destination.clone()))
        })
        .collect()
}

/// Append one attempt to the run's [`WRITEBACK_PROJECTIONS_FILE`].
///
/// Best effort, like the projection it records: a line that cannot be written is said on the
/// driver's standard error and changes nothing about the attempt or the run.
fn append_record(run_dir: &Path, record: &ProjectionRecord) {
    let path = run_dir.join(WRITEBACK_PROJECTIONS_FILE);
    // llmlint: ignore-block[changed_behavior_has_e2e] appending to a file in the run's own
    // directory fails only on a host whose run directory has been made unwritable, which no
    // CLI journey arranges; every journey reading the record drives the write that lands.
    let written = serde_json::to_string(record)
        .map_err(|error| error.to_string())
        .and_then(|line| {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|error| error.to_string())?;
            std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes())
                .map_err(|error| error.to_string())
        });
    if let Err(error) = written {
        eprintln!(
            "onetaskgraph write-back could not record a projection attempt at {}: {error}",
            path.display()
        );
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// One write-back projection attempt, as a run's
/// [`WRITEBACK_PROJECTIONS_FILE`](crate::cli::WRITEBACK_PROJECTIONS_FILE) holds it: one JSON
/// object per line, appended as the attempt ends and never rewritten.
///
/// What a projection's cost is read off: what it carried, how it ended, how long it took,
/// which store calls it made, and what the store said it spent. Entry 73 of
/// `docs/contract-divergences.md` states the shape and is the one source for it. The wire form
/// is flat — every key written, `null` where it says nothing — and this is the shape of it that
/// cannot say a contradiction: a member copy has no reason to be whole, and a failed attempt
/// names neither `actions` nor `spent`, the halves of a copy report only a landed one has.
/// `delivered` is the half a partial copy reports as it fails, so it is kept either way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ProjectionWire", into = "ProjectionWire")]
pub struct ProjectionRecord {
    // llmlint: ignore-block[invalid_states_unrepresentable] `at` is written by
    // `sys::now_rfc3339`, the crate's one timestamp writer, and is a string on every record
    // this crate keeps; `project` is the qualified id the worker parsed at its boundary, and the
    // type it was parsed into is private to the store mapping — a reader of this record only
    // names it; and each item is a plan node id, the plain string every identifier here is.
    /// When the attempt started, as an RFC 3339 UTC timestamp.
    pub at: String,
    /// The qualified onetaskgraph project the attempt projected onto.
    pub project: String,
    /// Whether the copy carried the whole project or named members of it, and why whole.
    pub scope: ProjectionScope,
    /// The plan node ids the copy carried: every node, for a whole copy.
    pub items: Vec<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Wall-clock milliseconds of the whole attempt, its reads included.
    pub duration_ms: u64,
    /// How the attempt ended, and what the store said about it.
    pub ended: ProjectionEnded,
    /// The copy report's `delivered` entries, verbatim: what the store did to each ticket a
    /// carried task delivers, whether the attempt landed or not. Empty where the report carried
    /// none, and then left off the line.
    pub delivered: Vec<Map<String, Value>>,
    /// Which store operations the attempt called, and how many items its targeted updates
    /// wrote each field on. `None` only on a line an earlier build wrote, which named none;
    /// version 4 added it, and every line this build writes names it.
    pub calls: Option<ProjectionCalls>,
}

/// How many times one projection attempt called each store operation — the one that failed
/// included, an operation not called left off — and, for an attempt that made targeted
/// updates, how many items each field was written on.
///
/// One value, so a record cannot name field updates without the `task-update` calls that wrote
/// them: [`ProjectionCalls::new`] refuses that, and is the only way to build one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectionCalls {
    counts: BTreeMap<StoreCall, NonZeroU64>,
    updated_fields: Option<BTreeMap<UpdatedField, NonZeroU64>>,
}

impl ProjectionCalls {
    /// The calls one attempt made, and what its targeted updates wrote where it made any.
    ///
    /// # Errors
    ///
    /// Refuses `updated_fields` beside no `task-update` call — fields no update wrote — and a
    /// `task-update` call beside no `updated_fields`, which every attempt that made one names.
    pub fn new(
        counts: BTreeMap<StoreCall, NonZeroU64>,
        updated_fields: Option<BTreeMap<UpdatedField, NonZeroU64>>,
    ) -> Result<Self, String> {
        match (
            updated_fields.is_some(),
            counts.contains_key(&StoreCall::TaskUpdate),
        ) {
            (true, false) => {
                return Err(
                    "`updated_fields` is named without a `task-update` call to have written them"
                        .to_owned(),
                )
            }
            (false, true) => {
                return Err(
                    "`task-update` was called and no `updated_fields` says what it wrote"
                        .to_owned(),
                )
            }
            (true, true) | (false, false) => {}
        }
        Ok(Self {
            counts,
            updated_fields,
        })
    }

    /// How many times each store operation was called; one not called is not named.
    #[must_use]
    pub fn counts(&self) -> &BTreeMap<StoreCall, NonZeroU64> {
        &self.counts
    }

    /// How many items each field was written on, where the attempt made a targeted update.
    #[must_use]
    pub fn updated_fields(&self) -> Option<&BTreeMap<UpdatedField, NonZeroU64>> {
        self.updated_fields.as_ref()
    }
}

/// One store operation a projection attempt can call, by the name the record and its
/// refusals spell it with. A closed set, so a call this build does not name is a compile error
/// rather than a word a reader has never seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoreCall {
    /// Reading the destination project for ownership or member-project identities.
    ProjectShow,
    /// Reading a source's member tasks once at a status-repair boundary.
    TaskList,
    /// Reading one destination task the landed baseline does not hold, by its own id.
    TaskShow,
    /// The copy, which only an attempt creating an item makes.
    ProjectCopy,
    /// A targeted update of one existing task, naming only the fields that changed.
    TaskUpdate,
    /// Setting one engine-owned project metadata key whose value changed.
    ProjectMetadataSet,
}

impl StoreCall {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::ProjectCopy | Self::TaskUpdate | Self::ProjectMetadataSet
        )
    }

    /// The name a refusal of this call carries, which is its word in the record.
    fn as_str(self) -> &'static str {
        match self {
            Self::ProjectShow => PROJECT_SHOW,
            Self::TaskList => "task-list",
            Self::TaskShow => TASK_SHOW,
            Self::ProjectCopy => PROJECT_COPY,
            Self::TaskUpdate => TASK_UPDATE,
            Self::ProjectMetadataSet => PROJECT_METADATA_SET,
        }
    }

    /// The store operation this call is, as the run's store-operation telemetry counts it.
    fn operation(self) -> crate::storeops::Operation {
        use crate::storeops::Operation;
        match self {
            Self::ProjectShow => Operation::Project,
            Self::TaskList => Operation::Tasks,
            Self::TaskShow => Operation::Task,
            Self::ProjectCopy => Operation::Copy,
            Self::TaskUpdate => Operation::TaskUpdate,
            Self::ProjectMetadataSet => Operation::ProjectMetadataSet,
        }
    }
}

/// One field a targeted update writes, as the record's `updated_fields` keys it: the store's own
/// [`onetaskgraph_plugin_api::UpdatedField`], converted by an exhaustive match so a field the
/// store adds is a compile error here rather than a key this build writes and cannot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdatedField {
    /// The task's title.
    Title,
    /// The task's body.
    Content,
    /// The task's status.
    Status,
    /// The task's priority.
    Priority,
    /// The task's metadata.
    Metadata,
    /// The tickets the task delivers.
    Delivers,
    /// The task's forward dependency edges.
    DependsOn,
}

/// A store field the record has no key for is handed back as the error: `repositories`,
/// `assignees` and `duplicate_of`, which the store reports only for an update that sets them,
/// and no targeted update the engine builds does — an existing item's repositories and
/// assignees are not modelled (see this module's head), and the engine closes nothing as a
/// duplicate.
impl TryFrom<onetaskgraph_plugin_api::UpdatedField> for UpdatedField {
    type Error = onetaskgraph_plugin_api::UpdatedField;

    fn try_from(field: onetaskgraph_plugin_api::UpdatedField) -> Result<Self, Self::Error> {
        use onetaskgraph_plugin_api::UpdatedField as Store;
        Ok(match field {
            Store::Title => Self::Title,
            Store::Content => Self::Content,
            Store::Status => Self::Status,
            Store::Priority => Self::Priority,
            Store::Metadata => Self::Metadata,
            Store::Delivers => Self::Delivers,
            Store::DependsOn => Self::DependsOn,
            Store::Repositories | Store::Assignees | Store::DuplicateOf => return Err(field),
        })
    }
}

/// What one projection attempt carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionScope {
    /// Every node of the plan, for the reason given — read off a line an earlier build wrote.
    Whole(WholeBecause),
    /// Only the lineages whose projection differs from what landed: every attempt this build
    /// makes.
    Members,
}

/// Why a projection attempt carried the whole project.
///
/// **Read, never written**: every attempt this build makes carries the lineages whose
/// projection differs from what landed, so a line naming one of these is a line an earlier
/// build wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WholeBecause {
    /// Nothing had landed in that driver yet: its first projection, including one an `adopt`
    /// started.
    First,
    /// The attempt before that one failed.
    AfterFailure,
    /// The store reported a version older than the first release offering a member copy.
    ///
    /// **Read, never written.** An engine that drove the store's binary decided this off the
    /// version the binary reported, so lines it wrote carry the reason and still read. The
    /// linked store always offers a member copy, so this build never gives it.
    StoreLacksMembers,
}

/// How one projection attempt ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectionEnded {
    /// The copy landed.
    Projected {
        /// How many items the copy report says it did each thing to, or `None` where no
        /// report was read — which a line an older engine wrote may say, and this one never
        /// does: the linked store always answers a copy with its report.
        actions: Option<ProjectionActions>,
        /// The copy report's `spent`, verbatim, or `None` where the report carried none.
        spent: Option<Map<String, Value>>,
    },
    /// The attempt failed, at whichever of its commands failed first.
    Failed {
        /// The store's class and kind, where its failure document gave them.
        classified: Option<ProjectionFailure>,
        // llmlint: ignore[invalid_states_unrepresentable] the store's own words, or the
        // worker's, carried to a reader exactly as the `Unprojected` surface carries them.
        /// What the store, or the worker, said went wrong.
        reason: String,
    },
}

/// What the store classed a failed attempt as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionFailure {
    /// Whether asking again unchanged could change the store's answer.
    pub class: FailureClass,
    // llmlint: ignore[invalid_states_unrepresentable] open by the store's own contract, for
    // the reason `Classified::kind` records; only ever named to a reader.
    /// The store's kind of failure, verbatim.
    pub kind: String,
}

/// How many items a copy report says the copy did each thing to, its project item included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionActions {
    /// Items the destination held no counterpart for, so the copy created one.
    pub created: u64,
    /// Items whose counterpart the copy rewrote.
    pub updated: u64,
    /// Items whose counterpart already read as the source does.
    pub unchanged: u64,
    /// Counterparts the source no longer holds, left as they were.
    pub orphaned: u64,
    /// Carried items the copy rewrote from a closed category — `done` or `cancelled`, as the
    /// attempt's own pre-copy read reported it — onto a word that is neither: a retry or a
    /// requeue of a cancelled node, which the store pairs with reopening the item. Derived by
    /// this worker, never the store's word; version 3 of the record added it.
    pub reopened: u64,
}

impl ProjectionRecord {
    fn of(at: String, project: &QualifiedId, took: Duration, attempted: &Attempted) -> Self {
        Self {
            at,
            project: project.as_str().to_owned(),
            scope: ProjectionScope::Members,
            items: attempted.items.clone(),
            duration_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            ended: match &attempted.result {
                Ok(landed) => ProjectionEnded::Projected {
                    actions: landed.actions,
                    spent: landed.spent.clone(),
                },
                Err(failed) => ProjectionEnded::Failed {
                    classified: failed
                        .classified
                        .as_ref()
                        .map(|classified| ProjectionFailure {
                            class: classified.class,
                            kind: classified.kind.clone(),
                        }),
                    reason: failed.reason.clone(),
                },
            },
            delivered: match &attempted.result {
                Ok(landed) => landed.delivered.clone(),
                Err(failed) => failed.delivered.clone(),
            },
            calls: Some(ProjectionCalls {
                counts: attempted
                    .calls
                    .iter()
                    .filter_map(|(call, count)| NonZeroU64::new(*count).map(|count| (*call, count)))
                    .collect(),
                // Named by exactly the attempts that made a targeted update, each field counted
                // once per item the store says it wrote it on.
                updated_fields: attempted
                    .calls
                    .get(&StoreCall::TaskUpdate)
                    .is_some_and(|count| *count > 0)
                    .then(|| {
                        attempted
                            .written
                            .iter()
                            .filter_map(|(field, count)| {
                                NonZeroU64::new(*count).map(|count| (*field, count))
                            })
                            .collect()
                    }),
            }),
        }
    }
}

/// The flat line [`ProjectionRecord`] is written as and read from, key for key as entry 73
/// states it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectionWire {
    /// Written on every line as [`WRITEBACK_PROJECTIONS_SCHEMA_VERSION`]; a line an earlier build
    /// wrote names none, and is version 1.
    #[serde(default = "unversioned_projection_line")]
    schema_version: u32,
    at: String,
    project: String,
    scope: ScopeWord,
    whole_because: Option<WholeBecause>,
    items: Vec<String>,
    outcome: OutcomeWord,
    class: Option<FailureClass>,
    kind: Option<String>,
    reason: Option<String>,
    duration_ms: u64,
    actions: Option<ActionsWire>,
    spent: Option<Map<String, Value>>,
    /// The one key a line may leave off: absent where no ticket was reported, so a line that
    /// reached none reads exactly as it did before tickets were. Held as an `Option` because
    /// version 1 is refused by this key's own name — so a line that *names* it, even as an
    /// empty list, has to be told apart from one that leaves it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivered: Option<Vec<Map<String, Value>>>,
    /// Every version 4 line names it; an earlier one names none, and is refused naming it.
    /// Held twice optional, so a line naming it as `null` is told apart from one leaving it off
    /// and refused by the key's own name rather than read as never having named it.
    #[serde(
        default,
        deserialize_with = "named",
        skip_serializing_if = "Option::is_none"
    )]
    calls: Option<Option<BTreeMap<StoreCall, NonZeroU64>>>,
    /// Only a version 4 line that made a targeted update names it; held as `calls` is.
    #[serde(
        default,
        deserialize_with = "named",
        skip_serializing_if = "Option::is_none"
    )]
    updated_fields: Option<Option<BTreeMap<UpdatedField, NonZeroU64>>>,
}

/// A key that is on the line, whatever it holds — `null` included — as `Some`; the key left
/// off stays `None` through `#[serde(default)]`.
fn named<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// The version of a projection line that names none: the shape before `delivered` existed.
fn unversioned_projection_line() -> u32 {
    1
}

/// The version that added `delivered`, and the last that named no `actions.reopened`.
const PROJECTION_LINE_WITH_DELIVERED: u32 = 2;

/// The version that added `actions.reopened`, and the last that named no `calls` — which is
/// the version a line an earlier build wrote is written back at, since it counts no calls.
const PROJECTION_LINE_WITH_REOPENED: u32 = 3;

/// [`ProjectionActions`] as a line carries it. `reopened` is held as an `Option` for the
/// reason `delivered` is: a version 1 or 2 line is refused by the key's own name, so a line
/// that names it — even as zero — has to be told apart from one that leaves it off.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionsWire {
    created: u64,
    updated: u64,
    unchanged: u64,
    orphaned: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reopened: Option<u64>,
}

impl From<ProjectionActions> for ActionsWire {
    fn from(actions: ProjectionActions) -> Self {
        Self {
            created: actions.created,
            updated: actions.updated,
            unchanged: actions.unchanged,
            orphaned: actions.orphaned,
            reopened: Some(actions.reopened),
        }
    }
}

impl From<ActionsWire> for ProjectionActions {
    fn from(wire: ActionsWire) -> Self {
        Self {
            created: wire.created,
            updated: wire.updated,
            unchanged: wire.unchanged,
            orphaned: wire.orphaned,
            reopened: wire.reopened.unwrap_or_default(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ScopeWord {
    Whole,
    Members,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum OutcomeWord {
    Projected,
    Failed,
}

impl TryFrom<ProjectionWire> for ProjectionRecord {
    type Error = String;

    fn try_from(wire: ProjectionWire) -> Result<Self, String> {
        let names_reopened = wire
            .actions
            .as_ref()
            .is_some_and(|actions| actions.reopened.is_some());
        let names_calls = wire.calls.is_some() || wire.updated_fields.is_some();
        match wire.schema_version {
            WRITEBACK_PROJECTIONS_SCHEMA_VERSION | PROJECTION_LINE_WITH_REOPENED
                if wire.actions.is_some() && !names_reopened =>
            {
                return Err(format!(
                    "a version {} line names `actions` without `actions.reopened`, which every \
                     landed attempt at that version names",
                    wire.schema_version
                ));
            }
            WRITEBACK_PROJECTIONS_SCHEMA_VERSION => {
                let Some(Some(calls)) = &wire.calls else {
                    return Err(format!(
                        "a version {WRITEBACK_PROJECTIONS_SCHEMA_VERSION} line names no `calls` \
                         object, which every line at that version names"
                    ));
                };
                if matches!(wire.updated_fields, Some(None)) {
                    return Err("a line names `updated_fields` as null".to_owned());
                }
                ProjectionCalls::new(calls.clone(), wire.updated_fields.clone().flatten())?;
            }
            1 | PROJECTION_LINE_WITH_DELIVERED | PROJECTION_LINE_WITH_REOPENED if names_calls => {
                return Err(format!(
                    "a version {} line names `calls` or `updated_fields`, which version \
                     {WRITEBACK_PROJECTIONS_SCHEMA_VERSION} added",
                    wire.schema_version
                ))
            }
            1 if wire.delivered.is_some() => {
                return Err(format!(
                    "a version 1 line names `delivered`, which version \
                     {PROJECTION_LINE_WITH_DELIVERED} added"
                ))
            }
            1 | PROJECTION_LINE_WITH_DELIVERED if names_reopened => {
                return Err(format!(
                    "a version {} line names `actions.reopened`, which version \
                     {PROJECTION_LINE_WITH_REOPENED} added",
                    wire.schema_version
                ))
            }
            1 | PROJECTION_LINE_WITH_DELIVERED | PROJECTION_LINE_WITH_REOPENED => {}
            other => {
                return Err(format!(
                    "`schema_version` {other} is not one this build reads (1, \
                     {PROJECTION_LINE_WITH_DELIVERED}, {PROJECTION_LINE_WITH_REOPENED}, \
                     {WRITEBACK_PROJECTIONS_SCHEMA_VERSION})"
                ))
            }
        }
        if !(crate::watchers::is_rfc3339(&wire.at) && wire.at.ends_with(['Z', 'z'])) {
            return Err(format!("`at` is not an RFC 3339 UTC time: {:?}", wire.at));
        }
        QualifiedId::try_from(wire.project.clone()).map_err(|why| format!("`project`: {why}"))?;
        if wire.items.iter().any(String::is_empty) {
            return Err("`items` names an empty node id".to_owned());
        }
        let scope = match (wire.scope, wire.whole_because) {
            (ScopeWord::Whole, Some(because)) => ProjectionScope::Whole(because),
            (ScopeWord::Members, None) => ProjectionScope::Members,
            (ScopeWord::Whole, None) => {
                return Err("a whole projection names no `whole_because`".to_owned())
            }
            (ScopeWord::Members, Some(_)) => {
                return Err(
                    "a member projection names a `whole_because`, which only a whole one has"
                        .to_owned(),
                )
            }
        };
        let ended = match wire.outcome {
            OutcomeWord::Projected => {
                if wire.class.is_some() || wire.kind.is_some() || wire.reason.is_some() {
                    return Err(
                        "a projected attempt names a failure's `class`, `kind` or `reason`"
                            .to_owned(),
                    );
                }
                ProjectionEnded::Projected {
                    actions: wire.actions.map(ProjectionActions::from),
                    spent: wire.spent,
                }
            }
            OutcomeWord::Failed => {
                if wire.actions.is_some() || wire.spent.is_some() {
                    return Err(
                        "a failed attempt names a copy report's `actions` or `spent`".to_owned(),
                    );
                }
                let classified =
                    match (wire.class, wire.kind) {
                        (Some(class), Some(kind)) => Some(ProjectionFailure { class, kind }),
                        (None, None) => None,
                        _ => return Err(
                            "a failed attempt names one of `class` and `kind` without the other"
                                .to_owned(),
                        ),
                    };
                ProjectionEnded::Failed {
                    classified,
                    reason: wire
                        .reason
                        .ok_or_else(|| "a failed attempt names no `reason`".to_owned())?,
                }
            }
        };
        Ok(Self {
            at: wire.at,
            project: wire.project,
            scope,
            items: wire.items,
            duration_ms: wire.duration_ms,
            ended,
            delivered: wire.delivered.unwrap_or_default(),
            calls: match wire.calls.flatten() {
                Some(counts) => Some(ProjectionCalls::new(counts, wire.updated_fields.flatten())?),
                None => None,
            },
        })
    }
}

impl From<ProjectionRecord> for ProjectionWire {
    fn from(record: ProjectionRecord) -> Self {
        let (scope, whole_because) = match record.scope {
            ProjectionScope::Whole(because) => (ScopeWord::Whole, Some(because)),
            ProjectionScope::Members => (ScopeWord::Members, None),
        };
        let (outcome, class, kind, reason, actions, spent) = match record.ended {
            ProjectionEnded::Projected { actions, spent } => (
                OutcomeWord::Projected,
                None,
                None,
                None,
                actions.map(ActionsWire::from),
                spent,
            ),
            ProjectionEnded::Failed { classified, reason } => {
                let (class, kind) = classified
                    .map(|failure| (Some(failure.class), Some(failure.kind)))
                    .unwrap_or_default();
                (OutcomeWord::Failed, class, kind, Some(reason), None, None)
            }
        };
        Self {
            // A record that counts its calls is written at the version that added them; one an
            // earlier build wrote counts none, and is written back at the last version that
            // named none rather than as a version 4 line missing a key every one names.
            schema_version: if record.calls.is_some() {
                WRITEBACK_PROJECTIONS_SCHEMA_VERSION
            } else {
                PROJECTION_LINE_WITH_REOPENED
            },
            at: record.at,
            project: record.project,
            scope,
            whole_because,
            items: record.items,
            outcome,
            class,
            kind,
            reason,
            duration_ms: record.duration_ms,
            actions,
            spent,
            delivered: (!record.delivered.is_empty()).then_some(record.delivered),
            calls: record
                .calls
                .as_ref()
                .map(|calls| Some(calls.counts.clone())),
            updated_fields: record
                .calls
                .and_then(|calls| calls.updated_fields)
                .map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        per_item_budget, projected, write_shadow, Claim, Classified, Deadline, FailureClass,
        Landing, Pending, ProjectedStatus, Review, ReviewColumn, Snapshot, WorkerState, Writeback,
        CHANGE_URL_KEY, COMMAND_FLOOR, DELIVERS_FIELD, ID_KEY, LANDING_COMMIT_KEY,
        LANDING_EVIDENCE_KEY, LANDING_KEY, NODE_KEY, SUPERSEDES_KEY,
    };
    use crate::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS;
    use crate::graph::NodeStatus;
    use crate::ledger::{LaunchRecord, RunPaths};
    use crate::plan::Node;
    use crate::projection::RunState;
    use onetaskgraph_core::{EngineError, GlobalId};
    use onetaskgraph_plugin_api::{Project, SourceError, StatusCategory};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::num::NonZeroU64;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    fn snapshot(status: NodeStatus) -> Snapshot {
        Fixture::new("queue").snapshot_with(|snapshot| {
            snapshot.project = "plans:deduplication".parse().expect("a qualified project");
            snapshot.dir = PathBuf::from("writeback");
            snapshot.statuses = BTreeMap::from([("node".to_owned(), status)]);
        })
    }

    /// The copy's deadline is the floor plus the per-item budget multiplied by the item count;
    /// the refusal says what it was computed from.
    ///
    /// The incident: a seven-item copy onto the `plans` board measured 71 to 72 seconds, and
    /// the larger of the floor and ten seconds per item allowed it 70 (#521). Under the
    /// shipped budget that copy is allowed the floor and seven twelve-second items besides.
    #[test]
    fn the_copy_deadline_is_the_floor_plus_the_budget_times_the_items() {
        let shipped = DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS;
        let copy = |items: usize| Deadline::Write {
            per_item: shipped,
            items,
        };
        assert_eq!(copy(7).within(), Duration::from_secs(144));
        assert_eq!(
            copy(7).refusal("project-copy"),
            "project-copy exceeded 144 seconds (the 60 second floor + 7 items × 12 seconds \
             per item)"
        );
        // Seven items at eleven seconds apiece — slower than the board measured — land.
        assert!(copy(7).within() > Duration::from_secs(7 * 11));
        // And a copy at the measured 10.2 seconds per item lands with a sixth to spare
        // however many items it carries, which the floor alone could never promise.
        for items in [1_usize, 7, 34, 1_000] {
            let measured = Duration::from_millis(10_200 * items as u64);
            assert!(
                copy(items).within() > measured + measured / 6,
                "{items} items at the measured pace outrun their deadline"
            );
        }

        // No items is the floor alone, and said as the arithmetic it is.
        assert_eq!(copy(0).within(), COMMAND_FLOOR);
        assert_eq!(
            copy(0).refusal("project-copy"),
            "project-copy exceeded 60 seconds (the 60 second floor + 0 items × 12 seconds \
             per item)"
        );

        // One of each, in the singular, so the line reads as a sentence.
        let one = Deadline::Write {
            per_item: NonZeroU64::MIN,
            items: 1,
        };
        assert_eq!(
            one.refusal("project-copy"),
            "project-copy exceeded 61 seconds (the 60 second floor + 1 item × 1 second per \
             item)"
        );

        // The reads are the floor alone, and their refusal is the line it always was.
        assert_eq!(Deadline::Floor.within(), COMMAND_FLOOR);
        assert_eq!(
            Deadline::Floor.refusal("project-show"),
            "project-show exceeded 60 seconds"
        );
        assert_eq!(
            Deadline::Floor.refusal("task-show"),
            "task-show exceeded 60 seconds"
        );

        // The product is exact for every count a `u64` of seconds can carry — well past
        // the four billion a narrower multiplication would have capped at — and saturates
        // to `u64::MAX` seconds beyond that, rather than wrapping to a figure the floor
        // would then govern alone.
        let vast = Deadline::Write {
            per_item: NonZeroU64::MIN,
            items: usize::MAX / 2,
        };
        assert_eq!(
            vast.within(),
            Duration::from_secs(usize::MAX as u64 / 2 + COMMAND_FLOOR.as_secs())
        );
        let saturated = Deadline::Write {
            per_item: NonZeroU64::MAX,
            items: 2,
        };
        assert_eq!(saturated.within(), Duration::MAX);
        assert_eq!(
            saturated.refusal("project-copy"),
            format!(
                "project-copy exceeded {} seconds (the 60 second floor + 2 items × {} seconds \
                 per item)",
                u64::MAX,
                u64::MAX
            )
        );
    }

    /// Every worked example entry 71 of the divergence record states is the deadline
    /// [`Deadline`] enforces and the refusal it gives, and the formula the entry states is
    /// the one `within` computes.
    ///
    /// The record's block is the one source every copy of this setting is held to, and
    /// `tests/contract.rs` holds it against the public types; the deadline itself is
    /// private, so this is where the block's arithmetic meets what the worker runs under.
    #[test]
    fn the_divergence_records_examples_are_the_deadlines_the_copy_runs_under() {
        let record = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("71."))
            .expect("the record still carries entry 71");
        let block = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("entry 71 carries its json block");
        let budget = serde_json::from_str::<Value>(block).expect("entry 71's block is JSON")
            ["budget"]
            .clone();

        assert_eq!(
            budget["floor_seconds"].as_u64().map(Duration::from_secs),
            Some(COMMAND_FLOOR),
            "entry 71 states a floor other than the one the copy runs under"
        );
        assert_eq!(
            budget["deadline"].as_str(),
            Some("floor_seconds + budget × items"),
            "entry 71 states a deadline formula other than the one `Deadline::within` computes"
        );
        let examples = budget["examples"]
            .as_array()
            .expect("entry 71 works an example");
        assert!(!examples.is_empty(), "{budget}");
        for example in examples {
            let items = usize::try_from(example["items"].as_u64().expect("an item count"))
                .expect("a count");
            let per_item = NonZeroU64::new(example["budget_seconds"].as_u64().expect("a budget"))
                .expect("entry 71 works an example under a budget of zero");
            let copy = Deadline::Write { per_item, items };
            assert_eq!(
                copy.within(),
                Duration::from_secs(example["deadline_seconds"].as_u64().expect("a deadline")),
                "entry 71's example is not the deadline the copy runs under: {example}"
            );
            assert_eq!(
                Some(copy.refusal("project-copy").as_str()),
                example["refusal"].as_str(),
                "entry 71's example is not the refusal the copy is killed with: {example}"
            );
        }
    }

    /// A rate-limited failure carries the wait its source asked for, read off the store's own
    /// typed value wherever the failure arrives — a call the engine failed, wrapped once more
    /// in a copy it could not undo, or one source of a partial answer, where the longest wait
    /// any of them asked for is the one taken — and every other failure, a rate limit naming
    /// no wait included, carries none, so the schedule decides.
    #[test]
    fn a_rate_limited_failure_carries_the_wait_its_source_asked_for() {
        use super::Failed;
        let limited = |seconds: Option<u64>| SourceError::RateLimited {
            retry_after_seconds: seconds,
            message: None,
        };
        let failed = |error: SourceError| EngineError::SourceFailed {
            name: "plans".to_owned(),
            error,
        };
        assert_eq!(
            Failed::engine("project-show", &failed(limited(Some(7)))).wait,
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            Failed::engine("project-show", &failed(limited(None))).wait,
            None
        );
        let unreachable = SourceError::Unavailable {
            message: "gone".to_owned(),
        };
        assert_eq!(
            Failed::engine("project-show", &failed(unreachable.clone())).wait,
            None
        );
        let undone = EngineError::CopyNotUndone {
            error: Box::new(failed(limited(Some(30)))),
            left_behind: onetaskgraph_core::LeftBehind::new(
                "plans:board/1".parse::<GlobalId>().expect("an id"),
            ),
            refusal: SourceError::Refused {
                message: "no".to_owned(),
            },
        };
        assert_eq!(
            Failed::engine("project-copy", &undone).wait,
            Some(Duration::from_secs(30))
        );
        let source = |error: SourceError| onetaskgraph_core::SourceFailure {
            source: onetaskgraph_plugin_api::SourceName::new("plans").expect("a source name"),
            error,
        };
        assert_eq!(
            Failed::partial(
                "task-show",
                &[
                    source(limited(Some(4))),
                    source(unreachable),
                    source(limited(Some(9)))
                ]
            )
            .wait,
            Some(Duration::from_secs(9))
        );
        assert_eq!(Failed::from("cancelled".to_owned()).wait, None);
    }

    /// Spent is summed across every call that reports one: requests added, each budget added
    /// to the one of the same name and unit — a lower bound wherever any summand was — and a
    /// budget only one call reported carried through; nothing at all where no call reported.
    #[test]
    fn spent_is_summed_across_every_call_that_reports_one() {
        let spent = |value: Value| -> onetaskgraph_core::Spent {
            serde_json::from_value(value).expect("a spend")
        };
        let copy = spent(json!({"requests": 7, "budgets": [
            {"budget": "graphql", "unit": "points", "amount": 12, "lower_bound": false}
        ]}));
        let update = spent(json!({"requests": 3, "budgets": [
            {"budget": "graphql", "unit": "points", "amount": 4, "lower_bound": true},
            {"budget": "rest", "unit": "requests", "amount": 1, "lower_bound": false}
        ]}));
        assert_eq!(
            Value::Object(super::summed([&copy, &update].into_iter()).expect("a sum")),
            json!({"requests": 10, "budgets": [
                {"budget": "graphql", "unit": "points", "amount": 16, "lower_bound": true},
                {"budget": "rest", "unit": "requests", "amount": 1, "lower_bound": false}
            ]})
        );
        assert_eq!(
            Value::Object(super::summed([&copy].into_iter()).expect("one")),
            serde_json::to_value(&copy).expect("serializes")
        );
        assert_eq!(super::summed(std::iter::empty()), None);
    }

    /// The name a refusal gives each store call is the word the record serializes it as, and
    /// the three an attempt makes are the calls `cli` publishes, so the record and a refusal
    /// cannot name one call two ways.
    #[test]
    fn every_store_call_is_named_as_the_record_writes_it() {
        use super::StoreCall;
        for call in [
            StoreCall::ProjectShow,
            StoreCall::TaskList,
            StoreCall::TaskShow,
            StoreCall::ProjectCopy,
            StoreCall::TaskUpdate,
            StoreCall::ProjectMetadataSet,
        ] {
            assert_eq!(
                json!(call.as_str()),
                serde_json::to_value(call).expect("a call serializes"),
                "{call:?}"
            );
        }
        assert_eq!(
            crate::cli::WRITEBACK_CLASSIFIED_COMMANDS,
            [
                StoreCall::ProjectShow.as_str(),
                StoreCall::TaskShow.as_str(),
                StoreCall::ProjectCopy.as_str()
            ]
        );
    }

    /// A wait the store asked for is kept where entry 72 says, and read back by any process as
    /// what is left of it: nothing once it has passed, and — from a file of another version or
    /// none this build can read — not "no wait" but unreadable, naming the file and why, since it
    /// may hold one that has not passed.
    #[test]
    fn a_recorded_wait_is_read_back_as_what_is_left_of_it() {
        use super::{AskedWait, Kept};
        let block = divergence_block("72.");
        assert_eq!(
            block["failure"]["rate_limit_wait"]["kept_in"].as_str(),
            Some(format!("<run dir>/{}", crate::cli::WRITEBACK_WAIT_FILE).as_str())
        );
        assert_eq!(
            block["failure"]["rate_limit_wait"]["unreadable"].as_str(),
            Some("no store call until it reads or is repaired")
        );
        let dir = scratch("asked-wait");
        assert_eq!(
            AskedWait::kept(&dir),
            Kept::Nothing,
            "a wait nobody recorded was read"
        );
        AskedWait::record(&dir, Duration::from_secs(30));
        let Kept::Left(left) = AskedWait::kept(&dir) else {
            panic!("the wait is still running");
        };
        assert!(
            left > Duration::from_secs(25) && left <= Duration::from_secs(30),
            "{left:?}"
        );
        AskedWait::record(&dir, Duration::ZERO);
        assert_eq!(
            AskedWait::kept(&dir),
            Kept::Nothing,
            "a wait that has passed still binds"
        );
        let path = dir.join(crate::cli::WRITEBACK_WAIT_FILE);
        for unreadable in [
            json!({"schema_version": 2, "not_before_unix_ms": 1}),
            json!({"schema_version": 1, "not_before_unix_ms": 1, "extra": 1}),
            json!("not a wait"),
        ] {
            std::fs::write(&path, unreadable.to_string()).expect("the file is written");
            let Kept::Unreadable(why) = AskedWait::kept(&dir) else {
                panic!("{unreadable} was read as no wait, or as a wait");
            };
            assert!(why.contains(&path.display().to_string()), "{why}");
        }
    }

    /// The budget the worker runs under is the one the launch record retained, and a
    /// record written before the field existed runs under the shipped default rather than
    /// under a budget of zero.
    #[test]
    fn the_per_item_budget_is_the_launch_records_or_the_shipped_default() {
        let paths = RunPaths {
            run: "budget".to_owned(),
            dir: PathBuf::from("budget"),
        };
        let chosen = LaunchRecord {
            writeback_item_budget: 25,
            success_hook: String::new(),
            failure_hook: String::new(),
            hook_timeout: 0,
            ..a_launch(&paths)
        };
        assert_eq!(
            per_item_budget(&chosen),
            NonZeroU64::new(25).expect("a budget")
        );

        let older: LaunchRecord = serde_json::from_value(json!({
            "run_id": "older",
            "project": "plans:older",
            "launcher": "test",
        }))
        .expect("a record predating the field reads");
        assert_eq!(older.item_budget(), None);
        assert_eq!(
            per_item_budget(&older),
            DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS
        );
    }

    fn divergence_block(number: &str) -> Value {
        let record = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with(number))
            .unwrap_or_else(|| panic!("the record still carries entry {number}"));
        let block = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .unwrap_or_else(|| panic!("entry {number} carries its json block"));
        serde_json::from_str(block).unwrap_or_else(|e| panic!("entry {number}'s block: {e}"))
    }

    /// A snapshot the store refused is not attempted again when it is published again, and
    /// any snapshot that differs from it is.
    ///
    /// The store would refuse the same projection the same way, so the only thing worth
    /// asking it about again is a graph that has changed.
    #[test]
    fn a_refused_snapshot_published_again_is_not_queued_and_a_different_one_is() {
        let refused = snapshot(NodeStatus::Failed);
        let mut pending = Pending {
            refused: Some(refused.clone()),
            ..Pending::default()
        };

        assert!(
            !pending.queue(refused.clone()),
            "the snapshot the store refused was queued to be refused again"
        );
        assert!(pending.latest.is_none());

        let changed = snapshot(NodeStatus::Done);
        assert!(
            pending.queue(changed.clone()),
            "a changed graph was not queued after a refusal"
        );
        assert!(pending.latest.as_ref() == Some(&changed));
    }

    /// Entry 72's rule is the one the worker classifies by: the class it names stops the
    /// timer, the calls it names are the three an attempt makes, a source error is classed by
    /// the store's own classifier — the kinds it names transient and every other refused —
    /// and a partial answer, like a copy's delivered tickets, is refused only where every
    /// failure is.
    ///
    /// Each failure is built as the store's own typed value and read through the functions
    /// the worker reads it through; no message is read to decide, which the pair of refusals
    /// below with the same words and different classes holds.
    #[test]
    fn the_divergence_records_refusal_rule_is_the_one_the_worker_classifies_by() {
        let block = divergence_block("72.");
        let rule = &block["failure"];
        assert_eq!(
            rule["commands"],
            json!([super::PROJECT_SHOW, super::TASK_SHOW, super::PROJECT_COPY]),
            "entry 72 names other calls than the three an attempt makes"
        );
        assert_eq!(
            rule["stops_the_timer"].as_str(),
            Some(FailureClass::Refused.as_str())
        );
        let transient: Vec<&str> = rule["transient"]
            .as_array()
            .expect("entry 72 names the kinds a wait can change")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let words = "the store's own words".to_owned();
        let every_source_error = [
            SourceError::Config {
                message: words.clone(),
            },
            SourceError::Auth {
                message: words.clone(),
            },
            SourceError::Refused {
                message: words.clone(),
            },
            SourceError::RateLimited {
                retry_after_seconds: Some(30),
                message: Some(words.clone()),
            },
            SourceError::Unavailable {
                message: words.clone(),
            },
            SourceError::Malformed {
                message: words.clone(),
            },
        ];
        for error in &every_source_error {
            let classified = Classified::of_source(error);
            // The kind is the store's own wire tag for the error.
            assert_eq!(
                json!(classified.kind),
                serde_json::to_value(error).expect("a source error serializes")["kind"],
                "{error:?}"
            );
            let expected = if transient.contains(&classified.kind.as_str()) {
                FailureClass::Transient
            } else {
                FailureClass::Refused
            };
            assert_eq!(classified.class, expected, "{error:?}");
        }

        // An engine failure wrapping a source's is that source's; one the engine decided on
        // its own no retry changes.
        let rate_limited = SourceError::RateLimited {
            retry_after_seconds: None,
            message: None,
        };
        let failed = EngineError::SourceFailed {
            name: "plans".to_owned(),
            error: rate_limited,
        };
        assert_eq!(
            Classified::of_engine(&failed),
            Classified {
                class: FailureClass::Transient,
                kind: "rate-limited".to_owned()
            }
        );
        let refused = EngineError::SourceRefused {
            name: "plans".to_owned(),
            error: SourceError::Refused {
                message: words.clone(),
            },
        };
        assert_eq!(Classified::of_engine(&refused).class, FailureClass::Refused);
        let undone = EngineError::CopyNotUndone {
            error: Box::new(failed.clone()),
            left_behind: onetaskgraph_core::LeftBehind::new(
                "plans:board/1".parse::<GlobalId>().expect("an id"),
            ),
            refusal: SourceError::Refused {
                message: words.clone(),
            },
        };
        assert_eq!(
            Classified::of_engine(&undone).class,
            FailureClass::Transient,
            "a copy that could not be undone is classed by the failure it wraps"
        );
        let stale = EngineError::StaleOrigin {
            item: "a".to_owned(),
            origin: "b".to_owned(),
        };
        assert_eq!(
            Classified::of_engine(&stale),
            Classified {
                class: FailureClass::Refused,
                kind: "stale-origin".to_owned()
            }
        );

        let partial = &rule["partial_answer"];
        assert_eq!(
            partial["refused_when"].as_str(),
            Some("every"),
            "entry 72 states a partial-answer rule other than the one the worker applies"
        );
        let of =
            |errors: &[SourceError]| Classified::of_all(errors.iter().map(Classified::of_source));
        assert_eq!(
            of(&[SourceError::Config {
                message: words.clone()
            }]),
            Some(Classified {
                class: FailureClass::Refused,
                kind: "config".to_owned()
            })
        );
        assert_eq!(
            of(&[
                SourceError::Config {
                    message: words.clone()
                },
                SourceError::Unavailable {
                    message: words.clone()
                },
            ]),
            Some(Classified {
                class: FailureClass::Transient,
                kind: "config, unavailable".to_owned(),
            }),
            "a partial answer with one entry a wait could change was read as refused"
        );
        assert_eq!(of(&[]), None, "an answer naming no failure was classified");
        assert_eq!(
            block["failure"]["delivered"]["refused_when"].as_str(),
            Some("every")
        );
    }

    /// Every failure the engine can answer with is named, and its kind is the one the store's
    /// own failure document gives it: the worker's exhaustive match and the store's own
    /// rendering cannot drift apart without this failing.
    #[test]
    fn every_engine_failure_is_named_as_the_store_names_it() {
        let words = || "the store's own words".to_owned();
        let source = SourceError::Unavailable { message: words() };
        let id = || "plans:board/1".parse::<GlobalId>().expect("an id");
        let failures = [
            EngineError::UnknownSource {
                name: "x".into(),
                configured: "plans".into(),
            },
            EngineError::Token { message: words() },
            EngineError::NoSources,
            EngineError::IncompleteSource {
                name: onetaskgraph_plugin_api::SourceName::new("plans").expect("a source name"),
            },
            EngineError::ExpectOneTask,
            EngineError::NotCached {
                name: "plans".into(),
            },
            EngineError::CommentlessDestination {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::QueryNotTasks,
            EngineError::CommentsNotDocuments,
            EngineError::ChangedWhileCopied { item: id() },
            EngineError::StoredContentDiverged {
                item: id(),
                line: 1,
                sent: Some("- a".to_owned()),
                stored: Some("* a".to_owned()),
            },
            EngineError::PrivateReferenceContent {
                item: "plans:a".into(),
                destination: "plans".into(),
                form: onetaskgraph_core::boundary::ReferenceForm::Unconfirmed,
            },
            EngineError::DesignatorNotConfigured {
                id: "plans:a".into(),
                designator: onetaskgraph_plugin_api::Designator::of_alias("a-public-alias-of-16")
                    .expect("an alias"),
            },
            EngineError::ProjectionRefused {
                item_id: "hi-1".into(),
                message: "refused".into(),
                next: "fix it".into(),
            },
            EngineError::SplitPrivateHome {
                project: id(),
                destinations: vec![(
                    onetaskgraph_plugin_api::SourceName::new("private").expect("a source name"),
                    vec![id()],
                )],
            },
            EngineError::NotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::NoDocuments {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::NoComments {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::CommentsNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::StatusNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::VersionMoved {
                id: "plans:doc".into(),
                expected: "old".into(),
                found: "new".into(),
                held: Box::new(onetaskgraph_core::cache::WriteResult {
                    version: Some("new".into()),
                    parts: None,
                    status: None,
                    priority: None,
                }),
            },
            EngineError::NoSuchProject {
                id: "plans:a".into(),
            },
            EngineError::NoSuchDocument {
                id: "plans:a".into(),
            },
            EngineError::NoSuchTask {
                id: "plans:a".into(),
            },
            EngineError::NoSuchComment {
                task: "plans:a".into(),
                comment: "c".into(),
            },
            EngineError::SourceUnavailable {
                name: "plans".into(),
                error: source.clone(),
            },
            EngineError::SourceFailed {
                name: "plans".into(),
                error: source.clone(),
            },
            EngineError::DestinationUnavailable {
                name: "plans".into(),
                error: source.clone(),
            },
            EngineError::NoSuchItem {
                id: "plans:a".into(),
            },
            EngineError::StaleOrigin {
                item: "a".into(),
                origin: "b".into(),
            },
            EngineError::StaleLink {
                item: "a".into(),
                link: "b".into(),
            },
            EngineError::NoProjectCounterpart {
                project: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
                missing: onetaskgraph_plugin_api::SourceName::new("board").expect("a source name"),
            },
            EngineError::NotAMember {
                id: id(),
                projects: vec![id()],
            },
            EngineError::SourceRefused {
                name: "plans".into(),
                error: source.clone(),
            },
            EngineError::MetadataNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
                record: onetaskgraph_plugin_api::MetadataRecord::Task,
            },
            EngineError::PriorityNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            EngineError::ContentNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
            },
            // The template failures 0.2.47 added: no write-back reaches them, since it copies
            // and never creates or renders, but the classification is total and each is held
            // to the store's own word for it.
            EngineError::NotCreatable {
                name: "plans".into(),
                kind: "in-memory".into(),
                record: onetaskgraph_plugin_api::MetadataRecord::Task,
            },
            EngineError::RenderingNotWritable {
                name: "plans".into(),
                kind: "in-memory".into(),
                record: onetaskgraph_core::RenderedRecord::Document,
            },
            EngineError::MissingAnswers {
                id: "plans:a".into(),
                names: vec!["acceptance_criteria".into()],
                reason: words(),
            },
            EngineError::Template {
                error: onetaskgraph_core::TemplateError::MissingRequired {
                    names: vec!["acceptance_criteria".into()],
                },
            },
            EngineError::NoStoredAnswers {
                record: onetaskgraph_core::RenderedRecord::Task,
                id: "plans:a".into(),
                reason: words(),
            },
            EngineError::NoTemplate {
                record: onetaskgraph_core::RenderedRecord::Task,
                id: "plans:a".into(),
            },
            EngineError::MalformedProvenance {
                record: onetaskgraph_core::RenderedRecord::Task,
                id: "plans:a".into(),
                problem: words(),
            },
            EngineError::TemplateNotAFile {
                record: onetaskgraph_core::RenderedRecord::Task,
                id: "plans:a".into(),
                reference: "onepipeline:plan-task".into(),
            },
            EngineError::NoPriority {
                name: "plans".into(),
                kind: "in-memory".into(),
                task: "plans:a".into(),
                priority: onetaskgraph_plugin_api::Priority::High,
            },
            EngineError::UnrecordedMember {
                item: id(),
                member: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("plans")
                    .expect("a source name"),
            },
            // The copy refusals 0.2.57 added: `--create` beside a lookup or onto a carrier, and a
            // routed item whose counterpart sits in a source it no longer routes to.
            EngineError::CreateWith {
                flag: onetaskgraph_core::CopyLookup::Recreate,
            },
            EngineError::CreateCarried {
                item: id(),
                carrier: id(),
            },
            EngineError::Misrouted {
                item: id(),
                counterpart: id(),
                route: onetaskgraph_plugin_api::SourceName::new("linear").expect("a source name"),
            },
            // The explicit-target refusals 0.11.0 added: a write-back never names a target.
            EngineError::TargetTaskWith {
                flag: onetaskgraph_core::CopyLookup::Create,
            },
            EngineError::TargetTaskNeedsOne,
            EngineError::TargetTaskSource {
                target: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
            },
            EngineError::TargetTaskMissing { target: id() },
            EngineError::TargetTaskOrigin {
                target: id(),
                item: id(),
                held: None,
            },
            // The copy refusals 0.12.14 added: conditions on a counterpart, which a write-back
            // never sets, a create another attempt holds or duplicated, and a create a GitHub
            // Projects source's `creation_owners` refuses.
            EngineError::ConditionsNotTasks,
            EngineError::OtherwiseWithoutStatus,
            EngineError::StatusConditionPreserved,
            EngineError::DestinationStatus {
                item: id(),
                destination: id(),
                held: onetaskgraph_plugin_api::StatusCategory::Done,
                allowed: vec![onetaskgraph_plugin_api::StatusCategory::Todo],
            },
            EngineError::CreationOwner {
                item: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
                reason: words(),
            },
            EngineError::CreateInProgress {
                item: id(),
                by: onetaskgraph_core::CreateHolder::Released,
            },
            EngineError::CreateDuplicated {
                item: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
                found: vec![id(), id()],
            },
            // The `task locate` refusals 0.12.9 added: a write-back never locates.
            EngineError::TargetNativeNeedsOne { count: 2 },
            EngineError::NotATask {
                id: id(),
                kind: onetaskgraph_core::NotATask::Project,
            },
            // The asset failures 0.3.3 added: a copied record whose content references an
            // asset it does not hold, or one bound for a plugin that stores none, and the
            // three a create or render refuses, which a write-back never performs.
            EngineError::AssetNotReferenced {
                record: "task".into(),
                asset: "diagram.png".into(),
            },
            EngineError::AssetNotGiven {
                record: "task".into(),
                asset: "diagram.png".into(),
            },
            EngineError::AssetGivenTwice {
                record: "task".into(),
                asset: "diagram.png".into(),
            },
            EngineError::AssetNotHeld {
                record: "plans:a".into(),
                asset: "diagram.png".into(),
            },
            EngineError::AssetsUnsupported {
                name: "plans".into(),
                kind: "linear".into(),
                record: "plans:a".into(),
                asset: "diagram.png".into(),
            },
            // The graph failures 0.3.11 added, which only `project graph` raises: a group value
            // that is not text, and tasks that depend on each other in a cycle.
            EngineError::GraphGroupNotText {
                task: id(),
                key: onetaskgraph_core::GroupKey::new("phase").expect("a group key"),
                value: Box::new(serde_json::json!(3)),
            },
            EngineError::DependencyCycle {
                tasks: vec![id(), id()],
            },
            // The screen failure 0.18.1 added, which only `Engine::screen` raises: a screen asked
            // about a task of a source that counts its requests.
            EngineError::ScreenReadsRemote { item: words() },
            EngineError::ApprovalAmbiguous {
                id: id(),
                kind: onetaskgraph_core::attestation::AttestationKind::try_from(
                    "review".to_owned(),
                )
                .expect("an attestation kind"),
                comments: vec![
                    onetaskgraph_plugin_api::NativeId::from("1"),
                    onetaskgraph_plugin_api::NativeId::from("2"),
                ],
            },
            EngineError::NotPrivateDestination {
                item: "plans:a".into(),
                destination: "plans".into(),
                declared: onetaskgraph_core::config::SourceVisibility::Public,
            },
            EngineError::DestinationNotPrivate {
                item: "plans:a".into(),
                destination: "plans".into(),
                reality: onetaskgraph_plugin_api::Visibility::Public,
            },
            EngineError::VisibilityUnreadable {
                item: "plans:a".into(),
                destination: "plans".into(),
                error: source.clone(),
            },
            EngineError::BoundaryRefused {
                item: "plans:a".into(),
                destination: "plans".into(),
                reason: words(),
            },
            EngineError::RepositoryVisibilityUnconfirmed {
                item: "plans:a".into(),
                destination: "plans".into(),
                declared: onetaskgraph_core::config::SourceVisibility::Public,
                predates: false,
            },
            EngineError::NotPrivateDestinationPredates {
                item: "plans:a".into(),
                destination: "plans".into(),
                declared: onetaskgraph_core::config::SourceVisibility::Public,
            },
            EngineError::SanitizeConflict {
                item: "plans:a".into(),
            },
            EngineError::SanitizeDryRun {
                item: "plans:a".into(),
                would_pass: true,
            },
            EngineError::TermsUnlisted {
                name: "plans".into(),
                why: words(),
            },
            EngineError::TermsUndecided {
                name: "plans".into(),
                why: words(),
            },
            EngineError::BoundaryUnavailable {
                item: "plans:a".into(),
                destination: "plans".into(),
                reason: words(),
            },
            EngineError::PrivateReference {
                item: "plans:a".into(),
                destination: "plans".into(),
                named: "vault".into(),
            },
            EngineError::PrivateItemReference {
                item: "plans:a".into(),
                destination: "plans".into(),
                reference: "vault:b".into(),
            },
            EngineError::ReferenceUnclassified {
                item: "plans:a".into(),
                reference: "vault:b".into(),
                destination: "plans".into(),
                why: words(),
            },
            EngineError::ProjectUnclassified {
                project: "plans:p".into(),
                why: words(),
            },
            EngineError::PrivateMemberOfPublicProject {
                item: "plans:a".into(),
                project: "plans:p".into(),
            },
            EngineError::ProjectionReference {
                task: id(),
                reference: "./notes.md".into(),
            },
            EngineError::ProjectionsMalformed {
                project: id(),
                why: words(),
            },
            EngineError::ProjectionNotMirrored {
                task: id(),
                projection: Box::new(onetaskgraph_core::MirrorTarget::View(id())),
                why: words(),
            },
            // A copy that could not be undone takes the class and kind of the failure it wraps.
            EngineError::CopyNotUndone {
                error: Box::new(EngineError::SourceRefused {
                    name: "plans".into(),
                    error: SourceError::Refused { message: words() },
                }),
                left_behind: onetaskgraph_core::LeftBehind::new(id()),
                refusal: source.clone(),
            },
            // So does a create whose malformed answer left the destination uncertain.
            EngineError::CopyDestinationUncertain {
                error: Box::new(EngineError::SourceRefused {
                    name: "plans".into(),
                    error: SourceError::Malformed { message: words() },
                }),
                destination: "plans".into(),
                operation: "write_task".into(),
            },
            // The refusals 0.14.12 added: a copy whose body is larger than its destination
            // holds, the batch reads and listings a write-back never sends, and a plan member
            // created from a template, which takes the class and kind of the failure it wraps.
            EngineError::Oversize {
                items: vec![onetaskgraph_core::Oversized {
                    source: id(),
                    destination: onetaskgraph_plugin_api::SourceName::new("board")
                        .expect("a source name"),
                    body_size: 70_000,
                    limit: 65_536,
                }],
            },
            EngineError::BatchDocument {
                what: words(),
                why: words(),
            },
            // The refusals 0.21.0 added: a file asset a destination stores no file for, and
            // the `project copy --into` refusals; a write-back reaches none of them.
            EngineError::FileAssetsUnsupported {
                name: "board".into(),
                kind: "github-projects".into(),
                record: "plans:a".into(),
                asset: "notes.txt".into(),
            },
            EngineError::IntoWith {
                flag: "--target-task",
            },
            EngineError::IntoNeedsOneProject,
            EngineError::IntoSource {
                target: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
            },
            EngineError::IntoUnsupported {
                name: "board".into(),
                kind: "local-md".into(),
            },
            EngineError::IntoMissing { target: id() },
            EngineError::IntoHeld {
                target: "board:1".into(),
                item: "plans:a".into(),
                origin: "plans:b".into(),
            },
            EngineError::LinkTitlesDropped { items: Vec::new() },
            EngineError::DocumentUnrecorded {
                item: id(),
                held: id(),
                destination: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
            },
            EngineError::TitleTemplateAddsNothing {
                title: onetaskgraph_plugin_api::TitleTemplate::plain(),
            },
            EngineError::ExceptElsewhere {
                item: id(),
                source_name: onetaskgraph_plugin_api::SourceName::new("board")
                    .expect("a source name"),
            },
            EngineError::UnnarrowedQuery { key: words() },
            EngineError::ProjectedSeveral {
                source_name: onetaskgraph_plugin_api::SourceName::new("plans")
                    .expect("a source name"),
                message: words(),
            },
            EngineError::ItemOutsideSource {
                item: "plans:a".into(),
                source_name: "board".into(),
            },
            EngineError::RepeatedPage { token: words() },
            EngineError::IfVersionOneTask,
            EngineError::RelationsIncomplete { items: words() },
            EngineError::NoAssignees {
                name: "plans".into(),
                kind: "local-md".into(),
                task: "plans:a".into(),
            },
            EngineError::SeveralAssignees {
                item: "plans:a".into(),
                count: 2,
            },
            EngineError::PlanMember {
                member: "a".into(),
                landed: vec!["plans:board".into()],
                error: Box::new(EngineError::SourceRefused {
                    name: "plans".into(),
                    error: source.clone(),
                }),
            },
        ];
        for failure in &failures {
            let classified = Classified::of_engine(failure);
            let store = onetaskgraph_core::Failure::from(failure);
            assert_eq!(classified.kind, store.kind(), "{failure:?}");
            // The one deliberate difference: a create another attempt holds is retried, as the
            // store's own next step says, once that attempt's lease has run out.
            let expected = if matches!(failure, EngineError::CreateInProgress { .. }) {
                FailureClass::Transient
            } else {
                store.class().into()
            };
            assert_eq!(
                classified.class, expected,
                "{failure:?} is classed otherwise than the store classes it"
            );
        }
    }

    /// Every field a targeted update can report writing is a key of the record's `updated_fields`
    /// but `repositories`, which no update the engine builds sets, and which is handed back
    /// rather than counted under another key.
    #[test]
    fn every_store_field_but_repositories_is_a_record_key() {
        use super::UpdatedField;
        use onetaskgraph_plugin_api::UpdatedField as Store;
        for (store, record) in [
            (Store::Title, UpdatedField::Title),
            (Store::Content, UpdatedField::Content),
            (Store::Status, UpdatedField::Status),
            (Store::Priority, UpdatedField::Priority),
            (Store::Metadata, UpdatedField::Metadata),
            (Store::Delivers, UpdatedField::Delivers),
            (Store::DependsOn, UpdatedField::DependsOn),
        ] {
            assert_eq!(UpdatedField::try_from(store), Ok(record));
            // The record's key is the store's own word for it.
            assert_eq!(
                serde_json::to_value(record).expect("a field serializes"),
                serde_json::to_value(store).expect("a field serializes")
            );
        }
        assert_eq!(
            UpdatedField::try_from(Store::Repositories),
            Err(Store::Repositories)
        );
    }

    /// A create another attempt holds under a live lease is asked again once the lease ends, one
    /// whose lease has already ended at once, and one another attempt released on the schedule.
    #[test]
    fn a_create_held_under_a_lease_waits_for_the_lease_to_end() {
        let item = || {
            "onepipeline-writeback:plan/task"
                .parse::<GlobalId>()
                .expect("an id")
        };
        let held = |until: &str| EngineError::CreateInProgress {
            item: item(),
            by: onetaskgraph_core::CreateHolder::Lease {
                until: serde_json::from_value(json!(until)).expect("an RFC 3339 instant"),
            },
        };
        let wait =
            super::engine_wait(&held("2999-01-01T00:00:00Z")).expect("a live lease is waited for");
        assert!(wait > Duration::from_secs(365 * 24 * 3600), "{wait:?}");
        assert_eq!(
            super::engine_wait(&held("2000-01-01T00:00:00Z")),
            Some(Duration::ZERO),
            "a lease already ended is waited for no longer"
        );
        let released = EngineError::CreateInProgress {
            item: item(),
            by: onetaskgraph_core::CreateHolder::Released,
        };
        assert_eq!(super::engine_wait(&released), None);
        assert_eq!(
            Classified::of_engine(&released).class,
            FailureClass::Transient
        );
        assert_eq!(
            Classified::of_engine(&held("2999-01-01T00:00:00Z")).class,
            FailureClass::Transient
        );
    }

    /// A build thread that ends without sending — which only a panic does — is its own
    /// failure, answered at once, and never reported as the store outlasting the deadline.
    #[test]
    fn a_store_build_that_ends_without_an_answer_is_not_a_timeout() {
        let (built, arrived) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _held = built;
            panic!("the build stopped short");
        })
        .join()
        .expect_err("the build panicked");
        let started = std::time::Instant::now();
        let failed = super::opened_by(&arrived, Deadline::Floor, super::Stretched::Once)
            .expect_err("nothing arrived");
        assert!(
            started.elapsed() < super::COMMAND_FLOOR,
            "the floor was waited out"
        );
        assert!(
            failed.reason.contains("ended without an answer")
                && !failed.reason.contains("exceeded"),
            "{}",
            failed.reason
        );
        assert_eq!(failed.classified, None);

        let (built, arrived) = std::sync::mpsc::channel();
        built.send(7).expect("the receiver is held");
        assert_eq!(
            super::opened_by(&arrived, Deadline::Floor, super::Stretched::Once).ok(),
            Some(7)
        );
    }

    #[test]
    fn returning_to_the_last_success_supersedes_a_different_pending_snapshot() {
        let first = snapshot(NodeStatus::Pending);
        let superseded = snapshot(NodeStatus::Running);
        let mut pending = Pending {
            latest: Some(superseded),
            last_success: Some(first.clone()),
            refused: None,
            attempts: 0,
            queued_items: 0,
            worker: WorkerState::Working,
            phase: super::RunPhase::Running,
            unprojected: Vec::new(),
            ..Pending::default()
        };

        assert!(pending.queue(first.clone()));
        assert!(pending.latest.as_ref() == Some(&first));
    }

    /// A driver that goes on driving after a close-out puts the retry schedule back.
    ///
    /// The close-out suspends it so a terminal snapshot is not left sitting out a
    /// minute's backoff inside a two-second window, which is right for a run that is
    /// ending and wrong for one that is not: an edit claimed on the way out sends the
    /// loop round again, and a projection that keeps failing under a suspended schedule
    /// is retried as fast as the store can refuse it. Asserted on the phase itself
    /// because that is the whole of what the two schedules differ by.
    #[test]
    fn the_close_out_phase_is_lifted_when_the_run_is_driven_again() {
        let writeback = Writeback {
            pending: Arc::new((Mutex::new(Pending::default()), Condvar::new())),
            per_item: DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS,
            held: Mutex::new(None),
            board: Mutex::new(super::Board::Driving),
            closures_owed: Mutex::new(std::collections::BTreeSet::new()),
            home_owed: std::sync::atomic::AtomicBool::new(false),
        };
        writeback.closing_out_until(Instant::now() + super::CLOSEOUT_WAIT, Pending::unlanded);
        assert!(
            writeback.pending.0.lock().expect("the state").phase == super::RunPhase::ClosingOut,
            "the close-out did not put the run into its closing-out phase"
        );

        writeback.driving_again();
        assert!(
            writeback.pending.0.lock().expect("the state").phase == super::RunPhase::Running,
            "a run driven on after a close-out is still in its closing-out phase, so a \
             failing projection is retried with no interval at all"
        );
    }

    /// A run's own end, arriving while the worker is waiting out a retry interval, is
    /// honoured then rather than once the interval nobody is waiting for has run out.
    ///
    /// In this process on purpose. The stop an operator types signals the whole process
    /// tree, so the journey beside this one — `a_stop_during_a_long_retry_interval_is_...`
    /// in `tests/e2e/store.rs` — cannot tell a worker that left because it was told from
    /// one the kill took with it whatever it was doing. Proving the worker's own half means
    /// watching it *after* its stop is requested, and only something holding this process
    /// open across that request can.
    ///
    /// What it watches is real: the thread [`Writeback::start`] spawns, the schedule that
    /// thread keeps, and its own reference to the state it shares — which it lets go of
    /// when, and only when, `worker` returns. The destination fails the way an unreachable
    /// one does: the run's own `onetaskgraph.yaml` names a source whose plugin program is
    /// not installed, which the linked store answers `unavailable` — a failure a wait can
    /// change, so the worker keeps retrying it on the schedule.
    #[test]
    fn a_stop_reaches_a_worker_that_is_waiting_out_a_retry_interval() {
        let dir = scratch("stop-mid-wait");
        std::fs::write(
            dir.join("onetaskgraph.yaml"),
            format!(
                "sources:\n  plans:\n    plugin: subprocess\n    config:\n      command: {:?}\n",
                dir.join("onetaskgraph-plugin-nobody-installed")
            ),
        )
        .expect("the run's store configuration is written");
        let paths = RunPaths {
            run: "stopmidwait".to_owned(),
            dir: dir.to_path_buf(),
        };
        let launch = a_launch(&paths);
        let writeback = Writeback::start(&paths, &launch).expect("a write-back worker");
        // One node, so there is something to carry: a run with nothing to project asks the
        // store nothing at all.
        let plan = crate::plan::Plan {
            schema_version: crate::plan::PLAN_SCHEMA_VERSION,
            goal: None,
            name: Some("stop-mid-wait".into()),
            concurrency: 1,
            tasks: vec![serde_json::from_value(json!({"id": "node"})).expect("a node")],
            export_edges: Vec::new(),
        };
        let state = RunState {
            graph: crate::graph::Graph::from_plan(&plan),
            plan: Some(plan),
            ..RunState::default()
        };
        writeback.publish(&paths, &launch, &state, &BTreeMap::new());

        // Four attempts in, the interval the worker is now waiting out is longer than every
        // one before it — so the last one this test actually watched is a lower bound on
        // what a stop would have to sit through if it were not honoured.
        let waited = intervals_between_attempts(&paths, 4);
        let outstanding = *waited.last().expect("an interval between attempts");
        assert!(
            outstanding >= Duration::from_secs(2),
            "the streak is not deep enough for a stop to have anything to wait out: {waited:?}"
        );
        let recorded = attempts_recorded(&paths);
        assert!(
            std::fs::read_to_string(paths.dir.join(crate::cli::WRITEBACK_PROJECTIONS_FILE))
                .expect("the record")
                .lines()
                .all(|line| line.contains("\"class\":\"transient\"")),
            "an unreachable store was not classed transient"
        );

        let shared = Arc::clone(&writeback.pending);
        let asked = Instant::now();
        drop(writeback);
        while Arc::strong_count(&shared) > 1 {
            assert!(
                asked.elapsed() < outstanding,
                "the worker was still running {:?} after its stop was requested, with an \
                 interval of at least {outstanding:?} outstanding",
                asked.elapsed()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            attempts_recorded(&paths),
            recorded,
            "the worker asked the destination again on its way out"
        );
    }

    /// How many attempts the worker has recorded: one line of the projection record each,
    /// appended as the attempt ends.
    fn attempts_recorded(paths: &RunPaths) -> usize {
        std::fs::read_to_string(paths.dir.join(crate::cli::WRITEBACK_PROJECTIONS_FILE))
            .map(|record| record.lines().count())
            .unwrap_or(0)
    }

    /// The wall-clock intervals between the worker's next `count` attempts, each read off
    /// the line the attempt appended to the run's projection record.
    fn intervals_between_attempts(paths: &RunPaths, count: usize) -> Vec<Duration> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut at: Vec<Instant> = Vec::new();
        let mut seen = attempts_recorded(paths);
        while at.len() < count {
            assert!(
                Instant::now() < deadline,
                "the worker made {} attempts, not the {count} this test reads its intervals \
                 off",
                at.len()
            );
            let now = attempts_recorded(paths);
            if now > seen {
                at.push(Instant::now());
                seen = now;
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        at.windows(2).map(|pair| pair[1] - pair[0]).collect()
    }

    /// A launch record naming a project to project into, and nothing else this worker reads.
    fn a_launch(paths: &RunPaths) -> LaunchRecord {
        serde_json::from_value(json!({
            "run_id": paths.run,
            "project": "plans:stop-mid-wait",
            "dir": paths.dir,
            "launcher": "test",
            "session": "test",
            "pid": crate::sys::pid(),
            "host": "test",
            "started": "linux-proc-stat:1",
            "started_at": "2026-09-01T00:00:00Z",
            "heartbeat_interval": 1_800,
        }))
        .expect("a launch record")
    }

    /// The launch wait is bounded by the copy deadline of the snapshot the driver queued, even
    /// once the worker has taken that snapshot to project it — which it may do before the driver
    /// asks how long to wait. A bound read off the queue after that take counts no nodes and
    /// falls back to the floor, so a plan large enough to lift its copy's deadline would be
    /// dispatched while its claim was still inside it.
    #[test]
    fn the_launch_wait_is_bounded_by_what_was_queued_after_the_worker_takes_it() {
        let per_item = NonZeroU64::new(10).expect("a budget");
        let nodes: BTreeMap<String, Node> = (0..12)
            .map(|index| {
                let id = format!("n{index}");
                let node = serde_json::from_value(json!({"id": id})).expect("a node");
                (id, node)
            })
            .collect();
        let snapshot = Fixture::new("launch-wait").snapshot_with(|snapshot| snapshot.nodes = nodes);
        let mut pending = Pending::default();
        assert!(pending.queue(snapshot), "the first snapshot is queued");
        // The worker takes it to project it before the driver asks how long to wait.
        assert!(pending.latest.take().is_some());
        assert_eq!(
            super::launch_wait(per_item, &pending),
            Duration::from_secs(60 + 120),
            "the launch wait did not follow the floor + 12 × 10 second deadline of the queued \
             copy"
        );
    }

    /// A driven unstarted node is written `queued` and its shadow task carries the tickets it
    /// delivers in the store's own `delivers` field; a closeout writes it `todo`. No reserved
    /// key carries the tickets on either side: the linked store always offers both.
    #[test]
    fn an_unstarted_node_is_queued_while_driven_and_carries_what_it_delivers() {
        for (claim, word) in [(Claim::Held, "queued"), (Claim::Released, "todo")] {
            let snapshot = Fixture::new("delivers").snapshot_with(|snapshot| {
                snapshot.claim = claim;
                snapshot
                    .statuses
                    .insert("design".to_owned(), NodeStatus::Ready);
                snapshot
                    .nodes
                    .get_mut("design")
                    .expect("the fixture holds the node")
                    .delivers = vec!["tickets:t-1".to_owned()];
            });
            let (front, _) =
                super::task_document(&snapshot, &snapshot.lineages(), "design", &BTreeMap::new())
                    .expect("the shadow task renders");
            assert_eq!(front["status"], word, "{claim:?}");
            assert_eq!(front.get("delivers").cloned(), Some(json!(["tickets:t-1"])));
            assert!(
                front["metadata"].get("onepipeline.delivers").is_none(),
                "a reserved key carries the tickets: {front}"
            );
        }
    }

    /// A copy report's failed tickets are named with their deliverer and the store's words on
    /// one line, a report failing no ticket describes none, and the class of each is the
    /// store's own: refused only where every failed ticket's is.
    #[test]
    fn a_delivered_report_names_each_failed_ticket_and_is_classed_by_every_one() {
        use super::failed_deliveries;
        // Built through the store's own types, so each failure's class is the one the store
        // decides for its cause rather than one written into a document here.
        let failure = |error: SourceError| {
            onetaskgraph_core::Failure::from(&EngineError::SourceRefused {
                name: "tickets".into(),
                error,
            })
        };
        let a_refusal = || {
            failure(SourceError::Refused {
                message: "cannot write\nnext: fix it".to_owned(),
            })
        };
        let rate_limited = || {
            failure(SourceError::RateLimited {
                retry_after_seconds: None,
                message: Some("slow down".to_owned()),
            })
        };
        let id = |id: &str| id.parse::<GlobalId>().expect("an id");
        let entry =
            |ticket: &str, failure: onetaskgraph_core::Failure| onetaskgraph_core::Delivered {
                ticket: id(ticket),
                deliverer: id("plans:p/a"),
                outcome: onetaskgraph_core::DeliveryOutcome::Failed {
                    from: Some(StatusCategory::Queued),
                    failure,
                },
                pruned: Vec::new(),
            };
        let refused = vec![entry("tickets:t/one", a_refusal())];
        let named = failed_deliveries(&refused).expect("a failed ticket is named");
        assert!(
            named.starts_with("ticket tickets:t/one (delivered by plans:p/a): ")
                && named.contains("cannot write next: fix it")
                && !named.contains('\n'),
            "the failed ticket is not named on one line with the store's words: {named}"
        );
        let classed = |entries: &[onetaskgraph_core::Delivered]| {
            Classified::of_all(entries.iter().filter_map(|entry| match &entry.outcome {
                onetaskgraph_core::DeliveryOutcome::Failed { failure, .. } => {
                    Some(Classified::of_delivery(failure))
                }
                _ => None,
            }))
        };
        assert_eq!(
            classed(&refused),
            Some(Classified {
                class: FailureClass::Refused,
                kind: "refused".to_owned()
            })
        );
        let mixed = vec![
            entry("tickets:t/one", a_refusal()),
            entry("tickets:t/two", rate_limited()),
        ];
        assert_eq!(
            classed(&mixed),
            Some(Classified {
                class: FailureClass::Transient,
                kind: "refused, rate-limited".to_owned(),
            })
        );
        let written = vec![onetaskgraph_core::Delivered {
            ticket: id("tickets:t/two"),
            deliverer: id("plans:p/a"),
            outcome: onetaskgraph_core::DeliveryOutcome::Written {
                from: StatusCategory::Todo,
                to: StatusCategory::Queued,
            },
            pruned: Vec::new(),
        }];
        assert_eq!(
            failed_deliveries(&written),
            None,
            "a report failing no ticket described one"
        );
    }

    /// Every word this projection writes, in the one arrangement that states them:
    /// the list, and an exhaustive match over it, so a ninth status stops this
    /// compiling until it is named here too.
    fn every_projected_word() -> Vec<String> {
        [
            ProjectedStatus::Todo,
            ProjectedStatus::Queued,
            ProjectedStatus::InProgress,
            ProjectedStatus::Done,
            ProjectedStatus::Failed,
            ProjectedStatus::ProviderFailed,
            ProjectedStatus::Cancelled,
            ProjectedStatus::Parked,
            ProjectedStatus::Skipped,
            ProjectedStatus::InReview,
        ]
        .into_iter()
        .inspect(|status| match status {
            ProjectedStatus::Todo
            | ProjectedStatus::Queued
            | ProjectedStatus::InProgress
            | ProjectedStatus::Done
            | ProjectedStatus::Failed
            | ProjectedStatus::ProviderFailed
            | ProjectedStatus::Cancelled
            | ProjectedStatus::Parked
            | ProjectedStatus::Skipped
            | ProjectedStatus::InReview => {}
        })
        .map(word)
        .collect()
    }

    /// The projected rework metadata is the replacement, reason, instruction and
    /// comments the divergence documents, under its reserved store key.
    #[test]
    fn the_rework_record_is_the_shape_entry_121_documents() {
        let record = include_str!("../docs/contract-divergences.md");
        let block: Value = record
            .split("\n## ")
            .find(|entry| entry.starts_with("121."))
            .and_then(|entry| entry.split("```json").nth(1))
            .and_then(|rest| rest.split("```").next())
            .map(|block| serde_json::from_str(block).expect("entry 121's block is JSON"))
            .expect("the record carries entry 121's block");
        let op = &block["ops"][0];
        let mut state = RunState::default();
        state.reworks.insert(
            op["id"].as_str().expect("an id").to_owned(),
            crate::projection::ReworkRecord {
                replacement: op["replacement"]
                    .as_str()
                    .expect("a replacement")
                    .to_owned(),
                reason: op["reason"].as_str().expect("a reason").to_owned(),
                instruction: op["instruction"]
                    .as_str()
                    .expect("an instruction")
                    .to_owned(),
                comments: serde_json::from_value(op["comments"].clone()).expect("comments"),
                title: None,
            },
        );
        let projected = super::reworks_of(&state);
        let replacement = op["replacement"].as_str().expect("a replacement");
        assert_eq!(json!(projected[replacement]), block["rework_metadata"]);
        assert_eq!(block["rework_metadata_key"], crate::taskgraph::REWORK_KEY);
    }

    #[test]
    fn every_word_and_key_this_projection_writes_is_named_by_the_divergence() {
        let divergence = include_str!("../docs/contract-divergences.md");
        let words = every_projected_word();
        for word in &words {
            assert!(
                divergence.contains(&format!("`{word}`")),
                "docs/contract-divergences.md does not name the projected status `{word}`"
            );
        }
        let keys = [
            LANDING_KEY,
            LANDING_COMMIT_KEY,
            CHANGE_URL_KEY,
            LANDING_EVIDENCE_KEY,
        ];
        for key in keys {
            assert!(
                divergence.contains(&format!("`{key}`")),
                "docs/contract-divergences.md does not name the reserved key `{key}`"
            );
        }
        // The task fields a shadow task carries at its top level because the plan declares
        // them, beyond the title, body, status and edges the contract already names.
        let fields = [DELIVERS_FIELD];
        for field in fields {
            assert!(
                divergence.contains(&format!("`{field}`")),
                "docs/contract-divergences.md does not name the task field `{field}`"
            );
        }
        // The key a rework's replacement carries what it answers under — entry 121's.
        assert!(
            divergence.contains(&format!("`{}`", crate::taskgraph::REWORK_KEY)),
            "docs/contract-divergences.md does not name the rework key"
        );
        // The keys that say which attempt of a lineage an item carries, beside the
        // `onepipeline.id` the contract already names — entry 80's.
        let lineage = [NODE_KEY, SUPERSEDES_KEY];
        for key in lineage {
            assert!(
                divergence.contains(&format!("`{key}`")),
                "docs/contract-divergences.md does not name the lineage key `{key}`"
            );
        }
        // And how many of each, because naming them all is not the same as
        // counting them: a document that lists eight words and then says six has
        // one sentence a reader trusts and one that is wrong.
        for stated in [
            format!("{} words where the contract names 5", words.len()),
            format!("the {} reserved keys beside the settlement", keys.len()),
            format!("the {} task field the write-back owns", fields.len()),
            format!("the {} lineage keys beside `{ID_KEY}`", lineage.len()),
        ] {
            assert!(
                divergence.contains(&stated),
                "docs/contract-divergences.md does not say \"{stated}\""
            );
        }
    }

    /// The four words that *are* onetaskgraph's own normalised categories stay
    /// the words the approved contract names them with.
    ///
    /// The other four are deliberately not here: they are names that vocabulary
    /// has none of, which `docs/contract-divergences.md` records as a divergence
    /// rather than the contract naming them.
    #[test]
    fn the_projected_categories_remain_named_by_the_approved_contract() {
        let contract = include_str!("../docs/contract.md");
        for status in [
            ProjectedStatus::Todo,
            ProjectedStatus::Queued,
            ProjectedStatus::InProgress,
            ProjectedStatus::Done,
            ProjectedStatus::Cancelled,
        ] {
            let native = word(status).replace(' ', "-");
            assert!(
                contract.contains(&format!("`{native}`")),
                "docs/contract.md no longer names the projected status category `{native}`"
            );
        }
    }

    /// Each settlement is projected under a word of its own.
    ///
    /// The defect this replaces put `done` on a node whose work was thrown away
    /// — the same word a merged node got, with only a nested `outcome` to
    /// disagree — and made a parked node indistinguishable from a cancelled one.
    /// So the assertion is that no two of these share a word, which is a
    /// property a mapping that collapsed any pair could not have.
    #[test]
    fn every_settlement_is_projected_under_a_word_of_its_own() {
        let settlements = [
            ("done", NodeStatus::Done, None),
            ("a task the agent failed", NodeStatus::Failed, None),
            (
                "a dispatch its provider killed",
                NodeStatus::Failed,
                Some(crate::engine::PROVIDER_FAILED),
            ),
            ("cancelled", NodeStatus::Cancelled, None),
            ("parked", NodeStatus::Parked, None),
        ];
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for (settlement, status, outcome) in settlements {
            let projected = word(projected(status, outcome, None, Claim::Held, COLUMN));
            if let Some(shared) = seen.insert(projected.clone(), settlement) {
                panic!(
                    "'{settlement}' and '{shared}' are both projected as `{projected}`, so a \
                     board cannot tell them apart"
                );
            }
        }
        assert_eq!(
            seen.keys().cloned().collect::<Vec<_>>(),
            ["cancelled", "done", "failed", "parked", "provider-failed"],
        );
    }

    /// A board with a review column, under the default setting for a draft on its author.
    const COLUMN: Review = Review {
        author_draft: crate::filter::AuthorDraft::InReview,
        column: ReviewColumn::Mapped,
    };

    /// Every outcome a `done` node settles on, under every landing, every setting for a draft
    /// waiting on its author and every state of what is known about the board's column, is shown as the one
    /// word the review-stop rule states: `in review` only for an unlanded review stop on a
    /// board with the column, `in progress` only for an author's draft the setting says is,
    /// and `done` for everything else — and the store is asked about the column exactly when
    /// the answer can move a word.
    #[test]
    fn a_review_stop_is_in_review_only_while_unlanded_and_only_where_the_board_has_the_column() {
        use crate::filter::AuthorDraft;
        let open = ["change-open"];
        let drafts = [
            crate::vcs::DRAFTED,
            crate::vcs::REVIEW_DRAFTED,
            crate::vcs::REVIEW_DRAFTED_UNCHECKED,
        ];
        let others = [
            "merged",
            "queued",
            "no-changes",
            "preserved",
            "settled-from-evidence",
        ];
        for author_draft in [AuthorDraft::InReview, AuthorDraft::InProgress] {
            for column in [
                ReviewColumn::Unasked,
                ReviewColumn::Mapped,
                ReviewColumn::Unmapped,
            ] {
                let review = Review {
                    author_draft,
                    column,
                };
                let shown = |outcome: &str, landing| {
                    projected(
                        NodeStatus::Done,
                        Some(outcome),
                        landing,
                        Claim::Held,
                        review,
                    )
                };
                // Until the store is asked a board is rendered as having the column, and the
                // worker renders again under the store's answer before it writes.
                let in_the_column = match column {
                    ReviewColumn::Unasked | ReviewColumn::Mapped => ProjectedStatus::InReview,
                    ReviewColumn::Unmapped => ProjectedStatus::Done,
                };
                for outcome in open.iter().chain(&drafts).chain(&others) {
                    assert_eq!(
                        shown(outcome, Some(Landing::Landed)),
                        ProjectedStatus::Done,
                        "{outcome} landed"
                    );
                    assert_eq!(shown(outcome, None), ProjectedStatus::Done, "{outcome}");
                }
                for outcome in open {
                    assert_eq!(shown(outcome, Some(Landing::Unlanded)), in_the_column);
                }
                for outcome in drafts {
                    assert_eq!(
                        shown(outcome, Some(Landing::Unlanded)),
                        match author_draft {
                            AuthorDraft::InReview => in_the_column,
                            AuthorDraft::InProgress => ProjectedStatus::InProgress,
                        },
                        "{outcome} under {author_draft:?}"
                    );
                }
                for outcome in others {
                    assert_eq!(
                        shown(outcome, Some(Landing::Unlanded)),
                        ProjectedStatus::Done,
                        "{outcome}"
                    );
                }
            }
        }
        // A node waiting on a release is still in hand, whatever the setting.
        assert_eq!(
            projected(
                NodeStatus::CompleteDraft,
                Some(crate::vcs::DRAFTED),
                Some(Landing::Unlanded),
                Claim::Held,
                COLUMN
            ),
            ProjectedStatus::InProgress
        );
        // The word round-trips as the record and the board spell it.
        assert_eq!(word(ProjectedStatus::InReview), "in review");
        assert_eq!(
            serde_json::from_value::<ProjectedStatus>(json!("in review")).expect("it reads"),
            ProjectedStatus::InReview
        );
        assert_eq!(
            ProjectedStatus::InReview.status().category,
            StatusCategory::InReview
        );
    }

    /// The word one projected status is written as, taken through the
    /// serializer that writes it rather than restated beside it.
    fn word(status: ProjectedStatus) -> String {
        match serde_json::to_value(status).expect("a projected status serializes") {
            Value::String(word) => word,
            other => panic!("a projected status is a string, not {other}"),
        }
    }

    static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);

    impl std::ops::Deref for Scratch {
        type Target = Path;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "onepipeline-writeback-{name}-{}-{}",
            crate::sys::pid(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&dir).expect("a unique scratch directory");
        Scratch(dir)
    }

    #[test]
    fn concurrent_scratch_directories_with_the_same_name_are_independent() {
        let first = std::thread::spawn(|| scratch("concurrent-same-name"));
        let second = std::thread::spawn(|| scratch("concurrent-same-name"));
        let first = first.join().expect("the first scratch directory");
        let second = second.join().expect("the second scratch directory");

        assert_ne!(&*first, &*second, "parallel invocations shared a directory");
        drop(first);
        assert!(
            second.is_dir(),
            "removing one invocation removed the other's directory"
        );
    }

    fn written(path: &Path) -> (Value, String) {
        let document = std::fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("{} was not written: {error}", path.display()));
        let (front, body) = document
            .strip_prefix("---\n")
            .expect("a projected document opens its front matter")
            .split_once("---\n")
            .expect("a projected document closes its front matter");
        (
            crate::yaml::from_str(front).expect("the front matter is YAML"),
            body.to_owned(),
        )
    }

    /// One store fixture: a destination project, the snapshot projected onto it,
    /// and what that destination already holds for each node.
    ///
    /// Held together rather than assembled per test because the properties that
    /// make it able to fail are properties of the three *together* — see
    /// [`undiscriminating`].
    struct Fixture {
        name: &'static str,
        dir: Scratch,
        snapshot: Snapshot,
        /// Where the destination already holds an item, by lineage root.
        ends: BTreeMap<String, GlobalId>,
        destination: Project,
    }

    impl Fixture {
        /// Two nodes, of which exactly one has a destination task; a project
        /// whose title is not the identifier the store holds it under; and
        /// authored labels, content and metadata on both sides.
        fn new(name: &'static str) -> Self {
            let dir = scratch(name);
            let node = |id: &str, deps: &[&str]| -> Node {
                serde_json::from_value(json!({
                    "id": id,
                    "title": format!("feat: {id} it"),
                    "task": format!("## What\n{id} it."),
                    "persona": "engineer",
                    "deps": deps,
                }))
                .expect("a plan node")
            };
            Self {
                name,
                snapshot: Snapshot {
                    previous: None,
                    project: "plans:board".parse().expect("a qualified project"),
                    dir: dir.to_path_buf(),
                    nodes: BTreeMap::from([
                        ("build".to_owned(), node("build", &["design"])),
                        ("design".to_owned(), node("design", &[])),
                    ]),
                    statuses: BTreeMap::from([
                        ("build".to_owned(), NodeStatus::Done),
                        ("design".to_owned(), NodeStatus::Done),
                    ]),
                    outcomes: BTreeMap::new(),
                    landings: BTreeMap::new(),
                    landing_commits: BTreeMap::new(),
                    change_urls: BTreeMap::new(),
                    stated_landings: BTreeMap::new(),
                    settlements: BTreeMap::new(),
                    superseded: BTreeMap::new(),
                    reworks: BTreeMap::new(),
                    continued_metadata: Ok(BTreeMap::new()),
                    authored: BTreeMap::new(),
                    inputs: BTreeMap::new(),
                    engine_bodies: BTreeMap::new(),
                    project_metadata: BTreeMap::from([(
                        "onepipeline.concurrency".into(),
                        json!(4),
                    )]),
                    claim: Claim::Held,
                    review: COLUMN,
                    dispatches: BTreeMap::new(),
                    driver: super::DriverWrite::Leave,
                    term_scope: Vec::new(),
                },
                // Only `build`. A node the plan has just added has no destination
                // task at all, and holding both kinds in one fixture is what makes an edge
                // onto an existing item and one onto a created one separable answers.
                ends: BTreeMap::from([(
                    "build".to_owned(),
                    "plans:board/002-build".parse().expect("a qualified task"),
                )]),
                destination: destination("A person's own board", &["planning", "q3"]),
                dir,
            }
        }

        /// The same fixture with one field of the snapshot restated.
        fn snapshot_with(mut self, edit: impl FnOnce(&mut Snapshot)) -> Snapshot {
            edit(&mut self.snapshot);
            self.snapshot.clone()
        }

        /// Write the shadow a creation of every lineage would, refusing a fixture that could
        /// not tell a right answer from a wrong one.
        fn project(&self) {
            self.create(&self.snapshot.lineages().roots().cloned().collect());
        }

        /// Write the shadow a creation of `created` alone writes.
        fn create(&self, created: &std::collections::BTreeSet<String>) {
            if let Some(missing) =
                undiscriminating(self.name, &self.destination, &self.snapshot, &self.ends)
            {
                panic!("{missing}");
            }
            write_shadow(&self.snapshot, created, &self.ends)
                .expect("the shadow project is written");
        }

        /// The project document and one node's task document, as written.
        fn project_document(&self) -> (Value, String) {
            written(&self.dir.join("projects").join(format!(
                "{}.md",
                super::project_file(&self.snapshot.project)
            )))
        }

        fn task_document(&self, node: &str) -> (Value, String) {
            written(
                &self
                    .dir
                    .join("tasks")
                    .join(super::project_file(&self.snapshot.project))
                    .join(format!("{}.md", super::task_file(node))),
            )
        }
    }

    /// What the base's write-back wrote for [`yaml_sensitive`], read back by the store, captured
    /// there and committed.
    const SHADOW_READ_BACK: &str =
        include_str!("../tests/fixtures/real-documents/writeback-read-back.json");

    /// The fixture with values a YAML writer could change the meaning of: words a YAML 1.1
    /// reader takes for booleans, number-, date- and null-like strings, a title past the width
    /// a folding writer folds at, flow indicators, comment marks and quotes, and multi-line
    /// content holding blank and whitespace-only lines.
    fn yaml_sensitive() -> Fixture {
        let mut fixture = Fixture::new("yaml-sensitive");
        let design = fixture
            .snapshot
            .nodes
            .get_mut("design")
            .expect("design exists");
        design.title = Some(
            "on: the 1.0 release — design it [carefully], {first}, # not a comment, and keep this \
             one title well past eighty characters"
                .to_owned(),
        );
        design.task = Some(
            "## What\nyes\n\n  indented: 0012\n\t\n- no\n\n## Acceptance criteria\n- \
                       \"quoted\" and 'single' — 2026-10-14\n"
                .to_owned(),
        );
        let build = fixture
            .snapshot
            .nodes
            .get_mut("build")
            .expect("build exists");
        build.title = Some("yes".to_owned());
        build.task = Some("null".to_owned());
        fixture.destination = destination(
            "A person's own board: \"quoted\" # and on: yes",
            &["planning", "on", "0012"],
        );
        fixture.destination.metadata.extend([
            ("authored.on".to_owned(), json!("on")),
            ("authored.number".to_owned(), json!("1e3")),
            ("authored.date".to_owned(), json!("2026-10-14T00:00:00Z")),
            ("authored.float".to_owned(), json!(1.5)),
            ("authored.flag".to_owned(), json!(true)),
            ("authored.none".to_owned(), Value::Null),
            (
                "authored.nested".to_owned(),
                json!({"list": ["~", "0x1F", ""], "y": "n"}),
            ),
        ]);
        fixture
    }

    /// A store answer as the values it read: less where on disk the document sits and the
    /// digest of its bytes, which a writer may quote or fold differently for the same values.
    fn read_value(item: impl serde::Serialize) -> Value {
        let mut value = serde_json::to_value(item).expect("a store value serialises");
        let fields = value.as_object_mut().expect("a store item is an object");
        fields.remove("location");
        fields.remove("version");
        value
    }

    /// The shadow store's project and task documents, written by the real write-back from
    /// [`yaml_sensitive`], including the home restatement for a routed project's initial
    /// creation, read back by the linked `local-md` source and edited in place — a task's status and metadata, the
    /// project's metadata — leaving every other value as it read.
    #[test]
    fn the_shadow_documents_read_back_and_edit_in_place_as_the_base_wrote_them() {
        let fixture = yaml_sensitive();
        fixture.project();
        super::restate_shadow_project(&fixture.snapshot, &fixture.destination)
            .expect("the fallback restates the existing home");
        let store = crate::taskgraph::Store::at(fixture.dir.to_path_buf());
        let attempt = super::Attempt::open(&store, &fixture.snapshot)
            .unwrap_or_else(|failed| panic!("{}", failed.reason));
        let project = super::shadow_id(&super::project_file(&fixture.snapshot.project));
        let read_project = || {
            let answer = attempt
                .runtime
                .block_on(attempt.engine.project(&project))
                .expect("the shadow source answers");
            read_value(
                super::shown(super::PROJECT_SHOW, &project, answer)
                    .unwrap_or_else(|failed| panic!("{}", failed.reason))
                    .item,
            )
        };
        let read_task = |node: &str| {
            let id = super::member_id(&fixture.snapshot, node);
            let answer = attempt
                .runtime
                .block_on(attempt.engine.task(&id))
                .expect("the shadow source answers");
            read_value(
                super::shown(super::TASK_SHOW, &id, answer)
                    .unwrap_or_else(|failed| panic!("{}", failed.reason))
                    .item,
            )
        };
        let read = json!({
            "project": read_project(),
            "tasks": {"build": read_task("build"), "design": read_task("design")},
        });
        let expected: Value =
            serde_json::from_str(SHADOW_READ_BACK).expect("the captured values are JSON");
        assert_eq!(read, expected, "the shadow documents read back differently");

        let design = super::member_id(&fixture.snapshot, "design");
        let key = MetadataKey::new("authored.reviewed".to_owned()).expect("a metadata key");
        let status = onetaskgraph_plugin_api::Status {
            category: StatusCategory::Cancelled,
            name: "cancelled".to_owned(),
        };
        attempt
            .runtime
            .block_on(attempt.engine.update_task(
                &design,
                &TaskUpdate {
                    status: Some(status.clone()),
                    metadata_set: BTreeMap::from([(key.clone(), json!("on"))]),
                    ..TaskUpdate::default()
                },
            ))
            .expect("the store edits the task document in place");
        let mut edited = read["tasks"]["design"].clone();
        edited["status"] = json!(status);
        edited["metadata"]["authored.reviewed"] = json!("on");
        assert_eq!(
            read_task("design"),
            edited,
            "the edit changed more of the task than its status and one metadata key"
        );

        attempt
            .runtime
            .block_on(
                attempt
                    .engine
                    .set_project_metadata(&project, &key, &json!("yes")),
            )
            .expect("the store edits the project document in place");
        let mut edited = read["project"].clone();
        edited["metadata"]["authored.reviewed"] = json!("yes");
        let after = read_project();
        assert_eq!(after["metadata"], edited["metadata"]);
        assert_eq!(
            (&after["title"], &after["content"], &after["labels"]),
            (&edited["title"], &edited["content"], &edited["labels"]),
            "the edit changed more of the project than one metadata key"
        );
    }

    /// Creation from an extant stored root has no ordinary start/reply path: known_id
    /// targets that root in place. Exercise the dormant branch over real source writes,
    /// the public held-image read, shadow materialization, and a creating store copy.
    #[test]
    fn a_created_stored_root_carries_images_through_the_real_store_seam() {
        use onetaskgraph_plugin_api::{AssetName, AssetPayload, AssetWrite, ItemWrite, TaskSource};
        for combine in [false, true] {
            let mut fixture = Fixture::new("stored-root-images");
            let author = fixture.dir.join("author");
            let board = fixture.dir.join("board");
            std::fs::create_dir_all(author.join("tasks/source")).unwrap();
            std::fs::create_dir_all(board.join("projects")).unwrap();
            super::document(
                &author.join("tasks/source/root.md"),
                &json!({"title": "Author", "project": "source"}),
                "![flow](./diagram.png)\n![root](./root.png)",
            )
            .unwrap();
            super::document(
                &author.join("tasks/source/replacement.md"),
                &json!({"title": "Replacement", "project": "source"}),
                "![flow](./diagram.png)\n![extra](./extra.png)",
            )
            .unwrap();
            super::document(
                &board.join("projects/board.md"),
                &json!({"title": fixture.destination.title}),
                "",
            )
            .unwrap();
            std::fs::write(fixture.dir.join("onetaskgraph.yaml"), format!(
            "sources:\n  authors:\n    plugin: local-md\n    config:\n      root: {}\n  plans:\n    plugin: local-md\n    config:\n      root: {}\n", author.display(), board.display()
        )).unwrap();
            let source = onetaskgraph_local_md::LocalMdSource::new(
                serde_json::from_value(json!({"root": author})).unwrap(),
            )
            .unwrap();
            let runtime = crate::taskgraph::runtime().unwrap();
            runtime.block_on(async {
                for (native, payloads) in [
                    (
                        "source/root",
                        vec![
                            ("diagram.png", b"root image bytes".to_vec()),
                            ("root.png", b"root only".to_vec()),
                        ],
                    ),
                    (
                        "source/replacement",
                        vec![
                            ("diagram.png", b"replacement image bytes".to_vec()),
                            ("extra.png", b"author only".to_vec()),
                        ],
                    ),
                ] {
                    let target = native.into();
                    let item = source.get_task(&target).await.unwrap().unwrap();
                    source
                        .write_task_with_assets(
                            &ItemWrite {
                                target: Some(target),
                                item,
                                depends_on: vec![],
                            },
                            None,
                            &AssetWrite {
                                assets: payloads
                                    .into_iter()
                                    .map(|(name, bytes)| {
                                        AssetPayload::of(AssetName::new(name).unwrap(), bytes)
                                    })
                                    .collect(),
                                recorded_assets: None,
                            },
                        )
                        .await
                        .unwrap();
                }
            });
            let node = fixture.snapshot.nodes.get_mut("design").unwrap();
            node.task = Some(
                if combine {
                    "![flow](./diagram.png)\n![root](./root.png)\n![extra](./extra.png)"
                } else {
                    "![flow](./diagram.png)\n![root](./root.png)"
                }
                .into(),
            );
            node.assets_from = combine.then(|| "authors:source/replacement".parse().unwrap());
            node.task_record = Some(crate::plan::TaskRecord {
                id: "source/root".into(),
                source: Some(onetaskgraph_plugin_api::SourceName::new("authors").unwrap()),
                ..Default::default()
            });
            let created = std::collections::BTreeSet::from(["design".to_owned()]);
            write_shadow(&fixture.snapshot, &created, &fixture.ends).unwrap();
            let attempt = super::Attempt::open(
                &crate::taskgraph::Store::isolated(fixture.dir.to_path_buf()),
                &fixture.snapshot,
            )
            .unwrap_or_else(|e| panic!("{}", e.reason));
            super::write_shadow_assets(&attempt, &fixture.snapshot, &created)
                .unwrap_or_else(|e| panic!("{}", e.reason));
            let shadow = super::member_id(&fixture.snapshot, "design");
            let report = attempt
                .runtime
                .block_on(
                    attempt.engine.copy(&onetaskgraph_core::CopyRequest {
                        status_policy: onetaskgraph_core::StatusPolicy::Source,
                        target_task: None,
                        into: None,
                        items: onetaskgraph_core::CopyItems::new(vec![super::shadow_id(
                            &super::project_file(&fixture.snapshot.project),
                        )])
                        .unwrap(),
                        scope: onetaskgraph_core::CopyScope::Members(
                            onetaskgraph_core::CopyItems::new(vec![shadow.clone()]).unwrap(),
                        ),
                        destination: onetaskgraph_plugin_api::SourceName::new("plans").unwrap(),
                        match_by: None,
                        recreate: false,
                        create: false,
                        dry_run: false,
                        comments: false,
                        no_link: false,
                        expect: None,
                        statuses: vec![],
                        conditions: onetaskgraph_core::CopyConditions::default(),
                    }),
                )
                .unwrap();
            let end = report
                .items
                .iter()
                .find(|item| item.source == shadow)
                .and_then(|item| item.action.destination())
                .expect("the task was created");
            let assets = attempt
                .runtime
                .block_on(attempt.engine.task_assets(end))
                .unwrap();
            let assets: BTreeMap<_, _> = assets
                .into_iter()
                .map(|asset| (asset.name.to_string(), asset.bytes))
                .collect();
            let mut expected = BTreeMap::from([
                (
                    "diagram.png".to_owned(),
                    if combine {
                        b"replacement image bytes".to_vec()
                    } else {
                        b"root image bytes".to_vec()
                    },
                ),
                ("root.png".to_owned(), b"root only".to_vec()),
            ]);
            if combine {
                expected.insert("extra.png".to_owned(), b"author only".to_vec());
            }
            assert_eq!(assets, expected);
        }
    }

    /// This process's file-size limit lowered to `bytes` while it is held, and SIGXFSZ ignored,
    /// so a write past it stops there: the bytes up to the limit land and the rest are refused
    /// with `EFBIG`, leaving the file that write was writing incomplete for as long as anyone
    /// cares to read it.
    ///
    /// Process-wide, which is safe because nextest runs each test in a process of its own.
    #[cfg(unix)]
    struct FileSizeLimit(libc::rlimit);

    #[cfg(unix)]
    impl FileSizeLimit {
        fn of(bytes: usize) -> Self {
            let mut held = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `held` is a valid `rlimit` for `getrlimit` to fill, and ignoring SIGXFSZ
            // installs no handler: the refused write returns `EFBIG` instead of ending us.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut held), 0);
            }
            let limited = libc::rlimit {
                rlim_cur: libc::rlim_t::try_from(bytes).expect("a small limit"),
                rlim_max: held.rlim_max,
            };
            // SAFETY: `limited` is a valid `rlimit` below the hard limit this process holds.
            assert_eq!(
                unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limited) },
                0,
                "the file-size limit is lowered"
            );
            Self(held)
        }
    }

    #[cfg(unix)]
    impl Drop for FileSizeLimit {
        fn drop(&mut self) {
            // SAFETY: restores the limit `of` read, which never exceeds the hard limit.
            unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &self.0) };
        }
    }

    /// Where `write_shadow` publishes `node`'s shadow task document.
    fn shadow_task(fixture: &Fixture, node: &str) -> PathBuf {
        fixture
            .dir
            .join("tasks")
            .join(super::project_file(&fixture.snapshot.project))
            .join(format!("{}.md", super::task_file(node)))
    }

    /// A create the store began from a shadow and never saw answered is recorded on that
    /// shadow alone, so both rewrites of it — the creating copy's and the one before a targeted
    /// update — keep the record, and a shadow that holds none is written as it always was.
    #[test]
    fn a_shadow_rewrite_keeps_the_store_s_create_in_flight() {
        let fixture = Fixture::new("create-in-flight");
        let created = std::collections::BTreeSet::from(["design".to_owned()]);
        write_shadow(&fixture.snapshot, &created, &fixture.ends).expect("the shadow is written");
        let path = shadow_task(&fixture, "design");
        let (plain, _) = written(&path);
        assert!(
            plain["metadata"].get(MetadataKey::CREATING_KEY).is_none(),
            "a shadow no create began from records none: {plain:#}"
        );
        let intent = json!({"board": {
            "key": "5127a680-f375-53c3-9348-5aba538809b5", "at": "2026-10-31T17:09:38Z",
            "attempt": "d83d14dc-4bb4-4611-bf60-1667a5162a23",
            "lease_until": "2026-10-31T17:09:38Z",
        }});
        let (mut front, body) = written(&path);
        front["metadata"][MetadataKey::CREATING_KEY] = intent.clone();
        super::document(&path, &front, &body).expect("the store's intent is recorded");

        write_shadow(&fixture.snapshot, &created, &fixture.ends).expect("the shadow is rewritten");
        let (rewritten, _) = written(&path);
        assert_eq!(rewritten["metadata"][MetadataKey::CREATING_KEY], intent);
        let mut expected = plain.clone();
        expected["metadata"][MetadataKey::CREATING_KEY] = intent.clone();
        assert_eq!(rewritten, expected, "nothing else of the shadow changes");

        let baseline = super::Baseline {
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
            path: fixture.dir.join("landed.json"),
            landed: super::LandedBaseline::empty(&fixture.snapshot.project),
        };
        super::refresh_shadow(&fixture.snapshot, &baseline).expect("the shadow is refreshed");
        let (refreshed, _) = written(&path);
        assert_eq!(refreshed["metadata"][MetadataKey::CREATING_KEY], intent);
    }

    /// The link the store records on a shadow to the item its copy landed survives the rewrite
    /// before every attempt, so a later attempt that only updates some other lineage leaves the
    /// shadow of an item already on the board naming that item; the rewrite a creating copy
    /// reads is still written without it.
    #[test]
    fn the_rewrite_before_an_attempt_keeps_the_store_s_link_to_the_landed_item() {
        let fixture = Fixture::new("link-kept");
        let created = std::collections::BTreeSet::from(["design".to_owned()]);
        write_shadow(&fixture.snapshot, &created, &fixture.ends).expect("the shadow is written");
        let path = shadow_task(&fixture, "design");
        let link = json!({"board": "board:I_3"});
        let located = json!({"board": {
            "id": "board:I_3",
            "location": {"url": "https://github.com/owner/service/issues/3"},
        }});
        let (mut front, body) = written(&path);
        front["metadata"][MetadataKey::COPIES_KEY] = link.clone();
        front["metadata"][MetadataKey::COPY_LOCATIONS_KEY] = located.clone();
        super::document(&path, &front, &body).expect("the store's link is recorded");

        let baseline = super::Baseline {
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
            path: fixture.dir.join("landed.json"),
            landed: super::LandedBaseline::empty(&fixture.snapshot.project),
        };
        super::refresh_shadow(&fixture.snapshot, &baseline).expect("the shadow is refreshed");
        let (refreshed, _) = written(&path);
        assert_eq!(
            refreshed["metadata"][MetadataKey::COPIES_KEY],
            link,
            "{refreshed:#}"
        );
        assert_eq!(
            refreshed["metadata"][MetadataKey::COPY_LOCATIONS_KEY],
            located,
            "{refreshed:#}"
        );

        write_shadow(&fixture.snapshot, &created, &fixture.ends).expect("the shadow is rewritten");
        let (recreated, _) = written(&path);
        for key in [MetadataKey::COPIES_KEY, MetadataKey::COPY_LOCATIONS_KEY] {
            assert!(
                recreated["metadata"].get(key).is_none(),
                "a creating copy's shadow carries no {key}: {recreated:#}"
            );
        }
    }

    /// The image-carrying step's rewrite of a created task's shadow document — `local-md`'s
    /// `write_task_with_assets`, carrying no answers — stopped part-way at each byte of the
    /// document it writes: a reader reading the shadow at that moment, with the write frozen incomplete,
    /// reads the document `write_shadow` published, whole, because the store writes the
    /// replacement beside it and renames it into place. The step says it failed, and once the
    /// limit is lifted the next step lands.
    #[cfg(unix)]
    #[test]
    fn a_shadow_rewrite_stopped_part_way_leaves_the_shadow_whole_and_the_next_step_lands() {
        let fixture = Fixture::new("rewrite-stopped");
        let created = std::collections::BTreeSet::from(["design".to_owned()]);
        let store = crate::taskgraph::Store::isolated(fixture.dir.to_path_buf());
        let attempt = super::Attempt::open(&store, &fixture.snapshot)
            .unwrap_or_else(|failed| panic!("{}", failed.reason));
        let path = shadow_task(&fixture, "design");
        write_shadow(&fixture.snapshot, &created, &fixture.ends).expect("the shadow is written");
        let whole = std::fs::read_to_string(&path).expect("the published document reads");
        super::write_shadow_assets(&attempt, &fixture.snapshot, &created)
            .unwrap_or_else(|failed| panic!("{}", failed.reason));
        let rewritten = std::fs::read_to_string(&path).expect("the rewritten document reads");
        for limit in 0..rewritten.len() {
            write_shadow(&fixture.snapshot, &created, &fixture.ends)
                .expect("the shadow is written");
            let stopped = {
                let _limit = FileSizeLimit::of(limit);
                super::write_shadow_assets(&attempt, &fixture.snapshot, &created)
            };
            let read = std::fs::read_to_string(&path).expect("the shadow document reads");
            assert_eq!(
                read, whole,
                "a write stopped at byte {limit} left the shadow document incomplete"
            );
            let failed = stopped.expect_err("a write stopped part-way fails the step");
            assert!(
                failed.reason.contains("File too large"),
                "the step names the stopped write: {}",
                failed.reason
            );
        }
        super::write_shadow_assets(&attempt, &fixture.snapshot, &created)
            .unwrap_or_else(|failed| panic!("{}", failed.reason));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), rewritten);
        let (front, content) = written(&path);
        assert_eq!(front["metadata"]["onepipeline.id"], "design");
        let published = whole.split_once("\n---\n").expect("a whole document").1;
        assert_eq!(content.trim_end(), published.trim_end());
    }

    /// The same engine reads the stable local shadow again after each command ends.
    #[test]
    fn a_retained_engine_reads_each_shadow_snapshot_fresh() {
        let mut fixture = Fixture::new("fresh-shadow");
        fixture.project();
        let store = crate::taskgraph::Store::at(fixture.dir.to_path_buf());
        let attempt = super::Attempt::open(&store, &fixture.snapshot)
            .unwrap_or_else(|failed| panic!("{}", failed.reason));
        let id = super::member_id(&fixture.snapshot, "design");
        let read = || {
            let answer = attempt
                .runtime
                .block_on(attempt.engine.task(&id))
                .expect("the shadow source answers");
            super::shown(super::TASK_SHOW, &id, answer)
                .unwrap_or_else(|failed| panic!("{}", failed.reason))
                .item
        };
        assert_eq!(read().status.category, StatusCategory::Done);
        attempt
            .runtime
            .block_on(attempt.engine.end_command())
            .expect("the command ends");
        fixture
            .snapshot
            .statuses
            .insert("design".to_owned(), NodeStatus::Cancelled);
        fixture
            .snapshot
            .nodes
            .get_mut("design")
            .expect("design exists")
            .title = Some("Changed now".to_owned());
        fixture.project();
        let current = read();
        assert_eq!(current.status.category, StatusCategory::Cancelled);
        assert_eq!(current.title, "Changed now");
    }

    /// A store built while its destination source's root is gone holds that source
    /// unavailable for as long as it lives, so the worker discards it after the attempt, and
    /// the attempt after the root returns builds the source again on a store it then keeps.
    ///
    /// Here the unavailable source is the destination itself; the journey of the same name
    /// in `linear_writeback` drives the worker through a run whose second source is the one.
    #[test]
    fn a_store_holding_a_source_it_could_not_build_is_rebuilt_once_the_source_returns() {
        let fixture = Fixture::new("unbuilt-source");
        let root = fixture.dir.join("board");
        std::fs::write(
            fixture.dir.join("onetaskgraph.yaml"),
            format!(
                "sources:\n  plans:\n    plugin: local-md\n    config:\n      root: {root:?}\n"
            ),
        )
        .expect("the run's store configuration is written");
        // Isolated from the host's user layer: a source it declares that cannot be built here
        // is a source this store holds unavailable, which is the one thing this test counts.
        let store = crate::taskgraph::Store::isolated(fixture.dir.to_path_buf());
        let mut baseline = super::Baseline::load(
            &fixture.dir,
            &fixture.snapshot.project,
            &home(&fixture.snapshot),
            Vec::new,
        );
        let mut retained = None;
        let mut attempt = |retained: &mut Option<super::Attempt>| {
            super::project(
                &store,
                retained,
                DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS,
                &fixture.snapshot,
                &mut baseline,
                super::Scope::Driven,
            )
            .result
            .err()
            .map(|failed| failed.reason)
        };

        let gone = attempt(&mut retained).expect("a store with no root to write to refused");
        assert!(
            gone.contains("source plans") && gone.contains("cannot canonicalize root"),
            "the store was not built while the root was gone: {gone}"
        );
        assert!(
            retained.is_none(),
            "a store holding a source it could not build was kept for the next attempt"
        );

        std::fs::create_dir_all(&root).expect("the root returns");
        let returned = attempt(&mut retained);
        assert!(
            !returned
                .as_deref()
                .is_some_and(|reason| reason.contains("cannot canonicalize root")),
            "the source was not built again once its root returned: {returned:?}"
        );
        assert!(
            retained.is_some(),
            "a store whose sources all built was discarded: {returned:?}"
        );
    }

    /// Why a fixture standing in for a store could not fail, or `None` when it
    /// can.
    ///
    /// Two rules, enforced where the fixture is built rather than trusted to be
    /// remembered per test, because each of them is a defect that shipped
    /// through a worker, a judge, an observer and a manager. Under a store whose
    /// project's native id *is* its title, writing the identifier as the title
    /// was byte-identical to preserving it; under a fixture holding one of
    /// everything the code filters on, an ignored filter and an honoured one
    /// produced the same bytes.
    fn undiscriminating(
        fixture: &str,
        destination: &Project,
        snapshot: &Snapshot,
        ends: &BTreeMap<String, GlobalId>,
    ) -> Option<String> {
        let missing = if snapshot.project.native() == destination.title {
            "its destination project's identifier is its own title, so writing the \
             identifier and preserving the title are the same bytes"
        } else if snapshot.nodes.len() < 2 {
            "it holds one node, so a projection that wrote the wrong one is \
             indistinguishable from one that wrote the right one"
        } else if !snapshot.nodes.keys().any(|id| ends.contains_key(id))
            || !snapshot.nodes.keys().any(|id| !ends.contains_key(id))
        {
            "every node has a destination task or none does, so a projection that \
             ignored what the destination already holds cannot be told from one that \
             read it"
        } else {
            return None;
        };
        Some(format!("fixture '{fixture}': {missing}"))
    }

    /// The rule the fixtures are built to, held against fixtures that break it.
    ///
    /// A check that passed a one-project, id-equals-title fixture would be the
    /// thing it exists to prevent, so each degenerate shape is stated here and
    /// the check has to name it.
    #[test]
    fn a_fixture_that_could_not_tell_a_right_answer_from_a_wrong_one_is_refused() {
        let sound = Fixture::new("discrimination");
        assert_eq!(
            undiscriminating(sound.name, &sound.destination, &sound.snapshot, &sound.ends),
            None,
            "the fixture every test here is built from does not meet its own rule"
        );

        let named = |missing: Option<String>, property: &str| {
            let said = missing.unwrap_or_else(|| {
                panic!("a fixture whose {property} could prove nothing was accepted")
            });
            assert!(
                said.contains("fixture 'degenerate'"),
                "the refusal does not name the fixture: {said}"
            );
            assert!(
                said.contains(property),
                "the refusal does not name the missing property: {said}"
            );
        };

        // A project whose title is the store's own identifier for it.
        named(
            undiscriminating(
                "degenerate",
                &destination("board", &[]),
                &sound.snapshot,
                &sound.ends,
            ),
            "identifier is its own title",
        );
        // One node, so an ignored project or node filter is invisible.
        let one = Fixture::new("one-node").snapshot_with(|snapshot| {
            snapshot.nodes.retain(|id, _| id == "build");
        });
        named(
            undiscriminating("degenerate", &sound.destination, &one, &sound.ends),
            "holds one node",
        );
        // Every node already known to the destination, so a projection that never
        // read it looks the same.
        named(
            undiscriminating(
                "degenerate",
                &sound.destination,
                &sound.snapshot,
                &BTreeMap::new(),
            ),
            "every node has a destination task or none does",
        );
    }

    /// The destination project a projection is written against.
    ///
    /// Built as the store's own `Project` value, which is what the projection reads.
    fn destination(title: &str, labels: &[&str]) -> Project {
        serde_json::from_value(json!({
            "id": "board",
            "title": title,
            "content": "A person's own description.",
            "status": {"category": "backlog", "name": "backlog"},
            "labels": labels
                .iter()
                .map(|name| json!({"id": name, "name": name, "color": null}))
                .collect::<Vec<_>>(),
            "url": null,
            "created_at": null,
            "updated_at": null,
            "metadata": {"authored.note": "keep this value", "authored.owner": "a person"},
            "repositories": [],
        }))
        .expect("the store's own project")
    }

    /// The rule's first consequence: everything a plan declares is replaced,
    /// which is what the projection is for.
    #[test]
    fn a_projection_replaces_every_field_the_plan_declares() {
        let mut fixture = Fixture::new("declared");
        fixture
            .snapshot
            .statuses
            .insert("build".to_owned(), NodeStatus::Running);
        fixture.project();

        let (front, body) = fixture.task_document("build");
        assert_eq!(front["title"], "feat: build it");
        assert_eq!(body, "## What\nbuild it.");
        assert_eq!(front["status"], "in progress");
        assert_eq!(
            front["depends_on"],
            json!([format!(
                "{}/{}",
                super::project_file(&fixture.snapshot.project),
                super::task_file("design")
            )]),
            "the projection lost the plan's dependency edge, or named its far end \
             the way no store resolves to a task of this project"
        );
        assert_eq!(front["metadata"]["onepipeline.id"], "build");
        assert_eq!(front["metadata"]["onepipeline.persona"], "engineer");
        // And the node the destination has no task for is written too, under its
        // own title rather than the other node's.
        let (design, _) = fixture.task_document("design");
        assert_eq!(design["title"], "feat: design it");
        assert_eq!(design["metadata"]["onepipeline.id"], "design");
    }

    /// Each live-edit field a node carries is written onto its task under the key
    /// `plan writeback-keys` names for it, and those keys are the projection-only
    /// constants and the live-edit fields exactly, each once.
    #[test]
    fn every_live_edit_field_is_written_under_the_key_writeback_keys_names() {
        let mut fixture = Fixture::new("live-edited");
        let node = fixture
            .snapshot
            .nodes
            .get_mut("build")
            .expect("the fixture holds it");
        node.amendment = Some("Keep the comment lines.".to_owned());
        node.context = Some("The reviewer asked for it.".to_owned());
        node.parked = true;
        node.branch = Some("me/build".to_owned());
        node.resume =
            Some(serde_json::from_value(json!({"branch": "me/build"})).expect("a resume"));
        fixture.project();
        let (front, _) = fixture.task_document("build");
        let keys = super::writeback_keys();
        for field in super::LIVE_EDIT_FIELDS {
            let key = super::node_field_key(field);
            assert!(
                front["metadata"].get(&key).is_some(),
                "{key} was not written: {front}"
            );
            assert!(keys.task.contains(&key), "{key} is not a write-back key");
        }
        let expected: std::collections::BTreeSet<String> = crate::taskgraph::PROJECTION_ONLY
            .iter()
            .map(|key| (*key).to_owned())
            .chain(super::LIVE_EDIT_FIELDS.map(|field| format!("onepipeline.{field}")))
            .collect();
        assert_eq!(keys.task, expected);
        assert_eq!(
            keys.task.len(),
            crate::taskgraph::PROJECTION_ONLY.len() + super::LIVE_EDIT_FIELDS.len(),
            "a key is named twice"
        );
        assert_eq!(
            keys.project,
            crate::taskgraph::PROJECT_PROJECTION_ONLY
                .iter()
                .map(|key| (*key).to_owned())
                .collect()
        );
    }

    /// Every field of a plan node is a live-edit field or one of the rest, each once. The
    /// destructuring names every field and fails to compile on one it does not, so a field
    /// added to the node is classified here before `plan writeback-keys` can omit it.
    #[test]
    fn every_node_field_is_classified_as_live_edit_or_not() {
        macro_rules! every_field {
            ($($field:ident),* $(,)?) => {{
                let crate::plan::Node { $($field: _),* } = crate::plan::Node::default();
                [$(stringify!($field)),*]
            }};
        }
        let every: std::collections::BTreeSet<&str> = every_field!(
            human_item,
            id,
            kind,
            command,
            timeout_seconds,
            guard,
            guard_timeout_seconds,
            task,
            persona,
            deps,
            max_turns,
            sets,
            skills,
            expects_no_diff,
            context,
            amendment,
            parked,
            executor,
            agent_graph,
            repo,
            repo_type,
            workflow,
            merge_policy,
            base_branch,
            branch,
            title,
            body,
            draft,
            publish,
            execution_checkout,
            pool,
            overflow,
            steps,
            resume,
            adoption,
            consumes,
            delivers,
            task_record,
            assets_from,
            classification,
        )
        .into_iter()
        .collect();
        // A plan authors these, or `task_document` writes them under no reserved key.
        let rest = [
            "human_item",
            "id",
            "kind",
            "command",
            "timeout_seconds",
            "guard",
            "guard_timeout_seconds",
            "task",
            "persona",
            "deps",
            "max_turns",
            "sets",
            "skills",
            "expects_no_diff",
            "executor",
            "agent_graph",
            "repo",
            "repo_type",
            "workflow",
            "merge_policy",
            "base_branch",
            "title",
            "body",
            "draft",
            "publish",
            "execution_checkout",
            "pool",
            "overflow",
            "steps",
            "adoption",
            "consumes",
            "delivers",
            "task_record",
            "assets_from",
            "classification",
        ];
        let mut classified: Vec<&str> = super::LIVE_EDIT_FIELDS.into_iter().chain(rest).collect();
        classified.sort_unstable();
        assert_eq!(
            classified,
            every.into_iter().collect::<Vec<_>>(),
            "a node field is unclassified, or classified twice"
        );
    }

    /// A write-back pass publishes each shadow document by its rename alone: the
    /// journal rebuilds the shadow store, and a sync per document is what pushed the
    /// loopcost scale journey past its bound.
    #[test]
    fn a_shadow_projection_asks_the_disk_for_renames_and_no_syncs() {
        use crate::ledger::disk::{watching, Step};

        let fixture = Fixture::new("unsynced");
        let watch = watching(None);
        fixture.project();
        let asked = watch.asked();
        drop(watch);

        // The project document and one task document per node.
        let documents = 1 + fixture.snapshot.nodes.len();
        assert_eq!(
            asked,
            vec![Step::Publish; documents],
            "the shadow projection synced a document it only has to publish"
        );
        assert_eq!(fixture.task_document("build").0["title"], "feat: build it");
    }

    /// A node carrying no title is written under its **id**, and a blank one is
    /// the same absence spelled differently.
    #[test]
    fn a_node_with_no_title_is_projected_under_its_id() {
        let mut fixture = Fixture::new("untitled");
        for (id, title) in [("build", Value::Null), ("design", json!("   "))] {
            let node = fixture
                .snapshot
                .nodes
                .get_mut(id)
                .expect("the fixture holds it");
            node.title = title.as_str().map(str::to_owned);
        }
        fixture.project();

        for id in ["build", "design"] {
            let (front, _) = fixture.task_document(id);
            assert_eq!(
                front["title"],
                json!(id),
                "an untitled node reached the board with no label a destination would take"
            );
            assert_eq!(
                front["metadata"]["onepipeline.id"],
                json!(id),
                "the derived title moved which node this item is"
            );
        }
    }

    /// The project shadow carries only the identity MembersOnly resolves.
    #[test]
    fn a_creation_shadow_names_the_project_without_restatements() {
        let fixture = Fixture::new("project-origin");
        fixture.project();
        let (front, body) = fixture.project_document();
        assert_eq!(
            front,
            json!({
                "title": fixture.snapshot.project.native(),
                "metadata": {"onetaskgraph.origin": fixture.snapshot.project.as_str()}
            })
        );
        assert!(body.is_empty());
    }

    /// A created item invents no labels and claims no destination item of its own, and an edge
    /// onto a lineage whose item already exists names that item — so the copy creating it needs
    /// no document of the far end — while one onto a lineage created beside it names that
    /// lineage's shadow task. Only what is created is written: a document of any other lineage
    /// is taken out.
    #[test]
    fn a_created_item_invents_no_labels_and_names_an_existing_far_end_by_its_item() {
        let mut fixture = Fixture::new("created");
        retried(&mut fixture, false);
        fixture.create(&["design".to_owned(), "ship".to_owned()].into());

        let (design, _) = fixture.task_document("design");
        assert_eq!(
            design["labels"],
            json!([]),
            "the projection invented labels for a task the destination does not hold"
        );
        assert_eq!(
            design["metadata"].get("onetaskgraph.origin"),
            None,
            "the projection claimed a destination task for a node the destination has none for"
        );
        let (ship, _) = fixture.task_document("ship");
        assert_eq!(
            ship["depends_on"],
            json!(["plans:board/002-build"]),
            "an edge onto a lineage whose item exists does not name that item"
        );
        let mut both = fixture.snapshot.clone();
        both.nodes.get_mut("ship").expect("a node").deps = vec!["design".to_owned()];
        let (front, _) = super::task_document(&both, &both.lineages(), "ship", &fixture.ends)
            .expect("the shadow task renders");
        assert_eq!(
            front["depends_on"],
            json!([format!(
                "{}/{}",
                super::project_file(&both.project),
                super::task_file("design")
            )]),
            "an edge onto a lineage created beside it does not name its shadow task"
        );
        let folder = fixture
            .dir
            .join("tasks")
            .join(super::project_file(&fixture.snapshot.project));
        assert!(
            !folder
                .join(format!("{}.md", super::task_file("build")))
                .exists(),
            "a lineage the copy does not create was written into its shadow"
        );
    }

    /// A settled node's item says which settlement closed it, and what the
    /// change that closed it was.
    ///
    /// The two halves are one fact: a status alone cannot say whether the work
    /// reached anybody, and a reader closing work on the word `done` would close
    /// it on a change request nobody has merged.
    #[test]
    fn a_settled_node_carries_the_change_that_closed_it_and_a_node_without_one_carries_none() {
        let mut fixture = Fixture::new("landing");
        fixture
            .snapshot
            .landings
            .insert("build".to_owned(), Landing::Landed);
        fixture
            .snapshot
            .landing_commits
            .insert("build".to_owned(), "d3adb33f".to_owned());
        fixture.snapshot.change_urls.insert(
            "build".to_owned(),
            "https://example.invalid/pull/7".to_owned(),
        );
        fixture.project();

        let (build, _) = fixture.task_document("build");
        assert_eq!(build["status"], "done", "a node that landed is not closed");
        assert_eq!(build["metadata"]["onepipeline.landing"], "landed");
        assert_eq!(build["metadata"]["onepipeline.landing_commit"], "d3adb33f");
        assert_eq!(
            build["metadata"]["onepipeline.change_url"],
            "https://example.invalid/pull/7"
        );
        // A landing the run observed names no tier beside it: the key is for a
        // landing resting on something else, and its absence is the observation.
        assert_eq!(build["metadata"].get(LANDING_EVIDENCE_KEY), None);

        // A node with no change of its own claims none, rather than claiming one
        // with an empty value a reader would have to interpret.
        let (design, _) = fixture.task_document("design");
        for absent in [
            "onepipeline.landing",
            "onepipeline.landing_commit",
            "onepipeline.change_url",
            LANDING_EVIDENCE_KEY,
        ] {
            assert_eq!(
                design["metadata"].get(absent),
                None,
                "a node with no change of its own was recorded as having {absent}"
            );
        }
    }

    /// Each settlement reaches the destination document under its own word, and
    /// the settlement itself is beside it.
    #[test]
    fn each_settlement_reaches_the_document_under_its_own_word() {
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for (settlement, status, outcome) in [
            ("done", NodeStatus::Done, None),
            ("failed", NodeStatus::Failed, None),
            (
                "provider-failed",
                NodeStatus::Failed,
                Some(crate::engine::PROVIDER_FAILED),
            ),
            ("cancelled", NodeStatus::Cancelled, None),
            ("parked", NodeStatus::Parked, None),
        ] {
            let mut fixture = Fixture::new("settlement-words");
            fixture.snapshot.statuses.insert("build".to_owned(), status);
            if let Some(outcome) = outcome {
                fixture
                    .snapshot
                    .outcomes
                    .insert("build".to_owned(), outcome.to_owned());
            }
            fixture.snapshot.settlements.insert(
                "build".to_owned(),
                json!({"status": status.as_str(), "outcome": outcome}),
            );
            fixture.project();

            let (build, _) = fixture.task_document("build");
            let word = build["status"]
                .as_str()
                .expect("a projected status is a string")
                .to_owned();
            assert_eq!(
                build["metadata"][crate::taskgraph::SETTLEMENT_KEY]["status"],
                json!(status.as_str()),
                "the settlement did not reach the item beside its word"
            );
            if let Some(shared) = seen.insert(word.clone(), settlement) {
                panic!("'{settlement}' and '{shared}' both reached the board as `{word}`");
            }
        }
        assert_eq!(seen.len(), 5, "two settlements shared a word: {seen:?}");
    }

    /// A draft-complete node reaches the board as `in progress`, and why it is
    /// still open is beside the word.
    ///
    /// It is the one node projected under a word that is not its settlement's,
    /// because it has not settled: its work is finished and the change it
    /// published cannot land until the release it awaits happens, so the run is
    /// still on it. `done` would tell a reader the change landed and `cancelled`
    /// would tell them nobody is coming back to it, so both halves are held —
    /// the word it takes, and the two it must not share with the settlements
    /// that do mean those things.
    #[test]
    fn a_draft_complete_node_reaches_the_board_as_in_progress_and_says_why() {
        let mut fixture = Fixture::new("draft-complete");
        fixture
            .snapshot
            .statuses
            .insert("build".to_owned(), NodeStatus::CompleteDraft);
        fixture
            .snapshot
            .outcomes
            .insert("build".to_owned(), crate::vcs::DRAFTED.to_owned());
        fixture
            .snapshot
            .landings
            .insert("build".to_owned(), Landing::Unlanded);
        fixture.snapshot.change_urls.insert(
            "build".to_owned(),
            "https://example.invalid/pull/9".to_owned(),
        );
        fixture.snapshot.settlements.insert(
            "build".to_owned(),
            json!({
                "status": NodeStatus::CompleteDraft.as_str(),
                "outcome": crate::vcs::DRAFTED,
                "detail": "awaiting the crate release of github.com/owner/engine",
            }),
        );
        fixture.project();

        let (build, _) = fixture.task_document("build");
        assert_eq!(
            build["status"], "in progress",
            "a node whose change cannot land yet did not reach the board as work still in hand"
        );
        // The two words it must not take, read off the projection that writes
        // them rather than restated beside it: a draft is neither closed nor
        // abandoned.
        for settled in [NodeStatus::Done, NodeStatus::Cancelled] {
            assert_ne!(
                build["status"].as_str(),
                Some(word(projected(settled, None, None, Claim::Held, COLUMN)).as_str()),
                "a draft-complete node took the board word `{}` settles under",
                settled.as_str()
            );
        }

        // Why it is still open, beside the word that cannot say it. The
        // settlement's own reason is on the reserved key, and the draft a person
        // opens to read it is beside that.
        assert_eq!(
            build["metadata"][crate::taskgraph::SETTLEMENT_KEY]["detail"],
            json!("awaiting the crate release of github.com/owner/engine"),
            "the draft reached the board with nothing on it saying why it is still open"
        );
        assert_eq!(
            build["metadata"]["onepipeline.change_url"],
            "https://example.invalid/pull/9"
        );
        assert_eq!(build["metadata"]["onepipeline.landing"], "unlanded");

        // A node held unlanded on its origin — its publication opens no change
        // request to be a draft — is the same work still in hand, under the same
        // word, and neither of the two a settlement takes.
        let held = word(projected(
            NodeStatus::CompleteHeld,
            Some(crate::vcs::HELD_FOR_RELEASE),
            Some(Landing::Unlanded),
            Claim::Held,
            COLUMN,
        ));
        assert_eq!(held, "in progress");
        for settled in [NodeStatus::Done, NodeStatus::Cancelled] {
            assert_ne!(
                held,
                word(projected(settled, None, None, Claim::Held, COLUMN))
            );
        }
    }

    use super::{
        decide, member_id, Baseline, LandedBaseline, ProjectionActions, Rendering, Scope,
        WholeBecause,
    };
    use onetaskgraph_plugin_api::{MetadataKey, TaskRef, TaskUpdate};

    fn home(
        snapshot: &Snapshot,
    ) -> std::collections::BTreeSet<onetaskgraph_plugin_api::SourceName> {
        std::collections::BTreeSet::from([snapshot.project.global().source])
    }

    /// A baseline saying every lineage of `snapshot` landed as it renders, each on an item of
    /// its own.
    fn landed_as(snapshot: &Snapshot) -> Baseline {
        let lineages = snapshot.lineages();
        let mut landed = LandedBaseline::empty(&snapshot.project);
        for root in lineages.roots() {
            let rendering = Rendering::of(snapshot, &lineages, root).expect("a lineage renders");
            let destination: GlobalId = format!("plans:board/{root}").parse().expect("an id");
            landed
                .items
                .insert(root.clone(), rendering.item.landed_at(&destination));
        }
        Baseline {
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
            path: snapshot.dir.join(crate::cli::WRITEBACK_LANDED_FILE),
            landed,
        }
    }

    /// What a driver carries of `now` against a baseline that says `last` landed, refusing a
    /// lineage it would read.
    fn carried(last: &Snapshot, now: &Snapshot) -> Vec<String> {
        let renderings = renderings(now);
        let decided = decide(
            now,
            &now.lineages(),
            &renderings,
            &landed_as(last),
            Scope::Driven,
        );
        assert!(decided.unread.is_empty(), "{:?}", decided.unread);
        decided.carried.into_iter().collect()
    }

    fn renderings(snapshot: &Snapshot) -> BTreeMap<String, Rendering> {
        let lineages = snapshot.lineages();
        lineages
            .roots()
            .map(|root| {
                (
                    root.clone(),
                    Rendering::of(snapshot, &lineages, root).expect("a lineage renders"),
                )
            })
            .collect()
    }

    /// A projection carries exactly the lineages whose projection differs from what the
    /// baseline says landed: a node whose word on the board moved, a node the baseline does not
    /// hold, and nothing for a change that renders no differently or that only the project item
    /// carries.
    #[test]
    fn a_projection_carries_exactly_the_lineages_that_differ_from_the_baseline() {
        let fixture = Fixture::new("carry");
        let last = fixture.snapshot.clone();

        assert_eq!(
            carried(&last, &last),
            Vec::<String>::new(),
            "a snapshot the baseline already holds carried a node"
        );

        let mut one = last.clone();
        one.statuses.insert("build".to_owned(), NodeStatus::Running);
        assert_eq!(carried(&last, &one), ["build"]);

        let mut both = one.clone();
        both.settlements
            .insert("design".to_owned(), json!({"status": "done"}));
        assert_eq!(carried(&last, &both), ["build", "design"]);

        // Pending and ready are both `queued` on the board, so moving between them is no change
        // to what a copy would write.
        let mut pending = last.clone();
        pending
            .statuses
            .insert("design".to_owned(), NodeStatus::Pending);
        let mut ready = last.clone();
        ready
            .statuses
            .insert("design".to_owned(), NodeStatus::Ready);
        assert_eq!(carried(&pending, &ready), Vec::<String>::new());

        let mut added = last.clone();
        let mut verify = added.nodes["design"].clone();
        verify.id = "verify".to_owned();
        verify.task_record = None;
        added.nodes.insert("verify".to_owned(), verify);
        assert_eq!(carried(&last, &added), ["verify"]);

        let mut project_level = last.clone();
        project_level
            .project_metadata
            .insert("onepipeline.goal".to_owned(), json!("a goal restated"));
        assert_eq!(
            carried(&last, &project_level),
            Vec::<String>::new(),
            "a change only the project item carries named a task"
        );

        // A repository is the one field a copy writes that the baseline does not keep, and the
        // edits that change one move the lineage's word too — a requeue of a parked node — so
        // the lineage is carried on a field the baseline keeps.
        let mut parked = last.clone();
        parked
            .statuses
            .insert("build".to_owned(), NodeStatus::Parked);
        let mut requeued = parked.clone();
        requeued
            .statuses
            .insert("build".to_owned(), NodeStatus::Ready);
        requeued.nodes.get_mut("build").expect("a node").repo =
            Some("github.com/owner/elsewhere".to_owned());
        assert_eq!(
            carried(&parked, &requeued),
            ["build"],
            "a requeue that moved the repository was not carried"
        );
    }

    /// No attempt is whole. A driver's first decision against the baseline the launch seeded
    /// carries the lineages whose projection differs from it — every one, for a fresh launch,
    /// since the seed records no word — and a lineage the baseline does not hold is read by the
    /// id the run knows for it rather than carried blind. A stop's release carries only the
    /// unstarted lineages the baseline says are `queued`, and reads rather than creates one it
    /// does not hold.
    #[test]
    fn no_attempt_is_whole_and_a_lineage_the_baseline_does_not_hold_is_read_by_its_id() {
        let fixture = Fixture::new("baseline-decide");
        let snapshot = fixture.snapshot.clone();
        let lineages = snapshot.lineages();
        let now = renderings(&snapshot);

        // Seeded: every item's word unknown, so the claim carries every lineage.
        let mut seeded = landed_as(&snapshot);
        for item in seeded.landed.items.values_mut() {
            item.status = None;
        }
        let decided = decide(&snapshot, &lineages, &now, &seeded, Scope::Driven);
        assert_eq!(
            decided.carried.iter().cloned().collect::<Vec<_>>(),
            lineages.roots().cloned().collect::<Vec<_>>()
        );

        // A baseline holding nothing reads each lineage the run knows an id for, by that id.
        let mut known = snapshot.clone();
        known.nodes.get_mut("build").expect("a node").task_record = Some(crate::plan::TaskRecord {
            id: "board/002-build".to_owned(),
            key: None,
            title: "Build".to_owned(),
            source: None,
            repositories: Vec::new(),
            priority: None,
        });
        let empty = Baseline {
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
            path: known.dir.join(crate::cli::WRITEBACK_LANDED_FILE),
            landed: LandedBaseline::empty(&known.project),
        };
        let decided = decide(
            &known,
            &known.lineages(),
            &renderings(&known),
            &empty,
            Scope::Driven,
        );
        assert_eq!(
            decided
                .unread
                .get("build")
                .map(ToString::to_string)
                .as_deref(),
            Some("plans:board/002-build")
        );
        assert!(!decided.carried.contains("build"));

        // The release: only a lineage whose word is `todo` now and `queued` in the baseline.
        let mut released = snapshot.clone();
        released.claim = Claim::Released;
        for status in released.statuses.values_mut() {
            *status = NodeStatus::Ready;
        }
        released
            .statuses
            .insert("build".to_owned(), NodeStatus::Running);
        let mut claimed = landed_as(&snapshot);
        for (root, item) in &mut claimed.landed.items {
            item.status = Some(if root == "design" {
                ProjectedStatus::Queued
            } else {
                ProjectedStatus::Todo
            });
        }
        let decided = decide(
            &released,
            &released.lineages(),
            &renderings(&released),
            &claimed,
            Scope::Release,
        );
        assert_eq!(
            decided.carried.into_iter().collect::<Vec<_>>(),
            ["design"],
            "the release carried other than the unstarted lineage the baseline says is queued"
        );
        assert!(decided.unread.is_empty());
    }

    /// Entry 93's example is the landed baseline's shape exactly: it deserializes through the
    /// type that writes the file, is a file this build reads for its project, and serializes
    /// back as itself — so the entry and the type cannot part. Every refusal the entry names is
    /// one the read makes, and the file's name and version are the constants the worker uses.
    #[test]
    fn entry_93s_example_is_the_landed_baseline_the_worker_writes_and_reads() {
        let block = divergence_block("93.");
        let landed = &block["landed"];
        assert_eq!(
            landed["file"].as_str(),
            Some(format!("<run dir>/{}", crate::cli::WRITEBACK_LANDED_FILE).as_str())
        );
        assert_eq!(
            landed["schema_version"].as_u64(),
            Some(u64::from(crate::cli::WRITEBACK_LANDED_SCHEMA_VERSION))
        );
        assert_eq!(landed["feeds_scheduling"], json!(false));
        let example = &landed["example"];
        let read: LandedBaseline = serde_json::from_value(example.clone())
            .unwrap_or_else(|error| panic!("entry 93's example is not a baseline: {error}"));
        assert_eq!(
            serde_json::to_value(&read).expect("a baseline serializes"),
            *example,
            "entry 93's example does not write back as itself"
        );
        let project: crate::taskgraph::QualifiedId = example["project"]
            .as_str()
            .expect("a project")
            .parse()
            .expect("a qualified project");
        let sources = std::collections::BTreeSet::from([project.global().source]);
        read.checked(&project, &sources)
            .unwrap_or_else(|why| panic!("entry 93's example is refused: {why}"));
        assert!(
            read.items.values().any(|item| item.status.is_none())
                && read.items.values().any(|item| item.status.is_some()),
            "the example shows no seeded item beside a landed one"
        );

        let other: crate::taskgraph::QualifiedId = "plans:another".parse().expect("a project");
        assert!(
            read.checked(&other, &sources).is_err(),
            "another run's file was read"
        );
        for (refused, patch) in [
            ("another version", json!({"schema_version": 2})),
            (
                "a foreign project key",
                json!({"project_metadata": {"team": "x"}}),
            ),
            ("a key the entry does not name", json!({"labels": []})),
        ] {
            let mut file = example.clone();
            for (key, value) in patch.as_object().expect("a patch") {
                file[key] = value.clone();
            }
            let accepted = serde_json::from_value::<LandedBaseline>(file.clone())
                .map_err(|error| error.to_string())
                .and_then(|landed| landed.checked(&project, &sources));
            assert!(accepted.is_err(), "{refused} was read: {file}");
        }
        for (refused, key, value) in [
            (
                "a foreign item key",
                "metadata",
                json!({"authored.note": "x"}),
            ),
            (
                "a destination that is not a qualified id",
                "destination",
                json!("bare"),
            ),
            (
                "a destination in another source",
                "destination",
                json!("elsewhere:writeback-quota-plan/002-build"),
            ),
            ("a digest that is not one", "content_sha256", json!("ABC")),
            ("a word the engine never writes", "status", json!("blocked")),
            (
                "a ticket that is not a qualified id",
                "delivers",
                json!(["bare"]),
            ),
            ("an edge naming no node", "depends_on", json!([""])),
            ("labels", "labels", json!([])),
        ] {
            let mut file = example.clone();
            file["items"]["build"][key] = value;
            let accepted = serde_json::from_value::<LandedBaseline>(file.clone())
                .map_err(|error| error.to_string())
                .and_then(|landed| landed.checked(&project, &sources));
            assert!(accepted.is_err(), "{refused} was read: {file}");
        }
        // An item in a source one of the run's members is in is one of this run's.
        let mut file = example.clone();
        file["items"]["build"]["destination"] = json!("elsewhere:writeback-quota-plan/002-build");
        let mut spanning = sources.clone();
        spanning.insert(onetaskgraph_plugin_api::SourceName::new("elsewhere").expect("a name"));
        serde_json::from_value::<LandedBaseline>(file)
            .expect("a baseline")
            .checked(&project, &spanning)
            .unwrap_or_else(|why| panic!("a member's item was refused: {why}"));
    }

    /// A lineage the baseline does not hold on a board an older build wrote — one item per
    /// attempt — is read at the furthest-along attempt the previous driver's shadow documents
    /// recorded an item for, and at the root's own task only where they record none.
    #[test]
    fn a_lineage_the_baseline_does_not_hold_is_read_at_its_furthest_along_recorded_item() {
        let mut fixture = Fixture::new("baseline-known-id");
        retried(&mut fixture, true);
        let snapshot = fixture.snapshot.clone();
        let lineages = snapshot.lineages();
        let chain = lineages.chain("build").expect("the lineage").to_vec();
        assert!(chain.len() >= 3, "{chain:?}");
        snapshot_task_record(&mut fixture.snapshot, "build", "board/000-root");
        let snapshot = fixture.snapshot.clone();
        let folder = snapshot
            .dir
            .join("tasks")
            .join(super::project_file(&snapshot.project));
        std::fs::create_dir_all(&folder).expect("the shadow folder");
        assert_eq!(
            super::known_id(&snapshot, &lineages, "build").map(|id| id.to_string()),
            Some("plans:board/000-root".to_owned()),
            "with no shadow document the root's own task is not the one read"
        );
        let write = |node: &str, origin: &str| {
            super::document(
                &folder.join(format!("{}.md", super::task_file(node))),
                &json!({"title": node, "metadata": {"onetaskgraph.origin": origin}}),
                "",
            )
            .expect("a shadow document");
        };
        write(&chain[0], "plans:board/000-root");
        write(&chain[1], "plans:board/older-attempt");
        // A document naming an item in another source names nothing on this destination.
        write(&chain[2], "elsewhere:board/stray");
        assert_eq!(
            super::known_id(&snapshot, &lineages, "build").map(|id| id.to_string()),
            Some("plans:board/older-attempt".to_owned())
        );
    }

    /// A baseline item outside the home's source and the member tasks' own is the run's only
    /// where the home's own member list names that source: a source a route could send an item
    /// to, with no member there, is refused. The store is asked only where such an item exists.
    #[test]
    fn a_baseline_item_in_a_source_no_member_is_in_is_refused() {
        let fixture = Fixture::new("baseline-members");
        let snapshot = fixture.snapshot.clone();
        let mut written = landed_as(&snapshot);
        let path = fixture.dir.join(crate::cli::WRITEBACK_LANDED_FILE);
        written.path = path.clone();
        written.save();
        let asked = std::cell::Cell::new(0);
        let members = |named: Vec<&'static str>| {
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                named
                    .into_iter()
                    .map(|source| onetaskgraph_plugin_api::SourceName::new(source).expect("a name"))
                    .collect()
            }
        };
        let read = super::Baseline::load(
            &fixture.dir,
            &snapshot.project,
            &home(&snapshot),
            members(vec!["linear"]),
        );
        assert_eq!(
            read.landed, written.landed,
            "a home-only baseline was not read"
        );
        assert_eq!(
            asked.get(),
            0,
            "the store was asked about a baseline it vouches nothing in"
        );

        let root = written.landed.items.keys().next().expect("an item").clone();
        written
            .landed
            .items
            .get_mut(&root)
            .expect("the item")
            .destination = "linear:board/routed".to_owned();
        written.save();
        let unvouched = super::Baseline::load(
            &fixture.dir,
            &snapshot.project,
            &home(&snapshot),
            members(vec![]),
        );
        assert!(
            unvouched.landed.items.is_empty(),
            "an item in a source with no member was taken as the run's"
        );
        assert_eq!(asked.get(), 1);
        let vouched = super::Baseline::load(
            &fixture.dir,
            &snapshot.project,
            &home(&snapshot),
            members(vec!["linear"]),
        );
        assert_eq!(
            vouched.landed, written.landed,
            "a member's item was refused"
        );
        assert_eq!(asked.get(), 2);
    }

    /// A member task's item is in its own source: the id the run knows for it with no shadow
    /// document is the task it was read out of, in the source its record names.
    #[test]
    fn a_member_tasks_known_id_is_in_the_source_its_record_names() {
        let mut fixture = Fixture::new("baseline-member-id");
        snapshot_task_record(&mut fixture.snapshot, "build", "member/000-build");
        let snapshot = fixture.snapshot.clone();
        let lineages = snapshot.lineages();
        assert_eq!(
            super::known_id(&snapshot, &lineages, "build").map(|id| id.to_string()),
            Some("plans:member/000-build".to_owned()),
            "a home task's record names no source, and its item is in the home's"
        );
        fixture
            .snapshot
            .nodes
            .get_mut("build")
            .and_then(|node| node.task_record.as_mut())
            .expect("a record")
            .source = Some(onetaskgraph_plugin_api::SourceName::new("linear").expect("a name"));
        let snapshot = fixture.snapshot.clone();
        assert_eq!(
            super::known_id(&snapshot, &lineages, "build").map(|id| id.to_string()),
            Some("linear:member/000-build".to_owned())
        );
    }

    fn snapshot_task_record(snapshot: &mut Snapshot, node: &str, id: &str) {
        snapshot.nodes.get_mut(node).expect("a node").task_record = Some(crate::plan::TaskRecord {
            id: id.to_owned(),
            key: None,
            title: node.to_owned(),
            source: None,
            repositories: Vec::new(),
            priority: None,
        });
    }

    /// The reason an engine that drove the store's binary gave for a store older than the
    /// member copy is one this build reads and never gives, and entry 73 says every reason is
    /// read-only now.
    #[test]
    fn every_reason_a_projection_was_whole_is_read_and_never_written() {
        let block = divergence_block("73.");
        let read_only = block["projection"]["whole_because_read_only"]
            .as_object()
            .expect("entry 73 names the reasons it reads and never writes");
        let every: std::collections::BTreeSet<String> = [
            WholeBecause::First,
            WholeBecause::AfterFailure,
            WholeBecause::StoreLacksMembers,
        ]
        .into_iter()
        .map(|reason| {
            serde_json::to_value(reason)
                .expect("serializes")
                .as_str()
                .expect("a word")
                .to_owned()
        })
        .collect();
        assert_eq!(
            read_only
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            every
        );
        assert_eq!(
            block["projection"]["fields"]["whole_because"]["written"],
            json!([]),
            "entry 73 says a reason to be whole is still written"
        );
    }

    /// A copy report is counted item by item, the project item included, and teaches the run
    /// where each lineage it created landed — without which the next attempt would create it
    /// again. An item that is no created lineage's shadow task teaches nothing.
    #[test]
    fn a_copy_report_is_counted_and_teaches_the_run_where_a_created_node_landed() {
        let fixture = Fixture::new("report");
        let snapshot = &fixture.snapshot;
        let report: onetaskgraph_core::CopyReport = serde_json::from_value(json!({
            "items": [
                {"source": format!("onepipeline-writeback:{}", super::project_file(&snapshot.project)),
                 "action": "unchanged", "destination": "plans:board", "via": "origin",
                 "link": "unchanged"},
                {"source": member_id(snapshot, "build"), "action": "updated",
                 "destination": "plans:board/002-build", "via": "origin", "link": "unchanged"},
                {"source": member_id(snapshot, "design"), "action": "created",
                 "destination": "plans:board/003-design", "via": "created", "link": "recorded"},
                {"source": "elsewhere:board/gone", "action": "orphaned",
                 "destination": "plans:board/009-gone"},
                {"source": "elsewhere:board/moving", "action": "failed",
                 "error": onetaskgraph_core::Failure::from(&onetaskgraph_core::EngineError::ChangedWhileCopied { item: "elsewhere:board/moving".parse().expect("an id") })},
            ],
            "spent": {"requests": 3, "budgets": []},
        }))
        .expect("the store's own report reads");
        // A failed outcome requires the source task to change during both copy
        // reads. Write-back copies an immutable local shadow, so no real settlement
        // can produce it. This store-report assertion covers the compatibility arm
        // without substituting a mutable source for the layer under test in an e2e.
        assert_eq!(
            super::actions(&report),
            ProjectionActions {
                created: 1,
                updated: 1,
                unchanged: 1,
                orphaned: 1,
                reopened: 0,
            }
        );
        assert_eq!(
            report.spent.as_ref().map(super::verbatim),
            Some(
                json!({"requests": 3, "budgets": []})
                    .as_object()
                    .cloned()
                    .expect("an object")
            ),
            "the record's `spent` is not the store's own, verbatim"
        );

        let learned = super::learn(&report, snapshot, &["design".to_owned()].into());
        assert_eq!(
            learned
                .iter()
                .map(|(root, id)| (root.as_str(), id.to_string()))
                .collect::<Vec<_>>(),
            [("design", "plans:board/003-design".to_owned())],
            "a lineage the copy did not create, or an item that is no lineage's, taught the run"
        );
    }

    /// A destination the store reports both `updated` and `orphaned` in one copy — an item an
    /// older build wrote, reused for a lineage while it still carried that build's origin — is
    /// counted under `updated` alone. An orphan at a destination the copy did not rewrite still
    /// counts. (The store's own `CopyAction` gives every orphan a destination, so an orphan
    /// naming none is no longer a report this build can be handed.)
    #[test]
    fn a_destination_the_copy_updated_is_not_also_counted_orphaned() {
        let fixture = Fixture::new("reused");
        let snapshot = &fixture.snapshot;
        let report: onetaskgraph_core::CopyReport = serde_json::from_value(json!({
            "items": [
                {"source": member_id(snapshot, "build"), "action": "updated",
                 "destination": "plans:board/002-build", "via": "origin", "link": "unchanged"},
                {"source": "onepipeline-writeback:older/build-2", "action": "orphaned",
                 "destination": "plans:board/002-build"},
                {"source": "elsewhere:board/gone", "action": "orphaned",
                 "destination": "plans:board/009-gone"},
            ],
        }))
        .expect("the store's own report reads");
        assert_eq!(
            super::actions(&report),
            ProjectionActions {
                created: 0,
                updated: 1,
                unchanged: 0,
                orphaned: 1,
                reopened: 0,
            }
        );
    }

    /// The fixture with `build` retried under `build-2`, and `build-2` under `build-3` where
    /// `twice` — a lineage of two or three, read off `superseded` alone. The head states its own
    /// title, body, persona and `delivers`, keeps `design` as its dependency, and is ready; every
    /// superseded attempt is recorded cancelled. `ship` depends on the head, so an edge onto a
    /// retried node has somewhere to be rewritten to.
    fn retried(fixture: &mut Fixture, twice: bool) -> Vec<String> {
        let mut chain = vec!["build".to_owned(), "build-2".to_owned()];
        if twice {
            chain.push("build-3".to_owned());
        }
        let head = chain.last().expect("a head").clone();
        for (superseded, replacement) in chain.iter().zip(chain.iter().skip(1)) {
            fixture
                .snapshot
                .superseded
                .insert(superseded.clone(), replacement.clone());
            fixture
                .snapshot
                .statuses
                .insert(superseded.clone(), NodeStatus::Cancelled);
            fixture.snapshot.settlements.insert(
                superseded.clone(),
                json!({"status": "cancelled", "outcome": "superseded"}),
            );
            let mut node: Node = serde_json::from_value(json!({
                "id": replacement,
                "title": format!("feat: {replacement} it again"),
                "task": format!("## What\n{replacement} it, again."),
                "persona": "reviewer",
                "deps": ["design"],
                "delivers": ["tickets:board/build"],
            }))
            .expect("a replacement node");
            node.branch = Some(format!("topic/{replacement}"));
            fixture.snapshot.nodes.insert(replacement.clone(), node);
            fixture
                .snapshot
                .statuses
                .insert(replacement.clone(), NodeStatus::Ready);
        }
        let ship: Node = serde_json::from_value(json!({
            "id": "ship", "title": "feat: ship it", "task": "## What\nShip it.",
            "persona": "engineer", "deps": [head],
        }))
        .expect("a dependent node");
        fixture.snapshot.nodes.insert("ship".to_owned(), ship);
        fixture
            .snapshot
            .statuses
            .insert("ship".to_owned(), NodeStatus::Pending);
        chain
    }

    /// One shadow task per lineage, under the **root's** file, saying what the **head** says:
    /// its title, body, word, fields, `delivers` and edges, with `onepipeline.id` the root,
    /// `onepipeline.node` the head and `onepipeline.supersedes` every id between, root first.
    /// The superseded attempts have no shadow task of their own — a stale one left in the
    /// shadow store is taken away — an edge onto the head names the item the root keys, and a
    /// head with no title is written under the root's id. The settlement keys are the head's
    /// own, so a superseded attempt's cancellation does not reach the item.
    #[test]
    fn one_shadow_task_per_lineage_is_keyed_by_the_root_and_says_what_the_head_says() {
        let mut fixture = Fixture::new("lineage");
        let chain = retried(&mut fixture, true);
        let stale = fixture
            .dir
            .join("tasks")
            .join(super::project_file(&fixture.snapshot.project))
            .join(format!("{}.md", super::task_file("build-2")));
        std::fs::create_dir_all(stale.parent().expect("a directory")).expect("the tasks dir");
        std::fs::write(&stale, "---\ntitle: left by an earlier build\n---\n")
            .expect("a stale task");
        fixture.project();

        let (build, body) = fixture.task_document("build");
        assert_eq!(build["title"], "feat: build-3 it again");
        assert_eq!(body, "## What\nbuild-3 it, again.");
        assert_eq!(
            build["status"], "queued",
            "the lineage carries a superseded attempt's word"
        );
        assert_eq!(build["metadata"][ID_KEY], "build");
        assert_eq!(build["metadata"][NODE_KEY], "build-3");
        assert_eq!(
            build["metadata"][SUPERSEDES_KEY],
            json!(["build", "build-2"])
        );
        assert_eq!(build["metadata"]["onepipeline.persona"], "reviewer");
        assert_eq!(build["metadata"]["onepipeline.branch"], "topic/build-3");
        assert_eq!(build["delivers"], json!(["tickets:board/build"]));
        assert_eq!(
            build["metadata"].get(crate::taskgraph::SETTLEMENT_KEY),
            None,
            "a superseded attempt's settlement reached the lineage's item"
        );
        assert_eq!(build["labels"], json!([]), "a shadow task invented labels");
        assert_eq!(
            build["depends_on"],
            json!([format!(
                "{}/{}",
                super::project_file(&fixture.snapshot.project),
                super::task_file("design")
            )])
        );
        for attempt in &chain[1..] {
            let own = fixture
                .dir
                .join("tasks")
                .join(super::project_file(&fixture.snapshot.project))
                .join(format!("{}.md", super::task_file(attempt)));
            assert!(
                !own.exists(),
                "a retry attempt was projected as a shadow task of its own: {attempt}"
            );
        }
        assert!(
            !stale.exists(),
            "a shadow task this snapshot did not write was left behind"
        );

        // An edge onto the head names the item the root keys.
        let (ship, _) = fixture.task_document("ship");
        assert_eq!(
            ship["depends_on"],
            json!(["plans:board/002-build"]),
            "an edge onto a retried node names something other than its lineage's root's item"
        );
        assert_eq!(ship["metadata"][NODE_KEY], "ship");
        assert_eq!(
            ship["metadata"].get(SUPERSEDES_KEY),
            None,
            "a node nothing superseded lists supersessions"
        );

        // A head with no title takes the root's id, not its own.
        fixture
            .snapshot
            .nodes
            .get_mut("build-3")
            .expect("the head")
            .title = None;
        fixture.project();
        let (untitled, _) = fixture.task_document("build");
        assert_eq!(untitled["title"], "build");

        // One lineage per root, in order: what a copy names and the record carries.
        assert_eq!(
            fixture
                .snapshot
                .lineages()
                .roots()
                .cloned()
                .collect::<Vec<_>>(),
            ["build", "design", "ship"]
        );
    }

    /// A retry changes the **root's** member rather than adding one: the member copy after it
    /// names the root, never the replacement, and a second retry of the same lineage names the
    /// same root again.
    #[test]
    fn a_retry_is_carried_as_a_change_to_the_root_member() {
        let mut fixture = Fixture::new("lineage-carry");
        let last = fixture.snapshot.clone();
        retried(&mut fixture, false);
        let once = fixture.snapshot.clone();
        assert_eq!(
            carried(&last, &once),
            ["build", "ship"],
            "a retry named the replacement as a member of its own, or missed the root"
        );

        let mut fixture = Fixture::new("lineage-carry-twice");
        retried(&mut fixture, true);
        let twice = fixture.snapshot.clone();
        assert_eq!(
            carried(&once, &twice),
            ["build"],
            "a second retry of one lineage named something other than its root"
        );
        assert_eq!(carried(&twice, &twice), Vec::<String>::new());
    }

    /// Entry 80's block names exactly the keys a lineage's shadow task is written under, the
    /// reads its category comes off, and the record key the reopen count lands on — held here
    /// because the keys are private to this module and the block is their one source.
    #[test]
    fn entry_80_names_the_lineage_keys_and_the_reopen_rule_the_projection_writes() {
        let block = divergence_block("80.");
        let keys: Vec<String> = block["lineage"]["keys"]
            .as_object()
            .expect("entry 80 names the lineage keys")
            .keys()
            .cloned()
            .collect();
        assert_eq!(keys, [ID_KEY, NODE_KEY, SUPERSEDES_KEY]);
        assert_eq!(block["lineage"]["keys"][ID_KEY], "root");
        assert_eq!(block["lineage"]["keys"][NODE_KEY], "head");
        assert_eq!(
            block["lineage"]["keys"][SUPERSEDES_KEY]["written_when"],
            "the head is not the root"
        );
        assert_eq!(block["lineage"]["shadow_tasks_per_lineage"], 1);
        assert_eq!(
            block["destination"]["word_known_by"]["not_held"],
            json!(super::TASK_SHOW)
        );
        assert_eq!(block["reopened"]["store_vocabulary_extended"], false);
        assert_eq!(
            block["reopened"]["record"]["from_schema_version"].as_u64(),
            Some(u64::from(super::PROJECTION_LINE_WITH_REOPENED))
        );
        assert_eq!(block["reopened"]["record"]["key"], "actions.reopened");
        assert!(
            serde_json::to_value(ProjectionActions::default())
                .expect("counts serialize")
                .get("reopened")
                .is_some(),
            "the record has no `reopened` for entry 80 to name"
        );
    }

    /// The update one item is sent, against what the baseline says landed for it.
    fn update_of(last: &Snapshot, now: &Snapshot, root: &str) -> TaskUpdate {
        let held = landed_as(last).landed.items[root].clone();
        let id: GlobalId = held.destination.parse().expect("an id");
        let ends = landed_as(now)
            .landed
            .items
            .iter()
            .map(|(root, item)| (root.clone(), item.destination.parse().expect("an id")))
            .collect();
        super::difference(
            &super::Held {
                id,
                item: held,
                edges: super::Edges::Landed,
            },
            &renderings(now)[root],
            &ends,
        )
        .expect("the difference is one an update can say")
    }

    fn keys(names: &[&str]) -> std::collections::BTreeSet<MetadataKey> {
        names
            .iter()
            .map(|name| MetadataKey::new(*name).expect("a key"))
            .collect()
    }

    /// A targeted update names exactly the fields whose projection differs from what landed, and
    /// nothing else: a status move is the status alone; a settlement adds the settlement and the
    /// landing keys it observed; a retry sets the lineage keys, removes the old head's settlement
    /// and moves the text; a rewritten body is the body; a reparent is the whole declared edge
    /// set, each far end the item its lineage's root keys; a word with no category of its own is
    /// written by name under `unknown`; and a lineage whose projection did not move is no update.
    #[test]
    fn a_targeted_update_names_exactly_the_fields_that_differ_from_what_landed() {
        let fixture = Fixture::new("difference");
        let last = fixture.snapshot.clone();
        assert!(update_of(&last, &last, "build").is_empty());

        let mut moved = last.clone();
        moved
            .statuses
            .insert("build".to_owned(), NodeStatus::Running);
        assert_eq!(
            update_of(&last, &moved, "build"),
            TaskUpdate {
                status: Some(onetaskgraph_plugin_api::Status {
                    category: StatusCategory::InProgress,
                    name: "in progress".to_owned(),
                }),
                ..TaskUpdate::default()
            }
        );

        let mut settled = moved.clone();
        settled
            .statuses
            .insert("build".to_owned(), NodeStatus::Failed);
        settled
            .settlements
            .insert("build".to_owned(), json!({"status": "failed"}));
        settled
            .landings
            .insert("build".to_owned(), Landing::Unlanded);
        let update = update_of(&moved, &settled, "build");
        assert_eq!(
            update
                .status
                .as_ref()
                .map(|status| (status.category, status.name.as_str())),
            Some((StatusCategory::Unknown, "failed"))
        );
        assert_eq!(
            update
                .metadata_set
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            keys(&[
                crate::taskgraph::SETTLEMENT_KEY,
                crate::taskgraph::PROJECTED_STATUS_KEY,
                LANDING_KEY
            ])
        );
        assert_eq!(
            update.metadata_set
                [&MetadataKey::new(crate::taskgraph::PROJECTED_STATUS_KEY).expect("a key")],
            json!("failed"),
            "the word a settlement is projected as is not recorded beside it"
        );
        assert!(update.metadata_remove.is_empty() && update.title.is_none());

        // A park settles nothing new: the word moves, and the record of it moves with it.
        let mut parked = settled.clone();
        parked
            .statuses
            .insert("build".to_owned(), NodeStatus::Parked);
        let update = update_of(&settled, &parked, "build");
        assert_eq!(
            update
                .metadata_set
                .iter()
                .map(|(key, value)| (key.as_str(), value.clone()))
                .collect::<Vec<_>>(),
            vec![(crate::taskgraph::PROJECTED_STATUS_KEY, json!("parked"))]
        );
        assert!(update.content.is_none() && update.depends_on.is_none());

        let mut fixture = Fixture::new("difference-retry");
        fixture
            .snapshot
            .settlements
            .insert("build".to_owned(), json!({"status": "done"}));
        let closed = fixture.snapshot.clone();
        retried(&mut fixture, false);
        let update = update_of(&closed, &fixture.snapshot, "build");
        assert_eq!(
            update
                .metadata_set
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            keys(&[
                NODE_KEY,
                SUPERSEDES_KEY,
                "onepipeline.branch",
                "onepipeline.persona"
            ]),
            "a retry set other than the lineage keys and the fields the head restated"
        );
        assert_eq!(
            update.metadata_remove,
            keys(&[
                crate::taskgraph::SETTLEMENT_KEY,
                crate::taskgraph::PROJECTED_STATUS_KEY
            ]),
            "the old head's settlement was not removed from the root's item"
        );
        assert_eq!(update.title.as_deref(), Some("feat: build-2 it again"));
        assert_eq!(
            update.content.as_deref(),
            Some("## What\nbuild-2 it, again.")
        );
        assert_eq!(
            update
                .delivers
                .as_ref()
                .map(|refs| refs.iter().map(TaskRef::as_str).collect::<Vec<_>>()),
            Some(vec!["tickets:board/build"])
        );
        assert!(update.depends_on.is_none(), "an unmoved edge was named");

        let mut amended = last.clone();
        amended.nodes.get_mut("design").expect("a node").task =
            Some("## What\nAmended.".to_owned());
        assert_eq!(
            update_of(&last, &amended, "design"),
            TaskUpdate {
                content: Some("## What\nAmended.".to_owned()),
                ..TaskUpdate::default()
            }
        );

        let mut reparented = last.clone();
        reparented.nodes.get_mut("design").expect("a node").deps = vec!["build".to_owned()];
        reparented.nodes.get_mut("build").expect("a node").deps = Vec::new();
        let update = update_of(&last, &reparented, "design");
        assert_eq!(
            update.depends_on.as_ref().map(|edges| edges
                .iter()
                .map(|edge| edge.to.id().to_owned())
                .collect::<Vec<_>>()),
            Some(vec!["plans:board/build".to_owned()]),
            "a reparent did not name the whole declared set by each far end's item"
        );
        assert_eq!(
            update_of(&last, &reparented, "build").depends_on,
            Some(Vec::new()),
            "an edge set emptied was not named, so the store could not take the edge away"
        );
    }

    /// Only an engine-owned project key the snapshot restates with another value than the one
    /// last landed is written, with that value: one that did not move sends nothing, and one the
    /// baseline does not hold — the destination never held it — is never written.
    #[test]
    fn only_an_engine_owned_project_key_that_moved_is_written() {
        let mut snapshot = Fixture::new("project-keys").snapshot;
        snapshot.project_metadata = BTreeMap::from([
            ("onepipeline.concurrency".to_owned(), json!(4)),
            ("onepipeline.goal".to_owned(), json!({"text": "ship it"})),
            ("onepipeline.name".to_owned(), json!("board")),
        ]);
        let mut landed = LandedBaseline::empty(&snapshot.project);
        landed.project_metadata = BTreeMap::from([
            ("onepipeline.concurrency".to_owned(), json!(2)),
            ("onepipeline.goal".to_owned(), json!({"text": "ship it"})),
        ]);
        assert_eq!(
            super::moved_project_keys(&snapshot, &landed),
            [(&"onepipeline.concurrency".to_owned(), &json!(4))]
        );
        landed
            .project_metadata
            .insert("onepipeline.concurrency".to_owned(), json!(4));
        assert!(super::moved_project_keys(&snapshot, &landed).is_empty());
    }

    /// The driver claim asks the store something exactly where it would change it: a claim to
    /// hold that is not what landed, or a release of a claim that landed naming this run — and
    /// never a release of another run's, or a projection that leaves the claim alone.
    #[test]
    fn the_driver_claim_differs_only_where_it_would_be_written() {
        let snapshot = Fixture::new("driver-claim").snapshot;
        let mine = json!({"run": "ship", "host": "builder", "session": null, "pid": 7,
                          "claimed_at": "2026-10-11T00:00:00.000Z"});
        let mut theirs = mine.clone();
        theirs["host"] = json!("elsewhere");
        let mut baseline = super::Baseline {
            repaired: Default::default(),
            repair_projects: Vec::new(),
            repair_current: Default::default(),
            repair_boundary: None,
            repair_retry: None,
            repair_deferred: Default::default(),
            repair_pending: Default::default(),
            path: std::path::PathBuf::from("unused"),
            landed: LandedBaseline::empty(&snapshot.project),
        };
        let hold = super::DriverWrite::Hold(serde_json::from_value(mine.clone()).expect("a claim"));
        let release = super::DriverWrite::Release {
            run: "ship".to_owned(),
            host: "builder".to_owned(),
        };
        assert!(
            baseline.driver_differs(&hold),
            "an unheld claim was not written"
        );
        assert!(
            !baseline.driver_differs(&release),
            "an unheld claim was released"
        );
        baseline
            .landed
            .project_metadata
            .insert(super::DRIVER_KEY.to_owned(), mine.clone());
        assert!(
            !baseline.driver_differs(&hold),
            "a landed claim was written again"
        );
        assert!(
            baseline.driver_differs(&release),
            "this run's claim was not released"
        );
        baseline
            .landed
            .project_metadata
            .insert(super::DRIVER_KEY.to_owned(), theirs);
        assert!(baseline.driver_differs(&hold));
        assert!(
            !baseline.driver_differs(&release),
            "another run's claim was released"
        );
        assert!(!baseline.driver_differs(&super::DriverWrite::Leave));
        let mut unchanged = snapshot.clone();
        unchanged.driver = super::DriverWrite::Leave;
        assert!(!baseline.project_differs(&unchanged));
    }

    /// A shadow store whose path is not UTF-8 is refused by name before the store is opened,
    /// rather than named to the store lossily — which would point it at a folder nobody wrote.
    #[cfg(unix)]
    #[test]
    fn a_shadow_store_path_that_is_not_utf8_is_refused_rather_than_named_lossily() {
        use std::os::unix::ffi::OsStrExt;
        let fixture = Fixture::new("not-utf8");
        let mut snapshot = fixture.snapshot.clone();
        snapshot.dir = fixture
            .dir
            .join(std::ffi::OsStr::from_bytes(b"shadow-\xff"));
        let store = crate::taskgraph::Store::at(fixture.dir.to_path_buf());
        let mut baseline =
            super::Baseline::load(&fixture.dir, &snapshot.project, &home(&snapshot), Vec::new);
        let attempted = super::project(
            &store,
            &mut None,
            DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS,
            &snapshot,
            &mut baseline,
            super::Scope::Driven,
        );
        assert!(attempted.calls.is_empty(), "{:?}", attempted.calls);
        let failed = match attempted.result {
            Ok(_) => panic!("a shadow store no setting can name was projected through"),
            Err(failed) => failed,
        };
        assert!(
            failed.reason.contains("is not a UTF-8 path"),
            "{}",
            failed.reason
        );
        assert!(
            !snapshot.dir.exists(),
            "the store was opened over a path it was never handed"
        );
    }
    /// Entry 178 of `docs/contract-divergences.md` states the overrun rule's figures, threshold,
    /// kind, record version and calls in prose; each is read back against the code that applies
    /// it, so the entry cannot drift from it.
    #[test]
    fn divergence_178_states_the_overrun_rule_the_code_applies() {
        use super::{Deadlined, StoreCall, Stretched, DEADLINE_OVERRUN, OVERRUNS_TO_STOP};
        use crate::cli::{WRITEBACK_COMMAND_FLOOR_SECONDS, WRITEBACK_PROJECTIONS_SCHEMA_VERSION};
        let record = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("178."))
            .expect("the record still carries entry 178");
        let entry = entry.split_whitespace().collect::<Vec<_>>().join(" ");

        let one_item =
            WRITEBACK_COMMAND_FLOOR_SECONDS + DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS.get();
        let [once, twice, fourfold, eightfold] = [
            Stretched::Once,
            Stretched::Twice,
            Stretched::Fourfold,
            Stretched::Eightfold,
        ]
        .map(|stretched| one_item * u64::from(stretched.times()));
        let stated = [
            format!("A one-item copy gets {once}, {twice}, {fourfold}, then {eightfold} seconds"),
            format!(
                "times {}, {}, then {}, which is the cap",
                Stretched::Twice.times(),
                Stretched::Fourfold.times(),
                Stretched::Eightfold.times()
            ),
            format!("kind `{DEADLINE_OVERRUN}`"),
            format!("schema version {WRITEBACK_PROJECTIONS_SCHEMA_VERSION}"),
        ];
        for stated in &stated {
            assert!(
                entry.contains(stated.as_str()),
                "entry 178 does not say: {stated}"
            );
        }
        assert_eq!(Stretched::after(OVERRUNS_TO_STOP - 1), Stretched::Eightfold);
        let ordinal = ["first", "second", "third", "fourth", "fifth"]
            [usize::try_from(OVERRUNS_TO_STOP).expect("a small count") - 1];
        assert!(
            entry.contains(&format!("stops on its {ordinal} overrun")),
            "entry 178 does not name the {ordinal} overrun as the stop"
        );
        for call in [
            Deadlined::Store(StoreCall::ProjectCopy),
            Deadlined::Store(StoreCall::TaskUpdate),
            Deadlined::Store(StoreCall::ProjectMetadataSet),
            Deadlined::Store(StoreCall::TaskShow),
            Deadlined::Store(StoreCall::ProjectShow),
            Deadlined::Open,
        ] {
            assert!(
                entry.contains(&format!("`{call}`")),
                "entry 178 does not name {call}"
            );
        }
    }
}
