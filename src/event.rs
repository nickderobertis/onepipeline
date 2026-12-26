//! The merged event stream's envelope.
//!
//! `onepipeline` merges the three libraries' streams into one, so it both
//! *relays* envelopes produced by `oneagentgraph` and `onevcs` and *emits* its
//! own. The envelope's *shape* — a version, a stamp, a stream, a sequence
//! number, a source, a kind, the labels, the payload, the artifacts — is the
//! `onemessagebus` core's, and the **words** in one are this crate's:
//! [`crate::vocabulary`] declares the sources, the phases, the reserved labels
//! and what a matcher may ask of them, and the types re-exported below are the
//! core's generic ones over that vocabulary, at the paths this crate has always
//! published them at. `docs/contract.md` is the one source of what they say, and
//! `tests/contract.rs` drives it through these re-exports.
//!
//! A sibling declares its own vocabulary over the same core, so a relayed
//! envelope is no longer one Rust value on both sides of a relay: it crosses at
//! its JSON form, which `src/vcs.rs` and `src/agentgraph.rs` do and which
//! `tests/contract.rs`'s drift check holds the two shapes to.
//!
//! What stays this crate's beyond the vocabulary is the closed set of kinds it
//! emits ([`PipelineKind`]), and the payload each carries, every one a
//! registered bus message in the registry this crate constructs.

use std::sync::OnceLock;

use onemessagebus::{Read, Registry};

pub use crate::vocabulary::{
    ArtifactRef, Envelope, Labels, Phase, Source, EVENT_ENVELOPE_FAMILY, EVENT_ENVELOPE_READS,
};
pub use onemessagebus::{Kind as EventKind, MAX_PAYLOAD_TEXT_BYTES};

/// The envelope version this crate stamps on everything it writes.
///
/// **2** since the journal's record shapes moved: at `1` an `edit-committed` may
/// be an accepted command that changed nothing; at `2` it means something changed,
/// an accepted command that did not is [`PipelineKind::CommandAccepted`], and both
/// kinds carry `operation_kinds` so a reader keys on what happened without
/// deserializing the command. Entry 65 of `docs/contract-divergences.md` proposes
/// the move.
///
/// The number is [`crate::vocabulary`]'s for the `pipeline` source, and the
/// newest version this crate's registry reads of `agent.event-envelope`: a test
/// beside this holds all three to one another. A **relayed** envelope keeps its
/// producer's own number, exactly as it keeps that producer's `stream`, `seq`,
/// `source` and kind.
pub const ENVELOPE_VERSION: u32 = EVENT_ENVELOPE_READS[0];

/// Every envelope version this build reads, newest first.
///
/// [`crate::vocabulary`]'s read-set for `agent.event-envelope`, which is what
/// the registry registers and what the fold asks that registry of a record.
/// Version `1` is read whole: nothing was removed from the envelope or from a
/// record's payload, so a `1` folds exactly as it always did.
pub const ENVELOPE_VERSIONS_READ: &[u32] = EVENT_ENVELOPE_READS;

/// Whether this build knows the envelope schema a record was written at.
///
/// Asked of **this library's own** records and never of a relayed one: a
/// sibling's version is that library's own vocabulary, and judging it by this
/// crate's table would refuse a producer for moving at its own pace.
///
/// Answered by [`Registry::read_at`] for `agent.event-envelope`, asked of a
/// registry holding that family alone — the answer reads no other family, so a
/// verb that only folds never builds the payload documents [`registry`] holds.
/// The read set is taken once per process rather than rebuilt for every record
/// folded, since a fold asks this of each record of a run. A
/// reader that meets `false` has met a record a *newer* build wrote, whose kinds
/// or payload may mean something this build would read wrongly. What the fold
/// does with that is report rather than guess — it marks the run as one it could
/// not read whole, and a driver says so before it converges.
#[must_use]
pub(crate) fn written_at_a_known_version(envelope: &Envelope) -> bool {
    static READ_AT: OnceLock<Vec<u32>> = OnceLock::new();
    READ_AT
        .get_or_init(|| {
            let envelopes = crate::spans::within("registry:events:envelopes", envelope_registry);
            envelopes
                .read_set(EVENT_ENVELOPE_FAMILY)
                .into_iter()
                .filter(|version| {
                    matches!(
                        envelopes.read_at(EVENT_ENVELOPE_FAMILY, *version),
                        Read::At(_)
                    )
                })
                .collect()
        })
        .contains(&envelope.v)
}

/// The envelope family at every version this build reads, and nothing else:
/// the ids [`crate::vocabulary::register_events`] registers it under.
fn envelope_registry() -> Registry {
    let mut envelopes = Registry::new();
    for version in EVENT_ENVELOPE_READS {
        envelopes
            .register_schema(
                onemessagebus::SchemaId::literal("agent", "event-envelope", *version),
                crate::vocabulary::event_envelope_schema(*version),
            )
            .unwrap_or_else(|why| unreachable!("the envelope schema registers: {why}"));
    }
    envelopes
}

/// The registry this crate constructs: [`crate::vocabulary::registry`]'s, with
/// every payload this crate emits registered beside the envelope that carries
/// it.
///
/// Built once per process, the first time a record is emitted or checked
/// against it, under the `registry:events` span and the `event-registry` host
/// phase: a verb that does neither never builds it. A build whose own payload
/// documents do not register fails there, which `payload`'s tests hold to.
///
/// Compiled only where something reads it — the debug-build payload check on
/// emit and the tests — so a release build carries no registry it never builds.
#[cfg(any(debug_assertions, test))]
pub(crate) fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let _phase = crate::hostphases::phase("event-registry");
        crate::spans::within("registry:events", crate::payload::registry)
    })
}

/// Every event kind this library emits, and exactly those.
///
/// Enumerated because they are `onepipeline`'s own vocabulary: a kind this crate
/// writes cannot be a typo, and a reader folds a closed set rather than matching
/// strings. The kinds a *sibling* produces stay [`EventKind`]'s wire string —
/// this crate relays those unchanged, and an enum there would reject a kind a
/// newer sibling already emits. `docs/contract.md` lists exactly these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum PipelineKind {
    /// The run was launched.
    RunStarted,
    /// A launch deliberately proceeded beside live repository holders.
    ConcurrentAcknowledged,
    /// A launch proceeded beside live repository holders its plan depends on.
    ConcurrentDeferred,
    /// Every dependency of a node has settled `done`, so it may dispatch now.
    NodeReady,
    /// A node's dispatch was started.
    NodeDispatched,
    /// A node reached a terminal status.
    NodeSettled,
    /// What the store did with the GitHub issues one landing closed: entry 132 of
    /// `docs/contract-divergences.md`.
    ///
    /// One per landing commit, once the store's `complete_issues` call for it has
    /// finished — projected, or failed for good — and never for a landing whose
    /// `closes` is empty. Carries the landed `node` (null outside a run), the
    /// `commit`, the `closes` it was handed, the `outcome`, the store's `items` and
    /// `unsupported` sources verbatim, and the failure's `class` and `reason`.
    LandingClosures,
    /// A dispatched node was handed back to the queue **without a settlement**.
    ///
    /// Written where a dispatch ended before any work began for a reason that
    /// is the host's rather than the node's — its repository identity admitted
    /// no session — so the node is queued again rather than settled, and `reason`
    /// says which such ending it was. `detail` is the sibling's own account.
    NodeRequeued,
    /// A live edit was accepted, and committing it is what made the change it
    /// records.
    ///
    /// Emitted only where at least one operation the command compiled to
    /// **changed** something a reader folding this record moves —
    /// `Operation::commits_a_change` decides that, exhaustively over the
    /// operations. That is the desired graph *and* the node record derived beside
    /// it, because those are one durable document to such a reader: an
    /// attestation, a park and a settlement from evidence move a node's recorded
    /// state without moving the graph, and are read back off this record by name.
    /// "Something changed" is what a reader has always taken this kind to mean,
    /// and it is exactly what it still means. The kinds of the operations it
    /// committed ride on the record as `operation_kinds`, so a reader keys on
    /// what happened without parsing the command that produced it.
    EditCommitted,
    /// A command was accepted and committed nothing a reader folds.
    ///
    /// The other half of the split above: a `finding` and a `complete` are
    /// accepted, are answered `applied`, and change nothing — each is a
    /// **report**, whose own record is a planner surface and a
    /// `completion-requested` respectively — so journalling them as committed
    /// edits made one kind carry two meanings.
    CommandAccepted,
    /// A live edit was refused, with the reason its submitter was told.
    EditRejected,
    /// A surface was *sent*. Delivery is a separate fact.
    PlannerSurfaceQueued,
    /// A hook kept a surface off the channel, so nothing was queued.
    PlannerSurfaceDropped,
    /// A surface was *consumed* by the planner. This is what restarts the check-in clock.
    PlannerSurfaced,
    /// The planner answered a consumed surface.
    PlannerReplied,
    /// A human action was attested.
    HumanAttested,
    /// A fresh driver was attached to an intact ledger.
    DriverAdopted,
    /// The run was ended by `stop`.
    RunStopped,
    /// A driver that drove the run let go of it without crashing, and how.
    ///
    /// Written once per driver ending — the run settled, paused on a decision,
    /// left with nothing it can drive, or a driver-side error it reports —
    /// **before** the driver releases the run's ownership lock and before any
    /// run-end hook fires, so a reader that finds the run free already finds
    /// this. Carries the driver's `pid`, the `settlement` word it returns
    /// (`error` for a reported error), the error's `reason` or `null`, and
    /// `last_answered_command`, the highest command envelope id this driver
    /// wrote an outcome line for, or `null` where it answered none.
    ///
    /// A driver killed by a signal or a panic writes nothing, so its absence
    /// after the last `driver-adopted`, on a driver proved over, is how a crash
    /// reads. It changes no state: every fold, view and hook reads past it.
    DriverExited,
    /// An in-flight dispatch recorded nothing past the stall threshold.
    QuietWorker,
    /// The loop is not running a node it has not settled, and this is why.
    ///
    /// Written when a hold **begins**, again when what the node is held by
    /// **changes**, and never on a pass where it is held by what it was held by
    /// before. `reasons` carries one entry per reason holding it at once, so a
    /// node behind three running nodes and a node whose dependency has not
    /// settled and a node that is both are three answers a reader tells apart
    /// without joining another record.
    NodeHeld,
    /// That hold cleared, carrying the reasons that were holding it.
    NodeUnheld,
    /// A blocking surface began holding a subtree of dependents back.
    DecisionPending,
    /// That surface was cleared, and the subtree it held was released.
    DecisionCleared,
    /// A cross-DAG edge resolved, with how far its upstream had got when it did.
    CrossDagSatisfied,
    /// A cross-DAG upstream advanced after its consumer recorded it.
    UpstreamModified,
    /// The planner requested completion, independently of graph mutation.
    CompletionRequested,
    /// A node is held under `published` adoption, waiting on releases.
    ///
    /// Raised when the wait begins and again on its own interval, so a wait
    /// nobody has ended cannot go silent. Each awaited release names its style,
    /// so a wait on a machine and a wait on a person are tellable apart from the
    /// payload as well as from the surface beside it.
    ReleaseWait,
    /// One release a node was waiting on has happened.
    ReleaseArrived,
    /// A fast-adoption node was told the releases it was waiting on arrived, and
    /// whether the note reached a running turn or its next dispatch.
    ReleaseAdopted,
    /// One mechanically checkable acceptance criterion was compared against the
    /// branch its node settled on.
    ///
    /// Emitted for every criterion this build could parse into "this named file
    /// holds this literal", carrying the answer — `match`, `mismatch`, or
    /// `unread`, the check declining to answer a file it could not read. A
    /// criterion it could not parse is not recorded at all: the check says
    /// nothing about prose it has no business ruling on.
    CriterionChecked,
    /// A drafting dispatch ran for a change request's body and produced none.
    ///
    /// Only where one was *configured and attempted*: a launch that named no
    /// pr-author graph, and a node that carried its own `body`, both spend no
    /// dispatch and neither is a failure to report. The payload's `ending` says
    /// which of the three it was, because they need three different fixes.
    BodyNotDrafted,
    /// A party of a node's conversation was **shown** a manager's note.
    ///
    /// Written when the relayed stream shows the presentation happening — the
    /// worker's turn opening on the note, the supervisor's turn opening after
    /// it — and never at delivery, where the conversation has only said where
    /// it *will* route the note. `note-delivered` records what was confirmed
    /// the moment the conversation acknowledged the note and what it routed
    /// onward; this is the record for each routed presentation that then
    /// happened, so a conversation interrupted between the two leaves no claim
    /// that the second party saw anything. Carries `party`, the `turn` the
    /// presentation opened, and the note.
    NoteShown,
    /// A run-end hook is about to be started, and this is the run's marker that
    /// one has fired.
    ///
    /// Journaled before the command starts, so a run carrying one fires neither
    /// hook again whichever process looks next. Carries `hook`, `command`, and
    /// `reason`.
    RunHookFired,
    /// A run-end hook ended, and how: `hook`, `exit`, `ending`, and the `log` its
    /// output was kept in.
    RunHookFinished,
    /// A driver let go of a run paused on a decision, so no run-end hook fired.
    ///
    /// Carries the `settlement` it let go at, which is `awaiting-planner`: the run
    /// has not ended, and the driver that adopts it judges again.
    RunHookWithheld,
    /// One pool-maintenance sweep an idle driver ran did something.
    ///
    /// Written once per sweep, and only where some slot ran, some identity was
    /// `claimed` by another run, some identity's `onevcs.toml` was
    /// `maintenance-unreadable`, or some identity failed — a sweep on which every
    /// identity answered `no-maintain-command`, `no-slots` or `not-due` writes
    /// nothing. Carries `started_at` and, per identity it records, the `every` it
    /// was maintained on and the sibling's own `outcome` — per slot, what ran, how
    /// it ended and its worktree's `disk` around it — or the `error` that stood in
    /// for one.
    PoolMaintenance,
    /// One live dispatch a host shutdown acted on: what its interrupt was
    /// answered with, and how it ended.
    ///
    /// Labelled with the node, one per dispatch the shutdown found running.
    /// `interrupt` is `delivered`, `no-turn` or `failed` — the three answers
    /// `oneagentgraph interrupt` gives, none of which is a failure — or
    /// `not-asked`, which is the `--force` path, where nothing was asked and no
    /// deadline was waited out. `ended` tells a dispatch that stopped on its own
    /// terms from one the deadline reaped, which is the distinction a later
    /// reader cannot recover from anything else.
    DispatchStopped,
    /// A host shutdown put this run down mid-flight, after its teardown and its
    /// preserving pushes.
    ///
    /// **Not a `run-stopped`.** The run has not ended: nothing was settled, no
    /// claim was released, and no run-end hook fired — `onepipeline adopt` picks
    /// it up again. Carries the scope that selected it, the run's owner, the
    /// grace, the dispatch tallies, the teardown `run-stopped` would have
    /// carried, and one entry per branch the shutdown offered to `onevcs`.
    HostShutdown,
    /// A landed lineage told `onevcs` which earlier attempts it superseded.
    ///
    /// Written when a node lands — publication closeout `merged`, a `settle`
    /// carrying a `landing`, or a relayed `merge-completed` — and its lineage
    /// holds earlier attempts on branches other than the one that landed, and by
    /// `onepipeline supersessions --record` for a run that settled before this
    /// existed. Labelled with nothing but the run; carries the landed `node`, the
    /// `landing` `onevcs` was told, each `superseded` attempt's `node` and
    /// `branch`, and the `failed` ones with the `error` that library answered.
    /// A failure changes nothing about the node's settlement.
    BranchesSuperseded,
    /// An idle maintenance pass retired finished branches, or could not.
    ///
    /// Written by the sweep that runs `pool-maintenance`, once per sweep, and only
    /// where `onevcs::retire_finished` deleted a branch or failed: each `retired`
    /// entry is that library's report of one branch — `identity`, `branch`,
    /// `class`, `proof`, `trigger` — and each `failed` one names the identity, the
    /// branch where the failure was one branch's, and the `error`. A failed pass
    /// never fails the run.
    BranchesRetired,
    /// A lifecycle node's change request was retitled: `node`, the title it
    /// carried `from`, the title it carries `to`, and `by` — `op` for a rework
    /// stating one, `drafter` for the body drafter's `replaced` verdict on a
    /// rework, `retitle` for the op of that name. The node's title in the graph
    /// moves with it.
    ChangeRetitled,
    /// An explicit discovery read and its host-reported cost.
    ReviewCommentsRead,
    /// A rework's publication could not verify that its change request's title
    /// still says what the change does, and left it unchanged: `node`, the
    /// `title` it kept, and the `reason` — the drafting dispatch failed, no body
    /// drafter is configured, or its answer carried no valid `title_check`. A
    /// later `retitle` or `change-retitled` clears it.
    TitleUnverified,
    /// A draft stacked on a change that republished with new commits started
    /// being brought onto it: `node`, each stack parent's branch and the head it
    /// is brought `onto`, and the `cause`.
    NodeRestackStarted,
    /// That restack published: `node`, the `head` its branch stands at, whether
    /// an agent was dispatched to conclude a conflict, and the publication's
    /// `outcome`. The node's ordinary `node-settled` follows.
    NodeRestacked,
    /// A draft's change request was found merged into its root: `node`, `change_url`,
    /// the `commit` it reached the root as, `detected_by` — `readjust`, or
    /// `absorber-landed` with the absorbing node as `via` — and the `trigger` whose
    /// readjustment found it. The node's landing is `landed` from it on.
    NodeLanded,
    /// A draft's change request was merged into another node's branch: `node`, the node
    /// it merged `into`, `change_url` and `commit`. It lands only with that node.
    NodeAbsorbed,
    /// A draft the host closed under its landed parent's deleted branch was reopened on
    /// that branch, restored: `node`, `change_url`, `restored_base`.
    ChangeReopened,
    /// A draft was brought onto its placement after a node it is connected to landed or
    /// was absorbed: `node`, its placement `from` and `to`, the `cause`, its `head`,
    /// whether an agent was dispatched, the `retarget` and its `content`. The node's
    /// ordinary `node-settled` follows.
    NodeReadjusted,
    /// A draft merged into the root carrying unlanded ancestors' work: `node`, `carried`.
    StackLandedOutOfOrder,
    /// A draft's change request was closed without merging: `node`, `change_url`.
    ChangeClosed,
    /// A later read of a draft republished without a check watch: `node`, `head`,
    /// `verdict`.
    NodeChecksRead,
    /// One repository's standings read failed: `repo`, `detail`. Its drafts stay as
    /// they were.
    ReadjustReadFailed,
    /// A reply to one review comment was posted on the host: `node`, `comment`, its
    /// `disposition` — `answered` by a rework's commits or `declined` — the reply's
    /// `url`, and the `commits` its body links.
    ReviewReplyPosted,
    /// A drafting of a rework's replies posted nothing: `node`, the `comments` it
    /// named, its `ending` — `unconfigured`, `failed` or `invalid` — and the `detail`.
    /// The replies stay owed and are drafted again on the next `onepipeline review`.
    ReviewReplyNotDrafted,
    /// A launch passed another driver's claim on its project with `--take-over`.
    ///
    /// Written by `start --take-over` beside its `run-started`, only where the
    /// project's `onepipeline.driver` named a claim; carries that claim whole as
    /// `previous` — its `run`, `host`, `session`, `pid` and `claimed_at`. The run it
    /// names stops at its own next read of the claim — before a publication, or as it
    /// lets go of the project. Entries 119 and 128 of
    /// `docs/contract-divergences.md` record it.
    DriverTakenOver,
    /// A driver found its project claimed by another run, and stopped.
    ///
    /// Written by the driver that read the claim, once, at the read that found
    /// it — at adoption, or at the read it makes immediately before a publication —
    /// carrying the claim it found as `by`. After it the driver dispatches and
    /// publishes nothing, and once its dispatches in flight have settled
    /// unpublished it acknowledges that claim and ends. Entries 119 and 128
    /// record it.
    DriverSuperseded,
    /// A manager landing registered its ownership and subjects with its flow,
    /// before it drafted, forwarded or touched anything. Kept in the landing's
    /// own journal, and mirrored into every run it was associated with.
    LandingRegistered,
    /// A manager landing started drafting its change request's body.
    LandingDrafting,
    /// A manager landing started the linked `onevcs` verb it forwards.
    LandingStarted,
    /// A manager landing's forwarded verb ended with status `0`.
    LandingFinished,
    /// A manager landing's forwarded verb ended non-zero, or its progress could
    /// not be relayed.
    LandingRefused,
    /// A manager landing's process was proved gone with no ending recorded,
    /// written by the reader that proved it.
    LandingDied,
    /// Dispatch scratch was removed at success or on request.
    ScratchRemoved,
    /// Dispatch scratch was measured and kept at a non-success ending or pause.
    ScratchRetained,
    /// A check on a change request this run published failed or ended with no
    /// verdict, required or not, and its one non-blocking `check-failed` surface was
    /// raised: one per (change request, head commit, check), carrying `node`,
    /// `change`, `head`, `check`, `state`, `conclusion`, `required`, `requirement`
    /// and `url`.
    CheckFailed,
    /// The driver stopped following checks still running on a published change
    /// request once onevcs's checks timeout had passed since its publication
    /// returned, and raised its one `checks-unfollowed` surface: `node`, `change`,
    /// `head`, `reason` and `checks`.
    ChecksUnfollowed,
    /// What the store answered when the run's home was marked `done`: entry 134 of
    /// `docs/contract-divergences.md`.
    ///
    /// At most one per run, once the store's `set_project_status` call for the run's
    /// home has finished — written, or failed for good — after the run reached the
    /// success ending. Carries the home's qualified `project`, the `outcome`, the
    /// `status` the store read back, and the failure's `class` and `reason`.
    ///
    /// Last, so adding it moves no earlier variant's place in the order.
    HomeStatus,
    /// A `kind: command` node's command was started: its `command` argv, the `log` its
    /// output is kept in, and its `timeout_seconds` where it has one. Records the node
    /// running; no agent is dispatched for it.
    CommandStarted,
    /// A `kind: command` node's command ended: `ending` (`exited`, `timed-out`,
    /// `cancelled` or `not-started`), its `exit_code` where it exited with one, and how
    /// long it ran. The node's `node-settled` follows it.
    CommandExited,
    /// A guarded node's guard was started: its `guard` argv, the `log` its output is kept
    /// in, and the `timeout_seconds` it is held to. Records the node running; nothing
    /// else is started for it until its verdict.
    GuardStarted,
    /// A guarded node's guard ended: its `verdict` (`needed`, `not-needed` or `failed`),
    /// its `ending` (`exited`, `timed-out`, `cancelled` or `not-started`), its `exit_code`
    /// where it exited with one, and how long it ran. Journalled before any settlement or
    /// dispatch the verdict leads to.
    GuardEvaluated,
    /// A draft its launch reworked in place starts its worker in a new conversation rather
    /// than continuing the one its earlier dispatch held: the `node`, and the `reason` — the
    /// settling run not on this host, its journal naming no dispatch to continue, or `onevcs`
    /// declining the earlier directory in its own words.
    ConversationFresh,
    /// One of the run's launch-recorded hooks was moved onto a replacement by
    /// `onepipeline hook migrate`: the `hook`, the command in force before
    /// (`from`), the replacement (`to`), the operator's `reason`, when (`at`), and
    /// who asked (`author`, `provenance`, and the command `envelope` that carried
    /// it to a driver, where one did). Every later reply, adoption, dispatch and
    /// run-end hook of the run runs the latest one's `to`; `launch.json` is left
    /// as it was launched.
    HookMigrated,
    /// One HTTP request the plan store sent for a store call this run's driver made, which
    /// its backend did not answer: the store's own report of it, as
    /// `onetaskgraph_plugin_api::RequestReport` states it — `source`, `sent_at`, `operation`,
    /// `kind`, `attempt`, `request_bytes`, `response_bytes`, `idle_ms`, `elapsed_ms`,
    /// `outcome` (`rate-limited`, `refused` or `transport-error`; never `answered`),
    /// `http_status` and `error`. A `rate-limited` one is stamped `significance: progress`.
    /// It carries no state change.
    StoreRequestUnanswered,
    /// A dispatch requiring at least one skill located every one in the worktree its
    /// worker is about to start in: the `attempt` its `node-dispatched` records, and per
    /// skill, in the node's authored order, its `name` and onevcs's `link` to the
    /// `SKILL.md` that worker receives. Its payload is [`crate::skills::SkillsLinked`].
    /// It stays in the run's journal: the repository it links may be private.
    SkillsLinked,
    /// A question, proposal, reply or follow-up draft a sealed process sent was held by its
    /// domain's export: `export`, which of the four it was, and `held_by`, the checks that
    /// held it, as a held branch's `node-settled` carries them. Labelled with the sending
    /// node where the sender was a dispatch. It carries no state change.
    SendHeld,
}

impl PipelineKind {
    /// The kind as it appears on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunStarted => "run-started",
            Self::ConcurrentAcknowledged => "concurrent-acknowledged",
            Self::ConcurrentDeferred => "concurrent-deferred",
            Self::NodeReady => "node-ready",
            Self::NodeDispatched => "node-dispatched",
            Self::NodeSettled => "node-settled",
            Self::LandingClosures => "landing-closures",
            Self::HomeStatus => "home-status",
            Self::NodeRequeued => "node-requeued",
            Self::EditCommitted => "edit-committed",
            Self::CommandAccepted => "command-accepted",
            Self::EditRejected => "edit-rejected",
            Self::PlannerSurfaceQueued => "planner-surface-queued",
            Self::PlannerSurfaceDropped => "planner-surface-dropped",
            Self::PlannerSurfaced => "planner-surfaced",
            Self::PlannerReplied => "planner-replied",
            Self::HumanAttested => "human-attested",
            Self::DriverAdopted => "driver-adopted",
            Self::RunStopped => "run-stopped",
            Self::DriverExited => "driver-exited",
            Self::QuietWorker => "quiet-worker",
            Self::NodeHeld => "node-held",
            Self::NodeUnheld => "node-unheld",
            Self::DecisionPending => "decision-pending",
            Self::DecisionCleared => "decision-cleared",
            Self::CrossDagSatisfied => "cross-dag-satisfied",
            Self::UpstreamModified => "upstream-modified",
            Self::CompletionRequested => "completion-requested",
            Self::ReleaseWait => "release-wait",
            Self::ReleaseArrived => "release-arrived",
            Self::ReleaseAdopted => "release-adopted",
            Self::CriterionChecked => "criterion-checked",
            Self::BodyNotDrafted => "body-not-drafted",
            Self::NoteShown => "note-shown",
            Self::RunHookFired => "run-hook-fired",
            Self::RunHookFinished => "run-hook-finished",
            Self::RunHookWithheld => "run-hook-withheld",
            Self::PoolMaintenance => "pool-maintenance",
            Self::DispatchStopped => "dispatch-stopped",
            Self::HostShutdown => "host-shutdown",
            Self::BranchesSuperseded => "branches-superseded",
            Self::BranchesRetired => "branches-retired",
            Self::ChangeRetitled => "change-retitled",
            Self::ReviewCommentsRead => "review-comments-read",
            Self::TitleUnverified => "title-unverified",
            Self::NodeRestackStarted => "node-restack-started",
            Self::NodeRestacked => "node-restacked",
            Self::NodeLanded => "node-landed",
            Self::NodeAbsorbed => "node-absorbed",
            Self::ChangeReopened => "change-reopened",
            Self::NodeReadjusted => "node-readjusted",
            Self::StackLandedOutOfOrder => "stack-landed-out-of-order",
            Self::ChangeClosed => "change-closed",
            Self::NodeChecksRead => "node-checks-read",
            Self::ReadjustReadFailed => "readjust-read-failed",
            Self::ReviewReplyPosted => "review-reply-posted",
            Self::ReviewReplyNotDrafted => "review-reply-not-drafted",
            Self::DriverTakenOver => "driver-taken-over",
            Self::DriverSuperseded => "driver-superseded",
            Self::LandingRegistered => "landing-registered",
            Self::LandingDrafting => "landing-drafting",
            Self::LandingStarted => "landing-started",
            Self::LandingFinished => "landing-finished",
            Self::LandingRefused => "landing-refused",
            Self::LandingDied => "landing-died",
            Self::ScratchRemoved => "scratch-removed",
            Self::ScratchRetained => "scratch-retained",
            Self::CheckFailed => "check-failed",
            Self::ChecksUnfollowed => "checks-unfollowed",
            Self::CommandStarted => "command-started",
            Self::CommandExited => "command-exited",
            Self::GuardStarted => "guard-started",
            Self::GuardEvaluated => "guard-evaluated",
            Self::ConversationFresh => "conversation-fresh",
            Self::HookMigrated => "hook-migrated",
            Self::StoreRequestUnanswered => "store-request-unanswered",
            Self::SkillsLinked => "skills-linked",
            Self::SendHeld => "send-held",
        }
    }

    /// The kind an envelope carries, when it is one of this library's own.
    ///
    /// `None` for anything else, which is every kind a sibling produced: the
    /// merged store holds all three vocabularies and only this one is closed.
    pub fn from_wire(kind: &EventKind) -> Option<Self> {
        // Looked up rather than scanned for: the fold asks this of every record, and a
        // sibling's kind, the most numerous by far, is none of them.
        static BY_WIRE: OnceLock<std::collections::HashMap<&'static str, PipelineKind>> =
            OnceLock::new();
        BY_WIRE
            .get_or_init(|| {
                // Reversed, so where two kinds were spelled alike the first would win.
                PIPELINE_KINDS
                    .iter()
                    .rev()
                    .map(|candidate| (candidate.as_str(), *candidate))
                    .collect()
            })
            .get(kind.0.as_str())
            .copied()
    }
}

impl std::fmt::Display for PipelineKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<PipelineKind> for EventKind {
    fn from(kind: PipelineKind) -> Self {
        Self(kind.as_str().to_string())
    }
}

/// Every kind, for the lookup above and for the contract's own list.
pub const PIPELINE_KINDS: &[PipelineKind] = &[
    PipelineKind::RunStarted,
    PipelineKind::ConcurrentAcknowledged,
    PipelineKind::ConcurrentDeferred,
    PipelineKind::NodeReady,
    PipelineKind::NodeDispatched,
    PipelineKind::NodeSettled,
    PipelineKind::LandingClosures,
    PipelineKind::HomeStatus,
    PipelineKind::NodeRequeued,
    PipelineKind::EditCommitted,
    PipelineKind::CommandAccepted,
    PipelineKind::EditRejected,
    PipelineKind::PlannerSurfaceQueued,
    PipelineKind::PlannerSurfaceDropped,
    PipelineKind::PlannerSurfaced,
    PipelineKind::PlannerReplied,
    PipelineKind::HumanAttested,
    PipelineKind::DriverAdopted,
    PipelineKind::RunStopped,
    PipelineKind::DriverExited,
    PipelineKind::QuietWorker,
    PipelineKind::NodeHeld,
    PipelineKind::NodeUnheld,
    PipelineKind::DecisionPending,
    PipelineKind::DecisionCleared,
    PipelineKind::CrossDagSatisfied,
    PipelineKind::UpstreamModified,
    PipelineKind::CompletionRequested,
    PipelineKind::ReleaseWait,
    PipelineKind::ReleaseArrived,
    PipelineKind::ReleaseAdopted,
    PipelineKind::CriterionChecked,
    PipelineKind::BodyNotDrafted,
    PipelineKind::NoteShown,
    PipelineKind::RunHookFired,
    PipelineKind::RunHookFinished,
    PipelineKind::RunHookWithheld,
    PipelineKind::PoolMaintenance,
    PipelineKind::DispatchStopped,
    PipelineKind::HostShutdown,
    PipelineKind::BranchesSuperseded,
    PipelineKind::BranchesRetired,
    PipelineKind::ChangeRetitled,
    PipelineKind::ReviewCommentsRead,
    PipelineKind::TitleUnverified,
    PipelineKind::NodeRestackStarted,
    PipelineKind::NodeRestacked,
    PipelineKind::NodeLanded,
    PipelineKind::NodeAbsorbed,
    PipelineKind::ChangeReopened,
    PipelineKind::NodeReadjusted,
    PipelineKind::StackLandedOutOfOrder,
    PipelineKind::ChangeClosed,
    PipelineKind::NodeChecksRead,
    PipelineKind::ReadjustReadFailed,
    PipelineKind::ReviewReplyPosted,
    PipelineKind::ReviewReplyNotDrafted,
    PipelineKind::DriverTakenOver,
    PipelineKind::DriverSuperseded,
    PipelineKind::LandingRegistered,
    PipelineKind::LandingDrafting,
    PipelineKind::LandingStarted,
    PipelineKind::LandingFinished,
    PipelineKind::LandingRefused,
    PipelineKind::LandingDied,
    PipelineKind::ScratchRemoved,
    PipelineKind::ScratchRetained,
    PipelineKind::CheckFailed,
    PipelineKind::ChecksUnfollowed,
    PipelineKind::CommandStarted,
    PipelineKind::CommandExited,
    PipelineKind::GuardStarted,
    PipelineKind::GuardEvaluated,
    PipelineKind::ConversationFresh,
    PipelineKind::HookMigrated,
    PipelineKind::StoreRequestUnanswered,
    PipelineKind::SkillsLinked,
    PipelineKind::SendHeld,
];

/// The id of a stored artifact.
///
/// This crate's own rather than the bus's, as it is `onevcs`'s: `onemessagebus`
/// 0.4.0 carries an artifact's id as a plain string on [`ArtifactRef`], and a
/// publication's failure evidence names a typed one.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct ArtifactId(pub String);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The envelope this build writes, as a document.
    const GOLDEN: &str = include_str!("../tests/golden/envelope-v2.json");

    /// One this build did **not** write, at the version before the bump.
    const GOLDEN_BEFORE: &str = include_str!("../tests/golden/envelope-v1.json");

    /// The shape this build stamps its own records with, held to a committed
    /// document — through the re-exported types, byte for byte.
    ///
    /// A runs root outlives the build that wrote into it and is read by things
    /// outside this repository, so the envelope is a published document rather
    /// than an internal struct: a field renamed, an optional one becoming an
    /// explicit null, or the version moving without anyone deciding to move it
    /// are all things a consumer finds out about by breaking.
    #[test]
    fn the_envelope_this_build_writes_is_the_committed_golden() {
        let golden: serde_json::Value = serde_json::from_str(GOLDEN).expect("the golden is JSON");
        assert_eq!(
            golden["v"],
            json!(ENVELOPE_VERSION),
            "the golden is not at the version this build writes. Bump ENVELOPE_VERSION and \
             add tests/golden/envelope-v<n>.json together, keeping the older file as the \
             read-compatibility reference"
        );

        let envelope: Envelope = serde_json::from_str(GOLDEN).expect("it parses");
        assert_eq!(envelope.v, ENVELOPE_VERSION);
        assert_eq!(envelope.source, Source::Pipeline);
        assert_eq!(envelope.kind, EventKind("edit-committed".into()));
        assert!(written_at_a_known_version(&envelope));
        assert_eq!(
            serde_json::to_string_pretty(&envelope).expect("it serializes"),
            GOLDEN.trim_end(),
            "the envelope changed shape. Bump ENVELOPE_VERSION, add the golden for the new \
             one, and keep this file as what the older version looked like"
        );
    }

    /// And the one before it still reads, whole, and comes back out unchanged.
    ///
    /// The version bump is a statement about what a **new** record promises, not
    /// a line drawn under the old ones: a v1 journal is the ordinary contents of
    /// a runs root, and this build folds it. It is also not restamped — reading a
    /// record does not make it this build's — so a store round-trips as its
    /// writer wrote it.
    #[test]
    fn the_envelope_version_before_this_one_is_still_read_and_never_restamped() {
        let before: serde_json::Value =
            serde_json::from_str(GOLDEN_BEFORE).expect("the golden is JSON");
        assert_eq!(before["v"], json!(1));
        assert!(
            ENVELOPE_VERSIONS_READ.contains(&1),
            "this build no longer reads the version its committed fixture is written at"
        );

        let envelope: Envelope = serde_json::from_str(GOLDEN_BEFORE).expect("it parses");
        assert!(written_at_a_known_version(&envelope));
        assert_eq!(envelope.v, 1, "a version this build read was rewritten");
        assert_eq!(
            serde_json::to_string_pretty(&envelope).expect("it serializes"),
            GOLDEN_BEFORE.trim_end()
        );

        // And a version nothing has published is not read, which is what makes
        // the set above a statement rather than a comment.
        let ahead: Envelope = serde_json::from_value(json!({
            "v": ENVELOPE_VERSION + 1,
            "ts": "2026-09-09T04:00:00.000Z",
            "stream": "onepipeline-7f3a",
            "seq": 43,
            "source": "pipeline",
            "kind": "edit-committed",
            "labels": {},
            "payload": {},
            "artifacts": []
        }))
        .expect("a newer build's record still parses structurally");
        assert!(!written_at_a_known_version(&ahead));
    }

    /// The version this build writes and the versions it reads are the
    /// registry's answer, not a second table kept here.
    ///
    /// Three statements of one number — the constant a writer stamps, the
    /// vocabulary's write version for the `pipeline` source, and the newest
    /// version the registry this crate constructs reads — so a change that moved
    /// one without the others fails here rather than in a store.
    #[test]
    fn the_registry_answers_the_envelope_versions_this_build_writes_and_reads() {
        let registry = registry();
        assert_eq!(
            registry.read_set(EVENT_ENVELOPE_FAMILY),
            ENVELOPE_VERSIONS_READ.to_vec()
        );
        assert_eq!(
            registry.writes(EVENT_ENVELOPE_FAMILY),
            Some(ENVELOPE_VERSION)
        );
        assert_eq!(Source::Pipeline.write_version(), ENVELOPE_VERSION);
        for version in ENVELOPE_VERSIONS_READ {
            assert_eq!(
                registry.read_at(EVENT_ENVELOPE_FAMILY, *version),
                Read::At(ENVELOPE_VERSION)
            );
        }
        match registry.read_at(EVENT_ENVELOPE_FAMILY, ENVELOPE_VERSION + 1) {
            Read::Unknown(unknown) => {
                assert_eq!(unknown.declared, ENVELOPE_VERSION + 1);
                assert_eq!(unknown.read_set, ENVELOPE_VERSIONS_READ.to_vec());
            }
            Read::At(at) => panic!("a version nothing published was read at {at}"),
        }
    }

    /// The registry a fold asks a record's version of holds the envelope family
    /// exactly as the whole registry does, and nothing beside it.
    #[test]
    fn the_folds_envelope_registry_is_the_whole_registrys_envelope_family() {
        let envelopes = envelope_registry();
        let whole = registry();
        let family: Vec<_> = whole
            .ids()
            .into_iter()
            .filter(|id| id.family() == EVENT_ENVELOPE_FAMILY)
            .collect();
        assert_eq!(envelopes.ids(), family);
        for id in family {
            assert_eq!(envelopes.schema(&id), whole.schema(&id), "{id}");
        }
    }

    /// The optional fields are optional in both directions: absent stays absent
    /// on the wire, and present survives the trip.
    ///
    /// `phase` is the one an envelope declares, and it is the field a store
    /// written before there was a phase depends on: a build that serialized it as
    /// an explicit null would rewrite every such record the first time it read
    /// one back.
    #[test]
    fn an_envelopes_optional_fields_round_trip_and_are_omitted_when_empty() {
        let bare = json!({
            "v": ENVELOPE_VERSION,
            "ts": "2026-09-09T04:00:00.000Z",
            "stream": "onepipeline-7f3a",
            "seq": 1,
            "source": "pipeline",
            "kind": "node-ready",
            "labels": {},
            "payload": {},
            "artifacts": []
        });
        let envelope: Envelope = serde_json::from_value(bare.clone()).expect("it parses");
        assert_eq!(envelope.dimensions.phase, None);
        assert_eq!(serde_json::to_value(&envelope).expect("serializes"), bare);

        let mut with = bare.clone();
        with["phase"] = json!("release");
        let envelope: Envelope = serde_json::from_value(with.clone()).expect("it parses");
        assert_eq!(envelope.dimensions.phase, Some(Phase::Release));
        assert_eq!(serde_json::to_value(&envelope).expect("serializes"), with);

        // The three defaulted containers are the same promise: a record that
        // omitted them reads, and comes back out omitting nothing it carried.
        let minimal = json!({
            "v": ENVELOPE_VERSION,
            "ts": "2026-09-09T04:00:00.000Z",
            "stream": "onepipeline-7f3a",
            "seq": 2,
            "source": "pipeline",
            "kind": "node-ready"
        });
        let envelope: Envelope = serde_json::from_value(minimal).expect("it parses");
        assert!(envelope.payload.is_empty() && envelope.artifacts.is_empty());
        assert_eq!(envelope.labels, Labels::default());
    }
}
