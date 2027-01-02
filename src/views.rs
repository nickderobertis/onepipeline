//! What the read-only views report.
//!
//! The views are the CLI's `runs`, `status`, `host`, `monitor`, `results`,
//! `goals`, `transcript`, and `telemetry`. The one distinction that has cost
//! real supervision time is named here as a type rather than left to prose:
//! whether a run is being driven, and if not, how it stopped being driven.
//!
//! The second is not a type but a rule: **a view never reports an unmeasured
//! thing as a measured nothing.** A dispatch that has named no tool says so; a
//! report this host cannot read says so; a bucket nothing produces is absent.
//!
//! Everything here **reads**. A view opens a run's ledger and its merged event
//! store, probes the recorded driver, and renders — and writes nothing back, so
//! rendering a run never counts as supervising it. Consuming a surface is the
//! channel's job, not a view's.

// llmlint: ignore-block[names_match_behavior] `Parked` reads as a deliberate idle, and
// for a *node* it is one — but this is the *run* liveness verdict, and `PARKED` is the
// word `docs/contract.md` fixes for it ("DRIVER DEAD vs PARKED vs UNDRIVEN"). Renaming it
// would make this crate's views disagree with the contract and with the operators who
// already read that word off them; the collision is exactly what the doc comment below
// exists to disarm. Raise it with the planner who owns the contract, not here.

/// Whether a run is being driven, and if not, why not.
///
/// The three are deliberately distinct. A run whose *driver* died is not lost —
/// its ledger is intact and `onepipeline adopt` attaches a fresh driver to it —
/// while a parked node is a planner's own deliberate idle and nothing to
/// intervene in. Reading one as the other is what this distinction exists to
/// prevent. And a run whose live driver has merely gone quiet is still driven:
/// nothing has proved that driver over, so it is not a run an adoption may take
/// out from under its own work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DriverLiveness {
    /// A driver holds the run and this host has observed it working.
    Driving,
    /// This host has proved the recorded driver process is gone, or the run's own
    /// journal records that driver letting go of it to fire its run-end hook.
    /// Nothing is driving the run; `adopt` is the way back.
    DriverDead,
    /// A live driver that has gone quiet: the driver the record names is not
    /// proved over on this host, and the run's journal has been quiet past
    /// [`parked_after_seconds`] with no decision outstanding.
    ///
    /// **Still driven.** A quiet journal is not a stopped driver — a relay
    /// blocked on a slow dispatch reads exactly like this and then writes again —
    /// so nothing here invites an `adopt`, which would end that live work. An
    /// operator who judges the driver wedged ends it with `stop`.
    Parked,
    /// A *node* the ledger records as started that nothing is driving.
    /// Deliberately not [`Parked`](Self::Parked), which is the state a planner's
    /// own `cancel` produces.
    Undriven,
}
// llmlint: ignore-end[names_match_behavior]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::event::{Envelope, Source};
use crate::filter::EventFilter;
use crate::graph::{self, Landing, NodeStatus};
use crate::journal::PipelineKind;
use crate::ledger::{self, LaunchRecord};
use crate::projection::{MemberLabel, Refusal, RunState, ServiceRecord};
use crate::rendercost::Rendered;
use crate::report::{ActivityText, Truncation, Voice};
use crate::sys;
use crate::vcs::LandingRead;
use crate::verbs::Grouping;

/// A run root a view refused, and the reason it gave.
///
/// Re-exported where the views are, because a rejection is part of what a view
/// reports: a root that was skipped is named on the same output a run is.
pub use crate::ledger::Skipped;

#[path = "views_transcript.rs"]
pub mod transcript;

/// Where one run's durable state lives.
///
/// Re-exported where the views are, because it is the type a consumer already
/// receives on [`RunView::paths`] and could not name — and because
/// [`report_for`](RunPaths::report_for) is how a reader of this run's store
/// resolves the copy [`report::retain`](crate::report::retain) wrote. What the
/// contract promises of it is `run`, `dir`, [`new`](RunPaths::new),
/// [`under`](RunPaths::under), [`reports_dir`](RunPaths::reports_dir), and
/// `report_for`; the segment sanitiser behind the last of those stays private,
/// so a report path is obtained by calling and never by restating.
// llmlint: ignore[invalid_states_unrepresentable] naming the type changes nothing about a run id: `run` is a `String` for the reason `src/ledger.rs`'s file-level suppression states, and `ledger::is_valid_run_id` remains the boundary every externally-supplied id crosses.
pub use crate::ledger::RunPaths;

/// One run, as a bounded listing reads it.
///
/// Re-exported where the views are, because it is a **view**: it answers the
/// questions `runs` and `status` answer, in the structure a consumer building
/// its own listing needs, and at a cost that does not grow with the run's
/// journal. `runs` and `status` given no run **are** this read; the entry points
/// that fold are the detail reads beside them.
///
/// [`NodeLanding`] comes with it because [`RunSummary::landings`] carries one per
/// node, [`NodePreserved`] because [`RunSummary::preserved`] does, and [`LaunchedBy`]
/// because [`RunSummary::launched_by`] does: a field a consumer cannot name is a field it
/// cannot read.
pub use crate::summary::{Listing, NodeLanding, NodePreserved, RunSummary, SUMMARY_SCHEMA_VERSION};

pub use crate::ledger::LaunchedBy;

/// The reading `onepipeline host` renders and `host --json` prints —
/// [`crate::verbs::Host::reading`] — with every type a field of it names, so a
/// consumer can name each one it reads.
pub use crate::freespace::{FreeSpace, FreeSpaceRoot, Role as FreeSpaceRole};
pub use crate::hostview::{
    DispatchRow, Gone, HostReading, ProofWord, SkippedRoot, HOST_READING_SCHEMA_VERSION,
};

/// The plan a run was launched with, read off its own `plan.json`.
///
/// The one loader over [`RunPaths::plan`]: `start` writes that document once and
/// nothing rewrites it, so what this answers is the plan as it was launched — the
/// name a listing labels the project by, the goal, and every node as the planner
/// authored it — and never the graph as edits have since moved it, which is the
/// fold's to say. A consumer holding a run's paths reads the plan through this
/// rather than parsing the file for itself, so the schema it reads it at is this
/// build's [`Plan`](crate::plan::Plan).
///
/// # Errors
///
/// [`Error::Ledger`](crate::Error::Ledger) when the file cannot be read, and
/// [`Error::Invalid`](crate::Error::Invalid), naming the file, when what it holds
/// is not a plan this build reads.
pub fn plan_of(paths: &RunPaths) -> crate::Result<crate::plan::Plan> {
    ledger::read_json(&paths.plan())
}

/// How a run is being driven, read over its **bounded** summary document.
///
/// The listing's own reading, published: `runs` and `status` given no run decide
/// this word for every row out of exactly these inputs — the driver claim the
/// document carries, the run's last write, and the run's own channel, asked now —
/// and a consumer that restated the rule from the document's fields would carry a
/// second run liveness to keep true. It costs what a row costs: one probe of the
/// recorded driver on this host and one read of the channel's queue, and no part
/// of the run's merged event store. The run's channel is found under the runs
/// root this process reads, which is where a listing found the document.
pub fn liveness_of(summary: &RunSummary) -> DriverLiveness {
    Row::of(&ledger::runs_root(), summary).liveness()
}

/// The word `runs` prints for one run, read over its **bounded** summary document.
///
/// The listing's own row word, published: `SETTLED`, a run's `ENDED` ending or
/// `PAUSED`, or else the [`DriverLiveness`] word — decided by the same reading
/// [`liveness_word`] makes over a fold, so the two give one word for one run. It
/// costs what [`liveness_of`] costs, and reads the run's channel under the runs
/// root this process reads, the way that does.
pub fn standing_word_of(summary: &RunSummary) -> &'static str {
    summary_standing_word(&ledger::runs_root(), summary)
}

/// How a run ended: the run-end hook judge's own verdict, read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EndingKind {
    /// Every node is `done`: the success hook's ending.
    Complete,
    /// A node is `failed` or `skipped`: the failure hook's `nodes` reason.
    Failed,
    /// A node is not `done`, none failed or skipped, and nothing is left to
    /// decide: the failure hook's `unfinished` reason.
    Unfinished,
    /// A `stop` was recorded and no driver has adopted the run since: the
    /// failure hook's `stopped` reason.
    Stopped,
}

impl EndingKind {
    /// The word a view prints for a run that ended this way.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Complete => "SETTLED",
            Self::Failed => "ENDED failed",
            Self::Unfinished => "ENDED unfinished",
            Self::Stopped => "ENDED stopped",
        }
    }
}

/// One node that was not `done` when a run ended — as a failure hook is handed it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct EndedNode {
    /// The node's id.
    pub id: String,
    // llmlint: ignore-block[invalid_states_unrepresentable] the status is a word rather than
    // a type because the type it would be, `graph::NodeStatus`, is engine-private, and
    // `docs/contract.md` names `EndedNode { id, status, outcome }` as the whole published
    // surface here — a public status enum would be vocabulary the contract did not ask for.
    // The only constructor is `hooks::unsettled`, which writes `NodeStatus::as_str`, and
    // `graph::tests::the_run_readings_schema_names_every_status_but_done` holds the words
    // below to that enum.
    /// The node's status word.
    #[schemars(extend("enum" = [
        "pending", "ready", "running", "waiting", "blocked", "parked", "cancelled",
        "complete-but-draft", "complete-but-held", "failed", "skipped"
    ]))]
    pub status: &'static str,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The outcome its settlement recorded, or `null` for a node that recorded none.
    pub outcome: Option<String>,
}

// llmlint: ignore-block[invalid_states_unrepresentable] `Ending { kind, nodes }` and
// `Paused { human_actions, blocking_surface }` are the published types exactly as the
// approved contract names them, and their fields are the `--json` document's `ending` and
// `paused` objects that the onepipeline-ui relink and the host's `scripts/follow-ups.sh`
// read; a variant per ending or per decision form would change that wire shape. The only
// constructors are `reading` and `Standing`, which build `nodes` from `hooks::unsettled`
// (empty when every node is `done`) and a `Paused` only where `hooks::verdict` found a
// decision outstanding — a waiting human action or a blocking surface.
/// How a run ended, and every node not `done` when it did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct Ending {
    /// Which ending: the run-end hook judge's verdict.
    pub kind: EndingKind,
    /// Every node not `done`, in plan order — the list a failure hook is handed,
    /// and empty for `complete`.
    pub nodes: Vec<EndedNode>,
}

/// The decision a run nothing is driving is paused on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct Paused {
    /// Each waiting human action, by node id: completed with `attest`, or
    /// retired with a `drop`.
    pub human_actions: Vec<String>,
    /// Whether a blocking planner question is outstanding, answered with `reply`.
    pub blocking_surface: bool,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The word a view prints for a run nothing drives that is paused on a decision.
const PAUSED_WORD: &str = "PAUSED";

/// The version of the document `status <RUN> --json` prints.
const RUN_READING_SCHEMA_VERSION: u32 = 5;

/// Whether a run is driven or ended, as one document a script reads:
/// `onepipeline status <RUN> --json`.
///
/// `ending` and `paused` are never both set, and both are `null` while the run is
/// driven. `schemas/run-reading.schema.json` states the document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[schemars(
    title = "RunReading",
    extend("allOf" = [
        {
            "if": {"properties": {"driven": {"const": true}}},
            "then": {"properties": {"ending": {"type": "null"}, "paused": {"type": "null"}}}
        },
        {
            "anyOf": [
                {"properties": {"ending": {"type": "null"}}},
                {"properties": {"paused": {"type": "null"}}}
            ]
        }
    ])
)]
pub struct RunReading {
    /// Effective opaque labels, including the overlay.
    // llmlint: ignore[invalid_states_unrepresentable] the public reading is the contract's string-to-string map, matching RunSummary and LaunchRecord; launch and overlay deserializers validate keys and values through LabelKey/LabelValue before RunView can serve them, and reading accepts no independent label input. Changing this field's Rust type would change that shared view contract.
    pub labels: BTreeMap<String, String>,
    /// Effective project group; null suppresses grouping.
    // llmlint: ignore[invalid_states_unrepresentable] this is the contract's nullable string view field, matching RunSummary and LaunchRecord; explicit groups and origins are validated with RunGroup at launch and deserialization, and overlays carry RunGroup. The reader only projects those checked records; a new public field type would change the shared view contract.
    pub group: Option<String>,
    /// The version of this document.
    #[schemars(extend("const" = RUN_READING_SCHEMA_VERSION))]
    pub schema_version: u32,
    /// The run.
    pub run_id: String,
    /// What the run is named by wherever the destination is not private: the run id itself
    /// where the linked `onevcs`'s public-output check passes it as metadata bound for a
    /// public destination, over every private identity registered on the host, and
    /// otherwise `run-` followed by the first 12 lowercase hex digits of the SHA-256 of the
    /// run id's UTF-8 bytes. Decided once, at the launch, and kept in its record; a run
    /// whose record holds none reads the same derivation over its id.
    // llmlint: ignore[invalid_states_unrepresentable] a field of the published `RunReading`, which the approved contract fixes as exactly its fields and `schemas/run-reading.schema.json` types as a string; the checked id is `publicid::PublicId` everywhere inside the crate, and `reading` is the only constructor, filling it from `publicid::of_record`, so a public newtype here would add surface the contract does not name and check nothing the crate's own type does not.
    pub public_id: String,
    // llmlint: ignore-block[invalid_states_unrepresentable] these five fields are the
    // `status <RUN> --json` document exactly as the approved contract fixes it — `word` and
    // `liveness` as the printed words, and `driven`, `ending` and `paused` as three fields
    // whose invariants the contract states and `schemas/run-reading.schema.json` encodes —
    // and the onepipeline-ui relink and the host's `scripts/follow-ups.sh` are written
    // against that shape. A discriminated state or new public word enums would change the
    // published surface the contract names. `reading` is the only constructor, building
    // every field from `Standing` and `DriverLiveness`, and
    // `the_run_readings_schema_allows_every_word_this_build_prints` holds the words.
    /// The word `status` and `runs` print for the run.
    #[schemars(extend("enum" = [
        "SETTLED", "ENDED failed", "ENDED unfinished", "ENDED stopped", "PAUSED",
        "ACTIVE", "PARKED", "DRIVER DEAD", "UNDRIVEN"
    ]))]
    pub word: &'static str,
    /// How the run is being driven: the driver-liveness word.
    #[schemars(extend("enum" = ["ACTIVE", "PARKED", "DRIVER DEAD", "UNDRIVEN"]))]
    pub liveness: &'static str,
    /// Whether anything is driving the run.
    pub driven: bool,
    /// How the run ended, or `null` for a run that has not.
    pub ending: Option<Ending>,
    /// The decision the run is paused on, or `null` for a run that is not.
    pub paused: Option<Paused>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Every node of the run's graph, in plan order, with where it has got to.
    pub nodes: Vec<ReadingNode>,
    /// Every command envelope claimed off the run's queue and not answered yet,
    /// in claim order — omitted when there is none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<UnansweredEnvelope>,
    /// Every live note the run's live driver holds in a receiver's inbox — its
    /// envelope already answered, with that note `queued` — in envelope order:
    /// omitted when there is none, and when no driver is live.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inbox: Vec<InboxNote>,
    /// The latest notes answered `queued` that have left their inbox — taken by
    /// a turn, carried, refused, withdrawn or expired — with what each note's own
    /// record says, the same notes the human `status` prints a `note:` line for:
    /// omitted when there is none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answered_notes: Vec<AnsweredNote>,
}

/// One node of a run, as `status <RUN> --json` reads it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct ReadingNode {
    /// The node's id.
    pub id: String,
    // llmlint: ignore-block[invalid_states_unrepresentable] a word rather than a type for
    // `EndedNode::status`'s reason: the type it would be, `graph::NodeStatus`, is
    // engine-private, and `reading` is the only constructor, writing `NodeStatus::as_str`.
    // `graph::tests::the_run_readings_schema_names_every_status_but_done` holds the words
    // below to that enum.
    /// The node's status word.
    #[schemars(extend("enum" = [
        "pending", "ready", "running", "waiting", "blocked", "parked", "cancelled", "done",
        "complete-but-draft", "complete-but-held", "failed", "skipped"
    ]))]
    pub status: &'static str,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The outcome its settlement recorded, or `null` for a node that recorded none.
    pub outcome: Option<String>,
    /// The detail its standing settlement recorded, or `null` for a node with none —
    /// one not yet settled, or settled without one.
    pub detail: Option<String>,
    /// The releases a node held for them still awaits, one per release in the order
    /// its reference rows list them: present exactly on a `complete-but-held` or
    /// `complete-but-draft` node whose settlement names them, and omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awaiting: Option<Vec<AwaitedRelease>>,
    /// Where its standing settlement was made — by this run, or continued from its project's
    /// store and from which run: present on a node that has settled, omitted on one that has
    /// not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
    // llmlint: ignore[invalid_states_unrepresentable] node ids, the plain `String` `id` above is, copied from the node's own validated `deps`.
    /// Each of its dependencies, in the order the node names them, whose result changed since
    /// the node last settled `done` before this run — a dependency settled again by any run
    /// since, one that ended before this node settled `done` over it included — and every
    /// dependency of a node that never settled `done`. A dependency continued unchanged
    /// from the store is not named. Omitted when none changed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed_dependencies: Vec<String>,
    /// The confidentiality domain the node is sealed in, as its dispatch recorded it:
    /// present on a sealed node once dispatched, omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

/// Where a node's standing settlement was made, as `status <RUN> --json` reads it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct Provenance {
    /// Whether this run settled the node or continued its settlement from the store.
    pub settled: SettledIn,
    /// The run that wrote the settlement: this run's id where it settled here; where it was
    /// continued, the run its stored settlement names — the public id the store carries — or,
    /// for a settlement written before settlements named their run, the run whose claim the
    /// launch read. Omitted where neither names one.
    // llmlint: ignore[invalid_states_unrepresentable] a run id, the plain `String` `RunReading::run_id` is; one read off a store was held to `ledger::is_valid_run_id` at that boundary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// Which run settled a node: this one, or one before it whose settlement the launch continued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SettledIn {
    /// A dispatch of this run, or this run's engine, settled it.
    Run,
    /// The launch continued the settlement its project's store held, and dispatched nothing.
    Store,
}

/// One release a held node awaits.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct AwaitedRelease {
    // llmlint: ignore-block[invalid_states_unrepresentable] a repository identity and a
    // release-target name are strings on every surface `onevcs` publishes them on, and
    // these are copied off the `node-settled` record that already carries them so.
    /// The producer's repository identity, its normalized origin.
    pub producer: String,
    /// The release target of it awaited.
    pub target: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// One envelope's live note waiting in a receiver's inbox, as `status <RUN>
/// --json` reads it: the envelope is answered, and its `delivery` is `queued`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct InboxNote {
    /// The channel envelope id — a decimal string in the document.
    #[serde(with = "crate::channel::deliveries::envelope_id")]
    #[schemars(with = "String")]
    pub envelope: u64,
    /// The receiving node and since when its note has waited there, as the run's
    /// live driver last wrote it — `queued`, the one state a note in an inbox has.
    pub delivery: InboxDelivery,
    /// How long it has waited since it was admitted, in whole seconds, as of
    /// this reading.
    pub waited_seconds: u64,
}

/// One note answered `queued` that has left its receiver's inbox, as `status
/// <RUN> --json` reads it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct AnsweredNote {
    /// The channel envelope id — a decimal string in the document.
    #[serde(with = "crate::channel::deliveries::envelope_id")]
    #[schemars(with = "String")]
    pub envelope: u64,
    /// Its 0-based position among the envelope's commands.
    pub index: u32,
    // llmlint: ignore[invalid_states_unrepresentable] a node id, the plain `String` `ReadingNode::id` is, copied from the note command the run's own queue holds.
    /// The node it was sent to.
    pub node: String,
    /// What its own record says became of it, as `status` prints it.
    pub answer: String,
    /// The reason its offer was answered undelivered, in the words the
    /// conversation answered with: present exactly where its record — the note
    /// offered to the receiver's turn and carried to the node's next dispatch
    /// because the conversation answered it undelivered — says so. A note such an
    /// answer left nowhere to go is refused, and its `answer` gives the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undelivered: Option<String>,
}

/// One command envelope claimed off a run's queue with no outcome yet, as
/// `status <RUN> --json` reads it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct UnansweredEnvelope {
    /// The channel envelope id — a decimal string in the document.
    #[serde(with = "crate::channel::deliveries::envelope_id")]
    #[schemars(with = "String")]
    pub envelope: u64,
    /// Where its live note stands, as the run's live driver last wrote it —
    /// omitted where no driver is live, which leaves the envelope to be answered
    /// by the run's next driver, and where the live driver holds no live note of
    /// it or behind one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
}

/// Where one claimed envelope's live note stands — the one type the run's
/// live-delivery sidecar and this reading both carry.
pub use crate::channel::deliveries::{Delivery, InboxDelivery};

/// Each envelope claimed off the run's queue with no outcome, in claim order,
/// with where its live note stands when a driver is live.
///
/// Read together with the driver's liveness, because the sidecar is the live
/// driver's own account: a driver that is gone delivers nothing, so whatever it
/// left behind says nothing, and every such envelope is the next driver's to
/// answer. Of an envelope with several receivers still delivering, the earliest
/// is the one named.
fn unanswered_of(view: &RunView, liveness: DriverLiveness) -> Vec<UnansweredEnvelope> {
    let ids = crate::channel::ChannelState::new(&view.paths).claimed_unanswered();
    let live = (!liveness.is_undriven())
        .then(|| crate::channel::deliveries::LiveDeliveries::read(&view.paths))
        .flatten();
    ids.into_iter()
        .map(|envelope| UnansweredEnvelope {
            envelope,
            delivery: live
                .as_ref()
                .and_then(|live| live.of_envelope(envelope).next().cloned()),
        })
        .collect()
}

/// Each live note the run's live driver holds in a receiver's inbox, from its
/// sidecar — nothing where no driver is live, since a driver that is gone holds
/// no inbox and the next one records an answer for each note it left.
///
/// **Nor one whose every note the journal has already answered.** A driver
/// journals what a receiver made of its notes and only then rewrites the
/// sidecar, so a read between the two finds a note both answered and still
/// queued; the journal is the record, and the note is read as answered.
fn inbox_of(view: &RunView, liveness: DriverLiveness) -> Vec<InboxNote> {
    if liveness.is_undriven() {
        return Vec::new();
    }
    let Some(live) = crate::channel::deliveries::LiveDeliveries::read(&view.paths) else {
        return Vec::new();
    };
    let held: Vec<InboxNote> = live
        .deliveries
        .into_iter()
        .filter_map(|entry| {
            let delivery = entry.delivery.into_inbox()?;
            let InboxDelivery::Queued { since, .. } = &delivery;
            Some(InboxNote {
                envelope: entry.envelope,
                waited_seconds: sys::now_millis().saturating_sub(*since) / 1_000,
                delivery,
            })
        })
        .collect();
    if held.is_empty() {
        return held;
    }
    let channel = crate::channel::ChannelState::new(&view.paths);
    // Off the records the fold keeps whole, as the answered-queued notes below
    // read them: a view opened off the checkpoint carries none of the run's
    // history, and the answer is among what it covers.
    let delivered = crate::withdrawal::readable(&view.state.recalled);
    held.into_iter()
        .filter(|note| !lane_answered(view, &channel, &delivered, note))
        .collect()
}

/// Whether the journal answers every note `note`'s envelope sent its receiver:
/// each delivered or refused. An envelope this reader cannot find is not
/// answered here — the sidecar's word stands.
fn lane_answered(
    view: &RunView,
    channel: &crate::channel::ChannelState,
    delivered: &[(Option<u64>, crate::edits::Operation)],
    note: &InboxNote,
) -> bool {
    let InboxDelivery::Queued {
        node,
        note: standing,
        ..
    } = &note.delivery;
    let Some(sent) = channel.commands_of(note.envelope) else {
        // llmlint: ignore-block[changed_behavior_has_e2e] no verb reaches this arm: the sidecar
        // names only an envelope its driver claimed off the queue, and the queue keeps every
        // envelope it was sent, so it is unreadable only where the channel's files are damaged —
        // and the answer there is the reading every build before this one gave, the sidecar's own.
        return false;
        // llmlint: ignore-end[changed_behavior_has_e2e]
    };
    sent.commands
        .iter()
        .enumerate()
        .filter(|(index, command)| {
            matches!(command, crate::channel::Command::Note { id, .. } if id == node)
                && standing
                    .index
                    .is_none_or(|at| usize::try_from(at).ok() == Some(*index))
        })
        .all(|(index, command)| {
            crate::withdrawal::delivered(
                delivered,
                note.envelope,
                u32::try_from(index).unwrap_or(u32::MAX),
            )
            .is_some()
                || refused_note(&view.state.recalled, note.envelope, index, command).is_some()
        })
}

/// Read one run's ending, its pause, or neither, off its fold.
///
/// The run-end hook judge's own verdict — `hooks::verdict` is
/// the one function the hook and this reading both call — for a run nothing is
/// driving, and nothing for one that is.
pub fn reading(view: &RunView) -> RunReading {
    let _queue = crate::channel::one_command_queue_read();
    let liveness = view.liveness();
    let statuses = view.state.statuses();
    let standing = Standing::of_parts(view, liveness, &statuses);
    let (ending, paused) = match &standing.reached {
        Reached::Ended(kind) => (
            Some(Ending {
                kind: *kind,
                nodes: crate::hooks::unsettled(&view.state, &statuses),
            }),
            None,
        ),
        Reached::Paused(paused) => (None, Some(paused.clone())),
        Reached::Neither => (None, None),
    };

    let inbox = inbox_of(view, liveness);
    RunReading {
        labels: view.launch.labels.clone(),
        group: view.launch.group.clone(),
        schema_version: RUN_READING_SCHEMA_VERSION,
        run_id: view.paths.run.clone(),
        public_id: crate::publicid::of_record(&view.launch).into_string(),
        word: standing.word(),
        liveness: liveness.as_str(),
        driven: !liveness.is_undriven(),
        ending,
        paused,
        nodes: reading_nodes(view, &statuses),
        unanswered: unanswered_of(view, liveness),
        answered_notes: answered_notes(view, &inbox).1,
        inbox,
    }
}

/// Every node of the graph, in plan order, as the reading lists it.
///
/// A node's detail and what it awaits are read off its **standing** settlement —
/// its latest `node-settled`, for a node whose status is one a settlement put it
/// in — so a node re-dispatched since is not reported with the words of the
/// settlement it has left. Both are the fold's, [`RunState::settled_details`] and
/// [`RunState::settled_awaiting`], so a reading resumed from the run's checkpoint
/// quotes a settlement the checkpoint covers. `awaiting` is read as data off that
/// record, never off the detail sentence, and only for a node that is still
/// awaiting a release.
fn reading_nodes(view: &RunView, statuses: &BTreeMap<String, NodeStatus>) -> Vec<ReadingNode> {
    view.state
        .graph
        .iter()
        .map(|node| {
            let status = statuses
                .get(&node.id)
                .copied()
                .unwrap_or(NodeStatus::Pending);
            let standing = !matches!(
                status,
                NodeStatus::Pending | NodeStatus::Ready | NodeStatus::Running
            );
            ReadingNode {
                id: node.id.clone(),
                status: status.as_str(),
                outcome: view.state.outcomes.get(&node.id).cloned(),
                detail: standing.then(|| settled_detail(view, &node.id)).flatten(),
                awaiting: (standing && status.awaits_release())
                    .then(|| view.state.settled_awaiting.get(&node.id).cloned())
                    .flatten(),
                provenance: standing.then(|| provenance_of(view, &node.id)).flatten(),
                changed_dependencies: changed_dependencies(view, node),
                domain: view
                    .state
                    .activity
                    .get(&node.id)
                    .and_then(|activity| activity.domain.clone()),
            }
        })
        .collect()
}

/// Where `node`'s standing settlement was made, or `None` for a node with none.
///
/// Continued where the run's launch journalled the store's settlement for it and the run has
/// dispatched nothing for it since; settled here otherwise.
fn provenance_of(view: &RunView, node: &str) -> Option<Provenance> {
    let settled = view.state.board_settlements.get(node)?;
    let continued = (!view.state.dispatched_nodes.contains(node))
        .then(|| {
            view.state.recalled.iter().rev().find_map(|event| {
                (event.source == crate::event::Source::Pipeline
                    && event.labels.node.as_deref() == Some(node)
                    && crate::journal::PipelineKind::from_wire(&event.kind)
                        == Some(crate::journal::PipelineKind::NodeSettled))
                .then(|| event.payload.get("continued"))
                .flatten()
            })
        })
        .flatten();
    Some(match continued {
        Some(from) => Provenance {
            settled: SettledIn::Store,
            run: settled
                .get(crate::payload::SETTLED_RUN)
                .or_else(|| from.get("run"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        },
        None => Provenance {
            settled: SettledIn::Run,
            run: Some(view.paths.run.clone()),
        },
    })
}

/// Each dependency of `node` whose result is not the one its last `done` settlement before
/// this run consumed, in the order the node names them: read against what the launch recorded
/// of the node's stored `inputs`, with every dependency changed for a node it recorded none
/// for, and a dependency's result the `run` its standing settlement in this run names.
fn changed_dependencies(view: &RunView, node: &crate::plan::Node) -> Vec<String> {
    let consumed = view
        .launch
        .inputs
        .get(&crate::engine::lineage_root(&view.state, &node.id));
    node.deps
        .iter()
        .filter(|dep| {
            let now = crate::engine::result_of(&view.state, dep);
            consumed
                .and_then(|consumed| consumed.get(&crate::engine::lineage_root(&view.state, dep)))
                != Some(&now)
        })
        .cloned()
        .collect()
}

/// Ordered by id, as the summary document records them, so a fold and a listing
/// row name a paused run's actions in one order.
fn waiting_nodes(statuses: &BTreeMap<String, NodeStatus>) -> Vec<String> {
    statuses
        .iter()
        .filter(|(_, status)| **status == NodeStatus::Waiting)
        .map(|(id, _)| id.clone())
        .collect()
}

/// What a run has reached: an ending — only once nothing drives it — a pause on a decision,
/// whether its driver let go there or, retained, waits there on it, or neither.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reached {
    /// It ended, this way.
    Ended(EndingKind),
    /// It is paused on this decision.
    Paused(Paused),
    /// It is driven, or its driver went while it had work it could move — or it
    /// has no graph.
    Neither,
}

impl Reached {
    /// Read off the statuses a graph holds, for a run driven or not.
    ///
    /// The run-end hook judge's [`verdict`](crate::hooks::verdict), behind the
    /// two things only a reader asks: a recorded stop is the run's ending whatever
    /// else it holds, unless the graph is complete; and a node that is ready,
    /// running or a draft is work the driver went while it could still move — a
    /// crash, not an ending and not a pause.
    ///
    /// `decision` names what a paused run is held on, and is asked only of one.
    fn of(
        driven: bool,
        present: &std::collections::BTreeSet<NodeStatus>,
        stop_recorded: bool,
        decision_outstanding: impl FnOnce() -> bool,
        decision: impl FnOnce() -> Paused,
    ) -> Self {
        let verdict = crate::hooks::verdict(present, decision_outstanding);
        let movable = present.iter().any(|status| {
            matches!(status, NodeStatus::Ready | NodeStatus::Running) || status.awaits_release()
        });
        // A driven run has not ended, and is paused exactly where its driver has nothing to do
        // but wait on the decision: a retained driver waits there rather than letting go.
        if driven {
            return match verdict {
                crate::hooks::Verdict::Paused if !movable => Self::Paused(decision()),
                _ => Self::Neither,
            };
        }
        match verdict {
            crate::hooks::Verdict::Success => Self::Ended(EndingKind::Complete),
            _ if stop_recorded => Self::Ended(crate::hooks::ReasonKind::Stopped.ending()),
            _ if movable => Self::Neither,
            crate::hooks::Verdict::Paused => Self::Paused(decision()),
            crate::hooks::Verdict::NotEnded => Self::Neither,
            crate::hooks::Verdict::Failure(kind) => Self::Ended(kind.ending()),
        }
    }
}

/// What says a run is being **watched**, and what a reader makes of it now.
///
/// Re-exported where the views are, because deciding whether anything is watching
/// a run is a read of the same kind as deciding whether anything is driving it —
/// and a consumer that cannot name the record cannot render a run's watchers.
/// [`Watchers::of`] is how the records are reached: the directory they sit in
/// stays private, so a reader asks rather than composing a path.
///
/// The asymmetry is **inverted** against [`DriverLiveness`], deliberately, and
/// `src/watchers.rs` states why: for a driver the worse error is reporting live
/// work as dead, and for a watch it is reporting a run as watched while nothing is
/// watching it.
pub use crate::watchers::{
    Watch, WatchStanding, WatchTerms, WatcherRecord, Watchers, WATCHER_SCHEMA_VERSION,
    WATCH_TERMS_SCHEMA_VERSION,
};

/// One run's timing and usage, with a breakdown that sums exactly to its wall
/// clock.
///
/// Re-exported here because [`RunSummary::timing`] carries one: the summary
/// **references** this type rather than restating its fields, so there is one
/// declaration of what a run's clock is rather than two to drift apart — and a
/// field a consumer cannot name is a field it cannot read. The five types are
/// what one document is made of, and `telemetry [--breakdown]` renders exactly
/// this.
pub use crate::telemetry::{Bucket, BucketName, Party, RunTelemetry, Usage};

/// One settlement write-back projection attempt, as a run records it.
///
/// Re-exported where the views are, because it is read the way a view is: what a run's
/// projections carried, how each ended and what it spent, off the run's own directory rather
/// than off a store. The nine types beside it are what one line is made of — a field a
/// consumer cannot name is a field it cannot read — and entry 73 of
/// `docs/contract-divergences.md` is the one statement of the line's shape.
pub use crate::writeback::{
    FailureClass, ProjectionActions, ProjectionCalls, ProjectionEnded, ProjectionFailure,
    ProjectionRecord, ProjectionScope, StoreCall, UpdatedField, WholeBecause,
};

/// How long a live driver's run may be quiet before it is reported
/// [`Parked`](DriverLiveness::Parked).
///
/// The default planner-update interval: a run that has not written, surfaced,
/// or dispatched for a whole interval is not merely between turns.
pub const DEFAULT_PARKED_AFTER_SECONDS: u64 = 1_800;

/// The environment variable that moves that threshold.
pub const PARKED_AFTER_ENV: &str = "ONEPIPELINE_PARKED_AFTER_SECONDS";

/// How a node whose dispatch a `stop` ended is reported.
///
/// One phrasing, in the two views that report an in-flight node, because they
/// are read together and a run that says two things about one node is a run
/// nobody trusts. It says what happened to the *worker* rather than what the
/// node produced: a stop ends the run's whole dispatch tree, and the process
/// that would have settled the node was in that tree — so the last thing the
/// record holds for it is that it started, and a reader with nothing else to go
/// on takes that for a node that produced nothing.
const ENDED_BY_THE_STOP: &str = "worker ended when the run was stopped";

/// How the same node reads when nothing established what became of its worker.
///
/// It has to be a different sentence: the worker is very likely still running,
/// and "ended" there is the false completion `stop` itself refuses to report.
const OUTLIVED_THE_STOP: &str = "worker may still be running: the stop could not reach it";

/// What a run's own record says a host shutdown did to it, where one stands.
///
/// The last `host-shutdown`, with the `dispatch-stopped` records beside it, and
/// **nothing if a `driver-adopted` follows**: an adoption is what takes the run
/// up again, so a run adopted since was shut down and then resumed, and calling
/// it shut down would send an operator to intervene in work that is running.
/// The same rule [`RunState::stop_recorded`] keeps for a stop, read off the
/// merged store rather than folded, because the two views that answer for it are
/// the two that already hold it.
struct HostShutdown {
    /// When the shutdown was recorded, in epoch milliseconds, or `None` for a
    /// timestamp this build cannot place — which is left out rather than guessed.
    at: Option<u64>,
    /// What became of each dispatch it acted on, by node — decoded through the
    /// record's registered payload, or `None` for a record that does not decode.
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the node id exactly as the record's `labels.node` carries it and as every other per-node map of a run is — `RunState::sessions`, `branches` and `landings` among them — and looked up only with a graph node's own `id`, so a node newtype here alone would be a conversion at one call site rather than a narrower set of values.
    dispatches: BTreeMap<String, Option<crate::payload::DispatchStopped>>,
    /// What became of each branch it offered to `onevcs`, by identity and branch
    /// together, or `None` where the `host-shutdown` record itself does not
    /// decode. The identity is part of the key because two repositories may carry
    /// one branch name, and what became of it in one says nothing of the other.
    branches: Option<BTreeMap<(String, String), crate::payload::PreservedWord>>,
}

/// Whether this run is still awaiting adoption after a host shutdown.
pub(crate) fn host_shutdown(view: &RunView) -> bool {
    HostShutdown::of(view).is_some()
}

impl HostShutdown {
    /// The shutdown this run is under, or `None` for a run that is not.
    ///
    /// Each record is read through the payload type its kind is registered
    /// under, which is the boundary a journal line crosses. One that does not
    /// decode is **not** dropped and not defaulted: the kind alone says a
    /// shutdown happened, and what it did is then said to be unreadable rather
    /// than guessed at.
    fn of(view: &RunView) -> Option<Self> {
        let decoded = |payload: &serde_json::Map<String, serde_json::Value>| {
            serde_json::Value::Object(payload.clone())
        };
        // A shutdown writes its `dispatch-stopped` records and then its
        // `host-shutdown`, so the records since the last `host-shutdown` are the
        // next one's — and a later shutdown's dispatches replace an earlier's
        // whole, rather than a node the second found nothing live for reading as
        // what the first did to it.
        let mut pending = BTreeMap::new();
        let mut dispatches = BTreeMap::new();
        let mut found: Option<(&str, Option<crate::payload::HostShutdown>)> = None;
        // Over the records the fold keeps whole, which hold every one of the three
        // kinds read here: a run's history is not read for a shutdown it has had
        // at most a few of.
        for event in &view.state.recalled {
            match PipelineKind::from_wire(&event.kind) {
                Some(PipelineKind::DriverAdopted) => {
                    pending.clear();
                    dispatches.clear();
                    found = None;
                }
                Some(PipelineKind::DispatchStopped) => {
                    if let Some(node) = event.labels.node.as_deref() {
                        pending.insert(
                            node.to_string(),
                            serde_json::from_value(decoded(&event.payload)).ok(),
                        );
                    }
                }
                Some(PipelineKind::HostShutdown) => {
                    dispatches = std::mem::take(&mut pending);
                    found = Some((
                        &event.ts,
                        serde_json::from_value(decoded(&event.payload)).ok(),
                    ));
                }
                _ => {}
            }
        }
        let (at, recorded) = found?;
        Some(Self {
            at: crate::projection::millis_of(at),
            dispatches,
            branches: recorded.map(|recorded| {
                recorded
                    .branches
                    .into_iter()
                    .map(|row| ((row.identity, row.branch), row.result))
                    .collect()
            }),
        })
    }

    /// The run-level line: that it was a host shutdown rather than a stop, when,
    /// and the verb that resumes it.
    fn line(&self, run: &str) -> String {
        format!(
            "  HOST SHUTDOWN: this run was put down by a host shutdown{}; it has not ended \
             and nothing was settled by it — onepipeline adopt {run} resumes it\n",
            self.at
                .map(|at| format!(
                    " {} ago",
                    crate::telemetry::duration(sys::now_millis().saturating_sub(at))
                ))
                .unwrap_or_default()
        )
    }

    /// What became of one node's dispatch, in the words the shutdown recorded.
    fn became_of(&self, node: &str) -> String {
        use crate::payload::{DispatchEndingWord as E, InterruptWord as I};
        match self.dispatches.get(node) {
            None => "no live dispatch when the host shutdown ran".to_string(),
            Some(None) => "its dispatch-stopped record could not be read".to_string(),
            Some(Some(stopped)) => format!(
                "worker {} by the host shutdown (interrupt {})",
                match stopped.ended {
                    E::Graceful => "graceful",
                    E::Killed => "killed",
                    E::StillRunning => "still-running",
                },
                match stopped.interrupt {
                    I::Delivered => "delivered",
                    I::NoTurn => "no-turn",
                    I::Failed => "failed",
                    I::NotAsked => "not-asked",
                }
            ),
        }
    }

    /// Whether one branch reached its origin, in the shutdown's own words, in
    /// every repository the shutdown recorded that branch name for.
    ///
    /// A node's plan names its repository by whatever spelling the plan used,
    /// and the record carries the identity `onevcs` resolved that to; this
    /// build cannot resolve one into the other, so a name the shutdown recorded
    /// in several repositories is answered for each of them by identity rather
    /// than with one verdict that may belong to another repository's branch.
    fn reached_its_origin(&self, branch: &str) -> String {
        let Some(branches) = &self.branches else {
            return "unknown: the host-shutdown record could not be read".to_string();
        };
        let recorded: Vec<(&str, crate::payload::PreservedWord)> = branches
            .iter()
            .filter(|((_, name), _)| name == branch)
            .map(|((identity, _), result)| (identity.as_str(), *result))
            .collect();
        match recorded.as_slice() {
            [] => {
                "not offered to a preserving push, so nothing says it is on an origin".to_string()
            }
            [(_, result)] => preserved_words(*result).to_string(),
            several => format!(
                "recorded under this name in {} repositories — {}",
                several.len(),
                several
                    .iter()
                    .map(|(identity, result)| format!("{identity}: {}", preserved_words(*result)))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        }
    }
}

/// What one preserving push's answer means for whether its branch is on an
/// origin.
const fn preserved_words(result: crate::payload::PreservedWord) -> &'static str {
    use crate::payload::PreservedWord as P;
    match result {
        P::Pushed => {
            "on its origin unproven: pushed without that repository's own hook or merge path \
             having run"
        }
        P::AlreadyOnOrigin => "already on its origin at this commit",
        P::NoRemote => "not on any origin: this identity has none to push to",
        P::Refused => "not on its origin: the preserving push was refused",
    }
}

/// Which of the two a stopped run's in-flight node gets.
fn became_of_the_worker(state: &crate::projection::RunState) -> &'static str {
    match state.stop {
        crate::projection::StopState::WorkersUndetermined => OUTLIVED_THE_STOP,
        _ => ENDED_BY_THE_STOP,
    }
}

/// Whether the run's **observer** graph is still watching, and if not, why not.
///
/// Beside [`DriverLiveness`] rather than inside it: the two are about different
/// processes and a run can be in any pairing of them, and a live driver
/// executing unwatched is the state this exists to report. Private, because
/// `docs/contract.md` names the driver tier and this is a rendering beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ObserverLiveness {
    /// The launch named an observer graph and nothing says its run has ended.
    Watching,
    /// The launch named one and this host can prove that graph run is over. The
    /// run is executing with nothing watching it — for now: a driver that
    /// notices starts another, so this is what the window between them reads as.
    ObserverDead,
    /// The launch named one, its driver has stopped starting another, and the
    /// record says why. Nothing is watching this run and nothing is going to,
    /// which is the state an operator has to act on rather than wait out.
    ObserverNotRestarted,
    /// The launch named no observer graph at all — the shipped default, since no
    /// agent is required to execute a plan. Nothing is watching this run either,
    /// and nothing ever was: a different fact, and a different fix.
    Unobserved,
}

impl ObserverLiveness {
    /// The word a view prints beside the driver tier. Nothing for an observer
    /// doing its job — which is the verdict [`observer_suffix`] renders as no
    /// suffix at all rather than by printing this.
    fn as_str(self) -> &'static str {
        match self {
            Self::Watching => "",
            Self::ObserverDead => "OBSERVER DEAD",
            Self::ObserverNotRestarted => "OBSERVER NOT RESTARTED",
            Self::Unobserved => "NO OBSERVER",
        }
    }
}

/// Whether anything is watching this run.
///
/// The launch record answers the first half — whether there is an observer at
/// all — and names the graph run whose own liveness is the second, which
/// [`agentgraph::graph_run_ended`] decides and documents.
///
/// [`agentgraph::graph_run_ended`]: crate::agentgraph::graph_run_ended
fn observer_liveness(launch: &LaunchRecord) -> ObserverLiveness {
    watching(
        launch.observer_graph(),
        &launch.graph_run,
        &launch.observer_ending,
        &launch.run_id,
    )
}

/// The same verdict, over the three things a record says about the observer.
///
/// Taken apart from the record because two documents carry them — the launch
/// record, and the summary document a listing reads instead of it — and one
/// reading over both is what stops a run reading `NO OBSERVER` on one view and
/// `ACTIVE` on the other.
fn watching(graph: Option<&str>, graph_run: &str, ending: &str, run: &str) -> ObserverLiveness {
    if graph.is_none() {
        return ObserverLiveness::Unobserved;
    }
    // The driver's own account first, because it is the stronger evidence: a
    // driver that has stopped starting another observer *knows* the run will not
    // be watched again, where the probe below reports only what this host can
    // prove and answers everything else with "still watching".
    if !ending.is_empty() {
        return ObserverLiveness::ObserverNotRestarted;
    }
    if crate::agentgraph::graph_run_ended(graph_run, run) {
        return ObserverLiveness::ObserverDead;
    }
    ObserverLiveness::Watching
}

impl DriverLiveness {
    /// The word a view prints for this verdict.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Driving => "ACTIVE",
            Self::DriverDead => "DRIVER DEAD",
            Self::Parked => "PARKED",
            Self::Undriven => "UNDRIVEN",
        }
    }

    /// Whether this verdict means nothing is driving the run.
    ///
    /// [`DriverDead`](Self::DriverDead) and [`Undriven`](Self::Undriven), and
    /// never [`Parked`](Self::Parked): a quiet driver that is still alive is still
    /// driving, and `adopt` is the way back only from the two that are not.
    pub fn is_undriven(self) -> bool {
        // llmlint: ignore[changed_behavior_has_e2e] no verb can produce `Undriven`: nothing in this crate constructs it as a run's verdict, so no journey through the binary reaches this arm, and it exists for a consumer of the published enum — which is why `driver::tests::an_undriven_run_is_the_settlement_a_planner_must_intervene_in` holds it through that public API. The `Parked` and `DriverDead` arms are driven end to end in `tests/e2e/driver.rs`, `cancellation.rs` and `watch.rs`.
        matches!(self, Self::DriverDead | Self::Undriven)
    }
}

/// How long a launch may be silent before it is reported parked.
pub fn parked_after_seconds() -> u64 {
    std::env::var(PARKED_AFTER_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_PARKED_AFTER_SECONDS)
}

/// Whether a **decision point** is outstanding, in either of the two forms one
/// takes: a ready human action nobody has attested, or a blocking surface nobody
/// has answered.
///
/// The one question every verdict about a stalled run asks, so the settlement and
/// the liveness verdict cannot disagree about the same run — a run reported
/// `PARKED` tells an operator its driver may be wedged and offers `stop`, and
/// doing that to a run whose next move is already sitting in a planner's queue
/// costs the work it holds for nothing.
pub fn decision_outstanding(state: &RunState, paths: &RunPaths) -> bool {
    state.awaiting_human_action() || blocking_surface(paths)
}

/// Whether a blocking surface is outstanding, read or not.
///
/// Unread counts. A question nobody has looked at is still a question the run is
/// waiting on, and a verdict that ignored it would report the run as abandoned —
/// sending an operator to intervene in a run whose next move is already sitting
/// in their own queue.
///
/// A surface nobody is waiting on does not count, and it is the one case where
/// the reasoning above runs out: the reader that asked the question has gone, so
/// there is no next move sitting in anybody's queue, and a run reported as
/// waiting for a planner would wait for ever.
///
/// **Neither does one a reply has already answered.** A question is answered on
/// the reply log, and releasing the pending slot is what a verdict additionally
/// does — so a question answered while nobody had claimed it is still sitting in
/// `waiting`, and a reconciler finding answered by the very edit it asked for is
/// exactly that case. Counting it would report a decision the run is held on
/// after the thing it asked for is on the graph, which is what
/// `watch --until surface` returned on for the rest of the run.
pub(crate) fn blocking_surface(paths: &RunPaths) -> bool {
    blocking_surface_past(paths, &std::collections::BTreeSet::new())
}

/// [`blocking_surface`], leaving out the surfaces whose ids are in `earlier`: those
/// a cursored watch already reported before its cursor.
pub(crate) fn blocking_surface_past(
    paths: &RunPaths,
    earlier: &std::collections::BTreeSet<u64>,
) -> bool {
    let channel = crate::channel::ChannelState::new(paths);
    let queue = channel.queue();
    let standing = || {
        queue
            .waiting
            .iter()
            .chain(queue.pending.iter())
            .filter(|surface| {
                surface.blocking && !surface.abandoned && !earlier.contains(&surface.id)
            })
    };
    // The reply log is read only where something is standing, so a run with no
    // blocking surface pays one queue read per poll rather than two files.
    if standing().next().is_none() {
        return false;
    }
    let answered = channel.answered();
    standing().any(|surface| {
        !surface
            .correlation
            .as_ref()
            .is_some_and(|correlation| answered.contains(correlation))
    })
}

/// Whether a run is being driven, and if not, why not.
///
/// Every unreadable input resolves toward "still working", so a busy driver is
/// never misreported: one live process, one fresh surface, or one recent ledger
/// write is enough to keep it reported as running. A pid recorded on another
/// host is exactly such an unknown — a pid means nothing across machines — so a
/// run another driver is holding reads as the live work it is.
///
/// **A record that names no driver at all is that same unknown.** A record
/// written before those keys existed defaults to pid `0` on a nameless host, and
/// a reader that probed `0` would prove the absence it was handed and report
/// `DRIVER DEAD` over a run it knows nothing about — so the pid and the host are
/// each read through the accessor that turns the record's silence back into
/// silence rather than into an answer.
///
/// **A recorded stop is decisive only until a driver adopts the run.** The fold
/// clears it at `driver-adopted` — see `RunState::stop` — because the stop was
/// evidence about the driver it ended, and the record the adoption rewrote names
/// the one driving the run now. So a run stopped and then adopted is judged here
/// like any other, by that driver, and a run stopped and never adopted still reads
/// as stopped.
pub fn liveness(launch: &LaunchRecord, state: &RunState, paths: &RunPaths) -> DriverLiveness {
    driver_liveness(
        state.stop_recorded()
            || let_go(
                launch.recorded_host(),
                launch.driver_pid(),
                state.let_go_by.as_ref(),
                paths,
            ),
        launch.recorded_host(),
        launch.driver_pid(),
        launch.driver_stamp(),
        state.last_write_at,
        state.awaiting_human_action(),
        paths,
    )
}

/// Whether the driver a record names is the one a run's journal records letting
/// go of the run, and that driver has released it.
///
/// That driver can still be a live process once it has let go — awaiting its
/// run-end hook, or finishing its watch — and it holds nothing then. So it is
/// matched by what the journal stamped — the host and pid of the stream that
/// wrote the record — against the claim the record makes, and a driver that
/// adopted the run since is a different claim.
///
/// **And by the lock.** A driver journals its scratch record inside its final
/// handover, *before* it releases the ownership lock, so the record alone names
/// a driver that still holds the run: read as let go there, the run reads as
/// nothing driving it, and an adoption made on that word is refused by the lock
/// it cannot take — or a fault arranged on the lock is removed by the release
/// that follows. Only once the lock no longer names that driver has it let go.
pub(crate) fn let_go(
    recorded_host: Option<&str>,
    pid: Option<std::num::NonZeroU32>,
    let_go_by: Option<&crate::projection::DriverClaim>,
    paths: &RunPaths,
) -> bool {
    match (recorded_host, pid) {
        (Some(host), Some(pid))
            if let_go_by.is_some_and(|claim| claim.is(Some(host), Some(pid))) =>
        {
            !ledger::lock_may_be_held_by(paths, host, pid.get())
        }
        _ => false,
    }
}

/// The same verdict, over the six things a record says and the run's own
/// channel.
///
/// Taken apart from the fold for the reason [`watching`] is: the bounded
/// listing reads these six off a summary document rather than off a whole
/// merged store, and a second implementation of this reading is a second run
/// liveness to keep true.
///
/// The pid is read with the stamp beside it, through the same
/// [`sys::claim_on`] a stop aims by; read alone it called a reissued pid a
/// live driver.
///
/// `undriven_by_record` is what the run's own record already says without asking
/// the host: a stop was recorded, or the driver the record names let go of the
/// run to fire its run-end hook — that driver is not driving, however alive it
/// is. See [`let_go`].
fn driver_liveness(
    undriven_by_record: bool,
    recorded_host: Option<&str>,
    pid: Option<std::num::NonZeroU32>,
    started: Option<&str>,
    last_write_at: Option<u64>,
    awaiting_human_action: bool,
    paths: &RunPaths,
) -> DriverLiveness {
    if undriven_by_record {
        return DriverLiveness::DriverDead;
    }
    if driver_claim_is_over(recorded_host, pid, started) {
        return DriverLiveness::DriverDead;
    }
    // A live pid is ownership, not progress.
    //
    // A run holding an outstanding decision point is *waiting*, not parked: the
    // loop that would be writing is deliberately holding a subtree back until a
    // person answers, and a driver reported dead there sends an operator to
    // intervene in work that is doing exactly what it should.
    // A dispatch member's heartbeat is activity a quiet run is judged by, as it was
    // when every beat was journalled; it is kept beside the journal now.
    let last_write_at = crate::heartbeat::last_write_with_beats(paths, last_write_at);
    if quiet_past_parked(last_write_at) && !(awaiting_human_action || blocking_surface(paths)) {
        return DriverLiveness::Parked;
    }
    DriverLiveness::Driving
}

/// Whether the driver a record names is proved, on this host, to be over.
///
/// A pid recorded on another host means nothing here, so it is never over.
/// Apart from [`driver_liveness`] because a watch asks it between reads: a
/// driver ending moves no file, so what a wait watches for has to ask the host.
pub(crate) fn driver_claim_is_over(
    recorded_host: Option<&str>,
    pid: Option<std::num::NonZeroU32>,
    started: Option<&str>,
) -> bool {
    recorded_host == Some(sys::hostname().as_str())
        && pid.is_some_and(|pid| sys::claim_on(pid.get(), started.unwrap_or_default()).is_over())
}

/// Whether a run last written at `last_write_at` has been quiet past
/// [`parked_after_seconds`] — the other half of a liveness that moves with the
/// clock rather than with a file.
pub(crate) fn quiet_past_parked(last_write_at: Option<u64>) -> bool {
    last_write_at
        .is_some_and(|last| sys::now_millis().saturating_sub(last) / 1_000 > parked_after_seconds())
}

/// Take the landings the run's **own settled report** recorded, where they say
/// more than its journal does.
///
/// A driver re-reads every unlanded change as it closes out — `engine`'s
/// `landings_after_asking_again` — and writes what it found there; without this
/// the report a consumer parses said `landed` while the view an operator opens
/// said `NOT landed`.
///
/// **Only ever `unlanded` → `landed`.** A report written at an earlier close-out
/// is older than the journal beside it, and a run still going has one — but a
/// base does not stop carrying what it carries, so taking the later answer in
/// that direction alone cannot un-land anything.
pub(crate) fn landings_the_run_re_read(state: &mut RunState, paths: &RunPaths) {
    // Read leniently: a report this build cannot parse — one a newer build
    // wrote, at a version this one refuses — leaves the view exactly as the
    // journal left it, which is the answer it always had.
    let Some(result) = ledger::read_json_opt::<crate::engine::RunResult>(&paths.result()) else {
        return;
    };
    for node in result.nodes {
        if node.landing == Some(Landing::Landed)
            && state.landings.get(&node.id) == Some(&Landing::Unlanded)
        {
            state.landings.insert(node.id, Landing::Landed);
        }
    }
}

/// One render of one view, and the scope every landing read it takes is asked
/// once inside.
///
/// Two things at once, because they are the same scope: what a render costs is
/// counted against it — see [`crate::rendercost`] — and the memo below is
/// emptied when it opens, so **a node not already recorded landed is asked again
/// on every render**. That is the point: the two answers a later merge changes
/// are exactly `not landed` and `could not be decided`, and a view that reused
/// yesterday's would be the stale claim this exists to stop making.
///
/// **One exception: an attach stream**, which renders after every batch of
/// records for as long as the run goes. There a node's read is carried across
/// that stream's consecutive renders for at most [`STREAM_READ_REUSE`] — see
/// [`StreamReads`] — and is taken again at once after the stream records a
/// settlement or restack of that node or its change merging, and on the stream's
/// final render — the one made once the run's loop has finished, or the one
/// printing the driver's exit where that came first — which reports the run as it
/// settled and carries nothing from the renders before it, taking up only the
/// answers the run's own close-out read once its loop had settled (see
/// [`closed_out`]). `status`, `results` and `watch` carry nothing and read on
/// every render.
///
/// Nested scopes are one render: `status` prints [`RunView::summary`] inside
/// itself, and a second scope there would empty the memo half-way through and
/// ask every node twice.
///
/// The outermost scope is also one **pass** of landing reads — see
/// [`crate::vcs::LandingPass`] — so each repository is asked once for every node
/// of it the render reports on, and nothing it read outlives the render.
struct Rendering(
    crate::rendercost::Render,
    #[allow(dead_code, reason = "held for its drop, which ends the render's pass")]
    Option<crate::vcs::Passing>,
);

impl Rendering {
    /// Record that this render reported on one node's landing, which is the set
    /// every read it takes is held against.
    fn reported(&self, node: &str) {
        self.0.reported(node);
    }
}

thread_local! {
    /// Every landing this render has already read, keyed by run and node.
    ///
    /// A render asks the sibling **at most once for each node whose line it
    /// prints**: `status` reports the same node on its own line and inside the
    /// summary it prints above it, and two reads of one node would double what a
    /// supervisory look costs to say one thing.
    //
    // llmlint: ignore[invalid_states_unrepresentable] a run id and a node id are the plain strings this whole crate spells them as — `RunPaths.run`, `RunState::landings`, `RunState::branches` — for the reason `src/ledger.rs`'s file-level suppression records, and `src/AGENTS.md` names a `RunId` newtype as interface drift. Newtypes at these two sites alone would disagree with every neighbour and convert at every boundary. Neither value is unchecked: the run id crossed `ledger::is_valid_run_id` when the run was launched, and the node id is one the run's own journal projected into its graph.
    static READ_THIS_RENDER: std::cell::RefCell<BTreeMap<(String, String), Carried>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };

    /// Whether the renders on this thread are an attach stream's, which carry the
    /// reads above from one render to the next — see [`StreamReads`].
    static RENDERING: std::cell::Cell<Renders> = const { std::cell::Cell::new(Renders::EachAlone) };
}

/// What one render on a thread keeps of the last one's landing reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Renders {
    /// Nothing: every view but an attach stream reads on every render.
    EachAlone,
    /// What is still inside [`STREAM_READ_REUSE`] and nothing has moved since.
    AsOneStream,
}

/// How long an attach stream carries a node's landing read across its renders.
///
/// The stream renders after every batch of records, which on a busy run is
/// back to back, and each render took every unlanded node's landing from
/// scratch — `onevcs` resolving the repository and running `git` some forty
/// times a node. That was nearly half the processes a busy attached command
/// started, and, one read after another, a tail after its run had finished. Ten
/// seconds is a merge somebody else performs going unreported for no longer than
/// a person takes to look up from it; the stream's own records end the reuse
/// sooner, and its last render carries none of it.
pub(crate) const STREAM_READ_REUSE: std::time::Duration = std::time::Duration::from_secs(10);

/// One landing read a render holds, and when it was taken.
struct Carried {
    read: std::rc::Rc<LandingRead>,
    taken: std::time::Instant,
}

impl Carried {
    /// Whether, at `now`, the read is still inside [`STREAM_READ_REUSE`].
    fn still_carried(&self, now: std::time::Instant) -> bool {
        now.saturating_duration_since(self.taken) < STREAM_READ_REUSE
    }
}

/// An attach stream's renders, carrying their reads from one to the next while
/// this is held.
///
/// Held by [`crate::driver`]'s attach loop on the thread that renders, and by
/// nothing else, so no other view ever reuses a read. It names the run it renders,
/// which is what lets that run's close-out hand it its reads — see [`closed_out`].
//
// llmlint: ignore[invalid_states_unrepresentable] a run id is the plain string this whole crate spells it as, for the reason the suppression on `READ_THIS_RENDER` records.
pub(crate) struct StreamReads(String);

impl StreamReads {
    /// Begin carrying reads across this thread's renders of `run`.
    pub(crate) fn begin(run: &str) -> Self {
        READ_THIS_RENDER.with_borrow_mut(BTreeMap::clear);
        RENDERING.set(Renders::AsOneStream);
        *handoff().streamed.entry(run.to_owned()).or_default() += 1;
        Self(run.to_owned())
    }

    /// Make ready for the render of `fresh`, the records the stream is about to
    /// print, `concluded` once the run's loop has finished.
    ///
    /// The stream's last render reports the run as it settled, so it carries no
    /// read from the renders before it — as does the render printing the driver's
    /// exit, which is the last one where nothing is left to print after it; before
    /// them, a node's read is carried only until the stream records something that
    /// moves it.
    pub(crate) fn before_render(&self, run: &str, fresh: &[&Envelope], concluded: bool) {
        // First, so a close-out read the run moved past is not what its last render
        // takes up, whichever of the two branches below that render is.
        let mut handed = handoff();
        handed.let_go_of_lapsed(std::time::Instant::now());
        for node in fresh.iter().filter_map(|event| moved_by(event)) {
            handed.reads.remove(&(run.to_owned(), node.to_owned()));
        }
        drop(handed);
        if concluded {
            self.start_from_close_out(run);
        } else {
            self.forget_moved(run, fresh);
        }
    }

    /// Carry nothing from the renders before into the next, which is the one
    /// reporting the run as it settled — except the reads the run's own close-out
    /// took in this process, after its loop's last settlement, still inside
    /// [`STREAM_READ_REUSE`] and moved by nothing the stream recorded since: see
    /// [`closed_out`]. Taken up, they are the stream's own to carry, and the
    /// hand-off lets go of them.
    fn start_from_close_out(&self, run: &str) {
        let mut handed = handoff();
        handed.let_go_of_lapsed(std::time::Instant::now());
        let settled: Vec<((String, String), Carried)> = handed
            .taken_up(run)
            .into_iter()
            .map(|(key, (read, taken))| {
                let carried = Carried {
                    read: std::rc::Rc::new(read),
                    taken,
                };
                (key, carried)
            })
            .collect();
        drop(handed);
        READ_THIS_RENDER.with_borrow_mut(|reads| {
            reads.clear();
            reads.extend(settled);
        });
    }

    /// Take a node's landing afresh where the stream just recorded something that
    /// moves it — see [`moved_by`]. Every other record of its session is a step
    /// of a publication whose outcome the run records as the node's settlement or
    /// restack, and is let go of there: letting go at each step read the node
    /// again on every render of its publication, some forty `git` each time, to
    /// answer what the read before it had.
    ///
    /// And every node's, where the stream just recorded the driver exiting: the
    /// render printing that reports the run as it settled, and the stream's last
    /// pass renders only what it has not printed yet — so where the exit was
    /// printed before the run's loop was seen to finish, that render is the
    /// stream's final one.
    fn forget_moved(&self, run: &str, events: &[&Envelope]) {
        if events.iter().any(|event| {
            event.source == Source::Pipeline && event.kind.0 == PipelineKind::DriverExited.as_str()
        }) {
            self.start_from_close_out(run);
            return;
        }
        READ_THIS_RENDER.with_borrow_mut(|reads| {
            for node in events.iter().filter_map(|event| moved_by(event)) {
                reads.remove(&(run.to_owned(), node.to_owned()));
            }
        });
    }
}

/// The node whose landing `event` can move, if it can move one: the run's record
/// of the node settling or restacking, which is where it records what each
/// publication of the node did, and the sibling's record of a change merging,
/// which is the landing itself.
fn moved_by(event: &Envelope) -> Option<&str> {
    let moves = match event.source {
        Source::Vcs => crate::vcs::is_landing(&event.kind),
        Source::Pipeline => {
            event.kind.0 == PipelineKind::NodeSettled.as_str()
                || event.kind.0 == PipelineKind::NodeRestacked.as_str()
        }
        Source::Agentgraph => false,
    };
    moves.then_some(event.labels.node.as_deref()).flatten()
}

/// Hand the landing reads the run's close-out just took to an attach stream
/// rendering the same run in this process, for its last render.
///
/// The driver's close-out — see `engine`'s `landings_after_asking_again` — asks
/// every unlanded node's landing once the run's loop has settled its last node,
/// and the attached stream's last render, a moment later, asked every one of them
/// again: ten branches read twice over in the closing seconds of every attached
/// command. Both report the run as it settled, so the render takes the close-out's
/// answer — inside [`STREAM_READ_REUSE`] of when it was `taken`, only where the
/// sibling answered it, and only where the stream recorded nothing that moves the
/// node since — and reads the rest.
///
/// Held only for a run an attach stream in this process is rendering, so a
/// detached driver's close-out, and `readjust`'s, hold nothing; and let go of when
/// that render takes them up, when they pass the window, and when the stream ends.
///
/// Each read comes with when it was asked, which for one the close-out took up
/// from the stream — see [`streamed_for_close_out`] — is when the stream asked it,
/// so handing it back never stretches its window.
pub(crate) fn closed_out(run: &str, reads: &[(String, LandingRead, std::time::Instant)]) {
    let mut handed = handoff();
    handed.let_go_of_lapsed(std::time::Instant::now());
    if !handed.streamed.contains_key(run) {
        return;
    }
    handed.reads.retain(|(closed, _), _| closed != run);
    // A refusal is not handed over: the last render asks again rather than repeat
    // that nothing could decide it a moment ago.
    handed.reads.extend(
        reads
            .iter()
            .filter(|(_, read, _)| matches!(read, LandingRead::Answered(_)))
            .map(|(node, read, taken)| ((run.to_owned(), node.clone()), (read.clone(), *taken))),
    );
}

/// The landing reads an attach stream rendering `run` in this process asked of
/// `nodes` and the run's close-out can take up rather than ask again, each with
/// when the stream asked it.
///
/// The hand-off [`closed_out`] makes, run the other way. The stream reads a node
/// again at its next render after the run records it settling or restacking, so
/// the close-out a moment later — see `engine`'s `landings_after_asking_again` —
/// asked again what the stream had just asked: a restacking command read every
/// draft above the reworked one twice over in its closing seconds. A read is taken
/// up only where the sibling answered it, only inside [`STREAM_READ_REUSE`] of when
/// it was asked, and only where this process recorded nothing that moves the node
/// after it was asked — see [`recorded`] — which is every record that does: while
/// the driver holds the run it is the one writer of a node's settlement and
/// restack, and it relays the records of the sessions it opened.
pub(crate) fn streamed_for_close_out(
    run: &str,
    nodes: &[&String],
) -> BTreeMap<String, (LandingRead, std::time::Instant)> {
    let mut handed = handoff();
    handed.let_go_of_lapsed(std::time::Instant::now());
    nodes
        .iter()
        .filter_map(|node| {
            let (read, asked) = handed
                .streamed_reads
                .get(&(run.to_owned(), (*node).clone()))?;
            Some(((*node).clone(), (read.clone(), *asked)))
        })
        .collect()
}

/// Note that this process just appended `envelope` to `run`'s journal, so a
/// stream read asked before it of a node it moves is not taken up by the close-out.
///
/// Called by [`crate::journal::Journal`] once the record is in the file, so a read
/// asked after this is asked of a store that holds it.
pub(crate) fn recorded(run: &str, envelope: &Envelope) {
    let Some(node) = moved_by(envelope) else {
        return;
    };
    let mut handed = handoff();
    if !handed.streamed.contains_key(run) {
        return;
    }
    let key = (run.to_owned(), node.to_owned());
    handed.streamed_reads.remove(&key);
    handed.moved.insert(key, std::time::Instant::now());
}

/// The reads [`closed_out`] hands an attach stream and the ones it hands the
/// close-out back — see [`streamed_for_close_out`] — and the runs a stream in this
/// process is rendering.
///
/// Process-wide rather than per thread like [`READ_THIS_RENDER`], because the
/// close-out runs on the engine's thread and the stream renders on the driver's.
//
// llmlint: ignore[invalid_states_unrepresentable] a run id and a node id are the plain strings this whole crate spells them as, for the reason the suppression on `READ_THIS_RENDER` above records.
struct Handoff {
    /// Each run an attach stream is rendering, and how many streams render it.
    streamed: BTreeMap<String, usize>,
    /// Each read handed over and not yet taken up, keyed by run and node, and when
    /// it was taken.
    reads: BTreeMap<(String, String), (LandingRead, std::time::Instant)>,
    /// Each answered read a stream asked, keyed by run and node, and when it was
    /// asked — the newest per node, and none asked before [`moved`](Self::moved)
    /// says this process last recorded the node moving.
    streamed_reads: BTreeMap<(String, String), (LandingRead, std::time::Instant)>,
    /// When this process last recorded each node of a streamed run moving.
    moved: BTreeMap<(String, String), std::time::Instant>,
}

impl Handoff {
    /// Let go of every read past [`STREAM_READ_REUSE`] at `now`, which nothing
    /// would take up.
    fn let_go_of_lapsed(&mut self, now: std::time::Instant) {
        let inside =
            |taken: &std::time::Instant| now.saturating_duration_since(*taken) < STREAM_READ_REUSE;
        self.reads.retain(|_, (_, taken)| inside(taken));
        self.streamed_reads.retain(|_, (_, asked)| inside(asked));
    }

    /// Keep a stream's read of `node`, asked at `asked`, for the run's close-out —
    /// where the sibling answered it, the run is streamed, and nothing moved the
    /// node after it was asked.
    fn streamed_read(
        &mut self,
        run: &str,
        node: &str,
        read: &LandingRead,
        asked: std::time::Instant,
    ) {
        if !matches!(read, LandingRead::Answered(_)) || !self.streamed.contains_key(run) {
            return;
        }
        let key = (run.to_owned(), node.to_owned());
        if self.moved.get(&key).is_some_and(|moved| *moved >= asked) {
            return;
        }
        self.streamed_reads.insert(key, (read.clone(), asked));
    }

    /// Every read held for `run`, let go of here.
    fn taken_up(
        &mut self,
        run: &str,
    ) -> Vec<((String, String), (LandingRead, std::time::Instant))> {
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.reads)
            .into_iter()
            .partition(|((closed, _), _)| closed == run);
        self.reads = kept.into_iter().collect();
        taken
    }
}

static HANDOFF: std::sync::Mutex<Handoff> = std::sync::Mutex::new(Handoff {
    streamed: BTreeMap::new(),
    reads: BTreeMap::new(),
    streamed_reads: BTreeMap::new(),
    moved: BTreeMap::new(),
});

/// [`HANDOFF`], whoever panicked while holding it: each entry is a whole read.
fn handoff() -> std::sync::MutexGuard<'static, Handoff> {
    HANDOFF
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Drop for StreamReads {
    fn drop(&mut self) {
        RENDERING.set(Renders::EachAlone);
        READ_THIS_RENDER.with_borrow_mut(BTreeMap::clear);
        let mut handed = handoff();
        let last = match handed.streamed.get_mut(&self.0) {
            Some(streams) if *streams > 1 => {
                *streams -= 1;
                false
            }
            _ => true,
        };
        if last {
            handed.streamed.remove(&self.0);
            handed.reads.retain(|(closed, _), _| *closed != self.0);
            handed
                .streamed_reads
                .retain(|(streamed, _), _| *streamed != self.0);
            handed.moved.retain(|(streamed, _), _| *streamed != self.0);
        }
    }
}

/// Begin rendering `view` over `run`.
fn rendering(view: Rendered, run: &str) -> Rendering {
    let render = crate::rendercost::rendering(view, run);
    if render.outermost() {
        let now = std::time::Instant::now();
        READ_THIS_RENDER.with_borrow_mut(|reads| match RENDERING.get() {
            Renders::EachAlone => reads.clear(),
            Renders::AsOneStream => reads.retain(|_, carried| carried.still_carried(now)),
        });
    }
    // A row of a listing reads through the listing's own pass, which holds every landing
    // the whole listing asks about: see [`drawn`].
    let pass = (render.outermost() && !crate::vcs::listing()).then(crate::vcs::passing);
    Rendering(render, pass)
}

/// Where one node's change stands, as the render printing it can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// On its base.
    Landed,
    /// There is work on its branch the base does not carry.
    NotLanded,
    /// Nothing this host can read decides it — which is neither of the other
    /// two, and is reported as itself.
    Undecided,
    /// The node never had a change to land, so nothing is said about one.
    NoChangeToLand,
}

/// What the settlement recorded, for the answers a later read can still move.
///
/// `landed` is deliberately not one of them: that answer is
/// [`Reported::TheRunObserved`] and is never read again, so a settlement value
/// carried alongside a read cannot be it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// The publication answered `unlanded`: there was a change, and it had not
    /// reached the base when the node settled.
    Unlanded,
    /// The publication answered no landing at all — a node that failed, or one
    /// whose base already carried its content.
    Nothing,
}

/// What a render reports about one node's landing.
///
/// Four cases rather than two records beside each other, because the pairs that
/// would be contradictory are the ones a reader acts on: a landing the run
/// observed is never re-read, so it can carry no later read to disagree with and
/// no settlement value to contradict.
enum Reported {
    /// The run itself observed the change reach its base. **Never re-read**: a
    /// base does not stop carrying work it has taken, so the one read that could
    /// move this could only agree with it, at a cost.
    TheRunObserved,
    /// An operator settling the node from evidence stated where its work landed.
    /// **Never re-read** either, and above all not by reading the branch the
    /// dispatch left behind: that branch is the record the settle corrected, so a
    /// read of it could only contradict the statement it was superseded by.
    Stated(crate::edits::StatedLanding),
    /// A read taken while this view rendered, over what the settlement recorded.
    ReadNow {
        settled: Settled,
        read: std::rc::Rc<LandingRead>,
    },
    /// The settlement said `unlanded` and there is no branch to ask about, so
    /// its own claim is all there has ever been and it stands, dated.
    UnlandedAtSettlement,
    /// The node never had a change to land.
    NoChangeToLand,
}

impl Reported {
    fn stands(&self) -> Stands {
        match self {
            Reported::TheRunObserved | Reported::Stated(_) => Stands::Landed,
            Reported::ReadNow { read, .. } => match read.as_ref() {
                LandingRead::Answered(landed) => match landed {
                    // A landing the branch has since gone past is not this
                    // node's work finished: the sibling's own `is_landed` says
                    // so, and the commits above it are work still to publish.
                    onevcs::Landed::Yes { .. } => Stands::Landed,
                    onevcs::Landed::InPart { .. } | onevcs::Landed::No => Stands::NotLanded,
                    // Deliberately not a `no`: the base carries the change and
                    // nothing records why, which is equally what somebody else
                    // making the same change leaves behind.
                    onevcs::Landed::Unknown => Stands::Undecided,
                },
                LandingRead::Refused { .. } => Stands::Undecided,
            },
            Reported::UnlandedAtSettlement => Stands::NotLanded,
            Reported::NoChangeToLand => Stands::NoChangeToLand,
        }
    }
}

/// What this render says about one node's landing, reading now wherever a read
/// could change the answer.
///
/// **Asked for every node whose line the render prints, and for no other** — the
/// render is told which those are as it prints them, so a read taken for a node
/// nobody is shown fails the bound `tests/e2e/landing.rs` holds.
fn reported_landing(view: &RunView, render: &Rendering, node: &str) -> Reported {
    reported_landing_of(
        &view.paths.run,
        render,
        node,
        view.state.landings.get(node).copied(),
        view.state.stated_landings.get(node),
        view.state.branches.get(node).map(String::as_str),
        view.state
            .graph
            .get(node)
            .and_then(|node| node.repo.as_deref()),
    )
}

/// The same report, over the four things a record says about one node's change.
///
/// Taken apart from the fold for the reason [`watching`] and [`driver_liveness`]
/// are: a bounded listing reads the settlement's own landing, the branch it
/// published, and the repository to narrow to off a summary document, and the
/// *decision* has to be the same decision either way — a second one would be a
/// second answer to "has this landed?" for a reader to meet.
fn reported_landing_of(
    run: &str,
    render: &Rendering,
    node: &str,
    settled: Option<Landing>,
    stated: Option<&crate::edits::StatedLanding>,
    branch: Option<&str>,
    repo: Option<&str>,
) -> Reported {
    render.reported(node);
    // Ahead of everything else, because the statement is what the record now
    // says: it is the correction of the very branch a read would be taken of.
    if let Some(stated) = stated {
        return Reported::Stated(stated.clone());
    }
    if settled == Some(Landing::Landed) {
        return Reported::TheRunObserved;
    }
    // The branch the dispatch reported, which is the only spelling of this work
    // the sibling can resolve, and the repository the question is narrowed to. A
    // node that settled without a branch — every node that never published, and
    // every node still in flight — has nothing to ask about; a node that names
    // no repository publishes nothing at all, so it has no change to land and
    // asking after one would search every identity this host knows for a branch
    // no repository of theirs was ever asked to carry.
    let asked = branch.zip(repo);
    let settled = match settled {
        Some(Landing::Unlanded) => Settled::Unlanded,
        // `landed` is unreachable here: it returned above, which is what makes
        // [`Settled`] the two answers a read can still move.
        Some(Landing::Landed) | None => Settled::Nothing,
    };
    match (asked, settled) {
        (Some((branch, repo)), settled) => Reported::ReadNow {
            settled,
            read: read_now(run, node, branch, repo),
        },
        (None, Settled::Unlanded) => Reported::UnlandedAtSettlement,
        (None, Settled::Nothing) => Reported::NoChangeToLand,
    }
}

/// One node's landing, read now — or handed back from the read this render
/// already took of it, or, inside an attach stream, the one it carries.
fn read_now(run: &str, node: &str, branch: &str, repo: &str) -> std::rc::Rc<LandingRead> {
    let key = (run.to_owned(), node.to_owned());
    if let Some(read) = READ_THIS_RENDER
        .with_borrow(|reads| reads.get(&key).map(|held| std::rc::Rc::clone(&held.read)))
    {
        return read;
    }
    // Asked of the render's pass, which hands back what the render already read
    // of this repository together and reads only what it did not — counted
    // against this node, which is what makes "no other per-node work" a
    // measurement rather than a promise.
    let asked = std::time::Instant::now();
    let read = std::rc::Rc::new(crate::vcs::landing_now(node, branch, Some(repo)));
    hold(run, node, std::rc::Rc::clone(&read), asked);
    read
}

/// Hold a read of one node, asked at `asked`, for the rest of this render, and,
/// inside an attach stream, for the renders after it — and for the run's
/// close-out, see [`streamed_for_close_out`].
fn hold(run: &str, node: &str, read: std::rc::Rc<LandingRead>, asked: std::time::Instant) {
    if RENDERING.get() == Renders::AsOneStream {
        handoff().streamed_read(run, node, &read, asked);
    }
    READ_THIS_RENDER.with_borrow_mut(|reads| {
        reads.insert(
            (run.to_owned(), node.to_owned()),
            Carried {
                read,
                taken: std::time::Instant::now(),
            },
        );
    });
}

/// Everything a view needs about one run, read once or kept current with
/// [`refresh`](Self::refresh).
///
/// Refresh returns [`Refreshed::Unchanged`] without parsing or folding a journal
/// record when the journal and externally resolved view data are unchanged.
/// [`Refreshed::Appended`] preserves the previous events exactly as a prefix;
/// only appended records are read, parsed and folded, in merge order.
/// [`Refreshed::Reread`] reads the whole store when its prefix changed, it shrank,
/// appended records sort before held records under the checkpoint coverage rule,
/// or labels, cross-DAG resolution or landing information changed incompatibly
/// with suffix processing. After every outcome, `events`, `state` and `launch`
/// equal a fresh [`open`](Self::open), including its label overlay and external
/// resolution. Existing callers of `open` retain the same behavior.
#[derive(Debug)]
pub struct RunView {
    /// Where the run's state lives.
    pub paths: RunPaths,
    /// Launch attribution with effective labels and group applied for this reading.
    /// The stored launch record remains immutable.
    pub launch: LaunchRecord,
    /// Its merged event store, in merge order.
    pub events: Vec<Envelope>,
    /// What the journal says about it.
    pub state: RunState,
    refresh: RefreshCursor,
}

/// What [`RunView::heads`] reads of a run: its state, and every record's head.
#[derive(Debug)]
pub struct RunHeads {
    /// The run's state, folded as `RunView::open` folds it. `view.events` is empty.
    pub view: RunView,
    /// Every record of the journal, in merged order, a repeated `(stream, seq)` included.
    pub heads: Vec<crate::journal::RecordHead>,
    /// The merged store's length.
    pub store_len: usize,
    /// The highest `seq` in the whole journal.
    pub last_seq: u64,
}

/// What changed when a long-lived [`RunView`] refreshed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refreshed {
    /// Nothing changed; no journal record was parsed or folded.
    Unchanged,
    /// Only the suffix starting at `first` was read, parsed and folded.
    Appended {
        /// The previous event count; earlier events are unchanged.
        first: usize,
    },
    /// The whole store was read again, as by [`RunView::open`].
    Reread,
}

#[derive(Debug)]
struct RefreshCursor {
    dir: PathBuf,
    stamp: Option<crate::appendstamp::Stamp>,
    receipt: Option<crate::appendstamp::Receipt>,
    coverage: crate::checkpoint::Coverage,
    result: Option<serde_json::Value>,
    upstreams: Option<BTreeMap<String, Option<crate::appendstamp::Stamp>>>,
    edges: EdgesResolved,
}

/// Which of a graph's cross-run edges a view holds an answer for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgesResolved {
    All,
    /// Only those a consumer still waits on, as [`RunView::over_selected`] resolves
    /// them, so an upstream only a settled consumer names moving is no reason to read
    /// anything.
    Open,
}

fn upstream_stamps(
    paths: &RunPaths,
    state: &RunState,
    resolved: EdgesResolved,
) -> BTreeMap<String, Option<crate::appendstamp::Stamp>> {
    let root = paths
        .dir
        .parent()
        .map_or_else(ledger::runs_root, Path::to_path_buf);
    let edges = match resolved {
        EdgesResolved::Open => crate::crossdag::open_edges(state),
        EdgesResolved::All => crate::crossdag::edges(&state.graph).into_keys().collect(),
    };
    edges
        .into_iter()
        .filter_map(|edge| {
            let reference = crate::crossdag::parse(&edge)?;
            let journal = RunPaths::under(&root, &reference.run).journal();
            let stamp = crate::appendstamp::Stamp::read(&journal);
            Some((edge, stamp))
        })
        .collect()
}

impl RunView {
    /// Read one run, or report why it cannot be read.
    pub fn open(paths: &RunPaths) -> crate::Result<Self> {
        if !paths.exists() {
            return Err(crate::Error::NoSuchRun {
                run: paths.run.clone(),
                root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            });
        }
        let stamp = crate::appendstamp::Stamp::read(&paths.journal());
        let mut launch: LaunchRecord = ledger::read_json(&paths.launch())?;
        (launch.labels, launch.group) = crate::labels::effective(paths, &launch)?;
        let mut events = crate::journal::read(&paths.journal());
        crate::journal::merge_order(&mut events);
        // Resumed from the run's checkpoint rather than folded from nothing: the
        // events above are the merged store this view hands to its caller, and what
        // no longer grows with them is the fold over them. See
        // [`crate::checkpoint`].
        let mut state = crate::checkpoint::fold_and_checkpoint(paths);
        let launch = crate::hookmigrate::in_force(launch, &state.migrated_hooks);
        landings_the_run_re_read(&mut state, paths);
        crate::heartbeat::apply(paths, &mut state);
        // A view resolves cross-DAG edges the same way the loop does, so a
        // consumer this run is about to dispatch is not reported blocked to the
        // person deciding whether to intervene. Reading only: rendering a run
        // records nothing about it.
        state.cross_dag = crate::crossdag::resolve_quietly(
            &paths
                .dir
                .parent()
                .map_or_else(ledger::runs_root, Path::to_path_buf),
            &state.graph,
        );
        let receipt = stamp.as_ref().and_then(|stamp| {
            (Some(stamp) == crate::appendstamp::Stamp::read(&paths.journal()).as_ref())
                .then(|| crate::appendstamp::Receipt::read(&paths.journal(), stamp))
                .flatten()
        });
        let mut coverage = crate::checkpoint::Coverage::default();
        for event in &events {
            coverage.absorb(Some(event), 0);
        }
        coverage.bytes = stamp.as_ref().map_or(0, |stamp| stamp.len);
        let refresh = RefreshCursor {
            dir: paths.dir.clone(),
            stamp,
            receipt,
            coverage,
            result: ledger::read_json_opt(&paths.result()),
            upstreams: crate::crossdag::resolution_stamps(
                &paths
                    .dir
                    .parent()
                    .map_or_else(ledger::runs_root, Path::to_path_buf),
                &state.graph,
                &state.cross_dag,
            ),
            edges: EdgesResolved::All,
        };
        Ok(Self {
            paths: paths.clone(),
            launch,
            events,
            state,
            refresh,
        })
    }

    /// The run's state and launch record **without its merged store**: the fold
    /// resumed from the run's checkpoint and the records appended past it, and no
    /// event of its history read.
    ///
    /// For a reader that renders from the state alone — `status --json`, a watch,
    /// `reply`'s check before it queues, a driver's own reading of its run — and
    /// on a long run that is the difference between reading what was appended and
    /// reading every byte the run has recorded. `events` is empty, so this is
    /// never handed to a reader of the store: those open the run with
    /// [`open`](Self::open). A [`refresh`](Self::refresh) of one re-reads the run
    /// whole, as `open` does.
    pub(crate) fn open_current(paths: &RunPaths) -> crate::Result<Self> {
        if !paths.exists() {
            return Err(crate::Error::NoSuchRun {
                run: paths.run.clone(),
                root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            });
        }
        Self::of_state(paths, crate::checkpoint::fold_and_checkpoint(paths))
    }

    /// A view of a run at `state`, a fold of its journal the caller already holds,
    /// with no event of its store: what [`open_current`](Self::open_current) reads
    /// the run as, for a caller keeping its own fold current.
    pub(crate) fn of_state(paths: &RunPaths, mut state: RunState) -> crate::Result<Self> {
        let mut launch: LaunchRecord = ledger::read_json(&paths.launch())?;
        (launch.labels, launch.group) = crate::labels::effective(paths, &launch)?;
        let launch = crate::hookmigrate::in_force(launch, &state.migrated_hooks);
        landings_the_run_re_read(&mut state, paths);
        crate::heartbeat::apply(paths, &mut state);
        let root = paths
            .dir
            .parent()
            .map_or_else(ledger::runs_root, Path::to_path_buf);
        state.cross_dag = crate::crossdag::resolve_open(&root, &state);
        let refresh = RefreshCursor {
            dir: paths.dir.clone(),
            stamp: None,
            receipt: None,
            coverage: crate::checkpoint::Coverage::default(),
            result: ledger::read_json_opt(&paths.result()),
            upstreams: None,
            edges: EdgesResolved::All,
        };
        Ok(Self {
            paths: paths.clone(),
            launch,
            events: Vec::new(),
            state,
            refresh,
        })
    }

    /// A view of a run over records a reader chose: the
    /// [`Selection::FirstScreen`](crate::journal::Selection::FirstScreen) records of
    /// [`read_selected`](crate::journal::read_selected), in that read's order.
    ///
    /// The state is folded from those records, and what they leave out decides no
    /// node's status, reason, awaits or result, the run's summary or `last_seq`, so
    /// each equals what [`open`](Self::open) reports. `events` holds what was chosen,
    /// not the run's history, and what the state tallies of the records left out, how
    /// many events a running node has produced above all, is of what was chosen too.
    /// Cross-run edges are resolved only where a consumer that
    /// has not settled still waits on one, since a settled consumer's status no longer
    /// reads its edge and each edge read is another run's whole ledger.
    ///
    /// [`refresh`](Self::refresh) folds what was appended after the read that chose
    /// these records, including what arrived before this call, and falls back to
    /// reading the store whole as `open` does where it does for any view.
    ///
    /// # Errors
    ///
    /// [`NoSuchRun`](crate::Error::NoSuchRun) where the run is not there, or an error
    /// where its launch record cannot be read.
    pub fn over_selected(paths: &RunPaths, events: Vec<Envelope>) -> crate::Result<Self> {
        let mut view = Self::folded_over(paths, &events)?;
        view.events = events;
        Ok(view)
    }

    /// Every record's head and the run's state, from one read of its journal that
    /// parses no payload of five kinds: `member-heartbeat`, `turn-activity`,
    /// `turn-message`, `turn-started` and `turn-completed`.
    ///
    /// Those five are the kinds the fold reads by their heads alone; a record of any
    /// other kind, a `turn-activity` recording a file change, which a tally leaves out,
    /// and any line not in the writers' field order or holding an escaped string, is
    /// parsed whole to fold it. The state equals [`open`](Self::open)'s for
    /// every node's status, reason, awaits and result, the run's summary, `last_seq`
    /// and each node's event tally, which counts every record. What only those five
    /// kinds' payloads say, the line a running node is drawn as doing above all, is
    /// what the other records say. `view.events` is empty; a reader parses the records
    /// it draws with [`fetch`](crate::journal::fetch), by the heads' handles.
    ///
    /// A line in the writers' form whose middle a complete reader refuses, the case
    /// [`read_selected`](crate::journal::read_selected) rules on for a line it
    /// discards, is one whose middle this read never parses unless its kind is folded
    /// whole, since knowing the complete reader refuses it would mean parsing the payload
    /// this read exists not to parse: where it is one of the five it is headed and folded
    /// by its opening, so
    /// its head and the places after it can differ from the complete read's, and
    /// `fetch` answers [`RecordMoved`](crate::Error::RecordMoved) for its handle.
    ///
    /// [`refresh`](Self::refresh) folds what was appended after this read, appending
    /// those records whole to `view.events`, and reads the store whole as `open`
    /// does where it does for any view. Cross-run edges are resolved as
    /// [`over_selected`](Self::over_selected) resolves them.
    ///
    /// # Errors
    ///
    /// [`NoSuchRun`](crate::Error::NoSuchRun) where the run is not there, or an error
    /// where its launch record cannot be read.
    pub fn heads(paths: &RunPaths) -> crate::Result<RunHeads> {
        if !paths.exists() {
            return Err(crate::Error::NoSuchRun {
                run: paths.run.clone(),
                root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            });
        }
        let mut state = crate::projection::unfolded();
        let read = crate::journal_heads::read_heads(&paths.journal(), |event, at| {
            crate::projection::fold_one_at(&mut state, event, at);
        });
        let view = Self::of_fold(paths, state, read.coverage)?;
        Ok(RunHeads {
            view,
            heads: read.heads,
            store_len: read.store_len,
            last_seq: read.last_seq,
        })
    }

    /// A view folded from `events`, a reading of the run's journal in merged order, and
    /// holding none of them: what [`over_selected`](Self::over_selected) builds on.
    fn folded_over(paths: &RunPaths, events: &[Envelope]) -> crate::Result<Self> {
        let state = crate::projection::fold(events);
        let mut coverage = crate::checkpoint::Coverage::default();
        for event in events {
            coverage.absorb(Some(event), 0);
        }
        Self::of_fold(paths, state, coverage)
    }

    /// A view of the run whose journal, read in merged order, folded to `state` and
    /// covers `coverage`, holding none of its records: what
    /// [`folded_over`](Self::folded_over) and [`heads`](Self::heads) build on.
    fn of_fold(
        paths: &RunPaths,
        mut state: RunState,
        mut coverage: crate::checkpoint::Coverage,
    ) -> crate::Result<Self> {
        if !paths.exists() {
            return Err(crate::Error::NoSuchRun {
                run: paths.run.clone(),
                root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            });
        }
        let journal = paths.journal();
        let stamp = crate::appendstamp::Stamp::read(&journal);
        let receipt = stamp
            .as_ref()
            .and_then(|stamp| crate::appendstamp::Receipt::read(&journal, stamp));
        let mut launch: LaunchRecord = ledger::read_json(&paths.launch())?;
        (launch.labels, launch.group) = crate::labels::effective(paths, &launch)?;
        let launch = crate::hookmigrate::in_force(launch, &state.migrated_hooks);
        landings_the_run_re_read(&mut state, paths);
        crate::heartbeat::apply(paths, &mut state);
        let root = paths
            .dir
            .parent()
            .map_or_else(ledger::runs_root, Path::to_path_buf);
        state.cross_dag = crate::crossdag::resolve_open(&root, &state);
        coverage.bytes = stamp.as_ref().map_or(0, |stamp| {
            crate::journal_selected::covered_bytes(&journal, stamp.len, &coverage.streams)
        });
        // Where appended bytes lie past what these records cover, the stamp must not
        // answer "unchanged" for them.
        let stamp = stamp.filter(|stamp| stamp.len == coverage.bytes);
        let refresh = RefreshCursor {
            dir: paths.dir.clone(),
            stamp,
            receipt,
            coverage,
            result: ledger::read_json_opt(&paths.result()),
            upstreams: crate::crossdag::stamps_of_answers(
                &root,
                crate::crossdag::open_edges(&state),
                &state.cross_dag,
            ),
            edges: EdgesResolved::Open,
        };
        Ok(Self {
            paths: paths.clone(),
            launch,
            events: Vec::new(),
            state,
            refresh,
        })
    }

    /// Bring this view up to date, preserving its event prefix on an append.
    ///
    /// See [`RunView`] and [`Refreshed`] for the outcomes and equality guarantee.
    /// An unsuccessful refresh leaves the previous view intact.
    pub fn refresh(&mut self) -> crate::Result<Refreshed> {
        let journal = self.paths.journal();
        let stamp = crate::appendstamp::Stamp::read(&journal);
        let mut launch: LaunchRecord = ledger::read_json(&self.paths.launch())?;
        (launch.labels, launch.group) = crate::labels::effective(&self.paths, &launch)?;
        // Overlaid with the hooks this view's fold holds, so it compares with the
        // view's own launch; a migration folded below is overlaid once it is.
        let launch = crate::hookmigrate::in_force(launch, &self.state.migrated_hooks);
        let result = ledger::read_json_opt::<serde_json::Value>(&self.paths.result());
        let resolved = self.refresh.edges;
        let upstreams = upstream_stamps(&self.paths, &self.state, resolved);
        if self.refresh.upstreams.as_ref() != Some(&upstreams) {
            crate::crossdag::resolve_for_refresh(
                &self
                    .paths
                    .dir
                    .parent()
                    .map_or_else(ledger::runs_root, Path::to_path_buf),
                &self.state.graph,
            );
            return self.reread();
        }
        let external_changed = serde_json::to_value(&launch)
            .map_err(|error| crate::Error::Invalid(error.to_string()))?
            != serde_json::to_value(&self.launch)
                .map_err(|error| crate::Error::Invalid(error.to_string()))?
            || result != self.refresh.result;
        if self.paths.dir != self.refresh.dir || external_changed {
            return self.reread();
        }
        if stamp == self.refresh.stamp {
            return Ok(Refreshed::Unchanged);
        }
        let receipt = stamp
            .as_ref()
            .and_then(|stamp| crate::appendstamp::Receipt::read(&journal, stamp));
        let continuous = receipt
            .as_ref()
            .zip(self.refresh.receipt.as_ref())
            .is_some_and(|(now, previous)| now.continues(previous));
        if !continuous
            || stamp
                .as_ref()
                .is_none_or(|stamp| stamp.len <= self.refresh.coverage.bytes)
        {
            return self.reread();
        }
        #[cfg(test)]
        refresh_tests::before_appended_read();
        let (mut grown, offset) = crate::journal::appended_range(
            &journal,
            self.refresh.coverage.bytes,
            stamp
                .as_ref()
                .map_or(0, |stamp| stamp.len - self.refresh.coverage.bytes),
        );
        if stamp.as_ref().is_none_or(|stamp| offset != stamp.len)
            || crate::appendstamp::Stamp::read(&journal) != stamp
            || !grown
                .iter()
                .all(|event| self.refresh.coverage.is_in_front_of(event))
        {
            return self.reread();
        }
        crate::journal::merge_order(&mut grown);
        let first = self.events.len();
        let mut state = self.state.clone();
        for event in &grown {
            crate::projection::fold_one(&mut state, event);
        }
        // A consumer that settled stops reading its edge, which a view resolving only
        // open edges has no reason to read anything over; one that stopped being
        // settled, or a new edge, is an edge it has no answer for.
        let upstreams_after = upstream_stamps(&self.paths, &state, resolved);
        let moved = match resolved {
            EdgesResolved::Open => upstreams_after
                .iter()
                .any(|(edge, stamp)| upstreams.get(edge) != Some(stamp)),
            EdgesResolved::All => upstreams_after != upstreams,
        };
        if moved {
            crate::crossdag::resolve_for_refresh(
                &self
                    .paths
                    .dir
                    .parent()
                    .map_or_else(ledger::runs_root, Path::to_path_buf),
                &state.graph,
            );
            return self.reread();
        }
        landings_the_run_re_read(&mut state, &self.paths);
        crate::heartbeat::apply(&self.paths, &mut state);
        if state.migrated_hooks != self.state.migrated_hooks {
            self.launch = crate::hookmigrate::in_force(launch, &state.migrated_hooks);
        }
        self.state = state;
        for event in &grown {
            self.refresh.coverage.absorb(Some(event), 0);
        }
        self.events.extend(grown);
        self.refresh.coverage.bytes = offset;
        self.refresh.stamp = stamp;
        self.refresh.receipt = receipt;
        self.refresh.upstreams = Some(upstreams_after);
        Ok(Refreshed::Appended { first })
    }

    fn reread(&mut self) -> crate::Result<Refreshed> {
        *self = Self::open(&self.paths)?;
        Ok(Refreshed::Reread)
    }

    /// How the run is being driven.
    pub fn liveness(&self) -> DriverLiveness {
        liveness(&self.launch, &self.state, &self.paths)
    }

    /// The surfaces nobody has read yet, and how stale the oldest is.
    ///
    /// These are the state a planner who never attached is blind to: the row
    /// above says only `ACTIVE`, and the delivery record they would look for is
    /// written on consumption, which has not happened.
    pub fn unread_surfaces(&self) -> (usize, Option<u64>) {
        let unread = self.unread();
        (unread.count, unread.oldest_seconds)
    }

    /// The same read, with what the queue is holding as well as how much.
    ///
    /// Crate-visible and behind the pair above: the count and the staleness are
    /// what the contract names, and which kinds are waiting is a rendering — see
    /// [`Unread`] for why the line carries it.
    pub(crate) fn unread(&self) -> Unread {
        Unread::of(&crate::channel::ChannelState::new(&self.paths).queue())
    }

    /// A one-line summary of where the run has got to.
    ///
    /// `n/n done` is the line a planner reads to decide a run is finished, and
    /// on its own it is the false completion this crate exists to stop
    /// reporting: every node can be done while every change is sitting in a pull
    /// request nobody merged. So the count of what has not landed rides the same
    /// line, and is absent — rather than a zero — when there is nothing to say.
    ///
    /// Read **as this line renders**, rather than as each node settled: a change
    /// that reached its base after the node that made it settled is not work
    /// nobody landed, and a count that said it was is what sent a supervisor to
    /// re-dispatch nodes whose work was already on the base. A landing this host
    /// cannot decide is counted under its own word rather than folded into
    /// either of the other two, because "not landed" is a claim and an undecided
    /// read makes none.
    // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the second source is `docs/contract-divergences.md` entry 33, and the gate reconciling it is `tests/contract.rs`: it refuses an entry that is neither marked resolved with the contract naming what its ruling adopted, nor marked open with the proposal it waits on. Entry 33 is open and states this exact proposal, because the contract is approved verbatim and amending it is the planner's, never this repository's.
    pub fn summary(&self) -> String {
        let render = rendering(Rendered::Summary, &self.paths.run);
        let statuses = self.state.statuses();
        let counted = |wanted: NodeStatus| statuses.values().filter(|s| **s == wanted).count();
        tally(
            counted(NodeStatus::Done),
            statuses.len(),
            counted(NodeStatus::Skipped),
            &outstanding_landings(self, &render),
        )
    }
}

/// The `n/m done` line, from the counts behind it.
///
/// One phrasing, because two readers meet it: the folding views build the counts
/// out of a run's whole store and the bounded listing builds them out of that
/// run's summary document, and a line worded twice is a line that drifts.
fn tally(done: usize, total: usize, skipped: usize, outstanding: &Outstanding) -> String {
    let unlanded = match outstanding.not_landed.len() {
        0 => String::new(),
        count => format!(", {count} not landed"),
    };
    let undecided = match outstanding.undecided.len() {
        0 => String::new(),
        count => format!(", {count} landing undecided"),
    };
    // What is *missing* from the count above splits two ways, and only one of
    // them is work that was attempted: `n/n done` on its own left a reader
    // unable to tell a node the run tried and lost from one it never asked at
    // all. Absent rather than a zero, like the clause before it.
    let skipped = match skipped {
        0 => String::new(),
        count => format!(", {count} never attempted"),
    };
    format!("{done}/{total} done{unlanded}{undecided}{skipped}")
}

/// What one run's unread surfaces are, as the one line reporting them needs them.
///
/// A blocking surface produces no other signal, and on a host holding thousands
/// of routine observer updates against a handful of questions a bare count read
/// the same either way.
#[derive(Debug, Default)]
pub(crate) struct Unread {
    pub(crate) count: usize,
    /// Absent when nothing is waiting, rather than a zero that reads as a queue
    /// somebody has just emptied.
    pub(crate) oldest_seconds: Option<u64>,
    /// Blocking kinds first — that is what the run is held on — then rarest
    /// first, since a rare kind behind a common one is the burial this repairs;
    /// then by name, so the line is stable to read.
    pub(crate) kinds: Vec<(String, usize)>,
    /// How many surfaces are in the queue that nobody is waiting on: their
    /// reader exited without an answer. Counted apart from [`count`](Self::count)
    /// rather than inside it — the count above is the one line a supervisor may
    /// not filter, and an entry nothing will ever answer degrades it — and
    /// reported all the same, because their text is still there to read.
    pub(crate) abandoned: usize,
}

/// How many kinds a line names before it summarises the rest.
///
/// The remainder is counted out loud rather than dropped: a silently truncated
/// list reads as the whole answer.
const MAX_NAMED_KINDS: usize = 4;

impl Unread {
    pub(crate) fn of(queue: &crate::channel::Queue) -> Self {
        let mut counts: BTreeMap<String, (bool, usize)> = BTreeMap::new();
        let unread = || queue.waiting.iter().filter(|surface| !surface.abandoned);
        for surface in unread() {
            // The kind is a stranger's: an observer's frame names it in that
            // persona's own vocabulary, so it goes through the same strip every
            // other borrowed value on these views does.
            let seen = counts.entry(one_line(&surface.kind)).or_insert((false, 0));
            seen.0 |= surface.blocking;
            seen.1 += 1;
        }
        let mut ordered: Vec<(bool, usize, String)> = counts
            .into_iter()
            .map(|(kind, (blocking, count))| (blocking, count, kind))
            .collect();
        ordered.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        Self {
            count: unread().count(),
            oldest_seconds: unread()
                .map(|surface| sys::now_millis().saturating_sub(surface.queued_at) / 1_000)
                .max(),
            kinds: ordered
                .into_iter()
                .map(|(_, count, kind)| (kind, count))
                .collect(),
            abandoned: queue
                .waiting
                .iter()
                .filter(|surface| surface.abandoned)
                .count(),
        }
    }

    /// The kinds, bounded: past [`MAX_NAMED_KINDS`] the line says how many it
    /// left out rather than ending where a reader cannot tell it was cut.
    pub(crate) fn phrase(&self) -> String {
        let named: Vec<String> = self
            .kinds
            .iter()
            .take(MAX_NAMED_KINDS)
            .map(|(kind, count)| format!("{count} {kind}"))
            .collect();
        let rest = match self.kinds.len().saturating_sub(named.len()) {
            0 => String::new(),
            more => format!(", and {more} other kind(s)"),
        };
        format!("{}{rest}", named.join(", "))
    }
}

/// What a view over a whole runs root read, and what it refused.
///
/// The second half is why this type exists. A view that opened every run it
/// could and silently dropped the rest reported a rejection as an *absence*: a
/// host with thirty run roots on it rendered as `no runs recorded`, which a
/// planner reads as "nothing is running". A refused root is a fact about the
/// root, and it is carried to the renderer rather than thrown away in the read.
#[derive(Debug)]
pub struct Survey {
    /// The runs root this survey read. Named on the output, because it is the
    /// scope of every claim made from it.
    pub root: PathBuf,
    /// The runs that read, oldest id first.
    ///
    /// From `onepipeline host` ([`crate::verbs::host`]) this is **empty**: that view
    /// opens no run whole — a run its derived documents decide is not opened at
    /// all, and a live one is folded from its checkpoint without its events being
    /// read into memory — so its answer is [`crate::verbs::Host::reading`].
    /// [`skipped`](Self::skipped) still names every run root it refused.
    pub views: Vec<RunView>,
    /// The run roots that did not, each with the reason it was refused.
    pub skipped: Vec<Skipped>,
}

impl Survey {
    /// Read every run under a root, keeping what could not be read.
    ///
    /// A root the ledger refused and a run whose launch record this build cannot
    /// accept are the same fact to a reader — one directory that claimed to be a
    /// run and is not being reported as one — so they arrive on one list.
    pub fn of(root: &Path) -> Self {
        let index = ledger::all_runs(root);
        let mut views = Vec::new();
        let mut skipped = index.skipped;
        for paths in index.runs {
            match RunView::open(&paths) {
                Ok(view) => views.push(view),
                // The refusal as `results` already words it: the file, the
                // offending field, and what was expected. Nothing is added to it
                // here — a second wording of one refusal is a second thing to
                // keep true.
                Err(error) => skipped.push(Skipped {
                    path: paths.dir,
                    reason: error.to_string(),
                }),
            }
        }
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        Self {
            root: root.to_path_buf(),
            views,
            skipped,
        }
    }

    /// The one run a caller named, surveyed on its own.
    ///
    /// It was opened by name, so a root it did not read is not this survey's to
    /// report: a caller who named a run that could not be read was refused
    /// outright rather than handed a view of it.
    pub fn of_one(view: RunView) -> Self {
        let root = view
            .paths
            .dir
            .parent()
            .map_or_else(ledger::runs_root, Path::to_path_buf);
        Self {
            root,
            views: vec![view],
            skipped: Vec::new(),
        }
    }
}

// llmlint: ignore-block[cli_output_contract] a refused run root is part of the answer, not
// a failure of the command: the empty case here *replaces* `no runs recorded`, so it cannot
// live on a stream other than the answer it replaces. The two driver sites that print these
// carry the exit code that goes with the same decision.
/// How many refused run roots a view names before it summarises the rest.
///
/// The remainder is counted out loud rather than dropped, exactly as
/// [`MAX_NAMED_KINDS`] counts the surface kinds it did not name: a silently
/// truncated list reads as the whole answer.
const MAX_NAMED_SKIPS: usize = 3;

/// What a view says about the run roots it refused, or nothing when it refused
/// none.
///
/// **One line: a count, and as many reasons as fit on it.** A count alone tells
/// a reader something is wrong and not which directory to look at, so a few
/// roots are named with the reason `results` prints for the same refusal — and a
/// line each is what buried the answer, because a third of the roots on a host
/// can be unreadable and the live verdict is what a reader opened the view
/// for.
pub(crate) fn skipped_lines(skipped: &[Skipped]) -> String {
    if skipped.is_empty() {
        return String::new();
    }
    // Every value on the line is a stranger's — a directory name on disk and a
    // refusal built from it — so both go through the same strip.
    let named: Vec<String> = skipped
        .iter()
        .take(MAX_NAMED_SKIPS)
        .map(|root| {
            format!(
                "{}: {}",
                one_line(&root.path.display().to_string()),
                one_line(&root.reason)
            )
        })
        .collect();
    let rest = match skipped.len().saturating_sub(named.len()) {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    format!(
        "{} run root(s) skipped: {}{rest}\n",
        skipped.len(),
        named.join("; ")
    )
}

/// What a whole-root view says when it has no run to report.
///
/// Two different facts, which is the whole reason this is a function: a root
/// with nothing in it and a root whose every run was refused both rendered as
/// `no runs recorded`, and only one of them means there is nothing running.
fn nothing_to_report(survey: &Survey) -> String {
    let mut out = if survey.views.is_empty() && !survey.skipped.is_empty() {
        format!(
            "no run under {} could be read\n",
            one_line(&survey.root.display().to_string())
        )
    } else {
        "no runs recorded\n".to_string()
    };
    out.push_str(&skipped_lines(&survey.skipped));
    out
}
// llmlint: ignore-end[cli_output_contract]

/// Where a run stands: whether anything is driving it, and if not, whether it
/// ended, is paused on a decision, or was left with work it could still move.
///
/// One reading behind both halves of what a view says about a run — the word on
/// its row and the advice beneath it — so no combination of graph state and
/// driver state can make the two disagree. Read apart, they did: a run whose
/// graph had completed printed `SETTLED` and, directly under it, an invitation
/// to attach a fresh driver to finished work.
struct Standing {
    /// How the run is being driven.
    liveness: DriverLiveness,
    /// Whether the run, if nothing drives it, has ended or is paused — and on
    /// what, which the advice under a paused run names.
    reached: Reached,
    /// Whether every node of the graph is `done`, driven or not.
    complete: bool,
    /// Whether the loop has anything left to converge.
    ///
    /// Carried beside [`reached`](Self::reached) rather than read off it, because
    /// the two answer different questions: a converged run holding a waiting
    /// human action is paused — an `attest` moves it — and it has still settled,
    /// its driver having written its result and gone.
    convergence: Convergence,
    /// The live driver and its silence, which the advice under a `PARKED` run
    /// names.
    quiet: Quiet,
}

/// What the advice under a `PARKED` run names: the live driver, and how long the
/// run's journal has been quiet.
#[derive(Debug, Clone, Copy)]
struct Quiet {
    /// The driver the record names, where it names one.
    pid: Option<std::num::NonZeroU32>,
    /// When the run's journal was last written, in epoch milliseconds.
    last_write_at: Option<u64>,
}

impl Quiet {
    /// The prescription for a `PARKED` run, phrased once for both views that give
    /// it: the driver is live and quiet, and `stop` is the one way to end it —
    /// never `adopt`, which would take a live driver's run out from under it.
    fn advice(self, run: &str) -> String {
        let driver = self.pid.map_or_else(
            || "its driver is alive".to_string(),
            |pid| format!("driver pid {pid} is alive"),
        );
        let quiet = self.last_write_at.map_or_else(
            || "its journal has been quiet".to_string(),
            |last| {
                format!(
                    "its journal has been quiet for {}",
                    crate::telemetry::duration(sys::now_millis().saturating_sub(last))
                )
            },
        );
        format!(
            "{driver} and {quiet}; it is still driving the run — if you judge it wedged, \
             end it with: onepipeline stop {run}"
        )
    }
}

/// Whether every node of a run's graph reached a state the loop is finished
/// with, so no further pass is coming.
///
/// A named verdict rather than a bare flag, because it is what
/// [`has_settled`] answers and what the channel refuses a reply on: read as the
/// wrong polarity it queues a verdict where nothing drains it, or turns away the
/// one reply a live run was waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Convergence {
    /// Nothing is left to converge: the run has settled.
    Settled,
    /// Something can still move, with or without a driver attached to move it.
    Moving,
}

impl Convergence {
    /// The verdict for a graph whose nodes have all settled, or not.
    fn of(converged: bool) -> Self {
        if converged {
            Self::Settled
        } else {
            Self::Moving
        }
    }
}

/// Where a run's **graph** has got to, as one answer rather than as the several
/// questions it is read from.
///
/// A closed set, because the questions behind it are not independent and reading
/// them as though they were is how a contradiction gets a name: every node `done`
/// implies every node settled, so "complete but not converged" describes no graph
/// — except the empty one, which is not a finished run but a run that has not
/// started, and which is [`Unrecorded`](Self::Unrecorded) here rather than a
/// coincidence of two flags.
///
/// One vocabulary over two readers: the folding views read it off a status map
/// and the bounded listing off a summary document's status counts, and each
/// reader has its own constructor so no half-answer crosses between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GraphStanding {
    /// Nothing has recorded a graph for this run at all.
    Unrecorded,
    /// Something can still move, with or without a driver attached to move it.
    Moving,
    /// Every node settled, and every one of them is `done`.
    Complete,
    /// Every node settled, and not every one of them is `done`.
    Converged,
}

impl GraphStanding {
    /// Read off a run's folded status map.
    fn of_statuses(statuses: &BTreeMap<String, NodeStatus>) -> Self {
        // An empty status map is a run whose graph nothing has read, not a run
        // with nothing left to do: `is_terminal` and `state_of` both answer an
        // empty map with the settled reading, and taking it would report a run
        // that has recorded nothing as finished.
        if statuses.is_empty() {
            return Self::Unrecorded;
        }
        if !graph::is_terminal(statuses) {
            return Self::Moving;
        }
        if graph::state_of(statuses) == graph::GraphState::Complete {
            return Self::Complete;
        }
        Self::Converged
    }

    /// The same reading off a summary document: the same words, counted.
    ///
    /// `converged` is the document's own [`RunSummary::graph_complete`], which is
    /// that same "every node settled, and there is a node" — derived once, where
    /// the graph was in hand, rather than guessed back out of a count.
    fn of_counts(counts: &BTreeMap<String, u64>, converged: bool) -> Self {
        if counts.is_empty() {
            return Self::Unrecorded;
        }
        if !converged {
            return Self::Moving;
        }
        if counts.keys().all(|word| word == NodeStatus::Done.as_str()) {
            return Self::Complete;
        }
        Self::Converged
    }

    /// Whether the loop has anything left to converge.
    fn converged(self) -> bool {
        matches!(self, Self::Complete | Self::Converged)
    }
}

impl Standing {
    /// Read one run's standing, once.
    fn of(view: &RunView) -> Self {
        Self::of_parts(view, view.liveness(), &view.state.statuses())
    }

    /// The same standing, over a liveness and a status map the caller already
    /// read — so a reading that reports the liveness beside the word asks the
    /// host once, and the two cannot disagree.
    fn of_parts(
        view: &RunView,
        liveness: DriverLiveness,
        statuses: &BTreeMap<String, NodeStatus>,
    ) -> Self {
        let graph = GraphStanding::of_statuses(statuses);
        let reached = Reached::of(
            !liveness.is_undriven(),
            &statuses.values().copied().collect(),
            view.state.stop_recorded(),
            || decision_outstanding(&view.state, &view.paths),
            || Paused {
                human_actions: waiting_nodes(statuses),
                blocking_surface: blocking_surface(&view.paths),
            },
        );
        Self {
            liveness,
            reached,
            complete: graph == GraphStanding::Complete,
            convergence: Convergence::of(graph.converged()),
            quiet: Quiet {
                pid: view.launch.driver_pid(),
                last_write_at: view.state.last_write_at,
            },
        }
    }

    /// The same standing, off one row of a bounded listing.
    ///
    /// The graph is read off the document's own status counts rather than off a
    /// status map, in the same words and by the same reading. Whether the run
    /// ended or is paused is the fold's own reading over the statuses the document
    /// counts, its recorded stop, and the decision the run's channel and the
    /// document's waiting nodes hold — so a row and a fold of one run give one
    /// word. A count under a word this build does not read is a graph it cannot
    /// judge, and reads as neither.
    fn of_row(row: &Row<'_>) -> Self {
        let graph = GraphStanding::of_counts(&row.summary.node_counts, row.summary.graph_complete);
        let liveness = row.liveness();
        let present: Option<std::collections::BTreeSet<NodeStatus>> = row
            .summary
            .node_counts
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(word, _)| NodeStatus::parse(word))
            .collect();
        let reached = present.map_or(Reached::Neither, |present| {
            Reached::of(
                !liveness.is_undriven(),
                &present,
                row.summary.stop_recorded,
                || row.summary.awaiting_human_action || blocking_surface(&row.paths),
                || Paused {
                    human_actions: row.summary.waiting.clone(),
                    blocking_surface: blocking_surface(&row.paths),
                },
            )
        });
        Self {
            liveness,
            reached,
            complete: graph == GraphStanding::Complete,
            convergence: Convergence::of(graph.converged()),
            quiet: Quiet {
                pid: row.summary.pid,
                last_write_at: crate::heartbeat::last_write_with_beats(
                    &row.paths,
                    row.summary.last_write_at,
                ),
            },
        }
    }

    /// The word a view prints for how the run is being driven, or how it ended.
    fn word(&self) -> &'static str {
        match &self.reached {
            Reached::Ended(kind) => kind.word(),
            Reached::Paused(_) => PAUSED_WORD,
            Reached::Neither if self.complete => EndingKind::Complete.word(),
            Reached::Neither => self.liveness.as_str(),
        }
    }

    /// What this run needs before it can move again, where it needs anything.
    ///
    /// `None` for a run something drives, and for one that ended: its ending is
    /// its whole reading, and a driver attached to it settles it again having
    /// moved nothing. A paused run needs its decision settled, and is told how —
    /// whether nothing drives it or a retained driver waits on that decision.
    /// What is left is a run whose driver went while it had work it could still
    /// move — the run `adopt` exists for.
    ///
    /// The other driven run given advice is one whose word is `PARKED`: its live
    /// driver has gone quiet, and the operator is told so and how to end it if it
    /// is wedged. One that settled while quiet reads `SETTLED`, and needs nothing.
    fn intervention(&self) -> Option<Intervention<'_>> {
        if self.word() == DriverLiveness::Parked.as_str() {
            return Some(Intervention::Quiet(self.quiet));
        }
        if let Reached::Paused(decision) = &self.reached {
            return Some(Intervention::Decide(decision));
        }
        if !self.liveness.is_undriven() {
            return None;
        }
        match &self.reached {
            Reached::Ended(_) => None,
            Reached::Paused(decision) => Some(Intervention::Decide(decision)),
            Reached::Neither => Some(Intervention::Adopt),
        }
    }
}

/// What a run nothing is driving needs before it can move again — or, for a
/// live driver gone quiet, what an operator may do about it.
enum Intervention<'a> {
    /// Nothing: the driver is live, and `stop` ends it if it is wedged.
    Quiet(Quiet),
    /// A fresh driver, and nothing else: work is waiting on the frontier for it.
    Adopt,
    /// The decision a paused run is held on, settled — or the run stopped.
    Decide(&'a Paused),
}

/// The prescription for a paused run, phrased once for both views that give it:
/// each way its decision is settled, and the one way to end it instead.
fn settle_or_stop(run: &str, decision: &Paused) -> String {
    let mut ways: Vec<String> = decision
        .human_actions
        .iter()
        .map(|node| {
            format!(
                "complete the waiting human action {node} with: onepipeline attest {run} \
                 {node} — or retire it with a `drop` on: onepipeline reply {run}"
            )
        })
        .collect();
    if decision.blocking_surface {
        ways.push(format!(
            "answer the blocking planner question with: onepipeline reply {run}"
        ));
    }
    ways.push(format!("or end the run with: onepipeline stop {run}"));
    format!("it is paused on a decision: {}", ways.join("; "))
}

/// The word a view prints for how a run is being driven.
///
/// A run whose graph completed is **settled**, not abandoned: its driver is
/// gone because there was nothing left for it to do. Reporting `DRIVER DEAD`
/// there would send a planner to intervene in finished work.
pub fn liveness_word(view: &RunView) -> &'static str {
    Standing::of(view).word()
}

/// The same word off one row of a **bounded listing**, for a verb that reports a
/// run without folding it.
///
/// The listing's own reading, reached rather than reimplemented: `runs` prints
/// this word for this run, and a second derivation of it would be a second
/// standing to keep true. Reading it costs what a row costs — the host's answer
/// about the recorded driver and the run's own channel — and no part of the run's
/// merged event store.
pub(crate) fn summary_standing_word(root: &Path, summary: &RunSummary) -> &'static str {
    Standing::of_row(&Row::of(root, summary)).word()
}

/// Whether a run has **settled**: every node of its graph reached a state the
/// loop is finished with, so there is no pass left to read anything handed to it.
///
/// A fact about the run rather than about a process, and deliberately so.
/// [`DriverLiveness`] answers *who is driving*, which is a different question
/// with a different answer at the same instant: a driver that has written the
/// run's result and released its ownership lock is still in the process table
/// for as long as it takes to exit, and reads as `ACTIVE` throughout. Anything
/// deciding whether a run can still take work in — `reply` is the one that
/// costs, because a reply queued for a run nobody will drive again is delivered
/// to nothing — has to ask this instead, or its answer depends on the order in
/// which a driver exits.
///
/// A run whose graph nothing has recorded has **not** settled: an empty status
/// map is a run that has not started, and `Standing::of` states that reading
/// once for every reader of it.
///
/// Crate-visible: what the contract names here is what a view *renders*, and this
/// is a reading the channel's own refusal shares with them rather than a promise
/// to a consumer.
pub(crate) fn has_settled(view: &RunView) -> bool {
    Standing::of(view).convergence == Convergence::Settled
}

/// Whether a run has **ended**: the reading `status` reports as its `ending` and
/// `runs` as a `SETTLED` or `ENDED` word — nothing drives it, and it neither is
/// paused on a decision nor holds work its driver went while it could still move.
///
/// Read off the run's bounded summary document where that is current for its
/// journal, as `runs` reads one row, and off a fold resumed from its checkpoint
/// where it is not. A run whose records cannot be read has not been shown to have
/// ended, so it reads as not ended. Asked by a driver of *another* run waiting on a
/// node of this one, which is why it costs a row rather than a fold.
pub(crate) fn has_ended(paths: &RunPaths) -> bool {
    let root = paths
        .dir
        .parent()
        .map_or_else(ledger::runs_root, Path::to_path_buf);
    let stamp = crate::summary::journal_stamp(paths);
    let current = ledger::read_json_opt::<RunSummary>(&paths.summary()).filter(|summary| {
        summary.run_id == paths.run && (summary.journal_len, summary.journal_mtime_ms) == stamp
    });
    let standing = match &current {
        Some(summary) => Standing::of_row(&Row::of(&root, summary)),
        // llmlint: ignore[changed_behavior_has_e2e] reached only where the document lags the journal — a read between an append and the summary rewrite that follows it, or a run predating the document — which no journey can place; it is `Standing::of`, the reading every `status` journey drives, and `crossdag::a_driver_gives_up_on_an_upstream_that_ended_or_never_existed_and_says_which` drives the row arm beside it.
        None => match RunView::open_current(paths) {
            Ok(view) => Standing::of(&view),
            Err(_) => return false,
        },
    };
    matches!(standing.reached, Reached::Ended(_))
}

/// Whether this run's driver tier leaves room to say anything about the graph
/// **watching** it.
///
/// Only a run that is actually executing does. A settled run needs no observer,
/// and a run nothing is driving has bigger news on the same line — reporting
/// either as unwatched would send an operator after a graph whose absence is not
/// the problem. The verdict itself is [`watching`]; this is the gate in front of
/// asking for one, which is also what keeps the launch record unread for every
/// row that could not print the answer.
fn may_report_an_observer(standing: &Standing) -> bool {
    standing.word() == DriverLiveness::Driving.as_str()
}

/// That word, and — where the driver recorded one — why nothing is watching.
///
/// The reason travels on the same line rather than under it, because this is the
/// one observer verdict a reader has to act on and the act depends on which
/// reason it is: a bound that is spent is a run to take over, and a graph that
/// would not start is a graph to fix first.
fn observer_suffix(view: &RunView, standing: &Standing) -> String {
    observer_phrase(
        may_report_an_observer(standing).then(|| observer_liveness(&view.launch)),
        &view.launch.observer_ending,
    )
}

/// The suffix itself, from the verdict and the reason it may carry.
///
/// One phrasing over both readers, for the reason [`tally`] is one: the listing
/// reads the observer off a summary document and the folding views read it off a
/// launch record, and a suffix worded twice is a suffix that drifts.
fn observer_phrase(verdict: Option<ObserverLiveness>, ending: &str) -> String {
    match verdict {
        None | Some(ObserverLiveness::Watching) => String::new(),
        Some(verdict @ ObserverLiveness::ObserverNotRestarted) => {
            format!("  {}: {}", verdict.as_str(), ending)
        }
        Some(verdict) => format!("  {}", verdict.as_str()),
    }
}

/// One run of a **bounded listing**, as the two views that render one read it.
///
/// The counterpart of [`RunView`] on the cheap path, and the distinction between
/// them is the whole of this type's reason to exist: a detail read may fold a
/// run's merged store, and a listing may never — a host holding five hundred runs
/// answers `runs` by reading five hundred bounded documents, not eleven gigabytes
/// of journal. What is *not* on the document stays a read of the host at the
/// moment of the question: whether the driver process is alive, what the run's
/// channel is holding, and whether a change has reached its base.
struct Row<'a> {
    /// Where the run's durable state lives, for exactly those reads.
    paths: RunPaths,
    /// The run's own record of itself, read rather than folded.
    summary: &'a RunSummary,
}

impl<'a> Row<'a> {
    fn of(root: &Path, summary: &'a RunSummary) -> Self {
        Self {
            paths: RunPaths::under(root, &summary.run_id),
            summary,
        }
    }

    /// How the run is being driven, read from the host now.
    ///
    /// **A driver the document names as over is asked of the launch record
    /// too.** The document copies the record's claim at each append, and a
    /// driver claims a run by rewriting the record without appending: a detached
    /// launch's retained driver, until its loop first appends, leaves a document
    /// current against the journal that names the launcher it took over from —
    /// a process that has exited. Read off the document alone that run is
    /// `DRIVER DEAD` while its driver is working. So where the document's claim
    /// reads over and the record names another, the record's is the one judged;
    /// a run whose driver did die names the same claim in both and pays the one
    /// read, and a live one pays nothing.
    fn liveness(&self) -> DriverLiveness {
        let judged = |host: Option<&str>, pid, started: Option<&str>| {
            driver_liveness(
                self.summary.stop_recorded
                    || let_go(host, pid, self.summary.let_go_by.as_ref(), &self.paths),
                host,
                pid,
                started,
                self.summary.last_write_at,
                self.summary.awaiting_human_action,
                &self.paths,
            )
        };
        let (host, pid, started) = (
            self.summary.host.as_deref(),
            self.summary.pid,
            self.summary.started.as_deref(),
        );
        let verdict = judged(host, pid, started);
        if verdict != DriverLiveness::DriverDead || self.summary.stop_recorded {
            return verdict;
        }
        match ledger::read_json_opt::<LaunchRecord>(&self.paths.launch()) {
            Some(launch)
                if (
                    launch.recorded_host(),
                    launch.driver_pid(),
                    launch.driver_stamp(),
                ) != (host, pid, started) =>
            {
                judged(
                    launch.recorded_host(),
                    launch.driver_pid(),
                    launch.driver_stamp(),
                )
            }
            _ => verdict,
        }
    }

    /// Whether anything is watching the run, where its driver tier leaves room
    /// to say so.
    ///
    /// Read off the **launch record**, and deliberately not off the summary
    /// document beside it: a driver rewrites what this asks under a live run and
    /// appends nothing — one that finds its observer gone starts another and
    /// records the new graph run, one that stops starting another records why —
    /// so a stored answer would name a graph run that had ended and say nothing
    /// about a run nobody will watch again. The read is a small file, it is not
    /// the run's merged store, and it happens only for a run this listing is
    /// already reporting as being driven.
    ///
    /// A record this build cannot read leaves the suffix off, which is where
    /// every unreadable observer input resolves: a run reported unwatched invites
    /// an operator to intervene, and doing that to a working observer is worse
    /// than saying nothing.
    fn observer_suffix(&self, standing: &Standing) -> String {
        if !may_report_an_observer(standing) {
            return String::new();
        }
        let Some(launch) = ledger::read_json_opt::<LaunchRecord>(&self.paths.launch()) else {
            return String::new();
        };
        observer_phrase(Some(observer_liveness(&launch)), &launch.observer_ending)
    }

    /// The `n/m done` line, with every landing it counts decided **now** —
    /// which is why the counts come off the document and the landings do not.
    fn tally(&self) -> String {
        let render = rendering(Rendered::Summary, &self.summary.run_id);
        let counted = |word: NodeStatus| {
            usize::try_from(*self.summary.node_counts.get(word.as_str()).unwrap_or(&0))
                .unwrap_or(usize::MAX)
        };
        // Saturating rather than summed, because every one of these counts is
        // *external input* — a document on disk that some other build wrote, and
        // that a hand-edit can put any number in — and a plain sum of them
        // overflows into a panic on a debug build rather than into a row that
        // reads oddly.
        let total = self
            .summary
            .node_counts
            .values()
            .copied()
            .map(|count| usize::try_from(count).unwrap_or(usize::MAX))
            .fold(0usize, usize::saturating_add);
        tally(
            counted(NodeStatus::Done),
            total,
            counted(NodeStatus::Skipped),
            &self.outstanding(&render),
        )
    }

    /// What of this run's work has not reached a base, asked of the document's
    /// own landing inputs and answered by reading the repository now.
    ///
    /// The one fact on this path that is deliberately *not* served out of the
    /// document. See [`RunSummary::landings`].
    fn outstanding(&self, render: &Rendering) -> Outstanding {
        // Every landing below asked together, so each repository is read once for
        // the whole count — the same nodes [`reported_landing_of`] reads, by the
        // same rules.
        let asked: Vec<crate::vcs::Question<'_>> = landing_questions(self.summary).collect();
        crate::vcs::landings_of(&asked);
        let mut outstanding = Outstanding::default();
        for (node, landing) in &self.summary.landings {
            if landing.drafted {
                continue;
            }
            let reported = reported_landing_of(
                &self.summary.run_id,
                render,
                node,
                Landing::parse(&landing.landing),
                // A stated landing reaches a summary as the `landed` word the
                // fold wrote for it, which is all a count reads: it is never
                // re-read here either.
                None,
                landing.branch.as_deref(),
                landing.repo.as_deref(),
            );
            match reported.stands() {
                Stands::NotLanded => outstanding.not_landed.push(node.clone()),
                Stands::Undecided => outstanding.undecided.push(node.clone()),
                Stands::Landed | Stands::NoChangeToLand => {}
            }
        }
        outstanding
    }

    fn unread(&self) -> Unread {
        Unread::of(&crate::channel::ChannelState::new(&self.paths).queue())
    }
}

/// What a run's row asks about its landings: a drafted node is not counted, and a node
/// recorded landed or naming no branch or repository is never read.
fn landing_questions(summary: &RunSummary) -> impl Iterator<Item = crate::vcs::Question<'_>> {
    summary
        .landings
        .iter()
        .filter(|(_, landing)| {
            !landing.drafted && Landing::parse(&landing.landing) != Some(Landing::Landed)
        })
        .filter_map(|(node, landing)| {
            Some(crate::vcs::Question {
                node,
                branch: landing.branch.as_deref()?,
                repo: Some(landing.repo.as_deref()?),
            })
        })
}

/// What a listing's own landing reads are recorded against: they are every row's at once.
const WHOLE_LISTING: &str = "(listing)";

/// Each of `rows` drawn, in order, every landing any of them reports asked first and each
/// repository once for all of them. `view` is the render the rows are, which those reads are
/// counted against.
fn drawn(
    rows: &[&RunSummary],
    view: Rendered,
    draw: impl Fn(&RunSummary) -> String + Sync,
) -> Vec<String> {
    let asked: Vec<crate::vcs::Question<'_>> = rows
        .iter()
        .flat_map(|summary| landing_questions(summary))
        .collect();
    let pass = {
        let _asking = crate::rendercost::rendering(view, WHOLE_LISTING);
        crate::vcs::ListingPass::read(&asked)
    };
    pass.draw(rows, |summary| draw(summary))
}

/// A grouped listing's text: each group's header over the rows of its runs. A group
/// narrowed to nothing — `--mine` over a project every run of which is somebody else's —
/// has no row to head.
fn grouped_rows(
    projects: &Projects,
    view: Rendered,
    draw: impl Fn(&RunSummary) -> String + Sync,
) -> String {
    let all: Vec<&RunSummary> = projects
        .groups
        .iter()
        .flat_map(|group| &group.runs)
        .collect();
    let mut rows = drawn(&all, view, draw).into_iter();
    let mut out = String::new();
    for group in projects
        .groups
        .iter()
        .filter(|group| !group.runs.is_empty())
    {
        out.push_str(&group.header());
        out.extend(rows.by_ref().take(group.runs.len()));
    }
    out
}

/// A bounded listing grouped by the project each run was launched from.
///
/// The relation a listing of run ids leaves in a supervisor's memory — *these
/// four runs are the same piece of work* — made a type: the engine records the
/// project on every launch record and every summary document, and this is the
/// listing read back along it. **The default shape of a listing**: `runs`,
/// `status` given no run and `goals` given no run render this, and `runs --flat`
/// is the ungrouped list beside it.
///
/// Built off a [`Listing`] and nothing else, so it costs what a listing costs and
/// folds nothing. A run whose summary carries no project — a record written
/// before the store was where a plan came from — is in one ordinary group of its
/// own, with [`project`](ProjectGroup::project) `None`, rendered `(no project)`
/// and ordered by its own recency exactly as every other group is: never hidden,
/// and never last by rule.
#[derive(Debug, Clone, PartialEq)]
pub struct Projects {
    /// The runs root the listing read. Named on the output, because it is the
    /// scope of every claim made from it.
    pub root: PathBuf,
    /// The groups, **newest activity first**: by the group's own
    /// [`last_write_at`](ProjectGroup::last_write_at), then by project id, so the
    /// order is total and stable. A group nothing datable was written to sorts
    /// last among the groups, then by id.
    pub groups: Vec<ProjectGroup>,
    /// The run roots that did not read, each with the reason it was refused — on
    /// the same terms [`Listing::skipped`] states.
    pub skipped: Vec<Skipped>,
}

/// One project's runs, as a grouped listing reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectGroup {
    /// The effective qualified project group, or `None` for ungrouped runs.
    // llmlint: ignore[invalid_states_unrepresentable] ProjectGroup.project is the existing public Option<String> field the contract preserves; replacing it with RunGroup would change that public shape beyond the tasked field additions. Its value is projected from RunSummary.group, whose launch and overlay inputs are validated, and grouping only compares those recorded ids.
    pub project: Option<String>,
    /// The newest launch name from the project or its copies, else the native id.
    pub name: Option<String>,
    /// The newest [`RunSummary::last_write_at`] in the group — the recency the
    /// group is ordered by.
    pub last_write_at: Option<u64>,
    /// The group's runs, in the [`Listing`]'s own order: most recently written
    /// first, then by id.
    pub runs: Vec<RunSummary>,
}

/// What a header names a group whose runs recorded no project.
pub const NO_PROJECT: &str = "(no project)";

/// What every group header opens with, and no run line can: a run id is one
/// path segment, and `status` and `goals` open a run's own line with it.
pub const GROUP_HEADER: &str = "== ";

impl Projects {
    /// Group a listing's rows by project.
    ///
    /// Keyed by effective [`RunSummary::group`]. Groups take their order from
    /// newest activity and their name from the newest launch belonging to that
    /// project or a recorded copy; runs keep the listing's order inside a group.
    pub fn of(listing: &Listing) -> Self {
        let mut groups: Vec<ProjectGroup> = Vec::new();
        for summary in &listing.summaries {
            let project = summary.group.clone();
            let group = match groups.iter_mut().find(|group| group.project == project) {
                Some(group) => group,
                None => {
                    groups.push(ProjectGroup {
                        project,
                        name: None,
                        last_write_at: None,
                        runs: Vec::new(),
                    });
                    groups.last_mut().expect("the group just pushed")
                }
            };
            group.last_write_at = group.last_write_at.max(summary.last_write_at);
            group.runs.push(summary.clone());
        }
        for group in &mut groups {
            group.name = group
                .runs
                .iter()
                .rev()
                .filter(|run| {
                    let launch = ledger::read_json::<LaunchRecord>(
                        &RunPaths::under(&listing.root, &run.run_id).launch(),
                    );
                    run.group.is_some()
                        && (run.group.as_deref() == Some(run.project.as_str())
                            || launch.is_ok_and(|launch| launch.project_origin == run.group))
                })
                .max_by_key(|run| &run.started_at)
                .and_then(|run| run.name.clone())
                .or_else(|| {
                    group.project.as_deref().map(|id| {
                        id.split_once(':')
                            .map_or(id, |(_, native)| native)
                            .to_owned()
                    })
                });
        }
        groups.sort_by(|a, b| {
            b.last_write_at
                .cmp(&a.last_write_at)
                .then_with(|| a.project.cmp(&b.project))
        });
        Self {
            root: listing.root.clone(),
            groups,
            skipped: listing.skipped.clone(),
        }
    }

    /// Every run across the groups, in the [`Listing`]'s own order — most
    /// recently written first, then by id — which is the flat listing the groups
    /// were built from.
    pub fn flat(&self) -> Vec<&RunSummary> {
        let mut rows: Vec<&RunSummary> = self.groups.iter().flat_map(|group| &group.runs).collect();
        rows.sort_by(|a, b| {
            b.last_write_at
                .cmp(&a.last_write_at)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        rows
    }

    /// Whether the listing has no run to report at all.
    fn is_empty(&self) -> bool {
        self.groups.iter().all(|group| group.runs.is_empty())
    }
}

impl ProjectGroup {
    /// The header line a grouped listing opens the group with: [`GROUP_HEADER`],
    /// the project id — or [`NO_PROJECT`] — and the plan's name where one was
    /// recorded.
    ///
    /// Opened with a marker no run line can start with, which is how it is told
    /// from the run lines beneath it: those are rendered exactly as the flat
    /// listing renders them, so a reader grepping a run's own lines out of a
    /// grouped listing finds the bytes it always found.
    pub fn header(&self) -> String {
        let project = self.project.as_deref().unwrap_or(NO_PROJECT);
        match &self.name {
            Some(name) => format!("{GROUP_HEADER}{project} — {}\n", one_line(name)),
            None => format!("{GROUP_HEADER}{project}\n"),
        }
    }
}

/// `onepipeline runs`: the listing as the binary prints it by default, grouped
/// by project.
///
/// A run root under this root that could not be read is named at the end rather
/// than dropped: an empty listing on a host that holds runs is the reading that
/// costs the most, because it is the one a planner acts on by starting more work.
/// `verbs::render_runs` is where the layout is chosen; this is the default one.
pub fn runs(root: &Path, mine_only: bool, session: &str) -> String {
    runs_of(
        &crate::verbs::runs(root, session, mine_only),
        Grouping::Grouped,
        session,
    )
}

/// `onepipeline runs`, over a grouped listing, laid out either way.
///
/// One row renderer behind both layouts, so a run's lines inside a group are
/// byte for byte the lines the flat listing renders for it.
pub(crate) fn runs_of(projects: &Projects, grouping: Grouping, session: &str) -> String {
    let row = |summary: &RunSummary| runs_row(&projects.root, summary, session);
    let mut out = match grouping {
        Grouping::Flat => drawn(&by_id(projects.flat()), Rendered::Summary, row).concat(),
        Grouping::Grouped => grouped_rows(projects, Rendered::Summary, row),
    };
    if projects.is_empty() {
        return nothing_grouped(projects);
    }
    out.push_str(&skipped_lines(&projects.skipped));
    out
}

/// One run's lines of `onepipeline runs`: its row, and beneath it either what a
/// run nothing is driving needs, or what nobody has read.
fn runs_row(root: &Path, summary: &RunSummary, session: &str) -> String {
    let owned = ledger::owned_by(&summary.session, session);
    let row = Row::of(root, summary);
    let marker = if owned { '*' } else { ' ' };
    let standing = Standing::of_row(&row);
    let mut out = format!(
        "{marker} {:<24} {:<24} {}  {}{}\n",
        summary.run_id,
        ledger::owner_label(&summary.launcher, &summary.session, session),
        row.tally(),
        standing.word(),
        row.observer_suffix(&standing)
    );
    // A run reported stopped keeps the line saying why it stopped rather
    // than an invitation to read updates nothing will follow up on. A run
    // that needs no intervention falls through to those updates instead:
    // its work is over, and what is left to say about it is what nobody has
    // read yet. So does a `PARKED` one, whose live driver will still read them.
    match standing.intervention() {
        Some(Intervention::Adopt) => {
            out.push_str(&format!(
                "    {} — its ledger is intact; attach a fresh driver with: \
                 onepipeline adopt {}\n",
                standing.word(),
                summary.run_id
            ));
            return out;
        }
        Some(Intervention::Decide(decision)) => {
            out.push_str(&format!(
                "    {} — {}\n",
                standing.word(),
                settle_or_stop(&summary.run_id, decision)
            ));
            return out;
        }
        Some(Intervention::Quiet(quiet)) => out.push_str(&format!(
            "    {} — {}\n",
            standing.word(),
            quiet.advice(&summary.run_id)
        )),
        None => {}
    }
    let unread = row.unread();
    if let (count, Some(stale)) = (unread.count, unread.oldest_seconds) {
        if count > 0 {
            out.push_str(&format!(
                "    {count} planner update(s) waiting ({}), unread for {}; \
                 read them with: onepipeline next {}\n",
                unread.phrase(),
                crate::telemetry::duration(stale * 1_000),
                summary.run_id
            ));
        }
    }
    out
}

/// Rows in the order the flat views render them: **by run id**.
///
/// [`Listing`] serves its rows most recently written first, which is the order
/// the ordering key on the document exists to make answerable without a fold,
/// and the grouped listing keeps that order inside each group. The flat views
/// render by id instead, because that is the order every reader of `runs --flat`
/// and the old `runs` has ever read them in and the row's own id is the thing
/// they scan for.
fn by_id(mut rows: Vec<&RunSummary>) -> Vec<&RunSummary> {
    rows.sort_by(|a, b| a.run_id.cmp(&b.run_id));
    rows
}

/// What a listing says when it has no run to report.
///
/// The same two facts [`nothing_to_report`] tells apart, over the listing's own
/// account of what it refused: a root with nothing in it and a root whose every
/// run was refused both rendered as `no runs recorded`, and only one of them
/// means there is nothing running.
///
/// A group that was read and then narrowed to nothing is still a run that was
/// read: `runs --mine` over a root holding other sessions' work says `no runs
/// recorded`, never that nothing under the root could be read.
fn nothing_grouped(projects: &Projects) -> String {
    // llmlint: ignore-block[cli_output_contract] a refused run root is part of the answer,
    // not a failure of the command, on the terms `skipped_lines` and its own block state:
    // this empty case *replaces* `no runs recorded`, so it cannot live on a stream other
    // than the answer it replaces.
    let mut out = if projects.groups.is_empty() && !projects.skipped.is_empty() {
        format!(
            "no run under {} could be read\n",
            one_line(&projects.root.display().to_string())
        )
    } else {
        "no runs recorded\n".to_string()
    };
    out.push_str(&skipped_lines(&projects.skipped));
    out
    // llmlint: ignore-end[cli_output_contract]
}

/// The **run-level** lines of `onepipeline status`: what it says about the run
/// itself rather than about any one of its nodes.
///
/// One phrasing over two readers, and the split is the point. `status` given one
/// run is a detail read and folds that run's whole store to say what each of its
/// nodes is doing; `status` given none is a **listing**, and answers these lines
/// out of each run's bounded summary document. Two wordings of the run's own
/// standing would be two things to keep true, and a supervisor reads them one
/// after the other.
fn status_run_lines(
    paths: &RunPaths,
    standing: &Standing,
    observer: &str,
    tally: &str,
    unread: &Unread,
) -> String {
    let run = &paths.run;
    let mut out = format!("{run}  {}{observer}  {tally}\n", standing.word());
    if let Some(intervention) = standing.intervention() {
        out.push_str(&match intervention {
            Intervention::Adopt => format!(
                "  {}: nothing is driving this run; adopt it or stop it\n",
                standing.word()
            ),
            Intervention::Quiet(quiet) => {
                format!("  {}: {}\n", standing.word(), quiet.advice(run))
            }
            Intervention::Decide(decision) => format!(
                "  {}: nothing is driving this run and {}\n",
                standing.word(),
                settle_or_stop(run, decision)
            ),
        });
    }
    // Whatever is in the slot, said either way — but not the same way. A surface
    // nobody is waiting on any more is not a decision this run is held on, and
    // reporting it as one is the defect this line used to have; saying nothing
    // about it instead would lose the last place its text is shown, since it has
    // been delivered and `next` does not hand it out twice.
    if let Some(held) = crate::channel::ChannelState::new(paths).held() {
        out.push_str(&format!(
            "  {}: {} — {}\n",
            match (held.abandoned, held.blocking) {
                (true, _) => "a planner update nobody is waiting on any more",
                (false, true) => "waiting for planner decision",
                (false, false) => "waiting for planner reply",
            },
            held.kind,
            held.message
        ));
    }
    if unread.count > 0 {
        out.push_str(&format!(
            "  {} planner update(s) waiting ({}), unread for {}\n",
            unread.count,
            unread.phrase(),
            crate::telemetry::duration(unread.oldest_seconds.unwrap_or(0) * 1_000)
        ));
    }
    // Off the count above and said out loud anyway. Nothing is waiting for an
    // answer to these, so counting them would inflate the one line a supervisor
    // may not filter — but their text is still in the queue and still worth
    // reading, and a surface that vanished without a word would be the same
    // silence from the other direction.
    if unread.abandoned > 0 {
        out.push_str(&format!(
            "  {} planner update(s) nobody is waiting on: whatever raised them ended \
             without an answer; read them with: onepipeline next {run}\n",
            unread.abandoned
        ));
    }
    out
}

/// `onepipeline status` given **no run**: the bounded listing.
///
/// Every run under the root, at a cost that does not grow with any of their
/// journals — the run-level lines alone, read out of each run's summary
/// document. What each node of a run is doing is `status <RUN>`'s to say, and
/// that is a detail read which folds: a per-node block for every run on a host
/// is a fold of every store on it, which is the cost this path exists to remove.
///
/// Grouped by project, under a header line each, with the run-level lines
/// beneath it exactly as the flat listing renders them.
pub(crate) fn status_listed(projects: &Projects) -> String {
    let mut out = grouped_rows(projects, Rendered::Status, |summary| {
        status_row(&projects.root, summary)
    });
    if projects.is_empty() {
        return nothing_grouped(projects);
    }
    out.push_str(&skipped_lines(&projects.skipped));
    out
}

/// One run's run-level lines of `onepipeline status`, off its bounded document.
fn status_row(root: &Path, summary: &RunSummary) -> String {
    let row = Row::of(root, summary);
    // Opened before anything under it renders, so the tally this line
    // carries and the landings it counts are one render and ask each node
    // once between them.
    let _render = rendering(Rendered::Status, &summary.run_id);
    let standing = Standing::of_row(&row);
    status_run_lines(
        &row.paths,
        &standing,
        &row.observer_suffix(&standing),
        &row.tally(),
        &row.unread(),
    )
}

/// `onepipeline status`.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the second source is `docs/contract-divergences.md` entry 33, and the gate reconciling it is `tests/contract.rs`: it refuses an entry that is neither marked resolved with the contract naming what its ruling adopted, nor marked open with the proposal it waits on. Entry 33 is open and states this exact proposal, because the contract is approved verbatim and amending it is the planner's, never this repository's.
pub fn status(survey: &Survey) -> String {
    let mut out = String::new();
    for view in &survey.views {
        out.push_str(&status_of(view));
    }
    if out.is_empty() {
        return nothing_to_report(survey);
    }
    out.push_str(&skipped_lines(&survey.skipped));
    out
}

/// `onepipeline status <RUN>`: one run's **detail** read, its run-level lines
/// and the block under them saying what each of its nodes is doing. The host's
/// providers are not asked: `--providers` is what asks them.
pub(crate) fn status_of(view: &RunView) -> String {
    status_reporting(view, Providers::Omitted)
}

/// Whether a `status` view ends with the host's provider report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Providers {
    /// `--providers`: the report is asked for and printed.
    Reported,
    /// The default: the report is neither asked for nor written, and nothing
    /// else in the view moves.
    Omitted,
}

/// One line per launch-recorded hook a `hook migrate` moved: the command in force,
/// which every later invocation of the hook runs, and the latest migration's reason.
/// Nothing for a run whose hooks are all the launch's own.
fn migrated_hook_lines(view: &RunView) -> String {
    view.state
        .migrated_hooks
        .iter()
        .map(|(hook, now)| {
            format!(
                "  hook {hook}: {} — migrated {}: {}\n",
                now.command,
                now.at,
                one_line(&now.reason)
            )
        })
        .collect()
}

/// [`status_of`], with the provider report said or left out.
pub(crate) fn status_reporting(view: &RunView, providers: Providers) -> String {
    let _queue = crate::channel::one_command_queue_read();
    // Asked before anything else is read, so a host that answers as slowly as the landing
    // read does holds nothing up.
    let asked = crate::review::ask(&view.paths, &view.state, || !view.liveness().is_undriven());
    let mut out = String::new();
    for event in &view.state.recalled {
        if event.source == crate::event::Source::Pipeline
            && event.kind.0 == crate::journal::PipelineKind::DriverTakenOver.as_str()
        {
            if let Ok(taken) = serde_json::from_value::<crate::payload::DriverTakenOver>(
                serde_json::Value::Object(event.payload.clone()),
            ) {
                for node in &taken.restarting {
                    out.push_str(&crate::continuation::restart_guidance(
                        node,
                        &taken.previous.host,
                    ));
                    out.push('\n');
                }
            }
        }
    }

    {
        // Opened before anything under it renders, so the summary this line
        // carries and the outstanding-landing lines below it are one render and
        // ask each node once between them.
        let render = rendering(Rendered::Status, &view.paths.run);
        // The nodes this render reports a landing on — the summary's, and every
        // node holding a change request — asked together, so each repository is
        // read once for all of them.
        let statuses = view.state.statuses();
        let mut reported = summarised(view);
        reported.extend(
            statuses
                .keys()
                .filter(|id| view.state.change_urls.contains_key(*id)),
        );
        read_side_by_side(view, &reported);
        let standing = Standing::of(view);
        out.push_str(&status_run_lines(
            &view.paths,
            &standing,
            &observer_suffix(view, &standing),
            &view.summary(),
            &view.unread(),
        ));
        // Before anything about a node, because it is what every node line
        // under it has to be read against: a run under a host shutdown is not a
        // wedged run to intervene in, it is one waiting to be picked up.
        let shutdown = HostShutdown::of(view);
        if let Some(shutdown) = &shutdown {
            out.push_str(&shutdown.line(&view.paths.run));
        }
        out.push_str(&driver_exit_lines(view));
        out.push_str(&check_ending_lines(view));
        out.push_str(&note_lines(view));
        out.push_str(&migrated_hook_lines(view));
        // What this run carried on from its project's store rather than ran, and where each
        // node it continued stands: a reader of a run launched on a host that never ran
        // them would otherwise find drafts with no dispatch behind them.
        if let Some(from) = FromTheStore::of(view) {
            out.push_str(&from.line());
            for node in from.continued.keys() {
                out.push_str(&format!(
                    "  {node}: continued from the store{}
",
                    from.where_it_stands(view, node)
                ));
            }
        }
        let statuses = view.state.statuses();
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Running {
                continue;
            }
            let age = view
                .state
                .dispatched_at
                .get(id)
                .map(|at| sys::now_millis().saturating_sub(*at));
            let age = crate::telemetry::duration(age.unwrap_or(0));
            if let Some(shutdown) = &shutdown {
                out.push_str(&format!("  {id}: {}, {age} in\n", shutdown.became_of(id)));
                continue;
            }
            if view.state.stop_recorded() {
                // What this node last did stays on the record and is
                // deliberately not repeated here — see [`ENDED_BY_THE_STOP`].
                let became = became_of_the_worker(&view.state);
                out.push_str(&format!("  {id}: {became}, {age} in\n"));
                continue;
            }
            out.push_str(&format!("  {id}: running for {age}"));
            match view.state.activity.get(id) {
                // A node the ledger records as running that no live dispatch is
                // driving is `UNDRIVEN`. Deliberately not `parked`: that word
                // means the opposite here — a node the planner idled with
                // `cancel`.
                None => out.push_str(&format!(" — {}", DriverLiveness::Undriven.as_str())),
                Some(activity) => out.push_str(&format!(" — {}", working(activity))),
            }
            // A restack is the node's own settled draft being moved, which the
            // word `running` alone would read as its work being done again.
            if let Some(onto) = view.state.restacking.get(id) {
                out.push_str(&format!(
                    "; restacking onto {}",
                    onto.as_slice()
                        .iter()
                        .map(|onto| format!(
                            "{} at {}",
                            one_line(&onto.branch),
                            one_line(&onto.head)
                        ))
                        .collect::<Vec<_>>()
                        .join(" and ")
                ));
            }
            out.push('\n');
        }
        // A node whose cancellation is still out there. Under its own word,
        // because neither of the two a reader has fits: `parked` is a planner's
        // own idle with nothing running, and `ready` is a node about to start.
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Parked {
                continue;
            }
            let Some(pending) = cancelling_for(&view.state, id) else {
                continue;
            };
            out.push_str(&format!(
                "  {id}: cancelling — asked to stop {pending} ago and its dispatch has not \
                 settled; it still holds the node's workspace, so wait for it rather than \
                 requeueing the node\n"
            ));
        }
        // A node that is ready and has not started. On its own that reads as
        // "about to go", which is what a node waiting on an occupied workspace
        // looks like for as long as it waits — one sat `ready` for forty minutes
        // while a supervisor looked for a wedge that was not there. So the two
        // are separate lines: what it is waiting for, or that it is waiting for
        // nothing but a slot.
        //
        // A node the driver holds for a release is neither: it is waiting on
        // something outside the run altogether, for as long as that takes, so it
        // says so first and the other two answers are not asked. A node it holds
        // for its identity's room is the same kind of answer — the driver
        // decided not to ask for the session — and reads next.
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Ready {
                continue;
            }
            match held_for_release(view, id)
                .or_else(|| held_for_workspace(view, id))
                .or_else(|| held_for_source(view, id))
            {
                Some(held) => out.push_str(&format!("  {id}: {held}\n")),
                None => out.push_str(&format!(
                    "  {id}: ready — {}\n",
                    waiting_on(&view.state, id)
                )),
            }
        }
        // What each amended node is currently judged against. Rendered whatever
        // that node's status is, because the reader this line is for is a
        // manager about to *replace* an amendment: `amend` replaces rather than
        // appends, so a ruling that is not readable before the replacement lands
        // is a ruling nobody can weigh against the one taking its place.
        for node in view.state.graph.iter() {
            if let Some(amendment) = &node.amendment {
                out.push_str(&format!(
                    "  {}: amended — {}\n",
                    node.id,
                    one_line(crate::ruling::split_attribution(amendment).1)
                ));
            }
        }
        for node in view.state.graph.iter() {
            for failure in provisioning_failures(&view.state, &node.id) {
                out.push_str(&format!("  {}: {}\n", node.id, one_line(&failure.line())));
            }
        }
        // What review asked of the drafts it sent back, what bringing each draft
        // onto its parents' new heads did, and which titles nothing verified: a
        // stack of drafts in review moves without any node failing, and this is
        // where a reader sees it move.
        for node in view.state.reworks.keys() {
            if let Some(reworked) = rework_phrase(&view.state, node) {
                out.push_str(&format!("  {}: {reworked}\n", one_line(node)));
            }
        }
        // What people merging drafts on the host did to the stack, and what the run
        // did about it: how each landing was found, what was absorbed into another
        // draft, where each draft was readjusted onto, and whose verdict is owed.
        for id in statuses.keys() {
            for said in readjust_phrases(&view.state, id) {
                out.push_str(&format!("  {id}: {said}\n"));
            }
        }
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Done {
                continue;
            }
            if let Some(restacked) = restack_phrase(&view.state, id) {
                out.push_str(&format!("  {id}: {restacked}\n"));
            }
            // Work its guard found nothing to do for reads `done` like the rest, so the
            // node, and why, is said: it is the one done node nothing ran for.
            if let Some(detail) = not_needed_detail(view, id, *node_status) {
                let said = detail.map(|detail| format!(": {}", one_line(&detail)));
                out.push_str(&format!(
                    "  {id}: {} ({}){}\n",
                    NodeStatus::Done.as_str(),
                    crate::guard::NOT_NEEDED,
                    said.unwrap_or_default()
                ));
            }
        }
        for id in view.state.titles_unverified.keys() {
            if let Some(title) = unverified_title_phrase(&view.state, id) {
                out.push_str(&format!("  {}: {title}\n", one_line(id)));
            }
        }
        // What refused, for the nodes that failed. A failed node otherwise reads
        // the same whether its own gate failed or an identity chain ran out, and
        // the two call for opposite actions from whoever is reading this.
        //
        // Only a chain that ran out is reported under the node's failure. One
        // that fell through and was then served is reported as the recovery it
        // was, under its own word.
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Failed {
                continue;
            }
            // A dispatch that died is not a node whose agent failed, and this
            // view is where somebody decides whether to re-run one. Said here as
            // well as in `results` for the reason the unlanded line below is:
            // deciding there is nothing left to do is a decision made from this
            // view, and a node reported as a plain failure over finished work is
            // what that decision used to be made on.
            let branch = view.state.branches.get(id).cloned().or_else(|| {
                view.state
                    .graph
                    .get(id)
                    .and_then(|node| node.branch.clone())
            });
            if let Some(died) = death_phrase(&view.state, id, branch.as_deref()) {
                out.push_str(&format!("  {id}: {died}\n"));
            }
            for record in chain_records(&view.state, id) {
                out.push_str(&format!(
                    "  {id}: {} — {}\n",
                    record.lead_in(),
                    chain_phrase(&record)
                ));
            }
        }
        // Said on this view because it is the one somebody reads when a run has
        // gone quiet and they are deciding whether it is stuck; nothing else here
        // tells waiting-on-a-release from stalled.
        let awaiting_release = awaiting_release_nodes(view);
        for (held, header) in [
            (NodeStatus::CompleteDraft, "complete and held as a draft"),
            (
                NodeStatus::CompleteHeld,
                "complete and held unlanded on its origin",
            ),
        ] {
            let nodes: Vec<_> = awaiting_release
                .iter()
                .filter(|(_, status, _)| *status == held)
                .collect();
            if nodes.is_empty() {
                continue;
            }
            out.push_str(&format!(
                "  {} node(s) {header}: the run is waiting on the release(s) each names, and \
                 is neither stalled nor finished\n",
                nodes.len()
            ));
            for (id, status, awaiting) in nodes {
                let says = awaiting
                    .as_deref()
                    .map(|detail| format!(" — {detail}"))
                    .unwrap_or_default();
                out.push_str(&format!("  {id}: {}{says}\n", status.as_str()));
            }
        }
        // The nodes that kept their branch rather than landing it. Nothing here
        // is outstanding — keeping it was the whole of what the plan asked — but
        // the branch is the one thing a reader of a quiet run cannot otherwise
        // find, and the work on it is what the plan's later workers build from.
        for (id, node_status) in &statuses {
            if *node_status != NodeStatus::Done {
                continue;
            }
            if let Some(kept) = preserved_phrase(&view.state, id) {
                out.push_str(&format!("  {id}: {} — {kept}\n", crate::engine::PRESERVED));
            }
        }
        // Every node holding a change request nothing has landed, whatever state
        // it is in: a stack of drafts is read bottom to top, and a reader needs
        // each one's change request and what it is drafted against to read it.
        for (id, node_status) in &statuses {
            if let Some(change) = open_change_phrase(view, &render, id) {
                out.push_str(&format!("  {id}: {} — {change}\n", node_status.as_str()));
            }
        }
        // The settled nodes whose work has not reached anyone. This view
        // otherwise reports only what is in flight, so a planner reading it saw
        // a run go quiet and took that for a run whose work had landed. Named
        // here rather than left to `results`, because deciding there is nothing
        // left to do is a decision made from this view.
        let outstanding = outstanding_landings(view, &render);
        if !outstanding.not_landed.is_empty() {
            out.push_str(&format!(
                "  {} node(s) have not landed: {} — read as this rendered; \
                 `results {}` names the change to open\n",
                outstanding.not_landed.len(),
                outstanding.not_landed.join(", "),
                view.paths.run
            ));
        }
        // Kept apart from the count above, because it is not a count of work
        // nobody landed: it is a count of nodes nothing here could decide, and
        // reporting them as unlanded would put back the false claim the line
        // above stopped making.
        if !outstanding.undecided.is_empty() {
            out.push_str(&format!(
                "  {} node(s) whose landing this host could not decide: {} — \
                 `results {}` says what refused, and names the change to open\n",
                outstanding.undecided.len(),
                outstanding.undecided.join(", "),
                view.paths.run
            ));
        }
        // The host's upkeep, where the driver is at it: a person reading a quiet
        // run wants to know the idle capacity is being spent on something.
        out.push_str(&crate::maintenance::status_line(view));
        out.push_str(&journal_loss_line(view));
        // What the run is running *in*, above the provider block: a supervisor's
        // watch guidance cuts this view at that line, and a reading below it
        // would be one no watch following that guidance could see. The root is
        // the run's own parent, because a run opened by name was resolved
        // under it.
        out.push_str(&crate::freespace::lines(
            view.paths
                .dir
                .parent()
                .unwrap_or_else(|| Path::new(ledger::DEFAULT_RUNS_DIR)),
        ));
        out.push_str(&crate::scratch::lines(view, Some(5)));
        if providers == Providers::Reported {
            if let Some(health) = crate::agentgraph::health() {
                out.push_str(&format!("  providers: {health}\n"));
            }
        }
    }
    out.push_str(&review_lines(view, asked));
    out
}

/// A node's change request that nothing has landed, and what it is drafted
/// against: its stack parent's branch and change request, the stack base and the
/// parents merged into it, or the base its session opened on — or `None` for a
/// node holding no change request, or one whose change is not reported unlanded.
///
/// Whether it landed is [`reported_landing`]'s answer, the one the outstanding
/// count beside it gives, so a change a read taken now finds on its base is on
/// neither. Named once because `results` and `status` both say it, for the reason
/// [`preserved_phrase`] is.
fn open_change_phrase(view: &RunView, render: &Rendering, id: &str) -> Option<String> {
    let state = &view.state;
    let url = state.change_urls.get(id)?;
    if !matches!(
        reported_landing(view, render, id).stands(),
        Stands::NotLanded
    ) {
        return None;
    }
    let parent = |parent: &crate::payload::StackParent| {
        let change = state
            .change_urls
            .get(&parent.node)
            .map(|url| format!(", {url}"))
            .unwrap_or_default();
        format!("{} ({}{change})", parent.node, parent.branch)
    };
    let against = match state.stacks.get(id) {
        Some(stack) => match (&stack.stack_base, stack.parents.as_slice()) {
            (None, [only]) => Some(format!(
                "{}'s branch {}{}",
                only.node,
                only.branch,
                state
                    .change_urls
                    .get(&only.node)
                    .map(|url| format!(" ({url})"))
                    .unwrap_or_default()
            )),
            (stack_base, parents) => Some(format!(
                "stack base {} merging {}",
                stack_base
                    .as_deref()
                    .or_else(|| state.bases.get(id).map(String::as_str))
                    .unwrap_or("(unnamed)"),
                parents.iter().map(parent).collect::<Vec<_>>().join(" and ")
            )),
        },
        None => state.bases.get(id).map(|base| format!("the root {base}")),
    };
    Some(match against {
        Some(against) => format!("{url} drafted against {against}"),
        None => url.clone(),
    })
}

/// Where a node settled [`PRESERVED`] kept its work: the branch, the commit it
/// stands at, and what putting it on its origin found to do — or `None` for every
/// node that settled any other way.
///
/// Named once because `results` and `status` both say it, for the reason
/// [`death_phrase`] is. A settlement that named no branch says nothing here,
/// rather than a sentence pointing at no branch.
///
/// [`PRESERVED`]: crate::engine::PRESERVED
fn preserved_phrase(state: &RunState, id: &str) -> Option<String> {
    if state.outcomes.get(id).map(String::as_str) != Some(crate::engine::PRESERVED) {
        return None;
    }
    let mut kept = format!("kept on {}", state.branches.get(id)?);
    if let Some(head) = state.heads.get(id) {
        kept.push_str(&format!(" at {head}"));
    }
    if let Some(remote) = state.remotes.get(id) {
        kept.push_str(&format!(" ({})", crate::vcs::preservation_word(*remote)));
    }
    Some(kept)
}

/// What a node that settled [`DISPATCH_DIED`] or [`PROVIDER_FAILED`] says, in one
/// sentence.
///
/// Named once because `results` and `status` both say it, and a manager reading
/// one after the other must not meet two accounts of the same node.
///
/// The two words open the sentence differently and end it identically, because
/// the difference between them is *what* killed the dispatch and the half a
/// reader acts on is the same either way. `provider-failed` says the provider
/// killed it outright: `task-failed` used to send that reader looking for what
/// the work got wrong, when nothing was wrong with the work at all.
///
/// It names the producer's own classification first, because that is what decides
/// whether anything is worth re-running: a rate limit twenty seconds after the
/// final report and a workspace deleted underneath a live turn call for opposite
/// next moves. Then — where the node left a branch, and where `onevcs` recorded
/// what that branch is at — it says the branch may carry finished work and names
/// the commit, which is the half that otherwise has to be dug out of the run's
/// journal by hand.
///
/// Except where the run's own records say that branch is no place to look. A
/// dispatch can die after its own publication landed, and then the landing is
/// the answer — named on its base at its landed commit, and no branch offered as
/// recoverable, because the work is already where it was going. And a branch an
/// idle pass retired as holding nothing beyond its base no longer exists, so it
/// is named as retired rather than as somewhere finished work might be.
///
/// It says **may**, deliberately. This crate cannot tell a worker's prose report
/// from a gate verdict, and a sentence that was sometimes wrong about "the gate
/// passed" would be worse than no sentence at all. So it points at the branch and
/// at the node's own transcript and lets a person read them.
///
/// `None` for every node that settled any other way, which is what keeps this out
/// of the line of a node whose agent really did fail its task.
///
/// [`DISPATCH_DIED`]: crate::engine::DISPATCH_DIED
/// [`PROVIDER_FAILED`]: crate::engine::PROVIDER_FAILED
fn death_phrase(state: &RunState, id: &str, branch: Option<&str>) -> Option<String> {
    let word = match state.outcomes.get(id).map(String::as_str) {
        Some(word @ (crate::engine::DISPATCH_DIED | crate::engine::PROVIDER_FAILED)) => word,
        _ => return None,
    };
    let classified = match state.causes.get(id) {
        Some(cause) => format!(" ({cause})"),
        // llmlint: ignore[changed_behavior_has_e2e] no invocation a user can type reaches
        // this arm: `engine::failed_task` settles this word only where it lifted a
        // classification, so a settlement carrying it without one is a journal an *older
        // build* wrote. Reaching it end to end means writing that journal by hand, which
        // would prove the fixture, and dropping the arm would put the run's own word behind
        // an unwrap. Held by this module's unit test instead, which folds that record.
        None => String::new(),
    };
    let provider = word == crate::engine::PROVIDER_FAILED;
    // Its work already reached the base, so there is nothing to recover: the
    // landing is what a reader is pointed at, whether or not the branch that
    // carried it still exists. Said without "rather than failing its task",
    // because a node whose work landed is not one anybody wonders that about.
    if let Some(landed) = state.landing_commits.get(id) {
        let opening = if provider {
            format!("the provider killed the dispatch{classified}")
        } else {
            format!("the dispatch died{classified}")
        };
        return Some(format!(
            "{opening} after its work landed on {} at {landed}",
            base_of(state, id)
        ));
    }
    let where_the_work_is = match (branch, state.heads.get(id)) {
        // A pass retired it as holding nothing beyond its base, so the branch
        // is gone and there is nothing on it to recover.
        (Some(branch), _) if state.retired_branches.contains(branch) => format!(
            "{branch} was retired as holding no work beyond {}",
            base_of(state, id)
        ),
        (Some(branch), Some(head)) => {
            format!("{branch} may carry finished work, at {head}")
        }
        (Some(branch), None) => format!("{branch} may carry finished work"),
        // The workspace went with the dispatch. Said outright, because the
        // absence of a branch here is the difference between work to recover and
        // work to redo.
        (None, _) => "it left no branch, so nothing of it survived".to_owned(),
    };
    // The provider death says what it was rather than what it was not, because
    // that is the reading `task-failed` used to deny it: nothing was wrong with
    // the work, so "rather than failing its task" is not the contrast to draw.
    let how = if provider {
        format!("the provider killed the dispatch{classified}, so nothing here is the work's fault")
    } else {
        format!("the dispatch died{classified} rather than failing its task")
    };
    Some(format!("{how}; {where_the_work_is}"))
}

/// The base a node's work is merged with: the one `onevcs` named for it, else
/// the one its plan names, else the words for one nobody recorded.
//
// llmlint: ignore-block[changed_behavior_has_e2e] the two fallbacks are unreachable from any
// invocation of this build: every lifecycle dispatch opens its session before it can land or
// leave a branch, and `onevcs` names the base on every `session-opened`, which the fold records.
// A died node without one is a journal an older build wrote or a person edited, so this
// module's `a_died_dispatch_names_its_landing_and_its_retirement_against_the_base_it_has`
// folds those records instead; the journeys hold the base the session names.
fn base_of(state: &RunState, id: &str) -> String {
    state
        .bases
        .get(id)
        .cloned()
        .or_else(|| {
            state
                .graph
                .get(id)
                .and_then(|node| node.base_branch.clone())
        })
        .unwrap_or_else(|| "its base".to_owned())
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// How long a node's cancellation has been waiting on the dispatch it asked to
/// stop, when one is still out there — see [`Recorded::cancelling_since`].
///
/// [`Recorded::cancelling_since`]: crate::projection::Recorded::cancelling_since
fn cancelling_for(state: &RunState, id: &str) -> Option<String> {
    let since = state.recorded.get(id)?.cancelling_since()?;
    Some(crate::telemetry::duration(
        sys::now_millis().saturating_sub(since),
    ))
}

/// What became of one candidate a node's identity chain stepped past.
///
/// Three answers rather than a bool, because the third is a different fact and
/// reading it as either of the others is a claim nothing supports: a chain this
/// run's records cannot follow is **not** a chain that ran out of candidates,
/// and a view that called it one would send every reader at a subscription that
/// was never the problem.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fallthrough {
    /// Another identity went on to run that side's invocation on that turn.
    PassedTo(String),
    /// Nothing served it: the chain had no successful candidate.
    Refused,
    /// This run's records do not say. A single-sided member attributes nothing
    /// per side or per turn, so nothing it publishes can be paired with.
    Unrecorded,
}

/// One rendered line's worth of what a node's identity chains did.
///
/// The advance, what became of it, and how many records said the same thing —
/// the last collapsed **here** rather than in the fold, because two turns of one
/// chain can end differently and a record that had collapsed them could only be
/// rendered as one of the two.
struct ChainRecord<'a> {
    /// The candidate the chain stepped past.
    refusal: &'a Refusal,
    /// What became of that side's turn afterwards.
    became: Fallthrough,
    /// How many records carried this same side, identity, reason, and ending.
    ///
    /// Non-zero for the reason [`Refusal::records`] is: a line exists only by
    /// having been recorded at least once, and a rendering that could hold a
    /// zero would be one that could say a chain recorded nothing.
    records: std::num::NonZeroU64,
}

impl ChainRecord<'_> {
    /// The word this record is reported under.
    ///
    /// A chain that ran out is why the node failed; one that recovered is
    /// evidence beside it, and saying `failed` over it is exactly the confusion
    /// this exists to end.
    fn lead_in(&self) -> &'static str {
        match self.became {
            Fallthrough::Refused => "failed",
            Fallthrough::PassedTo(_) | Fallthrough::Unrecorded => "fallback",
        }
    }
}

/// What one node's identity chains did, in arrival order and one entry per line
/// a view will render.
///
/// Records that agree on the side, the identity, the reason **and** the ending
/// are one fact recorded several times; records that differ in the ending are
/// two facts, and a run whose chain recovered on one turn and ran out on the
/// next says both.
fn chain_records<'a>(state: &'a RunState, node: &str) -> Vec<ChainRecord<'a>> {
    let mut records: Vec<ChainRecord<'a>> = Vec::new();
    for refusal in refusals_of(state, node) {
        let became = became_of(state, node, refusal);
        if let Some(same) = records.iter_mut().find(|seen| {
            seen.refusal.advanced.identity == refusal.advanced.identity
                && seen.refusal.advanced.role == refusal.advanced.role
                && seen.refusal.advanced.reason == refusal.advanced.reason
                && seen.refusal.member == refusal.member
                && seen.became == became
        }) {
            same.records = same.records.saturating_add(refusal.records.get());
            continue;
        }
        records.push(ChainRecord {
            refusal,
            became,
            records: refusal.records,
        });
    }
    records
}

/// What became of the turn one advance was recorded on.
///
/// Paired by **side and turn**, which is what the producer stamps on both
/// records: a two-party member runs one chain per side per turn, publishes an
/// advance per candidate that chain stepped past, and publishes the invocation
/// that actually ran beside them. An advance carrying neither — which is a
/// single-sided member's, the one kind that publishes no invocation at all — has
/// nothing to pair with, and is said to have nothing rather than assumed to have
/// run out.
fn became_of(state: &RunState, node: &str, refusal: &Refusal) -> Fallthrough {
    let (Some(role), Some(turn)) = (refusal.advanced.role, refusal.advanced.turn) else {
        return Fallthrough::Unrecorded;
    };
    match served_in(state, node, &refusal.member, role, turn) {
        Some(served) => Fallthrough::PassedTo(served.session.identity.clone()),
        None => Fallthrough::Refused,
    }
}

/// The invocation that ran one member's side on one turn, if this run recorded
/// one.
///
/// The member is part of the key as well as the side and the turn: a dispatch
/// runs more than one member, each numbers its own turns, and pairing across two
/// of them would name an identity that served somebody else's chain.
fn served_in<'a>(
    state: &'a RunState,
    node: &str,
    member: &MemberLabel,
    role: oneagentgraph::event::Role,
    turn: u64,
) -> Option<&'a ServiceRecord> {
    state.served.get(node)?.iter().find(|served| {
        served.member == *member && served.session.role == role && served.session.turn == turn
    })
}

/// Every provider refusal one node's dispatches recorded, in arrival order.
fn refusals_of<'a>(state: &'a RunState, node: &str) -> &'a [Refusal] {
    state.refusals.get(node).map_or(&[], Vec::as_slice)
}

/// How one candidate a chain stepped past reads on a rendered line.
///
/// The side first, because it is the half a reader most often gets wrong: the
/// two sides of a member prefer different identities, and an operator who
/// restored the wrong subscription spent a night watching the same failure.
///
/// A bare "refused" is reserved for a chain with **no** successful candidate.
/// Every other ending says the chain fell through and what happened next, so no
/// reader takes a recovery for the reason a node failed.
///
/// Every value on the line is a stranger's — an identity, a classification, a
/// role, and a member name, all read off a sibling's envelope, and for a
/// recovery a second identity read off a second one — so the whole phrase goes
/// through the same control strip the rest of this module uses.
fn chain_phrase(record: &ChainRecord) -> String {
    let refusal = record.refusal;
    // The role's own spelling, taken from the producing library's serialization
    // rather than matched into words of this crate's: the sides are that
    // library's vocabulary, and a second spelling of them here is a second thing
    // to keep true.
    let role = refusal
        .advanced
        .role
        .and_then(|role| serde_json::to_value(role).ok());
    let side = match (
        role.as_ref().and_then(serde_json::Value::as_str),
        &refusal.member,
    ) {
        (Some(role), _) => format!("the {role} side"),
        (None, MemberLabel::Named(member)) => format!("member '{member}'"),
        // Neither was stamped. The identity is still the thing to act on, and
        // naming a side the record does not carry would send the fix at a chain
        // nobody named — which is the failure this line exists to end.
        //
        // llmlint: ignore-block[changed_behavior_has_e2e] `oneagentgraph` labels a
        // member's envelopes with the member, so no producer reaches this arm; it is
        // written for one that stamps neither. The arm a producer does reach is driven in
        // `tests/e2e/views.rs`.
        (None, MemberLabel::Unstamped) => "a side the record does not name".to_string(),
        // llmlint: ignore-end[changed_behavior_has_e2e]
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] `FallbackAdvanced::reason` is a
    // required `String`, so no producer reaches the empty half; it is written for a newer
    // sibling that relaxes the field. The half a producer does reach is driven end to end.
    let reason = if refusal.advanced.reason.is_empty() {
        "for a reason the record does not carry".to_string()
    } else {
        format!("({})", refusal.advanced.reason)
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    // What was counted, said as what it is: records carrying this same side,
    // identity, reason, and ending. The producer stamps a turn on each advance
    // and nothing here counts them, so "on N turns" would be a measurement this
    // line never made.
    let again = if record.records.get() > 1 {
        format!(", recorded {} times", record.records)
    } else {
        String::new()
    };
    let identity = &refusal.advanced.identity;
    one_line(&match &record.became {
        Fallthrough::Refused => format!("{side}: identity '{identity}' refused {reason}{again}"),
        Fallthrough::PassedTo(who) => {
            format!("{side} fell through '{identity}' {reason} → served by '{who}'{again}")
        }
        Fallthrough::Unrecorded => format!(
            "{side} fell through '{identity}' {reason}; nothing this run recorded names what \
             served that turn{again}"
        ),
    })
}

/// How one judge verdict that failed a node reads on a rendered line.
///
/// Both halves are a stranger's — the criterion a graph declared and the
/// sentence a judge wrote — so the phrase goes through the same control strip
/// every other relayed value on these views does.
fn verdict_phrase(verdict: &crate::report::FailedVerdict) -> String {
    // A record that named neither is still worth a line: it says the node failed
    // on its judge, which is the fact a provider line above it would otherwise
    // be read as.
    let criterion = match &verdict.criterion {
        Some(criterion) => format!("'{criterion}'"),
        None => "a criterion the record does not name".to_string(),
    };
    let reason = match &verdict.reason {
        Some(reason) => reason.clone(),
        None => "the record carries no reason".to_string(),
    };
    one_line(&format!("{criterion} failed — {reason}"))
}

/// How the dependencies that skipped a node read on that node's own line.
///
/// Each carries its own status: a `failed` cause is work attempted and lost and
/// a `skipped` one is another node never tried, so a reader following the chain
/// back knows whether the next hop is the end of it.
fn skipped_by_phrase(causes: &[(String, NodeStatus)]) -> String {
    if causes.is_empty() {
        // Unreachable by construction, and phrased anyway: rendering nothing
        // would read as a fact the view lost.
        return "a dependency this run can no longer name".to_string();
    }
    causes
        .iter()
        .map(|(dependency, status)| format!("{dependency} ({})", status.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a person attested that a node this run **failed** had in fact landed.
///
/// Two records, because either alone says something else: an attestation is how
/// every human action completes, and the failure is what the status said before
/// anybody looked.
fn attested_after_failing(view: &RunView, node: &str) -> bool {
    view.state.attestations.contains(node)
        && view.events.iter().any(|event| {
            event.kind.0 == PipelineKind::NodeSettled.as_str()
                && event.labels.node.as_deref() == Some(node)
                && event
                    .payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    == Some(NodeStatus::Failed.as_str())
        })
}

/// The nodes whose change is still outstanding, read as the view renders.
///
/// Two lists rather than one, because the two call for opposite things from
/// whoever is reading them: a change the base does not carry is work somebody
/// has to land, and a landing this host cannot decide is a question somebody has
/// to answer by opening the change.
#[derive(Debug, Default)]
struct Outstanding {
    /// Read now, and the base does not carry it.
    not_landed: Vec<String>,
    /// Read now, and nothing this host can read decides it.
    undecided: Vec<String>,
}

/// What of this run's work has not reached a base, in id order.
///
/// Asked of the nodes whose publication answered a landing at all, which is what
/// it has always been counted over: a node that published nothing has no change
/// outstanding, and one whose settlement recorded a landing already is never
/// asked again. So the read happens for exactly the two answers a later merge
/// changes — `unlanded`, and a landing an earlier read could not decide.
///
/// Not "what had not landed as of settlement". A settlement is an observation of
/// a moment and the moment passes: a run reported four of eleven nodes done
/// while nine of the eleven had landed, and an adoption node was dispatched three
/// times against work that was already on its base.
fn outstanding_landings(view: &RunView, render: &Rendering) -> Outstanding {
    let summarised = summarised(view);
    read_side_by_side(view, &summarised);
    let mut outstanding = Outstanding::default();
    for node in summarised {
        match reported_landing(view, render, node).stands() {
            Stands::NotLanded => outstanding.not_landed.push(node.clone()),
            Stands::Undecided => outstanding.undecided.push(node.clone()),
            Stands::Landed | Stands::NoChangeToLand => {}
        }
    }
    outstanding
}

/// Take, side by side, the landing reads `nodes` will ask this render for and it
/// does not already hold — see [`crate::vcs::landings_now`] — so the render finds
/// each one taken rather than taking them one after another.
///
/// The same reads [`reported_landing_of`] would take, of the same nodes, counted
/// against the same render: a node recorded landed or stated is never read, a
/// node with no branch or no repository has nothing to read, and a node this
/// render or the attach stream it is part of already holds is not read again.
fn read_side_by_side(view: &RunView, nodes: &[&String]) {
    let run = &view.paths.run;
    let wanted: Vec<&String> = nodes
        .iter()
        .copied()
        .filter(|node| {
            !view.state.stated_landings.contains_key(*node)
                && view.state.landings.get(*node) != Some(&Landing::Landed)
                && view
                    .state
                    .graph
                    .get(node)
                    .is_some_and(|node| node.repo.is_some())
        })
        .filter(|node| {
            let key = (run.clone(), (*node).clone());
            !READ_THIS_RENDER.with_borrow(|reads| reads.contains_key(&key))
        })
        .collect();
    let asked = std::time::Instant::now();
    for (node, read) in crate::vcs::landings_now(&view.state, &wanted) {
        hold(run, &node, std::rc::Rc::new(read), asked);
    }
}

/// The nodes whose landing [`outstanding_landings`] reports on, in id order.
fn summarised(view: &RunView) -> Vec<&String> {
    let statuses = view.state.statuses();
    view.state
        .landings
        .keys()
        // A node whose change is held as a draft has not landed and is not one of
        // these: this list is work an operator has to *decide* about — a change
        // sitting open that nobody merged — and a draft is a change this run is
        // deliberately holding and will lift itself. It has a line of its own,
        // which says what it is waiting on.
        .filter(|node| {
            !statuses
                .get(*node)
                .is_some_and(|status| status.awaits_release())
        })
        // A reworked node's change is its replacement's now — the same branch and
        // the same change request — so it is counted once, under the replacement.
        .filter(|node| !view.state.reworks.contains_key(*node))
        .collect()
}

/// The nodes whose work is complete and whose change is held back for a release
/// — as a draft, or unlanded on its origin — with each one's status and what it is
/// waiting on.
///
/// The reason is the settlement's own detail, which is the same sentence `results`
/// prints — so a reader meeting this line and a reader opening `results` are told
/// the same thing rather than two accounts of one node.
fn awaiting_release_nodes(view: &RunView) -> Vec<(String, NodeStatus, Option<String>)> {
    view.state
        .statuses()
        .into_iter()
        .filter(|(_, status)| status.awaits_release())
        .map(|(node, status)| {
            let awaiting = settled_detail(view, &node).map(|detail| one_line(&detail));
            (node, status, awaiting)
        })
        .collect()
}

/// For a node standing `done` with outcome `not-needed`, the detail its guard's settlement
/// carried, where it carried one; `None` for every other node.
fn not_needed_detail(view: &RunView, node: &str, status: NodeStatus) -> Option<Option<String>> {
    (status == NodeStatus::Done
        && view.state.outcomes.get(node).map(String::as_str) == Some(crate::guard::NOT_NEEDED))
    .then(|| settled_detail(view, node))
}

/// The `detail` the newest `node-settled` for one node carried.
///
/// One read for the two views that print it, so a settlement cannot be quoted two
/// ways — off the fold, [`RunState::settled_details`], rather than the run's
/// history.
fn settled_detail(view: &RunView, node: &str) -> Option<String> {
    view.state.settled_details.get(node).cloned()
}

/// What a ready node reads as while the driver holds it for published releases,
/// or `None` for a node no release holds.
///
/// Read off the run's own record rather than off the driver: the hold is the
/// `node-held` the driver journalled with a `release` reason, which the fold keeps
/// in [`RunState::holds`] until a `node-unheld` or the release's adoption clears
/// it, so a view in another process reads exactly what the driver decided — each
/// reason through the engine's own reader of one, so a reason this build cannot
/// read whole is no release hold here either, as it is none to the driver. The
/// releases are named by the dependencies that publish them, as the record names
/// them, and the wait is timed from the record that opened it — omitted rather
/// than guessed for a record whose time this build cannot read.
fn held_for_release(view: &RunView, id: &str) -> Option<String> {
    let awaited: Vec<String> = view
        .state
        .holds
        .get(id)?
        .iter()
        .filter_map(crate::engine::release_awaited)
        .flatten()
        .map(|dependency| one_line(&dependency))
        .collect();
    // The driver names every release it holds a node for, so a hold naming none
    // is not one it wrote, and the node reads as it would with no hold at all.
    if awaited.is_empty() {
        return None;
    }
    let waited = view
        .state
        .held_since
        .get(id)
        .and_then(|since| since.get(crate::projection::RELEASE_AWAITED))
        .copied()
        .map_or_else(String::new, |since| {
            format!(
                ", waited {}",
                crate::telemetry::duration(sys::now_millis().saturating_sub(since))
            )
        });
    Some(format!(
        "held — awaiting the published release of {}{waited}",
        awaited.join(", ")
    ))
}

/// What a ready node reads as while the driver holds it for its repository
/// identity's room, or `None` for a node no workspace holds.
///
/// Off the run's own record, on [`held_for_release`]'s terms: the hold is the
/// `node-held` the driver journalled with a `workspace` reason, read through the
/// engine's own reader of one, so a view in another process reads exactly what
/// the driver decided. The numbers are the reading the driver held it on; the
/// holders are the sibling's to name, and the line says which verb names them.
fn held_for_workspace(view: &RunView, id: &str) -> Option<String> {
    let hold = view
        .state
        .holds
        .get(id)?
        .iter()
        .find_map(crate::engine::workspace_held)?;
    Some(format!(
        "held — the '{}' workspace admits no more sessions now ({}); `onevcs pool status {}` \
         names the holders",
        hold.identity,
        hold.describe(),
        hold.identity
    ))
}

/// What a ready node reads as while the driver holds it for a source declared private that
/// could not be asked about it, or `None` for a node no such hold holds.
///
/// Off the run's own record, on [`held_for_release`]'s terms: the hold is the `node-held`
/// with a `source` reason, read through the engine's own reader of one.
fn held_for_source(view: &RunView, id: &str) -> Option<String> {
    let hold = view
        .state
        .holds
        .get(id)?
        .iter()
        .find_map(crate::engine::source_held)?;
    // A backing-off source's next read is the driver's to know, which it keeps beside the
    // record; a run it never scheduled reads the backoff's first interval instead.
    let schedule = crate::unanswered::schedule_of(&view.paths.dir);
    Some(format!(
        "held — {}",
        one_line(&hold.describe_scheduled(schedule.as_ref()))
    ))
}

/// The kinds of hold a run records a node under, in the words its `node-held`
/// records and an elapsed watch's summary both spell them with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum HoldKind {
    /// Held until its dependencies settle `done`.
    Dependencies,
    /// Held because the run has reached its concurrency.
    Concurrency,
    /// Held by a decision point on the subtree it is in.
    Decision,
    /// Held for releases it adopts.
    Release,
    /// Held for room in its repository identity's workspace.
    Workspace,
    /// Held for a source declared private that could not be asked about it.
    Source,
}

impl HoldKind {
    /// The word the summary writes for this hold.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Dependencies => "dependencies",
            Self::Concurrency => "concurrency",
            Self::Decision => "decision",
            Self::Release => "release",
            Self::Workspace => "workspace",
            Self::Source => "source",
        }
    }
}

/// The run's observer graph as an elapsed watch's summary names it: the
/// verdict [`observer_liveness`] reaches, in the summary's own four words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ObserverState {
    /// The launch named an observer graph and nothing says its run has ended.
    Running,
    /// This host can prove the observer's graph run is over.
    Dead,
    /// The driver has stopped starting the observer again.
    NotRestarted,
    /// The launch named no observer graph.
    None,
}

/// Every hold the run's own record has a node under: one entry per kind of
/// hold on it, with when that kind of hold began, each reason read by the
/// engine's own reader of one. A node held for two reasons at once is two
/// entries, each timed from its own start. A reason this build cannot read
/// whole is not reported as some other kind; the start is `None` for a record
/// whose stamp this build cannot read.
// llmlint: ignore[invalid_states_unrepresentable] the node id is the key of `RunState::holds`, read out of the run's own `node-held` label and handed straight to an elapsed watch's summary to write back out; the crate spells a node id `String` everywhere it reads one off a record, for the reason `watch::Ending::NodeSettled` gives.
pub(crate) fn holds_of(view: &RunView) -> Vec<(String, HoldKind, Option<u64>)> {
    view.state
        .holds
        .iter()
        .flat_map(|(node, reasons)| {
            let mut kinds: Vec<HoldKind> = reasons
                .iter()
                .filter_map(crate::engine::hold_kind)
                .collect();
            kinds.sort_unstable();
            kinds.dedup();
            kinds.into_iter().map(|kind| {
                let since = view
                    .state
                    .held_since
                    .get(node)
                    .and_then(|since| since.get(kind.as_str()))
                    .copied();
                (node.clone(), kind, since)
            })
        })
        .collect()
}

/// The run's observer graph as an elapsed watch's summary names it. The
/// verdict is [`observer_liveness`]'s, which every view reads.
pub(crate) fn observer_state(launch: &LaunchRecord) -> ObserverState {
    match observer_liveness(launch) {
        ObserverLiveness::Watching => ObserverState::Running,
        ObserverLiveness::ObserverDead => ObserverState::Dead,
        ObserverLiveness::ObserverNotRestarted => ObserverState::NotRestarted,
        ObserverLiveness::Unobserved => ObserverState::None,
    }
}

/// What a ready node is waiting on, as far as this host can tell.
///
/// A lifecycle node cannot start until it can open a `onevcs` session over its
/// repository, and a session is held under an occupancy lease — so a ready node
/// whose repository somebody is already in is waiting on that lease, and waits
/// silently. The commonest holder is the node's *own* previous dispatch, which
/// is the state right after a cancel: the node is back on the frontier and the
/// dispatch it cancelled has not let go. Reported so that node reads differently
/// from one waiting for nothing but a concurrency slot, because a supervisor
/// spent forty minutes looking for a wedge in the second when it was the first.
///
/// Three answers and not two. A workspace this host **could not ask about** is
/// neither held nor free, and saying "queued" there would report an unmeasured
/// thing as a measured nothing — the one rule every view here is written to. The
/// holders themselves are `onevcs`'s own verdict, liveness included, because a
/// pid alone cannot say whether a lease is real.
fn waiting_on(state: &RunState, id: &str) -> String {
    const QUEUED: &str = "queued for dispatch";
    // A node with no repository has no workspace to be held out of.
    let Some(repo) = state.graph.get(id).and_then(|node| node.repo.as_deref()) else {
        return QUEUED.to_string();
    };
    let holders = match crate::vcs::holders_of(repo) {
        Ok(holders) => holders,
        Err(why) => {
            return format!(
                "{QUEUED}, and this host cannot say whether the '{repo}' workspace is \
                 free: {}",
                one_line(&why)
            )
        }
    };
    let held: Vec<String> = holders
        .into_iter()
        .filter(|holder| {
            holder.state == onevcs::Lifecycle::Open && holder.liveness == onevcs::Liveness::Live
        })
        .map(|holder| {
            format!(
                "session '{}' (owner_pid {})",
                holder.token.0, holder.owner_pid
            )
        })
        .collect();
    if held.is_empty() {
        return QUEUED.to_string();
    }
    format!(
        "waiting for the '{repo}' workspace, held by {}",
        held.join(", ")
    )
}

/// What one in-flight dispatch is doing now, on the line that reports it.
///
/// Four facts, because one alone misleads: what it last did, how much it has
/// done, how long ago, and — separately — whether it is still alive. A dispatch
/// that has recorded plenty and nothing recently is the wedged one; a first turn
/// that has run for twenty minutes and is still recording is healthy, and has
/// twice been reported dead for want of this line.
///
/// The age is of the last thing the dispatch **did**, and the heartbeat is
/// reported beside it rather than inside it: an age over every envelope can
/// never be older than one beat for anything that has not died, so a wedged
/// dispatch and a working one read the same.
fn working(activity: &crate::projection::NodeActivity) -> String {
    let ago = |at: u64| crate::telemetry::duration(sys::now_millis().saturating_sub(at));
    let alive = activity
        .last_heartbeat_at
        .filter(|beat| activity.progress.is_none_or(|done| *beat > done.last_at()))
        .map(|beat| format!("; alive {} ago", ago(beat)))
        .unwrap_or_default();
    // A dispatch whose every envelope has been a heartbeat has *started* and
    // produced nothing, which is neither a dispatch nothing is driving nor one
    // that is doing something. Said in those words rather than as an age of
    // nothing.
    // A sealed node says its domain and its shape's counts, never what it did.
    if let (Some(domain), Some(sealed)) = (&activity.domain, &activity.sealed) {
        let last = sealed
            .last_at
            .map(|at| format!(", {} ago", ago(at)))
            .unwrap_or_default();
        return format!(
            "sealed in {domain}: {} turn(s), {} tool call(s), {} message(s), {} char(s){last}{alive}",
            sealed.turns, sealed.tool_calls, sealed.messages, sealed.chars
        );
    }
    let Some(progress) = activity.progress else {
        return format!("nothing recorded yet{alive}");
    };
    let counted = format!(
        "{} event(s), {} ago{alive}",
        progress.events(),
        ago(progress.last_at())
    );
    // A reference is described now rather than when it was folded: the one
    // line its resolver gives, or the diagnostic naming the file it could not
    // read.
    let doing = activity.doing.as_ref().map(|doing| match doing {
        crate::projection::Doing::Said(said) => said.clone(),
        crate::projection::Doing::Referenced(reference) => {
            match transcript::resolve_entry(&reference.transcript()) {
                Ok(resolved) => one_line(&voiced(&resolved)),
                Err(unresolved) => one_line(&unresolved.to_string()),
            }
        }
    });
    match doing {
        Some(doing) => format!("now {doing} ({counted})"),
        // Absent rather than guessed: the dispatch has recorded something and
        // has not named a tool, so the count and the age are the whole of what
        // this line can claim.
        None => counted,
    }
}

/// Whether this host can prove a recorded dispatch is still running.
///
/// Three answers, because a row an operator acts on has to distinguish them.
/// `Stale` and `Held` are proofs in opposite directions; `Unproven` is the
/// answer this host does not have, and collapsing it into either is how a
/// registry row outlives the process it describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Proof {
    /// The dispatch's own registry entry names a live pid, and that pid started
    /// when the entry says it did.
    ///
    /// Deliberately not named for liveness: what this establishes is that the
    /// evidence agrees, to the resolution the host reports a process start at —
    /// one second, where that is `ps`. A pid reused *inside* that resolution by
    /// a process that also started then is the one case this cannot separate,
    /// and it is why the word is about the record rather than about the work.
    Held,
    /// This host proved the process behind the row is gone.
    Stale(String),
    /// This host cannot decide: the dispatch was recorded elsewhere, the
    /// registry cannot be read, or it holds no entry for the node at all.
    Unproven(String),
}

/// What a run's own dispatch registry says about the processes its work is in.
///
/// The registry, and not the ownership lock: the lock names the **driver**, which
/// starts the dispatch and does not outlive it, and judging a row by it answered
/// about the wrong process — a run stopped and then adopted carries its stop for
/// ever, so its fresh dispatches all read as ended. [`ledger::DispatchRecord`] is
/// what the run writes for each process its work is in, and what a `stop` aims
/// at, so a row here and the teardown an operator runs after reading it are
/// decided from one record.
// llmlint: ignore-block[invalid_states_unrepresentable] the key is the node id
// `DispatchRecord::node` carries, and a node id is the plain `String` every identifier in
// this crate is, for the reason `src/error.rs`'s file-level suppression states. The value
// is not this reader's to check either: it comes back from `ledger::dispatches_of`, which
// is the boundary that refuses an entry nothing may be acted on.
pub(crate) enum Registry {
    /// What the registry holds, by the node each entry names.
    Read(BTreeMap<String, Vec<ledger::DispatchRecord>>),
    /// The registry could not be read, and this is why.
    ///
    /// Not an absence: a run whose registry this build cannot enumerate is one
    /// nobody can say is idle, which is the whole reading this view exists to
    /// stop being made.
    Unreadable(String),
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl Registry {
    /// Whether any entry names a process that may still be its dispatch: one
    /// whose pid and start token hold, or a live pid this host cannot decide.
    /// Only an entry proved stale is not.
    pub(crate) fn has_live_entry(&self) -> bool {
        match self {
            Self::Unreadable(_) => false,
            Self::Read(by_node) => by_node
                .values()
                .flatten()
                .any(|record| !matches!(proof_of(record), Proof::Stale(_))),
        }
    }

    /// Read one run's registry, keeping the refusal where there is one.
    pub(crate) fn of(paths: &RunPaths) -> Self {
        match ledger::dispatches_of(paths) {
            Ok(records) => {
                let mut by_node: BTreeMap<String, Vec<ledger::DispatchRecord>> = BTreeMap::new();
                for record in records {
                    by_node.entry(record.node.clone()).or_default().push(record);
                }
                Self::Read(by_node)
            }
            Err(error) => Self::Unreadable(error.to_string()),
        }
    }

    /// What this registry proves about one node's dispatch.
    ///
    /// **Most certain first, and a live entry wins.** One node can hold more than
    /// one entry — a dispatch that was retried inside the run leaves the ended
    /// attempt's record behind until the process it named is collected — so a
    /// stale entry beside a live one says the older attempt ended, never that the
    /// node has nothing running.
    pub(crate) fn proves(&self, node: &str) -> Proof {
        let by_node = match self {
            Self::Unreadable(why) => {
                return Proof::Unproven(format!(
                    "the run's dispatch registry cannot be read: {why}"
                ))
            }
            Self::Read(by_node) => by_node,
        };
        let records = by_node.get(node).map(Vec::as_slice).unwrap_or_default();
        let mut unproven = None;
        let mut stale = None;
        for record in records {
            match proof_of(record) {
                Proof::Held => return Proof::Held,
                Proof::Unproven(why) => unproven.get_or_insert(why),
                Proof::Stale(why) => stale.get_or_insert(why),
            };
        }
        match (unproven, stale) {
            (Some(why), _) => Proof::Unproven(why),
            (None, Some(why)) => Proof::Stale(why),
            // No entry at all: the run says a dispatch is in flight and no
            // process claims it. Deliberately not a proof of staleness — the
            // entry is written by the executor as the dispatch starts, so a
            // reader between those two writes would report live work as ended.
            (None, None) => Proof::Unproven(
                "the run's dispatch registry holds no entry for it, so nothing here says which \
                 process it is in"
                    .to_string(),
            ),
        }
    }
}

/// Whether this host can prove the process one registry entry names is still the
/// dispatch it was recorded for.
///
/// Its pid says which process, and its start token says the pid is still that
/// process — a pid alone is what a two-day-old entry has, and a reused one
/// answers a liveness probe as alive.
pub(crate) fn proof_of(record: &ledger::DispatchRecord) -> Proof {
    if record.host != sys::hostname() {
        return Proof::Unproven(format!(
            "its dispatch runs on {}, and a pid means nothing across machines",
            record.host
        ));
    }
    if !sys::process_may_be_live(record.pid) {
        return Proof::Stale(format!("its dispatch (pid {}) is gone", record.pid));
    }
    match sys::process_start_token(record.pid) {
        // llmlint: ignore-block[changed_behavior_has_e2e] the host declining to answer is a
        // property of the machine rather than of anything a user types. The answers it does
        // give, and the other unproven arms that resolve alike, are driven end to end.
        None => Proof::Unproven(format!(
            "this host will not say when pid {} started",
            record.pid
        )),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        Some(token) => match token.reads(&record.started) {
            sys::TokenReading::Same => Proof::Held,
            #[cfg(target_os = "linux")]
            sys::TokenReading::Inexact => Proof::Unproven(format!(
                "its entry records pid {}'s start in the older `ps` spelling, which this host's \
                 clock can shift, and it no longer reads the same",
                record.pid
            )),
            sys::TokenReading::Different => Proof::Stale(format!(
                "pid {} is a different process from the one its dispatch was recorded in",
                record.pid
            )),
        },
    }
}

/// `onepipeline host` — every live dispatch on this host, across every planner.
///
/// A row here is a claim that a dispatch exists **now**, and it is acted on: an
/// operator leaves it alone, or ends it. So a row is rendered as live only where
/// this host can prove the process the dispatch is in is still that process —
/// the pid its own registry entry names, and the start token beside it. The run's
/// ownership lock is deliberately *not* what decides this — it names the driver,
/// and a driver is not the work; the reasoning is on the private reader that
/// replaced it. A row
/// proved to have nothing behind it is dropped and counted, and one this host
/// cannot decide either way is rendered saying so. Never a bare row that reads
/// as live work.
pub fn host(survey: &Survey) -> String {
    let mut out = format!("host {}\n", sys::hostname());
    // The scope of the claim. This scan has an under-reporting direction it
    // cannot see past — a run recorded under another runs root is a live
    // dispatch this view will never list — and a reader who does not know which
    // root was read cannot tell that absence from an idle host.
    out.push_str(&format!(
        "  reading {}\n",
        one_line(&survey.root.display().to_string())
    ));
    // And what that root, and the worktrees the runs under it work in, are on:
    // the resource whose exhaustion stops everything, beside the scope line so a
    // reader of a quiet host meets it first.
    out.push_str(&crate::freespace::lines(&survey.root));
    let mut rendered = false;
    let mut ignored: Vec<String> = Vec::new();
    for view in &survey.views {
        let registry = Registry::of(&view.paths);
        for (id, status) in &view.state.statuses() {
            if *status != NodeStatus::Running {
                continue;
            }
            let proof = registry.proves(id);
            if let Proof::Stale(why) = &proof {
                ignored.push(one_line(&format!("{}/{id}: {why}", view.paths.run)));
                continue;
            }
            let age = view
                .state
                .dispatched_at
                .get(id)
                .map(|at| sys::now_millis().saturating_sub(*at))
                .unwrap_or(0);
            rendered = true;
            out.push_str(&format!(
                "  {:<24} {:<20} {:<16} {}",
                view.paths.run,
                id,
                view.launch.launcher,
                crate::telemetry::duration(age)
            ));
            if let Proof::Unproven(why) = &proof {
                out.push_str(&format!("  UNPROVEN: {}", one_line(why)));
            }
            out.push('\n');
        }
    }
    if !rendered {
        out.push_str("  no live dispatches\n");
    }
    if !ignored.is_empty() {
        out.push_str(&format!(
            "  {} stale registry entr{} ignored: {}\n",
            ignored.len(),
            if ignored.len() == 1 { "y" } else { "ies" },
            ignored.join("; ")
        ));
    }
    out.push_str(&skipped_lines(&survey.skipped));
    out
}

/// One run's merged store as one reader is shown it.
///
/// **Read-time only.** The store is not touched and nothing is recorded: two
/// readers of the same run see it through different profiles and neither loses
/// an event the other keeps, which is the whole difference between this and the
/// source filters a launch passes through to `oneagentgraph` and `onevcs`.
///
/// Borrowed rather than cloned where nothing is dropped, because the common case
/// — `--all`, and the shipped `detailed` profile — is a filter that admits
/// everything.
pub fn shaped<'a>(view: &'a RunView, filter: &EventFilter) -> Vec<&'a Envelope> {
    view.events
        .iter()
        .filter(|event| filter.matches(event))
        .collect()
}

/// `onepipeline monitor` — one pass over the merged stream.
///
/// The first line is the contract, not a banner: every event line carries the
/// typed id a detail lookup resolves, and `monitor` never tries to *be* the
/// detail.
pub fn monitor(view: &RunView, filter: &EventFilter) -> String {
    monitor_of(view, &view.events, filter)
}

/// The same pass over a slice of the store the caller read itself.
///
/// What the `monitor` verb renders through, because the resume line it ends on
/// is a byte of the journal and the events above that line have to come out of
/// the one read that byte was taken from — [`RunView::open`]'s own read is a
/// different moment, and a record appended between the two would be one the
/// cursor stepped past without it ever being rendered.
pub(crate) fn monitor_of(view: &RunView, events: &[Envelope], filter: &EventFilter) -> String {
    monitor_shown(view, events.iter().filter(|event| filter.matches(event)))
}

/// The same pass over events a caller has **already shaped**: what a typed
/// read hands its renderer, where the profile was applied when the events were
/// read rather than when they are printed.
pub(crate) fn monitor_shown<'a>(
    view: &RunView,
    events: impl IntoIterator<Item = &'a Envelope>,
) -> String {
    let mut out = String::from(
        "Concise graph events; ask the producing library for full detail by stream id.\n",
    );
    for event in events {
        out.push_str(&event_line(view, event));
        out.push('\n');
    }
    // The run's own state has no node, so it has no graph id: it reaches the
    // reader as a trailer rather than as an event line.
    out.push_str(&format!(
        "-- {}  {}  {}  {}\n",
        view.paths.run,
        view.summary(),
        liveness_word(view),
        graph::state_of(&view.state.statuses()).as_str()
    ));
    out
}

/// One event as a reader is shown it: the typed id a detail lookup resolves,
/// what the event says, and what this crate knows about it since.
///
/// Crate-visible and without its terminator, because two verbs render the same
/// line and only one of them is building a document: `monitor` joins these into
/// one pass over the store, and `watch` writes one as each record arrives. A
/// second spelling of the line would let a supervisor's live view and their
/// replay of the same run disagree about what happened.
pub(crate) fn event_line(view: &RunView, event: &Envelope) -> String {
    let id = match event.source {
        Source::Pipeline => format!("graph:{}", event.labels.node.as_deref().unwrap_or("-")),
        Source::Agentgraph => format!("agent:{}", event.stream),
        Source::Vcs => format!("vcs:{}", event.stream),
    };
    format!(
        "{}  {:<28} {}{}",
        event.ts,
        id,
        summarize(event),
        superseded_suffix(view, event)
    )
}

/// What a line about a superseded node says beyond the event itself, or nothing
/// for every other line.
///
/// The stream keeps the `node-settled` that failed the node, and it is what the
/// run's own observer reads — see
/// [`crate::projection::RunState::superseded`] for what that observer did with an
/// unqualified one.
///
/// Only the records *about the node* carry it, which keeps it a qualification
/// rather than a banner: a relayed envelope of a sibling's is about the dispatch
/// that ran, and the supersession is this crate's own answer about the node.
fn superseded_suffix(view: &RunView, event: &Envelope) -> String {
    if event.source != Source::Pipeline {
        return String::new();
    }
    let Some(node) = event.labels.node.as_deref() else {
        return String::new();
    };
    match view.state.superseded.get(node) {
        Some(replacement) if view.state.reworks.contains_key(node) => {
            format!("  — reworked as {}", one_line(replacement))
        }
        Some(replacement) => format!("  — superseded, retried as {}", one_line(replacement)),
        None => String::new(),
    }
}

/// One control-stripped line derived from an event's recorded values.
fn summarize(event: &Envelope) -> String {
    const CAP: usize = 96;
    // A check's line names the check, whether it blocks the merge, and where its
    // log is — never cut, for the reason a surface is not: an address cut short
    // reaches nothing.
    if let Some(line) = crate::checkwatch::change_check_line(event) {
        return line
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
    }
    let mut detail = event.kind.0.clone();
    let surface = matches!(
        event.kind.0.as_str(),
        "planner-surface-queued" | "planner-surfaced"
    );
    if surface {
        for key in ["kind", "message", "source", "blocking"] {
            if let Some(value) = event.payload.get(key) {
                detail.push_str(&format!(" {key}={value}"));
            }
        }
    }
    // `landing` beside `status`: a `node-settled` and a `published` both carry
    // it, and a `monitor` line that showed only `done` said the same thing about a
    // merge and about an open change request.
    for key in ["status", "landing", "outcome", "state", "message", "reason"] {
        if surface && key == "message" {
            continue;
        }
        if let Some(value) = event.payload.get(key).and_then(|v| v.as_str()) {
            detail.push_str(&format!(" {value}"));
        }
    }
    // A node that kept its branch says where, on the one line `monitor` and
    // `watch` give its settlement: the outcome word alone names no branch, and
    // the branch is the whole of what such a node leaves a reader to act on.
    // Never cut, for the reason a surface is not — a head cut short names no
    // commit.
    let kept = event.source == Source::Pipeline
        && PipelineKind::from_wire(&event.kind) == Some(PipelineKind::NodeSettled)
        && event.payload.get("outcome").and_then(|v| v.as_str()) == Some(crate::engine::PRESERVED);
    if kept {
        for key in [
            "branch",
            crate::journal::SETTLED_HEAD,
            crate::journal::SETTLED_REMOTE,
        ] {
            if let Some(value) = event.payload.get(key).and_then(|v| v.as_str()) {
                detail.push_str(&format!(" {key}={value}"));
            }
        }
    }
    // A turn record referencing its history: the one line describing what it
    // holds — a tool call's command, path, pattern or argument, a message's or
    // an instruction's first line — or the diagnostic saying it could not be
    // read. Never cut here: the description is bounded already, and a path cut
    // short names no file.
    let referenced = described(event);
    if let Some(said) = &referenced {
        if !said.is_empty() {
            detail.push_str(&format!(" {said}"));
        }
    }
    // The agent's own words in a record carrying a copy, which name no tool and
    // so said nothing past the kind: its text or its reasoning, on the one line
    // oneharness draws it on. A tool's copy is left as the kind alone, as it
    // always was — its detail is `status`'s readout and the transcript's.
    else if event.kind.0 == "turn-activity" {
        let field = |key: &str| event.payload.get(key).and_then(serde_json::Value::as_str);
        if let Some(said) = field("kind")
            .and_then(Voice::of)
            .and_then(|voice| voice.line(field("output").unwrap_or_default()))
        {
            detail.push_str(&format!(" {said}"));
        }
    }
    let stripped: String = detail
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if surface || kept || referenced.is_some() {
        return stripped;
    }
    if stripped.chars().count() <= CAP {
        return stripped;
    }
    stripped.chars().take(CAP).collect()
}

/// The one line describing a turn record that references its history — the
/// resolver's description, or `transcript unavailable: <path>: <why>` — and
/// `None` for every record that carries no reference. A sealed node's activity is
/// described by its shape, as `transcript` describes it.
pub(crate) fn described(event: &Envelope) -> Option<String> {
    if event.source == Source::Agentgraph && event.kind.0 == "turn-activity" {
        if let Some(sealed) = transcript::sealed_of(&event.kind.0, &event.payload) {
            return Some(sealed.description());
        }
    }
    if event.source != Source::Agentgraph || !event.payload.contains_key("transcript") {
        return None;
    }
    transcript::entry_of_record(&event.kind.0, &event.payload).map(|resolved| match resolved {
        Ok(resolved) if event.kind.0 == "turn-activity" => voiced(&resolved),
        Ok(resolved) => resolved.description,
        Err(unresolved) => unresolved.to_string(),
    })
}

/// An activity's description as a readout draws it: the agent's own words and
/// reasoning under the marks oneharness's text view draws them with — the same
/// line a copy of them reads as — and a tool's description as it is.
fn voiced(resolved: &transcript::Entry) -> String {
    let voice = match resolved.text {
        transcript::Text::Message(_) => Some(Voice::Message),
        transcript::Text::Reasoning(_) => Some(Voice::Reasoning),
        _ => None,
    };
    voice
        .and_then(|voice| voice.block(&resolved.description))
        .unwrap_or_else(|| resolved.description.clone())
}

/// How a landing reads on a rendered line.
///
/// A phrase rather than the bare word, because it has to say **what decided it**:
/// a node that settled `done (queued)` was still reporting the settlement's
/// answer hours after its change had merged, and a supervisor re-dispatched three
/// nodes against a base that already carried their work.
///
/// `None` where the node never had a change to land, which is what its absence
/// on every other node's line has always meant.
fn landed_phrase(reported: &Reported, settled_at: Option<u64>) -> Option<String> {
    let ago = match settled_at {
        Some(at) => format!(
            " {} ago",
            crate::telemetry::duration(sys::now_millis().saturating_sub(at))
        ),
        // A settlement whose moment the ledger does not carry: the claim is
        // still the settlement's, and saying *when* would be inventing one.
        None => String::new(),
    };
    match reported {
        // The run's own observation, and the reason no read was taken.
        Reported::TheRunObserved => {
            Some("landed on its base — the run observed the change reach it".to_string())
        }
        // The operator's statement, on the tier it rests on and at the reference
        // it names, so a reader can tell it from an observation and go and read
        // the same evidence.
        Reported::Stated(stated) => Some(format!(
            "landed on its base — {tier}: stated from evidence at {reference}",
            tier = stated.tier(),
            reference = stated.reference()
        )),
        Reported::ReadNow { settled, read } => Some(match read.as_ref() {
            LandingRead::Answered(landed) => match landed {
                onevcs::Landed::Yes { .. } => {
                    format!("landed on its base — read now: {}", evidence(landed))
                }
                onevcs::Landed::InPart { .. } | onevcs::Landed::No => format!(
                    "NOT landed: read now, {} — open the change for where it is",
                    evidence(landed)
                ),
                onevcs::Landed::Unknown => undecided(&evidence(landed), settled, &ago),
            },
            // The one answer nothing gave, said in its own words rather than in
            // either of the other two — with the settlement's own dated claim
            // behind it, which is what it always was.
            LandingRead::Refused { because } => undecided(because, settled, &ago),
        }),
        // No branch to ask about, so the settlement's own claim is all there has
        // ever been: dated, and saying that nothing has moved it.
        Reported::UnlandedAtSettlement => Some(format!(
            "NOT landed: the change had not reached its base when this settled{ago}, and \
             no later read has said otherwise — open the change for where it is now"
        )),
        Reported::NoChangeToLand => None,
    }
}

/// How a landing nothing could decide reads, with the settlement's own dated
/// claim behind it where there was one.
///
/// One phrasing for the two ways a read fails to decide — the sibling answering
/// that it cannot tell, and the read refusing outright — because what a reader
/// does about either is the same: open the change and look.
fn undecided(because: &str, settled: &Settled, ago: &str) -> String {
    match settled {
        Settled::Unlanded => format!(
            "landing UNDECIDED: read now, {because}; it had not reached its base when this \
             settled{ago} — open the change for where it is now"
        ),
        Settled::Nothing => {
            format!("landing UNDECIDED: read now, {because} — open the change for where it is")
        }
    }
}

/// What decided one of the sibling's answers, in the words a line prints.
///
/// Composed here rather than in `crate::vcs`, because it is prose for a rendered
/// line: the tier is that library's own word for it, and the commit and the count
/// beside it are what a reader deciding what to do next needs.
fn evidence(landed: &onevcs::Landed) -> String {
    match landed {
        onevcs::Landed::Yes { evidence } => format!("{} at {}", landed.tier(), evidence.commit()),
        onevcs::Landed::InPart { evidence, unlanded } => format!(
            "{} at {}, with {unlanded} commit(s) above it the landing did not carry",
            landed.tier(),
            evidence.commit()
        ),
        onevcs::Landed::No => format!(
            "{}: the base does not carry what this branch changed",
            landed.tier()
        ),
        onevcs::Landed::Unknown => format!(
            "{}: the base already carries what this branch changed, and nothing records why",
            landed.tier()
        ),
    }
}

/// The newer of the run's last `driver-exited` and last `driver-adopted`.
///
/// A `driver-exited` older than the last adoption is the driver before this one,
/// as [`HostShutdown::of`] reads a shutdown an adoption has since taken up.
fn current_driver_record(view: &RunView) -> Option<&Envelope> {
    view.state.recalled.iter().rev().find(|event| {
        event.source == Source::Pipeline
            && matches!(
                PipelineKind::from_wire(&event.kind),
                Some(PipelineKind::DriverExited | PipelineKind::DriverAdopted)
            )
    })
}

/// How the run's current driver let go of it: the settlement of its last `driver-exited`,
/// where that record is newer than the run's last adoption. `None` for a run whose current
/// driver has recorded no exit — still driving, or gone without recording one.
pub(crate) fn ended_at(view: &RunView) -> Option<crate::payload::ExitSettlementWord> {
    let event = current_driver_record(view)?;
    if PipelineKind::from_wire(&event.kind) != Some(PipelineKind::DriverExited) {
        return None;
    }
    serde_json::from_value::<crate::payload::DriverExited>(serde_json::Value::Object(
        event.payload.clone(),
    ))
    .ok()
    .map(|exited| exited.settlement)
}

/// The adopting driver's line: live, or gone without recording an exit.
fn adopted_driver_line(event: &Envelope, ago: &str, liveness: DriverLiveness) -> String {
    let state = if liveness.is_undriven() {
        "exited without recording it"
    } else {
        "live"
    };
    let which = serde_json::from_value::<crate::payload::DriverAdopted>(serde_json::Value::Object(
        event.payload.clone(),
    ))
    .map_or_else(
        |_| String::new(),
        |adopted| format!(" — pid {}, adoption {}", adopted.pid, adopted.adoption),
    );
    format!("  driver: {state}, adopted{ago} ({}){which}\n", event.ts)
}

fn driver_exited_line(event: &Envelope, ago: &str) -> String {
    match serde_json::from_value::<crate::payload::DriverExited>(serde_json::Value::Object(
        event.payload.clone(),
    )) {
        Ok(exited) => format!(
            "  driver exited{ago} ({}): settled {}{}\n",
            event.ts,
            exited.settlement.as_str(),
            exited
                .reason
                .map(|reason| format!(" — {}", one_line(&reason)))
                .unwrap_or_default()
        ),
        Err(_) => format!(
            "  driver exited{ago} ({}): its driver-exited record could not be read\n",
            event.ts
        ),
    }
}

/// How the run's last driver to let go of it ended, and every command envelope
/// claimed off its queue that was never answered.
///
/// The first is the driver record that is current: the last `driver-exited`'s
/// time and settlement, with the error a driver reported, or — where a
/// `driver-adopted` is newer, so that exit is no longer this run's — the
/// adopting driver; nothing where neither was written. The second
/// is read off the channel rather than the journal: an envelope at or below the
/// command cursor with no outcome line is one no writer will claim again and
/// whose submitter was told nothing, which is what a reader deciding whether an
/// edit was applied or abandoned has to be told.
fn driver_exit_lines(view: &RunView) -> String {
    let mut out = String::new();
    let liveness = view.liveness();
    if let Some(event) = current_driver_record(view) {
        let ago = crate::projection::millis_of(&event.ts)
            .map(|at| {
                format!(
                    " {} ago",
                    crate::telemetry::duration(sys::now_millis().saturating_sub(at))
                )
            })
            .unwrap_or_default();
        if PipelineKind::from_wire(&event.kind) == Some(PipelineKind::DriverAdopted) {
            out.push_str(&adopted_driver_line(event, &ago, liveness));
        } else {
            out.push_str(&driver_exited_line(event, &ago));
        }
    }
    let unanswered = unanswered_of(view, liveness);
    if unanswered.is_empty() {
        return out;
    }
    let ids = unanswered
        .iter()
        .map(|envelope| envelope.envelope.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if liveness.is_undriven() {
        out.push_str(&format!(
            "  claimed with no outcome: command envelope(s) {ids} — taken off the queue and not \
             answered yet, so their submitters have been told nothing; the run's next driver \
             answers each before anything it claims itself\n"
        ));
        return out;
    }
    out.push_str(&format!(
        "  claimed with no outcome: command envelope(s) {ids} — taken off the queue and not \
         answered yet; the run's live driver answers each\n"
    ));
    let live = crate::channel::deliveries::LiveDeliveries::read(&view.paths);
    for envelope in &unanswered {
        let said: Vec<String> = live
            .iter()
            .flat_map(|live| live.of_envelope(envelope.envelope))
            .map(delivery_phrase)
            .collect();
        let said = if said.is_empty() {
            "claimed by the live driver, which has not said where it stands".to_string()
        } else {
            said.join("; ")
        };
        out.push_str(&format!("    envelope {}: {said}\n", envelope.envelope));
    }
    out
}

/// How many notes answered `queued` that have left their inbox `status` names
/// with what became of each, the latest first being the last printed.
const NOTES_SHOWN: usize = 5;

/// What `status` says of the run's queued notes: one `inbox:` line for each note
/// the live driver has admitted and not yet seen taken, withdrawn, expired or
/// answered — its mode, when it was admitted and how long it has waited, and
/// whether it is offered to its receiver's turn or held in onepipeline behind
/// another note, and why that turn cannot be interrupted where it cannot — and
/// then a `note:` line for each of the latest [`NOTES_SHOWN`] answered `queued`
/// that have left the inbox, with its own record: taken, carried or refused.
///
/// An envelope carrying a live note is answered as the note is handed to its
/// receiver's inbox, so a submitter is told at once what applied and what waits
/// for a turn; these lines are where the rest of that note's story is read.
fn note_lines(view: &RunView) -> String {
    let inbox = inbox_of(view, view.liveness());
    let mut out = String::new();
    for note in &inbox {
        out.push_str(&format!("  inbox: {}\n", inbox_phrase(note)));
    }
    let (earlier, answered) = answered_notes(view, &inbox);
    if earlier > 0 {
        out.push_str(&format!(
            "  {earlier} earlier note(s) answered queued are not shown here\n"
        ));
    }
    for note in answered {
        out.push_str(&format!(
            "  note: envelope {}'s note {} to {}, answered queued — {}\n",
            note.envelope, note.index, note.node, note.answer
        ));
    }
    out
}

/// One note waiting in an inbox, as its `inbox:` line says it.
fn inbox_phrase(note: &InboxNote) -> String {
    let InboxDelivery::Queued {
        node,
        since,
        deadline,
        note: standing,
    } = &note.delivery;
    let until = deadline.map_or_else(String::new, |deadline| {
        format!(
            ", until its deadline {}",
            sys::rfc3339_from_millis(deadline)
        )
    });
    let which = standing.index.map_or_else(
        || format!("envelope {}'s note", note.envelope),
        |index| format!("envelope {}'s note {index}", note.envelope),
    );
    let mode = standing
        .mode
        .map_or_else(String::new, |mode| format!(" ({})", mode.as_str()));
    let admitted = format!(
        "admitted {}, waiting {}",
        sys::rfc3339_from_millis(*since),
        waited_words(note.waited_seconds)
    );
    use crate::channel::deliveries::NoteStage;
    let stands = match standing.stage {
        Some(NoteStage::Held { behind_envelope }) => format!(
            "held in onepipeline, not yet offered, behind envelope {behind_envelope}'s note to \
             {node}"
        ),
        Some(NoteStage::Offered) => match &standing.cannot_interrupt {
            Some(reason) => format!(
                "offered to {node}'s turn, which cannot be interrupted ({}), so it waits for \
                 that turn to end and is delivered then",
                one_line(reason)
            ),
            None => format!("offered to {node}'s turn, not yet taken"),
        },
        // Written by a driver that named one entry per envelope and receiver.
        None => format!(
            "queued in {node}'s inbox — the envelope is answered, and {node}'s turn takes the \
             note when it takes notes"
        ),
    };
    format!("{which} to {node}{mode}, {admitted}{until} — {stands}")
}

/// A wait of `seconds`, as `status` says it: `1h02m03s`, `4m05s` or `7s`.
fn waited_words(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h{minutes:02}m{seconds:02}s")
    } else if minutes > 0 {
        format!("{minutes}m{seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// The latest [`NOTES_SHOWN`] notes answered `queued` that have left `inbox`,
/// each with what its own record says, beside how many earlier ones are not
/// listed.
fn answered_notes(view: &RunView, inbox: &[InboxNote]) -> (usize, Vec<AnsweredNote>) {
    let channel = crate::channel::ChannelState::new(&view.paths);
    // The latest answer per envelope: a withdrawal answers one again.
    let answers: BTreeMap<u64, crate::channel::CommandOutcome> = channel
        .outcomes()
        .into_iter()
        .map(|outcome| (outcome.id, outcome))
        .collect();
    let waiting = |id: u64, index: usize, node: &str| {
        inbox.iter().any(|note| {
            let InboxDelivery::Queued {
                node: at,
                note: standing,
                ..
            } = &note.delivery;
            note.envelope == id
                && at == node
                && standing
                    .index
                    .is_none_or(|at| usize::try_from(at).ok() == Some(index))
        })
    };
    let mut left: Vec<(u64, usize, crate::channel::Command)> = Vec::new();
    for (id, answer) in &answers {
        let queued: Vec<usize> = answer
            .results
            .iter()
            .filter(|result| result.outcome == crate::channel::CommandVerdict::Queued)
            .map(|result| result.index)
            .collect();
        if queued.is_empty() {
            continue;
        }
        let Some(sent) = channel.commands_of(*id) else {
            continue;
        };
        for index in queued {
            if let Some(command @ crate::channel::Command::Note { id: node, .. }) =
                sent.commands.get(index)
            {
                if !waiting(*id, index, node) {
                    left.push((*id, index, command.clone()));
                }
            }
        }
    }
    let earlier = left.len().saturating_sub(NOTES_SHOWN);
    // The commits carrying a note and the refusals naming an envelope are among the
    // records the fold keeps whole, so neither is read out of the run's history.
    let recalled = &view.state.recalled;
    let delivered = crate::withdrawal::readable(recalled);
    let shown = left
        .split_off(earlier)
        .into_iter()
        .filter_map(|(id, index, command)| {
            let crate::channel::Command::Note { id: node, .. } = &command else {
                return None;
            };
            let reached = crate::withdrawal::delivered(
                &delivered,
                id,
                u32::try_from(index).unwrap_or(u32::MAX),
            );
            let refused = refused_note(recalled, id, index, &command);
            let undelivered = crate::withdrawal::undelivered(
                &delivered,
                id,
                u32::try_from(index).unwrap_or(u32::MAX),
            );
            let answer = reached
                .map(|reached| {
                    let said = format!(
                        "note-delivered {}",
                        crate::withdrawal::disposition(&reached)
                    );
                    match (&undelivered, &reached) {
                        (Some(why), _) => format!("{said} — undelivered: {}", one_line(why)),
                        (
                            None,
                            crate::note::Reached::Carried {
                                reason: Some(reason),
                            },
                        ) => format!("{said} ({})", one_line(reason)),
                        _ => said,
                    }
                })
                .or(refused)
                .unwrap_or_else(|| {
                    "no answer is recorded yet: the driver that handed it is gone, and the run's \
                     next driver records one"
                        .to_string()
                });
            Some(AnsweredNote {
                envelope: id,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                node: node.clone(),
                answer,
                undelivered,
            })
        })
        .collect();
    (earlier, shown)
}

/// The refusal the run journalled for `command`, at `index` of envelope `id`,
/// if it journalled one: named by its index, or — in a record written before
/// refusals named one — by the command as sent.
fn refused_note(
    events: &[Envelope],
    id: u64,
    index: usize,
    command: &crate::channel::Command,
) -> Option<String> {
    let sent = serde_json::json!(command);
    events.iter().find_map(|event| {
        let at = event
            .payload
            .get("index")
            .and_then(serde_json::Value::as_u64);
        (event.source == Source::Pipeline
            && PipelineKind::from_wire(&event.kind) == Some(PipelineKind::EditRejected)
            && event
                .payload
                .get("envelope")
                .and_then(serde_json::Value::as_u64)
                == Some(id)
            && at.map_or_else(
                || event.payload.get("command") == Some(&sent),
                |at| usize::try_from(at).ok() == Some(index),
            ))
        .then(|| {
            let reason = event
                .payload
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("no reason was recorded");
            // A refusal's reason is recorded as its error reads, `refused: …`.
            format!(
                "refused: {}",
                one_line(reason.strip_prefix("refused: ").unwrap_or(reason))
            )
        })
    })
}

/// What `status` says of one claimed envelope's live note.
fn delivery_phrase(delivery: &Delivery) -> String {
    match delivery {
        Delivery::Queued {
            node,
            since,
            deadline,
            ..
        } => match deadline {
            Some(deadline) => format!(
                "its note queued in {node}'s inbox since {}, until its deadline {}",
                sys::rfc3339_from_millis(*since),
                sys::rfc3339_from_millis(*deadline)
            ),
            None => format!(
                "its note queued in {node}'s inbox since {}",
                sys::rfc3339_from_millis(*since)
            ),
        },
        Delivery::Delivering {
            node,
            since,
            deadline,
        } => match deadline {
            Some(deadline) => format!(
                "delivering a live note to {node} since {}, until its deadline {}",
                sys::rfc3339_from_millis(*since),
                sys::rfc3339_from_millis(*deadline)
            ),
            None => format!(
                "delivering a live note to {node} since {}",
                sys::rfc3339_from_millis(*since)
            ),
        },
        Delivery::Held {
            node,
            since,
            behind_envelope,
        } => format!(
            "held behind envelope {behind_envelope}'s note to {node} since {}",
            sys::rfc3339_from_millis(*since)
        ),
    }
}

/// What a view says about the records the run's own store does not hold whole,
/// or nothing when it holds them all.
///
/// Every line either view prints is folded from that store, so a loss inside it
/// is the one fact that makes the rest of them unprovable — a `node-settled`
/// nobody can read renders as a node that never settled, and an `edit-committed`
/// nobody can read renders as a node the run never had. It is said here because
/// the only place it used to be said was the driver's stderr, which a detached
/// run writes to a log file nobody opens.
///
/// Off the losses the run's checkpoint's fold already met and what lies past it —
/// [`crate::checkpoint::integrity`] — rather than a read of the whole store.
fn journal_loss_line(view: &RunView) -> String {
    let integrity = crate::checkpoint::integrity(&view.paths);
    if integrity.is_whole() {
        return String::new();
    }
    format!(
        "  journal: {} — this run's record of itself is incomplete\n",
        integrity.phrase()
    )
}

/// What a run carried on from its project's store: each node it continued, with the run the
/// store's claim named when the launch read it, and how many nodes the run dispatched itself.
///
/// Read off the run's own records — the `node-settled` a launch journals `continued` for each
/// lineage its store held `done`, and every `node-dispatched` — so a run launched before
/// continuation existed has none, and says nothing.
struct FromTheStore {
    // llmlint: ignore[invalid_states_unrepresentable] a node id and a run id, each the plain `String` the run's own records carry them as — the key is the `node-settled` label every view of `RunView` keys by, and the value is the run the claim named, which `continuation::claim_of` refused unless a line could carry it before the launch journaled it.
    continued: BTreeMap<String, Option<String>>,
    dispatched: usize,
}

impl FromTheStore {
    fn of(view: &RunView) -> Option<Self> {
        let mut continued = BTreeMap::new();
        // A continued settlement is among the records the fold keeps whole, and the
        // nodes the run dispatched are folded as they are: neither is read out of
        // the run's history.
        for event in &view.state.recalled {
            if event.source != crate::event::Source::Pipeline {
                continue;
            }
            let Some(node) = event.labels.node.clone() else {
                continue;
            };
            if crate::journal::PipelineKind::from_wire(&event.kind)
                != Some(crate::journal::PipelineKind::NodeSettled)
            {
                continue;
            }
            if let Some(from) = event.payload.get("continued") {
                let run = from
                    .get("run")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                continued.insert(node, run);
            }
        }
        (!continued.is_empty()).then_some(Self {
            continued,
            dispatched: view.state.dispatched_nodes.len(),
        })
    }

    /// The run's line: launched here from the store, how many nodes it continued and from
    /// which run, and how many it dispatched. A launch names the one claim it read on every
    /// node it continues, so its continued nodes name one run or none.
    fn line(&self) -> String {
        let from = self
            .continued
            .values()
            .find_map(|run| run.as_deref())
            .map(|run| format!(" from run '{run}'"))
            .unwrap_or_default();
        format!(
            "  launched on this host from the store: {} continued{from}, {} dispatched\n",
            counted(self.continued.len(), "node"),
            counted(self.dispatched, "node")
        )
    }

    /// Where one continued node's work stands: its branch and its change request.
    fn where_it_stands(&self, view: &RunView, node: &str) -> String {
        let mut said = String::new();
        if let Some(branch) = view.state.branches.get(node) {
            said.push_str(&format!(" on {branch}"));
        }
        if let Some(url) = view.state.change_urls.get(node) {
            said.push_str(&format!(" — {url}"));
        }
        said
    }
}

fn counted(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        _ => format!("{count} {what}s"),
    }
}

/// The node's sessions whose provisioning failed, oldest first.
fn provisioning_failures<'state>(
    state: &'state RunState,
    node: &str,
) -> &'state [crate::provisioning::Failure] {
    state
        .provisioning_failures
        .get(node)
        .map_or(&[], Vec::as_slice)
}

/// `onepipeline results` — per-node outcomes, with each node's own evidence.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the second source is `docs/contract-divergences.md` entry 33, and the gate reconciling it is `tests/contract.rs`: it refuses an entry that is neither marked resolved with the contract naming what its ruling adopted, nor marked open with the proposal it waits on. Entry 33 is open and states this exact proposal, because the contract is approved verbatim and amending it is the planner's, never this repository's.
pub fn results(view: &RunView) -> String {
    results_over(
        view,
        &crate::journal_selected::pipeline_records(&view.paths.journal()),
    )
}

/// `onepipeline results` as the binary prints it: [`results`]'s text, off the run's
/// checkpoint and one read of its journal that parses only the records the text is printed
/// from.
///
/// # Errors
///
/// A run whose store cannot be read.
pub(crate) fn results_read(paths: &RunPaths) -> crate::Result<(RunView, Vec<Envelope>)> {
    let mut view = RunView::open_current(paths)?;
    let appended = crate::journal_selected::results_records(&paths.journal());
    let own = appended
        .iter()
        .filter(|event| event.source == Source::Pipeline)
        .cloned()
        .collect();
    view.events = appended;
    crate::journal::merge_order(&mut view.events);
    Ok((view, own))
}

/// [`results`], given this crate's own records of the run in the order they were appended.
pub(crate) fn results_over(view: &RunView, own_records: &[Envelope]) -> String {
    // One command reads its channel's command queue once, however many notes it asks about.
    let _queue = crate::channel::one_command_queue_read();
    let asked = crate::review::ask(&view.paths, &view.state, || !view.liveness().is_undriven());
    let render = rendering(Rendered::Results, &view.paths.run);
    // Every node has a line here, so every node is asked about at once, and each
    // repository is read once for all of them.
    read_side_by_side(
        view,
        &view
            .state
            .graph
            .iter()
            .map(|node| &node.id)
            .collect::<Vec<_>>(),
    );
    // The run and how its graph stands — deliberately not the node tally the
    // other views carry, because every line under this one is a node's own
    // status and a header that also said `done` would read as one of them.
    let mut out = format!(
        "{}  {}\n",
        view.paths.run,
        graph::state_of(&view.state.statuses()).as_str()
    );
    out.push_str(&review_lines(view, asked));
    let shut_down = HostShutdown::of(view);
    let from_the_store = FromTheStore::of(view);
    if let Some(from) = &from_the_store {
        out.push_str(&from.line());
    }
    let statuses = view.state.statuses();
    for node in view.state.graph.iter() {
        let status = statuses
            .get(&node.id)
            .copied()
            .unwrap_or(NodeStatus::Pending);
        out.push_str(&format!("  {:<24} {}", node.id, status.as_str()));
        if let Some(outcome) = view.state.outcomes.get(&node.id) {
            out.push_str(&format!(" ({outcome})"));
        }
        // A node its guard found not needed says why on its own line, as the guard
        // amendment prints it: the reason is the whole of what that settlement carries.
        let not_needed = not_needed_detail(view, &node.id, status);
        if let Some(Some(detail)) = &not_needed {
            out.push_str(&format!(": {}", one_line(detail)));
        }
        // Beside the status word for the same reason `status` gives it a line:
        // `parked` on its own says the planner idled the node, and says nothing
        // about the dispatch still running for it.
        if let Some(pending) = cancelling_for(&view.state, &node.id) {
            out.push_str(&format!(" — cancelling, asked to stop {pending} ago"));
        }
        // Beside the status word, because it is the fact the status word does
        // not carry: `done` is the same for a change that merged and one still
        // sitting in a pull request. Rendered for both landings rather than only
        // the unlanded one — a reader who sees the qualifier where a change was
        // open and nothing where it merged is reading the absence, which is what
        // every other node's absence already means.
        let reported = reported_landing(view, &render, &node.id);
        if let Some(phrase) = landed_phrase(&reported, view.state.settled_at.get(&node.id).copied())
        {
            out.push_str(&format!(" — {phrase}"));
        }
        // The attestation settles the node, so the status word alone would
        // report a dispatch that failed as one that succeeded. Both records
        // ride the line instead: what this run got, and what a person said
        // afterwards — which is also what released everything under it.
        if attested_after_failing(view, &node.id) {
            out.push_str(" — settled failed, attested as landed");
        }
        if status == NodeStatus::Running && view.state.stop_recorded() {
            out.push_str(&format!(" — {}", became_of_the_worker(&view.state)));
        }
        // A node a host shutdown left in flight. Its branch and whether that
        // branch reached an origin are the two things a reader deciding what to
        // do with this host needs, and the node's own status word carries
        // neither: it still reads `running`, because the shutdown settled
        // nothing.
        if status == NodeStatus::Running {
            if let Some(shutdown) = &shut_down {
                out.push_str(&format!(" — {}", shutdown.became_of(&node.id)));
                if let Some(session) = view.state.sessions.get(&node.id) {
                    out.push_str(&format!(
                        "; its work is on {} ({})",
                        session.branch(),
                        shutdown.reached_its_origin(session.branch().as_str())
                    ));
                }
            }
        }
        // What the dispatch reported, before what the plan asked for: an
        // unpinned lifecycle node's branch is named by the sibling that cut it,
        // so the plan does not know it and a reader looking for the work would
        // find nothing.
        let branch = view
            .state
            .branches
            .get(&node.id)
            .or(node.branch.as_ref())
            .cloned();
        if let (NodeStatus::Parked | NodeStatus::Failed | NodeStatus::Cancelled, Some(branch)) =
            (status, &branch)
        {
            out.push_str(&format!(" — preserved on {branch}"));
        }
        // A node that kept its branch rather than landing it says where, beside
        // the outcome word: it is `done`, and the word alone sends nobody to the
        // branch the plan's later workers build from.
        if let Some(kept) = preserved_phrase(&view.state, &node.id) {
            out.push_str(&format!(" — {kept}"));
        }
        // Where the dispatch an adoption cleared had got to. The node itself is
        // dispatched again and settles under its own words, and none of them say
        // that an *earlier* dispatch committed work somewhere: the driver that
        // was running it exited without settling anything, so this line is the
        // only place that branch and that session are ever named.
        if let Some(session) = view.state.abandoned.get(&node.id) {
            out.push_str(&format!(
                " — a dispatch was abandoned when the run was adopted; its work is on {} \
                 (onevcs session {})",
                session.branch(),
                session.token().0
            ));
        }
        // A node this run did not dispatch, because its project's store held it settled.
        if from_the_store
            .as_ref()
            .is_some_and(|from| from.continued.contains_key(&node.id))
        {
            out.push_str(" — continued from the store");
            if let Some(branch) = view.state.branches.get(&node.id) {
                out.push_str(&format!(" on {branch}"));
            }
        }
        // The one piece of evidence a person actually opens — and, for a change
        // nothing has landed, what it is drafted against.
        if let Some(change) = open_change_phrase(view, &render, &node.id) {
            out.push_str(&format!(" — {change}"));
        } else if let Some(url) = view.state.change_urls.get(&node.id) {
            out.push_str(&format!(" — {url}"));
        }
        if let Some(restacked) = restack_phrase(&view.state, &node.id) {
            out.push_str(&format!(" — {restacked}"));
        }
        for said in readjust_phrases(&view.state, &node.id) {
            out.push_str(&format!(" — {said}"));
        }
        out.push('\n');
        if let Some(title) = unverified_title_phrase(&view.state, &node.id) {
            out.push_str(&format!("      {title}\n"));
        }
        for failure in provisioning_failures(&view.state, &node.id) {
            out.push_str(&format!("      {}\n", one_line(&failure.line())));
        }
        // Before the detail, because it is what the detail is evidence *for*: the
        // detail is the producer's own sentence about how the dispatch ended, and
        // this says what that means for the node — which used to be a thing a
        // manager derived by opening `events.jsonl` and counting commits.
        if let Some(died) = death_phrase(&view.state, &node.id, branch.as_deref()) {
            out.push_str(&format!("      died: {died}\n"));
        }
        if let Some(detail) = settled_detail(view, &node.id).filter(|_| not_needed.is_none()) {
            out.push_str(&format!("      detail: {}\n", one_line(&detail)));
        }
        // What this node is judged against beyond its own task prose. Under the
        // node rather than beside it, because it is prose rather than a word,
        // and rendered before the settlement's own reasons because it is what
        // those reasons were reached against.
        if let Some(amendment) = &node.amendment {
            // The ruling's own words: whose it is is the dispatch's to read.
            out.push_str(&format!(
                "      amendment: {}\n",
                one_line(crate::ruling::split_attribution(amendment).1)
            ));
        }
        // Why the judge failed it, then which chains ran out, then which
        // recovered — in that order, because that is the order they matter in.
        //
        // The verdict is first because it is the thing that actually failed the
        // node, and it used to be reachable only by opening the node's retained
        // report by hand while three provider lines sat above it pointing
        // somewhere else. A chain that ran out gets the `provider` line, which
        // is a retry aimed at a subscription; a chain that recovered gets its
        // own word, because a fix aimed at it changes nothing.
        if status == NodeStatus::Failed {
            for verdict in crate::report::failed_verdicts(&view.events, &node.id) {
                out.push_str(&format!("      verdict: {}\n", verdict_phrase(&verdict)));
            }
            let chains = chain_records(&view.state, &node.id);
            for record in chains
                .iter()
                .filter(|record| record.became == Fallthrough::Refused)
            {
                out.push_str(&format!("      provider: {}\n", chain_phrase(record)));
            }
            for record in chains
                .iter()
                .filter(|record| record.became != Fallthrough::Refused)
            {
                out.push_str(&format!("      fallback: {}\n", chain_phrase(record)));
            }
        }
        // Why the run never asked this node to do anything. `skipped` on its own
        // says a dependency of *some* kind went wrong and leaves a reader to
        // rebuild the graph by hand to find which — which is how a node stayed
        // skipped over work that had already merged. The dependency is known at
        // the moment the skip is derived, so it is named where the skip is
        // reported.
        if status == NodeStatus::Skipped {
            out.push_str(&format!(
                "      never attempted; skipped by: {}\n",
                skipped_by_phrase(&graph::skipped_by(
                    &view.state.graph,
                    &statuses,
                    &view.state.settled(),
                    &node.id
                ))
            ));
        }
        if status == NodeStatus::Waiting {
            if let Some(task) = &node.task {
                out.push_str(&format!("      action: {task}\n"));
            }
            let unblocks = graph::unblocks(&view.state.graph, &node.id);
            if !unblocks.is_empty() {
                out.push_str(&format!("      unblocks: {}\n", unblocks.join(", ")));
            }
        }
    }
    out.push_str(&superseded_lines(view));
    // Under the graph, because a hook is the run's rather than any node's.
    // In the order they were appended, and only this crate's own: no relayed record
    // decides a graph's ending or a home status, and those are nearly all of a long run.
    out.push_str(&crate::hooks::results_lines(&view.paths, own_records));
    // And what the store answered when the run's home was marked `done`, the run's too.
    out.push_str(&crate::home::results_line(own_records));
    // And the last maintenance sweep that did something, for the same reason.
    out.push_str(&crate::maintenance::results_lines(view));
    out.push_str(&crate::scratch::lines(view, None));
    out.push_str(&check_ending_lines(view));
    out.push_str(&journal_loss_line(view));
    out
}

/// The checks the run's last `driver-exited` named as still running, or as no
/// longer followed, as `results` and `status` print them: nothing where it named
/// neither.
fn check_ending_lines(view: &RunView) -> String {
    crate::checkwatch::ending_sections(view.state.recalled.iter().rev().find(|event| {
        event.source == Source::Pipeline
            && PipelineKind::from_wire(&event.kind) == Some(PipelineKind::DriverExited)
    }))
}

/// What the run's results say about the nodes a `retry` replaced, or nothing
/// where it replaced none.
///
/// **Under the graph, because they are not in it** — every line above is a node
/// the run is still executing, and these vanished from the results altogether;
/// [`crate::projection::RunState::superseded`] is what that cost. The line says
/// what became of the node rather than what its last dispatch scored, and names
/// the replacement because that is where the work went: a supersession inherits
/// the branch, so the replacement's own line above is where the work is.
fn superseded_lines(view: &RunView) -> String {
    let mut out = String::new();
    for (node, replacement) in &view.state.superseded {
        match rework_phrase(&view.state, node) {
            Some(reworked) => out.push_str(&format!("  {:<24} {reworked}\n", one_line(node))),
            None => out.push_str(&format!(
                "  {:<24} superseded — retried as {}\n",
                one_line(node),
                one_line(replacement)
            )),
        }
    }
    out
}

/// What a `rework` asked of the node it superseded — its replacement, its reason
/// and the review comments it answers — or `None` for a node no rework replaced.
///
/// Named once because `results` and `status` both say it, for the reason
/// [`preserved_phrase`] is.
fn rework_phrase(state: &RunState, id: &str) -> Option<String> {
    let rework = state.reworks.get(id)?;
    let answering = if rework.comments.is_empty() {
        "naming no review comment".to_owned()
    } else {
        format!(
            "answering {}",
            rework
                .comments
                .iter()
                .map(|comment| one_line(&comment.url))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Some(format!(
        "reworked — as {}: {}; {answering}",
        one_line(&rework.replacement),
        one_line(&rework.reason)
    ))
}

/// What readjustment found and did about a node, each a phrase both views print:
/// how its landing was found, the draft it was absorbed into, where its last
/// readjustment moved it and why, and a check verdict still owed.
fn readjust_phrases(state: &RunState, id: &str) -> Vec<String> {
    let mut said = Vec::new();
    if let Some(landed) = state.landed_how.get(id) {
        said.push(match (&landed.detected_by, &landed.via) {
            (crate::payload::LandingDetection::AbsorberLanded, Some(via)) => format!(
                "landed with {} at {}, which it was merged into",
                one_line(via),
                one_line(&landed.commit)
            ),
            _ => format!(
                "landed at {}, found merged on the host by a readjustment",
                one_line(&landed.commit)
            ),
        });
    }
    if let Some(into) = state.absorbed.get(id) {
        if !state.landed_how.contains_key(id) {
            said.push(format!(
                "merged into {}'s branch, and lands only with it",
                one_line(into)
            ));
        }
    }
    if let Some(readjusted) = state.readjusted.get(id) {
        let onto = if readjusted.to.stack_parents.is_empty() {
            format!("the root {}", one_line(&readjusted.to.base))
        } else {
            format!(
                "{} ({})",
                one_line(&readjusted.to.base),
                readjusted
                    .to
                    .stack_parents
                    .iter()
                    .map(|parent| one_line(parent))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let content = match readjusted.content {
            crate::payload::ReadjustContent::Merged => "",
            crate::payload::ReadjustContent::Pending => ", nothing merged yet: `retry` merges it",
        };
        said.push(format!(
            "readjusted onto {onto} from {} after {} landed or merged, change request {}{content}",
            one_line(&readjusted.from.base),
            readjusted
                .cause
                .iter()
                .map(|cause| one_line(cause))
                .collect::<Vec<_>>()
                .join(", "),
            match readjusted.retarget {
                crate::payload::RetargetWord::Retargeted => "retargeted",
                crate::payload::RetargetWord::Unchanged => "already on it",
                crate::payload::RetargetWord::None => "not moved",
            }
        ));
    }
    if state.outcomes.get(id).map(String::as_str) == Some(crate::vcs::REVIEW_DRAFTED_UNCHECKED)
        && !state.superseded.contains_key(id)
    {
        said.push("check verdict outstanding until the next trigger reads it".to_owned());
    }
    said
}

/// What the last restack a node published did — the parent it was brought onto,
/// at which commit, and whether an agent turn was spent on it — or `None` for a
/// node never restacked.
fn restack_phrase(state: &RunState, id: &str) -> Option<String> {
    let record = state.restacks.get(id)?;
    let parent = |onto: &crate::payload::RestackOnto| {
        let node = state.stacks.get(id).and_then(|stack| {
            stack
                .parents
                .iter()
                .find(|parent| parent.branch == onto.branch)
                .map(|parent| parent.node.clone())
        });
        match node {
            Some(node) => format!(
                "{}'s branch {} at {}",
                one_line(&node),
                one_line(&onto.branch),
                one_line(&onto.head)
            ),
            None => format!("{} at {}", one_line(&onto.branch), one_line(&onto.head)),
        }
    };
    Some(format!(
        "restacked onto {}, {} an agent turn",
        record
            .onto
            .as_slice()
            .iter()
            .map(parent)
            .collect::<Vec<_>>()
            .join(" and "),
        if record.restacked.agent_dispatched {
            "with"
        } else {
            "without"
        }
    ))
}

/// A node whose rework left its change request's title unverified: the title it
/// kept, why nothing checked it, and the op that sets one — or `None`.
fn unverified_title_phrase(state: &RunState, id: &str) -> Option<String> {
    let unverified = state.titles_unverified.get(id)?;
    Some(format!(
        "title unverified — {:?}{}: {}; `retitle` sets one",
        one_line(&unverified.title),
        state
            .change_urls
            .get(id)
            .map(|url| format!(" on {}", one_line(url)))
            .unwrap_or_default(),
        one_line(&unverified.reason)
    ))
}

/// `onepipeline transcript` — one dispatch's turns, its tools, and its words.
///
/// Two sources, because they answer at different times and neither is the whole
/// answer. The merged store carries every `turn-activity` as it arrives, so a
/// turn's tools are readable *while it runs*; the onejudge report a
/// `member-settled` retained carries the conversation itself, which is what a
/// reader asking why a turn did what it did needs, and which exists only once
/// the member has settled.
///
/// A report this run did not keep a copy of is said to be unretained rather
/// than passed over: an absent transcript and an unread one are different facts.
/// The path the producer named is printed and **never opened** — the only file
/// this verb reads is the run's own copy, made when the settlement was ingested.
pub fn transcript(view: &RunView, only: Option<&str>) -> String {
    let mut out = String::new();
    // Derived once for the whole run rather than per node.
    let settlements = crate::report::evidence(&view.paths, &view.events);
    for node in nodes_with_agent_records(view, only) {
        // Every value on a rendered line is a stranger's: a node label a
        // producer stamped, a member it named, a path it chose, a role its
        // report carried. One control character in any of them rewrites the
        // line around it, so they all go through the same strip.
        out.push_str(&format!("{}  {}\n", view.paths.run, one_line(&node)));
        for event in view
            .events
            .iter()
            .filter(|event| event.source == Source::Agentgraph)
            .filter(|event| event.labels.node.as_deref() == Some(node.as_str()))
        {
            // A sealed node's record is one shape line, and never anything it carried.
            if let Some(sealed) = transcript::sealed_of(&event.kind.0, &event.payload) {
                out.push_str(&format!("  {}\n", one_line(&sealed.description())));
                continue;
            }
            let field = |key: &str| {
                event
                    .payload
                    .get(key)
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
            };
            match event.kind.0.as_str() {
                "turn-started" => {
                    out.push_str(&format!(
                        "  turn {}\n",
                        event
                            .payload
                            .get("turn")
                            .map_or_else(|| "-".to_string(), ToString::to_string)
                    ));
                    out.push_str(&referenced_text(event, "instruction"));
                }
                "turn-message" => {
                    out.push_str(&referenced_text(event, &format!("{} said", field("role"))));
                }
                "turn-activity" => out.push_str(&activity_lines(
                    "    ",
                    field("kind"),
                    field("name"),
                    // Read through the resolver: a record referencing its
                    // history is shown the whole of what the history holds,
                    // and one carrying a copy is read the same way a retained
                    // report's event is — a result's text is under `output`
                    // and it carries no `detail` at all, so a third column read
                    // out of `detail` was blank on every observation a turn
                    // made.
                    &ActivityText::relayed(&event.payload),
                    // Not cut: a copy is inside the journal's bound already,
                    // and a reference's text is the whole of what was said.
                    usize::MAX,
                )),
                _ => {}
            }
        }
        for settled in settlements
            .iter()
            .filter(|settled| settled.node.as_deref() == Some(node.as_str()))
        {
            // Named by the member that settled with it: a graph runs more than
            // one, and a reader looking at two reports has to know whose is
            // whose. The path is the producer's own, printed so a reader knows
            // what the settlement claimed — and it is not what is opened.
            out.push_str(&format!(
                "  report {} {}\n",
                one_line(settled.member.as_deref().unwrap_or("-")),
                one_line(&settled.named.display().to_string())
            ));
            let Some(document) = crate::report::read(&settled.kept) else {
                out.push_str(
                    "    not retained by this run, so it is not read: only this run's own \
                     copy of a report is ever opened\n",
                );
                continue;
            };
            let turns = crate::report::turns(&document);
            if turns.is_empty() {
                out.push_str("    it carries no transcript\n");
            }
            for turn in turns {
                out.push_str(&format!("    {}\n", one_line(&turn.role)));
                for line in turn.text.lines() {
                    out.push_str(&format!("      {}\n", one_line(line)));
                }
                for item in turn.activity {
                    out.push_str(&activity_lines(
                        "      ",
                        &item.kind,
                        &item.name,
                        &item.text,
                        MAX_TOOL_OUTPUT_CHARS,
                    ));
                }
            }
        }
    }
    if out.is_empty() {
        out.push_str("no dispatch has recorded a transcript\n");
    }
    out
}

/// What `transcript --launching-session` says of a run whose launching session has
/// no history to show: how that history comes to be recorded.
const LAUNCHING_SESSION_UNRECORDED: &str = "The launching session is recorded by oneharness's \
     hooks: `[[sync.hooks]]` entries with `event` `user-prompt`, `user-answer`, `post-tool` and \
     `turn-end`, each running `oneharness history record {harness}`, installed with \
     `oneharness sync`.";

/// `onepipeline transcript RUN --launching-session` — the session the run was
/// launched from, read off the regular oneharness session file its hooks recorded.
///
/// Each turn is laid out exactly as [`transcript`] lays out a dispatch's: `turn N`,
/// its prompt under `instruction`, and each tool event under it. A run recording no
/// launcher session, and a session with no recorded history, say how one is recorded.
///
/// Crate-visible: the verb and its output are the contract, not this function.
///
/// # Errors
///
/// The launch record unreadable, or a history directory or session file that
/// cannot be read, naming it.
pub(crate) fn launching_session(paths: &RunPaths) -> crate::Result<String> {
    let launch: LaunchRecord = ledger::read_json(&paths.launch())?;
    if !ledger::attributed(&launch.session) {
        return Ok(format!(
            "run '{}' records no launching session.\n{LAUNCHING_SESSION_UNRECORDED}\n",
            paths.run
        ));
    }
    let session = launch.session;
    let dir = crate::user_words::history_dir()?;
    let unreadable = |what: &Path, why: String| {
        crate::Error::Refused(format!(
            "the launching session's history cannot be read: {}: {why}",
            what.display()
        ))
    };
    let path = match oneharness_core::io::history::find_session_path(&dir, None, &session) {
        Ok(Some(path)) => path,
        Ok(None) => {
            return Ok(format!(
                "run '{}' was launched from session {session}, which has no recorded history \
                 in {}.\n{LAUNCHING_SESSION_UNRECORDED}\n",
                paths.run,
                dir.display()
            ))
        }
        Err(why) => return Err(unreadable(&dir, why.to_string())),
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] `find_session_path` opens this very file to
    // read its opening line before it answers it, so a file that cannot be read is refused
    // there, naming it — which `a_runs_launching_session_shows_*` drives through an unreadable
    // store; this read fails only when the file changes in between, a race no journey can
    // arrange without a failpoint the engine does not carry.
    let text = std::fs::read_to_string(&path).map_err(|why| unreadable(&path, why.to_string()))?;
    // llmlint: ignore-end[changed_behavior_has_e2e]
    let mut out = format!("{}  launching session {}\n", paths.run, one_line(&session));
    let mut turn = 0_u64;
    // A last line still being written is not a line yet.
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    // Each line read through oneharness's own history type, so a line of the wrong
    // shape is counted and said rather than drawn with its fields defaulted.
    let mut unreadable = 0_usize;
    for line in complete.lines() {
        use oneharness_core::domain::history::HistoryLine;
        match serde_json::from_str::<HistoryLine>(line) {
            Ok(HistoryLine::RunStarted(started)) => {
                turn += 1;
                out.push_str(&format!("  turn {turn}\n    instruction\n"));
                for line in started.prompt.lines() {
                    out.push_str(&format!("      {}\n", one_line(line)));
                }
            }
            Ok(HistoryLine::Event(line)) => {
                let Ok(event) = serde_json::to_value(&line.event) else {
                    unreadable += 1;
                    continue;
                };
                out.push_str(&activity_lines(
                    "    ",
                    &line.event.kind,
                    line.event.name.as_deref().unwrap_or_default(),
                    &ActivityText::of(&line.event.kind, |key| event.get(key)),
                    // The history holds the whole of each text, as a dispatch's
                    // referenced activity does, so neither is cut.
                    usize::MAX,
                ));
            }
            Ok(HistoryLine::Run(_)) => {}
            Err(_) => unreadable += 1,
        }
    }
    if unreadable > 0 {
        out.push_str(&format!(
            "  {unreadable} line{} of {} could not be read as history, and {} not shown\n",
            if unreadable == 1 { "" } else { "s" },
            path.display(),
            if unreadable == 1 { "is" } else { "are" }
        ));
    }
    Ok(out)
}

/// The nodes this run's merged store carries an `oneagentgraph` record for, in
/// id order.
///
/// Any record, not only a settled turn: a node whose dispatch is still running
/// has a transcript worth reading, and that is most of what this verb is for.
///
/// Crate-visible: `docs/contract.md` names the views, not the parts one is
/// assembled from, and a public item the contract does not name is a promise
/// this crate did not make.
pub(crate) fn nodes_with_agent_records(view: &RunView, only: Option<&str>) -> Vec<String> {
    let mut nodes: Vec<String> = view
        .events
        .iter()
        .filter(|event| event.source == Source::Agentgraph)
        .filter_map(|event| event.labels.node.clone())
        .filter(|node| only.is_none_or(|wanted| wanted == node))
        .collect();
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}

/// How much of a tool's own output one line of a **retained report** prints.
///
/// Explicit rather than incidental, because the sources this verb reads are
/// bounded differently. A `turn-activity` copy is inside
/// [`MAX_PAYLOAD_TEXT_BYTES`](crate::event::MAX_PAYLOAD_TEXT_BYTES) by the time
/// it is in the store — this crate's own promise about its own envelope, cut and
/// marked at ingest — and a `turn-activity` reference is shown the whole of what
/// its history file holds, which is what a reader opens the transcript for; so
/// neither is cut here. A retained report's output is the harness's raw bytes
/// with nothing bounding them at all: reports on this host carry single outputs
/// past sixty kilobytes, and one of those splatted whole into a terminal beside
/// the journal's own record of the same call is the rendering this ceiling
/// exists to prevent.
///
/// So it is the journal's bound, read as a **character** ceiling against a byte
/// one. What it cuts on the report path it counts out loud.
const MAX_TOOL_OUTPUT_CHARS: usize = crate::event::MAX_PAYLOAD_TEXT_BYTES;

/// The whole text a `turn-started` or `turn-message` references, laid out under
/// `label` — or, for a reference that resolved to nothing, the diagnostic that
/// says so on the label's own line.
///
/// Nothing for a record carrying a copy instead, which this view has never
/// drawn and still does not: a journal written before references renders as it
/// did, and the copy is the producer's bounded summary rather than the text.
fn referenced_text(event: &Envelope, label: &str) -> String {
    if !event.payload.contains_key("transcript") {
        return String::new();
    }
    let label = one_line(label);
    match transcript::entry_of_record(&event.kind.0, &event.payload) {
        Some(Ok(resolved)) => {
            let (transcript::Text::Instruction(text)
            | transcript::Text::Message(text)
            | transcript::Text::Reasoning(text)) = &resolved.text
            else {
                return format!("    {label}  {}\n", one_line(&resolved.description));
            };
            let mut out = format!("    {label}\n");
            for line in text.lines() {
                out.push_str(&format!("      {}\n", one_line(line)));
            }
            out
        }
        Some(Err(unresolved)) => format!("    {label}  {}\n", one_line(&unresolved.to_string())),
        None => String::new(),
    }
}

/// One event of a turn as the transcript lays it out, under `indent`.
///
/// A tool's half of an exchange is one line — its kind, its name, and
/// [`activity_text`], its third column. The agent's own words are not a tool and are not drawn as one:
/// they are oneharness's own text view of them ([`Voice::block`]), `›` before
/// what it said and `(thinking)` before what it reasoned, a paragraph laid out
/// under its mark rather than flattened into a column beside no tool name. A file
/// change names no tool either, and is its kind and its one line.
fn activity_lines(
    indent: &str,
    kind: &str,
    name: &str,
    text: &ActivityText,
    ceiling: usize,
) -> String {
    if let ActivityText::Changed(line) = text {
        return format!("{indent}{}  {}\n", one_line(kind), one_line(line));
    }
    let ActivityText::Spoken {
        voice,
        text,
        truncated,
    } = text
    else {
        return format!(
            "{indent}{} {}  {}\n",
            one_line(kind),
            one_line(name),
            activity_text(text, ceiling)
        );
    };
    let whole = text.chars().count();
    let kept: String = text.chars().take(ceiling).collect();
    let Some(block) = voice.block(&kept) else {
        // Said and empty is still said: the kind alone, rather than nothing a
        // reader could tell from the event never having arrived.
        return format!("{indent}{}\n", one_line(kind));
    };
    let mut out: String = block
        .lines()
        .map(|line| format!("{indent}{line}\n"))
        .collect();
    let notes = omissions(whole, *truncated, ceiling);
    if !notes.is_empty() {
        out.insert_str(out.len() - 1, &format!(" … [{}]", notes.join("; ")));
    }
    out
}

/// What a rendered text leaves out, said rather than dropped: how much of it a
/// reader is looking at when this view cut it, and whether the producer had
/// already cut it short.
fn omissions(whole: usize, truncated: Truncation, ceiling: usize) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    if whole > ceiling {
        notes.push(format!("{ceiling} of {whole} characters"));
    }
    match truncated {
        Truncation::Whole => {}
        Truncation::Cut => notes.push("already cut short by the producer".to_string()),
        // Not silence, and not `false`: a flag this build cannot read leaves
        // whether the output is whole unanswered, and a line that said nothing
        // would be answering it.
        Truncation::Unreadable => {
            notes.push("the producer's truncation flag is unreadable".to_string());
        }
    }
    notes
}

/// The third column of a tool's line: what a call acted on, or what a result
/// returned.
///
/// Whichever half the event is, because a `tool_result` carries its text under
/// `output` and carries no `detail` at all — reading only the latter rendered
/// every observation a turn made as a blank column, which is a run's own
/// evidence hidden by its reader. Either text is a stranger's, so either goes
/// through the same control-character strip every other borrowed value on these
/// views does.
///
/// **What is not printed is said rather than dropped.** An output the producer
/// had already cut short says so, and one this view cuts says how much of it a
/// reader is looking at — a truncated output rendered as though it were whole is
/// how a reader concludes a tool returned nothing further, which is the reading
/// this verb exists to correct. A result that returned nothing renders as the
/// empty column it is, and says nothing about what it left out, because it left
/// nothing out.
///
/// The agent's own words are laid out by [`activity_lines`] rather than put in
/// a column; handed one anyway, this reads it as the text it carries.
fn activity_text(text: &ActivityText, ceiling: usize) -> String {
    let (output, truncated) = match text {
        ActivityText::Acted(detail)
        | ActivityText::Changed(detail)
        | ActivityText::Unavailable(detail) => return one_line(detail),
        ActivityText::Returned { output, truncated }
        | ActivityText::Spoken {
            text: output,
            truncated,
            ..
        } => (output, *truncated),
    };
    if output.is_empty() {
        return String::new();
    }
    let stripped = one_line(output);
    let whole = stripped.chars().count();
    let mut text: String = stripped.chars().take(ceiling).collect();
    let notes = omissions(whole, truncated, ceiling);
    if !notes.is_empty() {
        text.push_str(&format!(" … [{}]", notes.join("; ")));
    }
    text
}

/// One control-stripped line, so a relayed value cannot rewrite the rendering
/// around it.
///
/// Shared with the settlements this crate *composes* out of a sibling's values —
/// `crate::lifecycle` names the ref a publication compared against — so the rule
/// is one rule rather than one per place a sibling's text reaches a line.
pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `onepipeline goals` — what each run is for, and how far it has got.
pub fn goals(survey: &Survey) -> String {
    let mut out = String::new();
    for view in &survey.views {
        out.push_str(&goals_of(view));
    }
    if out.is_empty() {
        return nothing_to_report(survey);
    }
    out.push_str(&skipped_lines(&survey.skipped));
    out
}

/// `onepipeline goals` given **no run**: every run, grouped by project.
///
/// The goal lines are the fold's — the goal text and the identities come off a
/// run's projected plan, which no bounded document carries — so the survey is
/// what they are read from, and the grouping says only which run goes under
/// which header and in what order. A run the survey read that the grouping does
/// not place, or the other way about, is a run that appeared or went between the
/// two reads, and it is left to the next listing rather than invented here.
pub(crate) fn goals_grouped(survey: &Survey, projects: &Projects) -> String {
    let mut out = String::new();
    for group in projects
        .groups
        .iter()
        .filter(|group| !group.runs.is_empty())
    {
        out.push_str(&group.header());
        for summary in &group.runs {
            if let Some(view) = survey
                .views
                .iter()
                .find(|view| view.paths.run == summary.run_id)
            {
                out.push_str(&goals_of(view));
            }
        }
    }
    if survey.views.is_empty() || projects.is_empty() {
        return nothing_to_report(survey);
    }
    out.push_str(&skipped_lines(&survey.skipped));
    out
}

/// One run's lines of `onepipeline goals`.
fn goals_of(view: &RunView) -> String {
    // The same lines a listing prints off `aim.json`, off this view's own fold; the stamp
    // is of no journal because nothing stores this one.
    crate::aim::Aim::of_state(&view.state, (0, 0)).lines(
        &view.paths.run,
        liveness_word(view),
        &view.summary(),
    )
}

/// `onepipeline goals` given **no run**, as the binary prints it: [`goals_grouped`]'s lines
/// off each run's bounded documents, with no journal opened.
///
/// A run is listed where its launch record reads, as the folding survey lists one: a run
/// whose record does not is named as skipped, whatever its derived documents say.
pub(crate) fn goals_listed(root: &Path) -> String {
    let (mut listing, aims) = crate::summary::Listing::with_aims(root);
    let mut unreadable = Vec::new();
    listing.summaries.retain(|summary| {
        let paths = RunPaths::under(root, &summary.run_id);
        match ledger::read_json::<LaunchRecord>(&paths.launch()) {
            Ok(_) => true,
            Err(error) => {
                unreadable.push(Skipped {
                    path: paths.dir,
                    reason: error.to_string(),
                });
                false
            }
        }
    });
    listing.skipped.extend(unreadable);
    listing.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    let projects = Projects::of(&listing);
    if projects.is_empty() {
        return nothing_grouped(&projects);
    }
    let mut out = grouped_rows(&projects, Rendered::Summary, |summary| {
        let row = Row::of(root, summary);
        aims.get(&summary.run_id).map_or_else(String::new, |aim| {
            aim.lines(
                &summary.run_id,
                summary_standing_word(root, summary),
                &row.tally(),
            )
        })
    });
    out.push_str(&skipped_lines(&projects.skipped));
    out
}

// llmlint: ignore-block[cli_output_contract] The approved status/results SDK renderers return String and existing terminal diagnostics are part of that view. The planner ruled to retain those signatures and show host-read failures in the view; review and results --json carry failures through their separate exit/error paths. The refusal journey drives all three paths.
fn review_lines(view: &RunView, asked: crate::review::Asked) -> String {
    match asked.lines(&view.paths) {
        Ok(lines) => lines,
        Err(error) => format!("  review state could not be read: {error}\n"),
    }
}
// llmlint: ignore-end[cli_output_contract]

#[cfg(test)]
mod tests {
    /// Why the attach stream's carrying is held by unit tests over its own render
    /// scopes rather than by a journey: a read carried and a read taken afresh print
    /// the same line whenever nothing moved in between, which is the only case the
    /// carrying exists for, so no command's output tells them apart. What a journey
    /// can see — the round's git processes, bounded in `tests/e2e/review_round.rs` —
    /// is the cost carrying saves, not which read a render took; these drive the real
    /// render scope, the real stream guard and the real records the stream is handed.
    fn reads_held() -> Vec<String> {
        READ_THIS_RENDER.with_borrow(|reads| reads.keys().map(|(_, node)| node.clone()).collect())
    }

    fn holding(nodes: &[&str]) {
        for node in nodes {
            hold(
                "demo",
                node,
                std::rc::Rc::new(crate::vcs::LandingRead::Refused {
                    because: "unread".into(),
                }),
                std::time::Instant::now(),
            );
        }
    }

    /// A stream's next render keeps the reads still inside their window, and lets go of
    /// one past it; a render outside a stream keeps nothing, and neither does one after
    /// the stream ends.
    #[test]
    fn a_stream_render_keeps_its_reads_inside_their_window_and_no_other_render_does() {
        let stream = StreamReads::begin("demo");
        holding(&["fresh"]);
        let stale = std::time::Instant::now()
            .checked_sub(STREAM_READ_REUSE)
            .expect("an instant a window ago");
        READ_THIS_RENDER.with_borrow_mut(|reads| {
            reads.insert(
                ("demo".to_owned(), "stale".to_owned()),
                Carried {
                    read: std::rc::Rc::new(crate::vcs::LandingRead::Refused {
                        because: "unread".into(),
                    }),
                    taken: stale,
                },
            );
        });
        drop(rendering(Rendered::Summary, "demo"));
        assert_eq!(reads_held(), ["fresh"], "the stream's next render");
        drop(stream);
        assert!(
            reads_held().is_empty(),
            "a stream that ended left its reads behind"
        );

        holding(&["alone"]);
        drop(rendering(Rendered::Status, "demo"));
        assert!(
            reads_held().is_empty(),
            "a render outside a stream kept a read"
        );
    }

    /// What an attach stream lets go of before each render, over the records that
    /// render is about to print — the one call the driver's attach loop makes: a
    /// node's read goes where the stream records it settling or restacking, or its
    /// change merging; it stays through the steps of a publication — a fetch, a
    /// push, the publication itself — through a record of its own that moves
    /// nothing, an agent's, and another node's; and every read goes before the
    /// render made once the run's loop has finished, and before the one printing
    /// the driver's exit.
    ///
    /// A structural assertion rather than a journey, and for a reason beyond the one
    /// above: the stream's last render folds the run's own settled report — see
    /// [`landings_the_run_re_read`] — so a change the driver's close-out found landed
    /// prints landed whether or not that render read it again, and a move made between
    /// two renders is visible only as a landing that changed with no record of the
    /// node, which no offline journey can time inside the window.
    #[test]
    fn an_attach_stream_lets_go_of_a_read_where_a_record_moves_its_landing() {
        let stream = StreamReads::begin("demo");
        for (lets_go, record) in [
            (
                true,
                relayed(
                    EventKind("merge-completed".into()),
                    Source::Vcs,
                    Some("a"),
                    &[],
                ),
            ),
            (
                true,
                relayed(
                    EventKind("change-merged".into()),
                    Source::Vcs,
                    Some("a"),
                    &[],
                ),
            ),
            (
                false,
                relayed(EventKind("push".into()), Source::Vcs, Some("a"), &[]),
            ),
            (
                false,
                relayed(EventKind("fetch".into()), Source::Vcs, Some("a"), &[]),
            ),
            (
                false,
                relayed(EventKind("published".into()), Source::Vcs, Some("a"), &[]),
            ),
            (
                true,
                event(crate::journal::PipelineKind::NodeSettled, Some("a"), &[]),
            ),
            (
                true,
                event(crate::journal::PipelineKind::NodeRestacked, Some("a"), &[]),
            ),
            (
                false,
                event(crate::journal::PipelineKind::NodeDispatched, Some("a"), &[]),
            ),
            (
                false,
                relayed(
                    EventKind("turn-message".into()),
                    Source::Agentgraph,
                    Some("a"),
                    &[],
                ),
            ),
        ] {
            holding(&["a", "b"]);
            stream.before_render("demo", &[&record], false);
            let expected: &[&str] = if lets_go { &["b"] } else { &["a", "b"] };
            assert_eq!(
                reads_held(),
                expected,
                "{:?} {}",
                record.source,
                record.kind.0
            );
        }
        holding(&["a", "b"]);
        stream.before_render("demo", &[], true);
        assert!(
            reads_held().is_empty(),
            "the final render carried a read into it"
        );
        holding(&["a", "b"]);
        stream.before_render(
            "demo",
            &[&event(
                crate::journal::PipelineKind::DriverExited,
                None,
                &[],
            )],
            false,
        );
        assert!(
            reads_held().is_empty(),
            "the render printing the driver's exit carried a read into it"
        );
    }

    /// The stream's last render takes up the run's close-out reads in place of
    /// asking again — only the answered ones, only the run's own, only inside the
    /// window, and only where nothing the stream recorded since moved the node; a
    /// render before the last takes up none of them.
    ///
    /// Not a journey, because the last render prints the same line from a read it
    /// took up as from one it asked again, and a refusal, a lapsed window or a move
    /// between the two reads is visible only as a landing a person changed inside a
    /// ten-second window, which no offline journey can time — the reason this
    /// module's carrying is held here at all.
    #[test]
    fn the_last_render_of_a_stream_takes_up_the_close_out_s_answered_reads() {
        let answered = || crate::vcs::LandingRead::Answered(onevcs::Landed::No);
        let refused = crate::vcs::LandingRead::Refused {
            because: "no answer".into(),
        };
        let now = std::time::Instant::now();
        let stale = now
            .checked_sub(STREAM_READ_REUSE)
            .expect("an instant a window ago");
        let stream = StreamReads::begin("closing");

        closed_out(
            "closing",
            &[
                ("kept".into(), answered(), now),
                ("moved".into(), answered(), now),
                ("refused".into(), refused, now),
            ],
        );
        closed_out("other", &[("elsewhere".into(), answered(), now)]);
        stream.before_render("closing", &[], false);
        assert!(
            reads_held().is_empty(),
            "a render before the last took one up"
        );

        let moved = event(
            crate::journal::PipelineKind::NodeRestacked,
            Some("moved"),
            &[],
        );
        stream.before_render("closing", &[&moved], true);
        assert_eq!(reads_held(), ["kept"], "the last render's reads");
        let held = READ_THIS_RENDER.with_borrow(|reads| {
            reads
                .get(&("closing".to_owned(), "kept".to_owned()))
                .map(|carried| (*carried.read).clone())
        });
        assert_eq!(held, Some(answered()), "the close-out's own answer");

        // A close-out read the window has passed is asked again.
        closed_out("closing", &[("kept".into(), answered(), stale)]);
        stream.before_render("closing", &[], true);
        assert!(
            reads_held().is_empty(),
            "a read past its window was taken up"
        );
        drop(stream);
    }

    /// What the close-out hands over is held no longer than a render could want
    /// it: never for a run no stream in this process renders, and let go of once
    /// the last render took it up, once it passed its window, and once the stream
    /// ended — while an answer inside all three still reaches that render.
    ///
    /// Not a journey, because what is held, and for how long, changes no line any
    /// command prints: a read let go of is asked again and answers the same.
    #[test]
    fn the_close_out_s_hand_off_is_let_go_of_once_nothing_could_take_it_up() {
        let answered = || crate::vcs::LandingRead::Answered(onevcs::Landed::No);
        let now = std::time::Instant::now();
        let stale = now
            .checked_sub(STREAM_READ_REUSE)
            .expect("an instant a window ago");

        // A run no stream renders — a detached driver's, `readjust`'s — holds nothing.
        closed_out("unwatched", &[("a".into(), answered(), now)]);
        assert!(
            handed_over("unwatched").is_empty(),
            "an unwatched run held its reads"
        );

        let stream = StreamReads::begin("reclaimed");
        // Past its window, a read is let go of by the next hand-off or render.
        closed_out("reclaimed", &[("old".into(), answered(), stale)]);
        assert_eq!(handed_over("reclaimed"), ["old"]);
        stream.before_render("reclaimed", &[], false);
        assert!(
            handed_over("reclaimed").is_empty(),
            "a lapsed read was held"
        );

        closed_out(
            "reclaimed",
            &[("a".into(), answered(), now), ("b".into(), answered(), now)],
        );
        assert_eq!(
            handed_over("reclaimed"),
            ["a", "b"],
            "what the close-out handed over"
        );
        stream.before_render("reclaimed", &[], false);
        assert_eq!(
            handed_over("reclaimed"),
            ["a", "b"],
            "a render before the last let go of what the last will want"
        );
        stream.before_render("reclaimed", &[], true);
        assert_eq!(reads_held(), ["a", "b"], "the last render's reads");
        assert!(
            handed_over("reclaimed").is_empty(),
            "taken up, and still held"
        );

        // Handed over again and never taken up: the stream's end lets go of it.
        closed_out("reclaimed", &[("c".into(), answered(), now)]);
        assert_eq!(handed_over("reclaimed"), ["c"]);
        drop(stream);
        assert!(handed_over("reclaimed").is_empty(), "outlived its stream");
        closed_out("reclaimed", &[("d".into(), answered(), now)]);
        assert!(
            handed_over("reclaimed").is_empty(),
            "held after its stream ended"
        );
    }

    /// The run's close-out takes up what a stream rendering it just asked — only the
    /// answered reads, only the streamed run's, only inside the window of when each
    /// was asked, and only where this process recorded nothing moving the node after
    /// it was asked, whichever side of the read the record landed on; a read asked
    /// outside a stream, and any once the stream ends, is asked again.
    ///
    /// Not a journey, for the reason above made sharper: the close-out writes the
    /// same `result.json` from a read it took up as from one it asked again, and
    /// the cases that tell them apart — a refusal, a lapsed window, a move recorded
    /// while the stream's read was out — need a host refusing one call or a record
    /// landing inside one read, neither of which an offline journey can place. What a
    /// journey sees is the reads this saves, bounded by `tests/e2e/review_round.rs`.
    #[test]
    fn the_close_out_takes_up_a_stream_s_answered_read_of_a_node_nothing_moved_since() {
        let answered = || crate::vcs::LandingRead::Answered(onevcs::Landed::No);
        let refused = crate::vcs::LandingRead::Refused {
            because: "no answer".into(),
        };
        let restacked = |node| event(crate::journal::PipelineKind::NodeRestacked, Some(node), &[]);
        let now = std::time::Instant::now();
        let stale = now
            .checked_sub(STREAM_READ_REUSE)
            .expect("an instant a window ago");
        let nodes: Vec<String> = [
            "kept",
            "refused",
            "moved",
            "late",
            "stale",
            "untouched",
            "unread",
        ]
        .map(String::from)
        .to_vec();
        let asked: Vec<&String> = nodes.iter().collect();

        hold("taking", "alone", std::rc::Rc::new(answered()), now);
        let stream = StreamReads::begin("taking");
        let read = |node: &str, read, asked| {
            hold("taking", node, std::rc::Rc::new(read), asked);
        };
        read("kept", answered(), now);
        read("refused", refused, now);
        // Moved after it was asked, the record landing once the read was held.
        read("moved", answered(), now);
        super::recorded("taking", &restacked("moved"));
        // Moved after it was asked, the record landing while the read was out.
        let before = std::time::Instant::now();
        super::recorded("taking", &restacked("late"));
        read("late", answered(), before);
        read("stale", answered(), stale);
        // A record that moves nothing lets go of nothing.
        read("untouched", answered(), std::time::Instant::now());
        super::recorded(
            "taking",
            &event(
                crate::journal::PipelineKind::NodeDispatched,
                Some("untouched"),
                &[],
            ),
        );
        // And a move recorded before the read was asked does not stop it.
        super::recorded("taking", &restacked("kept"));
        read("kept", answered(), std::time::Instant::now());

        let taken = streamed_for_close_out("taking", &asked);
        assert_eq!(
            taken.keys().map(String::as_str).collect::<Vec<_>>(),
            ["kept", "untouched"],
            "what the close-out took up"
        );
        assert_eq!(taken["kept"].0, answered(), "the stream's own answer");
        assert!(
            streamed_for_close_out("elsewhere", &asked).is_empty(),
            "another run's close-out took a read up"
        );
        assert!(
            streamed_for_close_out("taking", &[&"alone".to_owned()]).is_empty(),
            "a read asked outside the stream was taken up"
        );

        drop(stream);
        assert!(
            streamed_for_close_out("taking", &asked).is_empty(),
            "a read outlived its stream"
        );
    }

    /// The nodes the close-out's hand-off holds for `run`.
    fn handed_over(run: &str) -> Vec<String> {
        handoff()
            .reads
            .keys()
            .filter(|(closed, _)| closed == run)
            .map(|(_, node)| node.clone())
            .collect()
    }

    /// A read is carried inside its window and taken again once the window has
    /// passed, measured from when the read was taken.
    #[test]
    fn a_carried_landing_read_lapses_at_the_end_of_its_window() {
        let taken = std::time::Instant::now();
        let carried = Carried {
            read: std::rc::Rc::new(crate::vcs::LandingRead::Refused {
                because: "unread".into(),
            }),
            taken,
        };
        assert!(carried.still_carried(taken));
        assert!(
            carried.still_carried(taken + STREAM_READ_REUSE - std::time::Duration::from_millis(1))
        );
        assert!(!carried.still_carried(taken + STREAM_READ_REUSE));
        assert!(!carried.still_carried(taken + STREAM_READ_REUSE * 6));
    }

    use super::*;
    use crate::event::{EventKind, Labels, ENVELOPE_VERSION};
    use crate::filter::Filters;
    use crate::plan::{Node, Plan, PLAN_SCHEMA_VERSION};
    use serde_json::json;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onepipeline-views-{name}-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch root");
        dir
    }

    /// Each word a `host-shutdown` records for a branch reads back as where
    /// that branch is, and a branch it never offered is not called safe.
    ///
    /// `pushed` is the one a journey drives end to end, off a real preserving
    /// push in `tests/e2e/shutdown.rs`; the rest are the sibling's other three
    /// answers and the absence of one, which is what a node whose session opened
    /// after the shutdown ran reads as.
    #[test]
    fn a_shut_down_branch_reads_as_where_its_preserving_push_left_it() {
        use crate::payload::{DispatchEndingWord, DispatchStopped, InterruptWord, PreservedWord};
        let shutdown = HostShutdown {
            at: crate::projection::millis_of("not a timestamp"),
            dispatches: BTreeMap::from([
                (
                    "build".to_string(),
                    Some(DispatchStopped {
                        pid: 1,
                        interrupt: InterruptWord::Delivered,
                        detail: String::new(),
                        ended: DispatchEndingWord::Graceful,
                        waited_ms: 0,
                    }),
                ),
                ("garbled".to_string(), None),
            ]),
            branches: Some(BTreeMap::from([
                (
                    ("repo".to_string(), "pushed".to_string()),
                    PreservedWord::Pushed,
                ),
                (
                    ("repo".to_string(), "already-on-origin".to_string()),
                    PreservedWord::AlreadyOnOrigin,
                ),
                (
                    ("repo".to_string(), "no-remote".to_string()),
                    PreservedWord::NoRemote,
                ),
                (
                    ("repo".to_string(), "refused".to_string()),
                    PreservedWord::Refused,
                ),
                // One name in two repositories, with different answers.
                (
                    ("one".to_string(), "shared".to_string()),
                    PreservedWord::Pushed,
                ),
                (
                    ("two".to_string(), "shared".to_string()),
                    PreservedWord::Refused,
                ),
            ])),
        };
        for (branch, says) in [
            ("pushed", "on its origin unproven"),
            ("already-on-origin", "already on its origin"),
            ("no-remote", "not on any origin"),
            ("refused", "the preserving push was refused"),
            ("never-offered", "not offered to a preserving push"),
        ] {
            let read = shutdown.reached_its_origin(branch);
            assert!(read.contains(says), "{branch}: {read}");
        }
        // A name recorded in two repositories is answered for each, by identity,
        // and never with one of the two verdicts alone.
        assert_eq!(
            shutdown.reached_its_origin("shared"),
            "recorded under this name in 2 repositories — one: on its origin unproven: pushed \
             without that repository's own hook or merge path having run; two: not on its \
             origin: the preserving push was refused"
        );
        assert_eq!(
            shutdown.became_of("build"),
            "worker graceful by the host shutdown (interrupt delivered)"
        );
        assert_eq!(
            shutdown.became_of("later"),
            "no live dispatch when the host shutdown ran"
        );
        // A record that does not decode is said to be unreadable, never guessed.
        assert_eq!(
            shutdown.became_of("garbled"),
            "its dispatch-stopped record could not be read"
        );
        let unread = HostShutdown {
            branches: None,
            dispatches: BTreeMap::new(),
            at: shutdown.at,
        };
        assert!(unread
            .reached_its_origin("pushed")
            .contains("could not be read"));
        // An instant this build cannot place is left out rather than guessed.
        let line = shutdown.line("run-1");
        assert!(line.starts_with("  HOST SHUTDOWN: this run was put down by a host shutdown;"));
        assert!(
            line.contains("onepipeline adopt run-1 resumes it"),
            "{line}"
        );
    }

    /// Each of the four answers `onevcs` gives reads back as one of the three
    /// things a line can say, with the evidence that decided it.
    ///
    /// Two of the four are exactly the readings that must not be collapsed: a
    /// landing the branch has gone past is **not** finished work — the sibling's
    /// own `is_landed` says so, and the commits above it are work still to
    /// publish — and a base that carries the change with nothing recording why is
    /// **undecided** rather than landed. Driven through the answer rather than
    /// through a repository, because what is decided here is which answer is
    /// which; `tests/e2e/landing.rs` drives the repository.
    #[test]
    fn each_answer_the_sibling_gives_reads_back_as_one_of_the_three_with_its_evidence() {
        use crate::vcs::LandingRead;
        use onevcs::{Landed, LandingEvidence, Sha};
        let read = |landed: Landed| Reported::ReadNow {
            settled: Settled::Unlanded,
            read: std::rc::Rc::new(LandingRead::Answered(landed)),
        };
        let recorded = LandingEvidence::RecordedLanding {
            commit: Sha("abc1234".into()),
        };

        let yes = Landed::Yes {
            evidence: recorded.clone(),
        };
        assert_eq!(read(yes.clone()).stands(), Stands::Landed);
        assert_eq!(evidence(&yes), "a recorded landing at abc1234");

        let part = Landed::InPart {
            evidence: recorded,
            unlanded: std::num::NonZeroUsize::new(2).expect("two"),
        };
        assert_eq!(read(part.clone()).stands(), Stands::NotLanded);
        assert_eq!(
            evidence(&part),
            "a recorded landing at abc1234, with 2 commit(s) above it the landing did not carry"
        );

        assert_eq!(read(Landed::No).stands(), Stands::NotLanded);
        assert!(evidence(&Landed::No).contains("the base does not carry"));

        assert_eq!(
            read(Landed::Unknown).stands(),
            Stands::Undecided,
            "a base that carries the change with nothing recording why was read as an answer"
        );
        assert!(evidence(&Landed::Unknown).contains("nothing records why"));

        // And a read that got no answer at all is undecided too.
        assert_eq!(
            Reported::ReadNow {
                settled: Settled::Nothing,
                read: std::rc::Rc::new(LandingRead::Refused {
                    because: "this host could not decide it".into()
                }),
            }
            .stands(),
            Stands::Undecided
        );
    }

    pub(super) fn plan() -> Plan {
        Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: Some(crate::plan::Goal {
                text: "close the coverage gap".into(),
            }),
            name: Some("demo".into()),
            concurrency: 4,
            tasks: vec![Node {
                id: "build".into(),
                persona: Some("engineer".into()),
                task: Some("## What\ndo it".into()),
                ..Node::default()
            }],
            export_edges: Vec::new(),
        }
    }

    pub(super) fn launch(pid: u32) -> LaunchRecord {
        LaunchRecord {
            schema_version: None,
            run_id: "demo".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: "graphs/dag-scope.yaml".into(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: String::new(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: "claude-code".into(),
            session: "session-a".into(),
            pid,
            host: sys::hostname(),
            started: sys::process_start_token(pid)
                .map(|token| token.recorded().to_string())
                .unwrap_or_default(),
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
            filters: Filters::default(),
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

    fn write_run(root: &Path, run: &str, pid: u32, events: &[Envelope]) -> RunPaths {
        let paths = RunPaths::under(root, run);
        paths.create().expect("the run directory");
        let mut record = launch(pid);
        record.run_id = run.to_string();
        ledger::write_json(&paths.launch(), &record).expect("a launch record");
        for event in events {
            ledger::append_line(
                &paths.journal(),
                &serde_json::to_string(event).expect("an event"),
            )
            .expect("appended");
        }
        paths
    }

    /// One entry in a run's dispatch registry, as the executor writes it.
    ///
    /// Written by hand rather than through `claim_dispatch` because what these
    /// exercise is a reader meeting a record another process left behind — a pid
    /// that has gone, one on another machine, one a reused pid now answers for —
    /// and none of those is a state a claim this process takes can be in.
    fn register(paths: &RunPaths, record: &ledger::DispatchRecord) {
        std::fs::create_dir_all(paths.dispatches()).expect("the registry directory");
        ledger::write_json(&paths.dispatch(record.pid, 0), record).expect("a registry entry");
    }

    /// The entry a live dispatch of this process leaves: the pid *and* the start
    /// token that says the pid is still that process.
    fn dispatched_here(node: &str) -> ledger::DispatchRecord {
        ledger::DispatchRecord {
            node: node.to_string(),
            pid: sys::pid(),
            host: sys::hostname(),
            dispatched_at: sys::now_rfc3339(),
            started: sys::process_start_token(sys::pid())
                .map(|token| token.recorded().to_string())
                .unwrap_or_default(),
        }
    }

    /// A `monitor` renders from the same read of the journal its cursor is taken
    /// from, not from the view's own earlier one.
    ///
    /// A record is put between the two reads here, which no invocation of the
    /// binary can be made to do on demand: had the events come from the view, the
    /// cursor would step past that record and no later pass would render it.
    #[test]
    fn a_monitor_renders_a_record_appended_after_its_view_was_read_before_its_cursor_passes_it() {
        let root = scratch("view-one-read");
        let paths = write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let view = RunView::open(&paths).expect("the run reads");
        let late = event(
            crate::journal::PipelineKind::NodeReady,
            Some("late-arrival"),
            &[],
        );
        ledger::append_line(
            &paths.journal(),
            &serde_json::to_string(&late).expect("an event"),
        )
        .expect("appended");
        assert!(
            view.events
                .iter()
                .all(|seen| seen.labels.node.as_deref() != Some("late-arrival")),
            "the view was read after the append, so this proves nothing"
        );

        let document = crate::watch::monitored(&paths, view, &EventFilter::default(), None)
            .expect("the pass reads")
            .render();
        let held = std::fs::metadata(paths.journal())
            .expect("the journal is there")
            .len();
        assert!(
            document.ends_with(&format!("-- cursor 1:demo:{held}")),
            "{document}"
        );
        assert!(
            document.contains("graph:late-arrival"),
            "the cursor passed a record this pass never rendered:\n{document}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    fn event(
        kind: crate::journal::PipelineKind,
        node: Option<&str>,
        fields: &[(&str, serde_json::Value)],
    ) -> Envelope {
        relayed(
            EventKind(kind.as_str().into()),
            Source::Pipeline,
            node,
            fields,
        )
    }

    /// The same envelope, for a kind a *sibling* produced: those stay wire
    /// strings, which is the half of the merged store this crate does not close.
    fn relayed(
        kind: EventKind,
        source: Source,
        node: Option<&str>,
        fields: &[(&str, serde_json::Value)],
    ) -> Envelope {
        Envelope {
            v: ENVELOPE_VERSION,
            ts: sys::now_rfc3339(),
            stream: "s".into(),
            seq: 0,
            source,
            kind,
            dimensions: Default::default(),
            labels: Labels {
                run_id: Some("demo".into()),
                round: Some(1),
                node: node.map(str::to_string),
                ..Labels::default()
            },
            payload: crate::journal::payload(fields),
            artifacts: Vec::new(),
        }
    }

    /// A release hold is timed from the record that **opened** it: restating it —
    /// as a driver does when what it awaits shrinks, or an adopting driver does
    /// with the hold it inherits — is not a new wait, while a dispatch, an unhold
    /// or a hold for something else ends it, and a record whose time cannot be
    /// read times nothing.
    ///
    /// Stated over records rather than driven, because the restatement and the
    /// reset a journey would need are a driver's timing to produce and each would
    /// be the whole journey; `adoption.rs` drives the hold the status line reads.
    /// When the release hold on `id` began, as the fold dates it over `records`.
    fn release_hold_since(records: &[Envelope], id: &str) -> Option<u64> {
        let mut state = RunState::default();
        for record in records {
            crate::projection::fold_one(&mut state, record);
        }
        state
            .held_since
            .get(id)
            .and_then(|since| since.get(crate::projection::RELEASE_AWAITED))
            .copied()
    }

    #[test]
    fn a_release_hold_is_timed_from_the_record_that_opened_it() {
        use crate::journal::PipelineKind::{NodeDispatched, NodeHeld, NodeUnheld};
        let at = |kind, reason: &str, ts: &str| {
            let mut record = event(
                kind,
                Some("consumer"),
                &[("reasons", json!([{"kind": reason, "awaiting": ["engine"]}]))],
            );
            record.ts = ts.to_owned();
            record
        };
        let first = "2026-09-18T12:00:00.000Z";
        let later = "2026-09-18T12:05:00.000Z";
        let opened = crate::projection::millis_of(first);
        let reopened = crate::projection::millis_of(later);
        assert!(opened.is_some() && reopened.is_some());

        let restated = [
            at(NodeHeld, "release", first),
            at(NodeHeld, "release", later),
        ];
        assert_eq!(release_hold_since(&restated, "consumer"), opened);
        assert_eq!(release_hold_since(&restated, "another"), None);

        for ended in [NodeUnheld, NodeDispatched] {
            let records = [
                at(NodeHeld, "release", first),
                at(ended, "release", first),
                at(NodeHeld, "release", later),
            ];
            assert_eq!(release_hold_since(&records, "consumer"), reopened);
            assert_eq!(release_hold_since(&records[..2], "consumer"), None);
        }
        let elsewhere = [
            at(NodeHeld, "release", first),
            at(NodeHeld, "concurrency", first),
        ];
        assert_eq!(release_hold_since(&elsewhere, "consumer"), None);

        let unreadable = [at(NodeHeld, "release", "not a time")];
        assert_eq!(release_hold_since(&unreadable, "consumer"), None);
    }

    fn dead_pid() -> u32 {
        sys::reaped_pid()
    }

    /// The one line a supervisor may not filter out says *what* is waiting.
    ///
    /// A blocking question behind a pile of routine updates is exactly the case
    /// a bare count hid: this host's own history holds a handful of questions
    /// against thousands of observer surfaces, and both rendered as a number.
    /// So the kinds are named, the blocking one leads, and a queue of unrelated
    /// kinds is summarised out loud rather than silently cut.
    #[test]
    fn the_unread_line_names_the_kinds_waiting_and_leads_with_a_blocking_one() {
        let root = scratch("unread-kinds");
        let paths = write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let channel = crate::channel::ChannelState::new(&paths);
        let queue = |kind: &str, blocking: bool| {
            channel
                .push(crate::channel::Surface {
                    domain: None,
                    id: 0,
                    kind: kind.into(),
                    message: format!("something about {kind}"),
                    source: "proposal".into(),
                    blocking,
                    queued_at: sys::now_millis(),
                    abandoned: false,
                    asker: None,
                    workstream: None,
                    correlation: None,
                    declined_ruling: None,
                })
                .expect("the surface queues");
        };
        for _ in 0..6 {
            queue("observation", false);
        }
        queue("planner-question", true);
        for kind in ["edit-rejected", "quiet-worker", "check-in", "proposal"] {
            queue(kind, false);
        }

        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.unread_surfaces().0, 11);
        let unread = view.unread();
        // The blocking kind leads; then the rarest, so the common one that
        // buries it never comes first; then the count that stands for the rest.
        assert_eq!(
            unread.phrase(),
            "1 planner-question, 1 check-in, 1 edit-rejected, 1 proposal, and 2 other kind(s)"
        );

        let rendered = runs(&root, false, "session-a");
        assert!(
            rendered.contains("11 planner update(s) waiting (1 planner-question,"),
            "{rendered}"
        );
        assert!(
            status(&Survey::of(&root)).contains("1 planner-question,"),
            "{}",
            status(&Survey::of(&root))
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A skip with no cause to name still says the node was never attempted.
    ///
    /// The empty list is unreachable from a plan this crate executes, so the
    /// phrase has no journey of its own — and it is held here rather than left
    /// untested, because what it guards against is `results` printing a bare
    /// `skipped by:` that a reader takes for a view that lost the fact.
    #[test]
    fn a_skip_with_no_cause_left_in_the_graph_is_still_phrased() {
        assert_eq!(
            skipped_by_phrase(&[]),
            "a dependency this run can no longer name"
        );
        assert_eq!(
            skipped_by_phrase(&[
                ("build".to_string(), NodeStatus::Failed),
                ("lint".to_string(), NodeStatus::Skipped),
            ]),
            "build (failed), lint (skipped)"
        );
    }

    #[test]
    fn a_driver_this_host_can_prove_is_gone_reads_as_driver_dead() {
        let root = scratch("dead");
        write_run(
            &root,
            "demo",
            dead_pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::DriverDead);
        assert!(view.liveness().is_undriven());
        assert!(runs(&root, false, "session-a").contains("DRIVER DEAD"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// A live pid the host has handed on since the driver recorded it is a
    /// driver that is gone, on both readings a run has.
    ///
    /// The record names this test's own live process, stamped as a process it is
    /// not — what a host that reissued a dead driver's pid leaves behind. Read on
    /// the pid alone, that is a live driver, and it was: `adopt` refused a run
    /// its own `start --attach` had settled as "still being driven" on Windows,
    /// where a freed pid is handed on within moments. The stamp is what says
    /// otherwise, and both the whole view and the bounded listing read it.
    #[test]
    fn a_live_pid_stamped_as_another_process_reads_as_driver_dead() {
        let root = scratch("reissued");
        let paths = write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let mut record: LaunchRecord = ledger::read_json(&paths.launch()).expect("the record");
        record.started = "the driver it named, which is not this process".into();
        ledger::write_json(&paths.launch(), &record).expect("the record is rewritten");

        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::DriverDead);
        assert!(view.liveness().is_undriven());
        let listed = runs(&root, false, "session-a");
        assert!(listed.contains("DRIVER DEAD"), "{listed}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A run this quiet is parked — unless a decision is outstanding.
    ///
    /// Both halves of the same setup, so the difference between them is only the
    /// blocking surface: a live pid, and a last write old enough that silence
    /// alone would park it.
    fn quiet_run(root: &Path, run: &str) -> RunPaths {
        let mut stale = event(
            crate::journal::PipelineKind::RunStarted,
            None,
            &[("plan", json!(plan()))],
        );
        // Far older than `DEFAULT_PARKED_AFTER_SECONDS`, so the verdict does not
        // depend on the threshold's environment override.
        stale.ts = "2020-01-01T00:00:00Z".into();
        write_run(root, run, sys::pid(), &[stale])
    }

    /// And a quiet live driver is still a driver: `PARKED` is driven, with
    /// neither an ending nor a pause, and its advice names the live pid and
    /// `stop` and never `adopt` — on the folded view and on the listing row.
    #[test]
    fn a_live_driver_that_has_gone_quiet_with_nothing_outstanding_reads_as_parked() {
        let root = scratch("quiet-parked");
        let paths = quiet_run(&root, "demo");
        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::Parked);
        assert!(!view.liveness().is_undriven());
        let read = reading(&view);
        assert_eq!(read.word, "PARKED");
        assert!(read.driven);
        assert_eq!(read.ending, None);
        assert_eq!(read.paused, None);

        let pid = format!("driver pid {} is alive", sys::pid());
        for rendered in [status(&Survey::of(&root)), runs(&root, false, "session-a")] {
            assert!(rendered.contains("PARKED"), "{rendered}");
            assert!(rendered.contains(&pid), "{rendered}");
            assert!(
                rendered.contains("its journal has been quiet for "),
                "{rendered}"
            );
            assert!(rendered.contains("onepipeline stop demo"), "{rendered}");
            assert!(!rendered.contains("adopt"), "{rendered}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// A live driver gone quiet after every node of its graph settled is still
    /// driving: it has written no ending, so a run that would read ended were
    /// nothing driving it reads neither ended nor paused while it does.
    #[test]
    fn a_live_quiet_driver_whose_every_node_settled_is_driven_and_not_ended() {
        for status in ["done", "failed"] {
            let root = scratch(&format!("quiet-settled-{status}"));
            let events = [
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeSettled,
                    Some("build"),
                    &[("status", json!(status))],
                ),
            ]
            .map(|mut stale| {
                // As `quiet_run`'s: far older than the threshold's default.
                stale.ts = "2020-01-01T00:00:00Z".into();
                stale
            });
            let paths = write_run(&root, "demo", sys::pid(), &events);
            let view = RunView::open(&paths).expect("the run reads");
            assert_eq!(view.liveness(), DriverLiveness::Parked, "{status}");
            let read = reading(&view);
            assert_eq!(read.liveness, "PARKED", "{status}");
            assert!(read.driven, "{status}");
            assert_eq!(read.ending, None, "{status}");
            assert_eq!(read.paused, None, "{status}");
            std::fs::remove_dir_all(&root).ok();
        }
    }

    /// A quiet run whose record names no pid — what an older build left — is
    /// still `PARKED`, and its advice says its driver is alive without inventing
    /// a pid, and still offers `stop` rather than `adopt`.
    #[test]
    fn a_quiet_run_whose_record_names_no_pid_is_advised_without_one() {
        let root = scratch("quiet-no-pid");
        let paths = quiet_run(&root, "demo");
        without(&paths, &["pid", "started"]);
        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::Parked);
        let rendered = status(&Survey::of(&root));
        assert!(
            rendered.contains("PARKED: its driver is alive and its journal has been quiet for "),
            "{rendered}"
        );
        assert!(rendered.contains("onepipeline stop demo"), "{rendered}");
        assert!(!rendered.contains("driver pid"), "{rendered}");
        assert!(!rendered.contains("adopt"), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// The same silence, with a blocking surface nobody has answered.
    ///
    /// A decision point takes two forms, and `settlement_of` already reports this
    /// run `awaiting-planner`. A liveness verdict that read only the graph's human
    /// actions called the very same run `PARKED` — inviting an `adopt` that may
    /// end its driver while the answer sits unread in a planner's queue.
    #[test]
    fn a_live_driver_quiet_behind_a_blocking_surface_reads_as_active() {
        let root = scratch("quiet-blocking");
        let paths = quiet_run(&root, "demo");
        crate::channel::ChannelState::new(&paths)
            .push(crate::channel::Surface {
                domain: None,
                id: 0,
                kind: "blocker".into(),
                message: "Node build needs a decision; proceed?".into(),
                source: "watcher".into(),
                blocking: true,
                queued_at: sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: Some("build".into()),
                correlation: None,
                declined_ruling: None,
            })
            .expect("the surface queues");

        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::Driving);
        assert!(!view.liveness().is_undriven());
        std::fs::remove_dir_all(&root).ok();
    }

    /// And the same silence with that decision **answered**, which is what a
    /// reconciler finding looks like once the edit it asked for is committed.
    ///
    /// The surface is still on the queue — a record is answered, never removed —
    /// so a reader that counted it would keep reporting a planner decision for
    /// the rest of the run, which is what `watch --until surface` returned on
    /// and what the Stop hook's watch invariant failed against.
    #[test]
    fn a_blocking_surface_a_reply_answered_is_no_longer_a_decision() {
        let root = scratch("quiet-answered");
        let paths = quiet_run(&root, "demo");
        let correlation =
            crate::findings::correlation(crate::findings::FindingKind::SessionConflict, "build")
                .expect("a key");
        let channel = crate::channel::ChannelState::new(&paths);
        channel
            .push(crate::channel::Surface { domain: None,
                id: 0,
                kind: "finding".into(),
                message: "node 'build' did not converge on its conflict with the base; answer with a `retry`"
                    .into(),
                source: "reconciler".into(),
                blocking: true,
                queued_at: sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: Some("build".into()),
                correlation: Some(correlation.clone()),
                declined_ruling: None,
            })
            .expect("the finding queues");
        assert!(blocking_surface(&paths), "the finding is not a decision");

        channel
            .answer_bound(
                &crate::channel::Reply {
                    message: Some("answered by the edit it asked for".into()),
                    ..crate::channel::Reply::default()
                },
                Some(&correlation),
            )
            .expect("the finding is answered");

        assert!(!blocking_surface(&paths));
        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::Parked);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_live_driver_that_is_writing_reads_as_active() {
        let root = scratch("live");
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        assert_eq!(view.liveness(), DriverLiveness::Driving);
        assert!(!view.liveness().is_undriven());
        std::fs::remove_dir_all(&root).ok();
    }

    /// A record that names **no driver** is not a driver this host can prove is
    /// gone.
    ///
    /// Two shapes, and the first is the one a guard on the host name alone would
    /// miss: a record carrying this host and no pid at all. `0` is not a process
    /// here, so a reader that probed it would prove the absence it was handed and
    /// report `DRIVER DEAD` over a run it knows nothing about — and `DRIVER DEAD`
    /// is what invites the `adopt` that displaces a driver. The second is the
    /// record 141 roots on one host actually hold: none of the five keys, read
    /// off disk exactly as a view meets it.
    #[test]
    fn a_launch_record_naming_no_driver_is_never_read_as_a_dead_one() {
        let root = scratch("no-driver");
        let live = event(
            crate::journal::PipelineKind::RunStarted,
            None,
            &[("plan", json!(plan()))],
        );

        // The record as an older build left it: this host, and nothing that says
        // which process on it.
        let paths = write_run(&root, "unclaimed", dead_pid(), std::slice::from_ref(&live));
        without(&paths, &["pid", "started"]);
        let view = RunView::open(&paths).expect("a record naming no pid still reads");
        assert_eq!(view.launch.driver_pid(), None);
        assert_eq!(view.launch.recorded_host(), Some(sys::hostname().as_str()));
        assert_eq!(
            view.liveness(),
            DriverLiveness::Driving,
            "a pid nobody recorded was probed, and its absence read as a dead driver"
        );

        // And the whole historical shape: none of the five.
        let older = write_run(&root, "oldest", dead_pid(), std::slice::from_ref(&live));
        without(
            &older,
            &[
                "session",
                "pid",
                "host",
                "started",
                "started_at",
                "heartbeat_interval",
            ],
        );
        let view = RunView::open(&older).expect("a record predating all five still reads");
        assert_eq!(view.launch.driver_pid(), None);
        assert_eq!(view.launch.recorded_host(), None);
        assert_eq!(view.launch.launched_at(), None);
        assert_eq!(view.launch.heartbeat_interval, 0);
        assert_ne!(view.liveness(), DriverLiveness::DriverDead);

        // And both are on the view an operator opens, under the label an
        // unattributed launch has always had.
        let rendered = runs(&root, false, "session-a");
        assert!(rendered.contains("unclaimed"), "{rendered}");
        assert!(rendered.contains("oldest"), "{rendered}");
        assert!(rendered.contains("[unknown]"), "{rendered}");
        assert!(
            !rendered.contains("run root(s) skipped"),
            "a record an older build wrote was refused:\n{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// Take keys off a run's launch record, leaving the record an older build of
    /// this crate wrote.
    ///
    /// Edited on the file rather than built from the struct: what these read is a
    /// *document* that never carried the key, and a record this build serialises
    /// carries every one of them.
    fn without(paths: &RunPaths, keys: &[&str]) {
        let mut document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(paths.launch()).expect("the record"))
                .expect("a launch record");
        let fields = document.as_object_mut().expect("a launch record");
        for key in keys {
            fields.remove(*key);
        }
        std::fs::write(paths.launch(), document.to_string()).expect("an older build's record");
    }

    #[test]
    fn a_pid_recorded_on_another_host_never_reads_as_dead() {
        let root = scratch("elsewhere");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut record = launch(dead_pid());
        record.host = "some-other-host".into();
        ledger::write_json(&paths.launch(), &record).expect("a launch record");
        ledger::append_line(
            &paths.journal(),
            &serde_json::to_string(&event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            ))
            .expect("an event"),
        )
        .expect("appended");

        let view = RunView::open(&paths).expect("the run reads");
        assert_eq!(
            view.liveness(),
            DriverLiveness::Driving,
            "a pid means nothing across machines"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// `status` names what became of the latest notes answered `queued` that have
    /// left their inbox — each by its own record, taken or refused — and says how
    /// many earlier ones it leaves out rather than dropping them silently. Seven
    /// notes, each in an envelope of its own: the first two are left out, and the
    /// last five are each named once, with the record that answered it.
    ///
    /// Built from a real run directory and channel rather than a driven run: a
    /// journey reaching six queued notes holds six turns open one after another,
    /// and what is under test is only how the reading bounds what it prints.
    #[test]
    fn status_names_the_latest_queued_notes_results_and_counts_the_rest() {
        let root = scratch("queued-notes");
        let note = |text: &str| -> crate::channel::Command {
            serde_json::from_value(json!({
                "op": "note", "id": "build", "addressee": "worker", "text": text,
            }))
            .expect("a note command")
        };
        let texts: Vec<String> = (0..7).map(|at| format!("note number {at}")).collect();
        let mut events = vec![event(
            crate::journal::PipelineKind::RunStarted,
            None,
            &[("plan", json!(plan()))],
        )];
        for (id, text) in texts.iter().enumerate() {
            let command = json!(note(text));
            events.push(if id == 6 {
                event(
                    crate::journal::PipelineKind::EditRejected,
                    None,
                    &[
                        ("author", json!("planner")),
                        ("command", command),
                        ("reason", json!("refused: the note was not delivered")),
                        ("envelope", json!(id)),
                        ("index", json!(0)),
                    ],
                )
            } else {
                event(
                    crate::journal::PipelineKind::EditCommitted,
                    None,
                    &[
                        ("author", json!("planner")),
                        ("command", command),
                        (
                            "operations",
                            json!([{
                                "kind": "note-delivered", "node": "build",
                                "addressee": "worker", "text": text,
                                "reached": "worker", "turn": "turn-end",
                                "envelope": id, "index": 0,
                            }]),
                        ),
                    ],
                )
            });
        }
        let paths = write_run(&root, "demo", dead_pid(), &events);
        let channel = crate::channel::ChannelState::new(&paths);
        for text in &texts {
            let id = channel
                .submit(crate::channel::Author::planner(), &[note(text)])
                .expect("queued");
            channel
                .answer_commands(&crate::channel::CommandOutcome {
                    id,
                    applied: true,
                    reason: None,
                    results: vec![crate::channel::CommandResult {
                        index: 0,
                        op: "note".into(),
                        outcome: crate::channel::CommandVerdict::Queued,
                        reason: None,
                        refusal: None,
                        turn: None,
                    }],
                })
                .expect("answered");
        }
        let view = RunView::open(&paths).expect("the run reads");
        let lines = note_lines(&view);
        assert!(
            lines.contains("  2 earlier note(s) answered queued are not shown here\n"),
            "{lines}"
        );
        for id in 0..2 {
            assert!(
                !lines.contains(&format!("envelope {id}'s note")),
                "an earlier note was named: {lines}"
            );
        }
        for id in 2..6 {
            assert!(
                lines.contains(&format!(
                    "  note: envelope {id}'s note 0 to build, answered queued — note-delivered \
                     `worker` (turn: turn-end)\n"
                )),
                "{lines}"
            );
        }
        assert!(
            lines.contains(
                "  note: envelope 6's note 0 to build, answered queued — refused: the note was \
                 not delivered\n"
            ),
            "{lines}"
        );
        assert!(
            !lines.contains("inbox:"),
            "a dead driver's inbox was read: {lines}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_run_nobody_recorded_is_no_such_run() {
        let root = scratch("missing");
        let error = RunView::open(&RunPaths::under(&root, "nowhere")).unwrap_err();
        assert!(matches!(error, crate::Error::NoSuchRun { .. }));
        assert!(runs(&root, false, "session-a").contains("no runs recorded"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn only_the_reader_sees_mine_and_a_foreign_run_is_labelled_by_digest() {
        let root = scratch("owner");
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let listing = runs(&root, false, "session-a");
        assert!(listing.contains("[mine]"), "{listing}");

        let foreign = runs(&root, false, "session-b");
        assert!(!foreign.contains("[mine]"), "{foreign}");
        assert!(
            !foreign.contains("session-a"),
            "{foreign} leaks the session id"
        );
        assert!(runs(&root, true, "session-b").contains("no runs recorded"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// A directory under the runs root that this build will not read is a
    /// **rejection**, and every whole-root view names it beside the runs that
    /// did read.
    ///
    /// The reading it replaces: the same root listed one run and said nothing
    /// about the other directory, so a planner could not tell a root holding one
    /// run from a root holding one run and one it could not open.
    ///
    /// **Unreadable** is what is named here, and it is not the same thing as
    /// unfamiliar: a launch record carrying a key this build does not know is
    /// read and listed, which is the run beside them below.
    #[test]
    fn a_run_root_this_build_refuses_is_named_rather_than_dropped() {
        let root = scratch("skipped");
        write_run(
            &root,
            "readable",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        // A run whose launch record another build wrote, carrying a key this one
        // has never had. It reads, and the run is on the view.
        let newer = write_run(&root, "from-a-newer-build", sys::pid(), &[]);
        let mut written: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(newer.launch()).expect("the launch record this build wrote"),
        )
        .expect("a launch record");
        written["channel_id"] = json!("a field a later build removed");
        std::fs::write(newer.launch(), written.to_string()).expect("a launch record");
        std::fs::create_dir_all(root.join("no-launch")).expect("a directory with no launch");
        // And one whose launch record is not a launch record: a document with
        // none of what this build needs to say anything about the run.
        let empty = RunPaths::under(&root, "not-a-record");
        empty.create().expect("the run directory");
        std::fs::write(empty.launch(), json!({"oops": true}).to_string())
            .expect("a launch record this build cannot read");

        let survey = Survey::of(&root);
        assert_eq!(survey.views.len(), 2, "{:?}", survey.skipped);
        assert_eq!(survey.skipped.len(), 2, "{:?}", survey.skipped);

        for rendered in [
            runs(&root, false, "session-a"),
            status(&survey),
            goals(&survey),
        ] {
            assert!(rendered.contains("readable"), "{rendered}");
            assert!(rendered.contains("from-a-newer-build"), "{rendered}");
        }
        // `host` lists dispatches rather than runs, so the runs it read are not
        // on it — the roots it could not read still are.
        for rendered in [
            runs(&root, false, "session-a"),
            status(&survey),
            goals(&survey),
            host(&survey),
        ] {
            assert!(rendered.contains("2 run root(s) skipped"), "{rendered}");
            assert!(rendered.contains("no-launch"), "{rendered}");
            assert!(rendered.contains("launch.json"), "{rendered}");
            // What the record was missing, as the schema named it: a refusal
            // that only counted the roots would leave a reader nothing to act
            // on.
            assert!(rendered.contains("run_id"), "{rendered}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// A root whose every run was refused is not a root with nothing in it, and
    /// the two must not read alike: one means nothing is running and the other
    /// means this build cannot see what is.
    #[test]
    fn a_root_whose_every_run_is_refused_does_not_read_as_no_runs_recorded() {
        let root = scratch("all-refused");
        std::fs::create_dir_all(root.join("no-launch")).expect("a directory with no launch");

        let survey = Survey::of(&root);
        assert!(survey.views.is_empty());
        for rendered in [
            runs(&root, false, "session-a"),
            status(&survey),
            goals(&survey),
        ] {
            assert!(
                !rendered.contains("no runs recorded"),
                "a rejected root reported as an absence: {rendered}"
            );
            assert!(rendered.contains("no run under"), "{rendered}");
            assert!(rendered.contains("1 run root(s) skipped"), "{rendered}");
            assert!(rendered.contains("no-launch"), "{rendered}");
        }

        // An empty root is still the other fact, and still says so.
        let empty = scratch("all-refused-empty");
        assert_eq!(runs(&empty, false, "session-a"), "no runs recorded\n");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    /// A dispatch row nothing is driving is not a live dispatch.
    ///
    /// Measured on a real host: six rows aged 12h–52h rendered as a live fleet
    /// while nothing matching them was running. The row is dropped and counted
    /// rather than rendered, because an operator acts on this list — and the
    /// action it invites for work that does not exist is the one that ends work
    /// that does.
    #[test]
    fn a_host_row_whose_driver_is_gone_is_counted_rather_than_rendered_live() {
        let root = scratch("host-stale");
        let paths = write_run(
            &root,
            "ghosted",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
            ],
        );
        // The registry entry a dispatch that died left behind: its pid is one
        // this host can prove is gone.
        register(
            &paths,
            &ledger::DispatchRecord {
                pid: dead_pid(),
                started: "a token from the process that died".into(),
                ..dispatched_here("build")
            },
        );

        let rendered = host(&Survey::of(&root));
        assert!(
            !rendered.contains("ghosted               "),
            "a dispatch nothing is driving was rendered as a live row: {rendered}"
        );
        assert!(rendered.contains("no live dispatches"), "{rendered}");
        assert!(
            rendered.contains("1 stale registry entry ignored"),
            "{rendered}"
        );
        assert!(rendered.contains("ghosted/build"), "{rendered}");
        assert!(rendered.contains("is gone"), "{rendered}");
        // And the scope of the claim is on the output, because the scan cannot
        // see a run recorded under another root.
        assert!(rendered.contains(&root.display().to_string()), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// The same run with a live process actually running the dispatch: the row
    /// renders, and it renders as live.
    #[test]
    fn a_host_row_backed_by_a_live_registry_entry_renders_as_a_live_dispatch() {
        let root = scratch("host-live");
        let paths = write_run(
            &root,
            "driven",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
            ],
        );
        register(&paths, &dispatched_here("build"));

        let rendered = host(&Survey::of(&root));
        assert!(rendered.contains("driven"), "{rendered}");
        assert!(rendered.contains("build"), "{rendered}");
        assert!(!rendered.contains("no live dispatches"), "{rendered}");
        assert!(!rendered.contains("stale registry"), "{rendered}");
        assert!(!rendered.contains("UNPROVEN"), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A lock this host cannot check the pid against is neither proof. The row
    /// stays visible — dropping a dispatch that may be running is the other
    /// error — and it says outright that nothing backs it.
    #[test]
    fn a_host_row_this_host_cannot_prove_either_way_says_so_rather_than_reading_live() {
        let root = scratch("host-unproven");
        let paths = write_run(
            &root,
            "elsewhere",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
            ],
        );
        register(
            &paths,
            &ledger::DispatchRecord {
                host: "some-other-host".into(),
                ..dispatched_here("build")
            },
        );

        let rendered = host(&Survey::of(&root));
        assert!(rendered.contains("elsewhere"), "{rendered}");
        assert!(rendered.contains("UNPROVEN"), "{rendered}");
        assert!(rendered.contains("some-other-host"), "{rendered}");
        assert!(!rendered.contains("stale registry"), "{rendered}");

        // An entry from a build that predates the stamp is the same answer for a
        // different reason: nothing says the pid is still the process the
        // dispatch was recorded in, and the registry refuses the whole read
        // rather than hand back a row nobody may act on.
        register(
            &paths,
            &ledger::DispatchRecord {
                started: String::new(),
                ..dispatched_here("build")
            },
        );
        let rendered = host(&Survey::of(&root));
        assert!(rendered.contains("UNPROVEN"), "{rendered}");
        assert!(rendered.contains("no start token"), "{rendered}");

        // And a live pid whose start token disagrees with the one recorded is a
        // *different* process wearing a reused pid: proved stale.
        register(
            &paths,
            &ledger::DispatchRecord {
                started: "the process it was recorded in, which was not this one".into(),
                ..dispatched_here("build")
            },
        );
        let rendered = host(&Survey::of(&root));
        assert!(
            rendered.contains("1 stale registry entry ignored"),
            "{rendered}"
        );
        assert!(rendered.contains("different process"), "{rendered}");

        // And with nothing in the registry at all, the run says a dispatch is in
        // flight and no process claims it — which is neither proof.
        std::fs::remove_dir_all(paths.dispatches()).expect("the registry is taken away");
        std::fs::create_dir_all(paths.dispatches()).expect("an empty registry");
        let rendered = host(&Survey::of(&root));
        assert!(rendered.contains("UNPROVEN"), "{rendered}");
        assert!(rendered.contains("holds no entry for it"), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// One advance a member's chain published, as the producer publishes it.
    fn advanced(role: Option<&str>, turn: Option<u64>, identity: &str, reason: &str) -> Envelope {
        advanced_for("worker", role, turn, identity, reason)
    }

    /// The same, for a named member: a dispatch runs more than one, and each
    /// numbers its own turns.
    fn advanced_for(
        member: &str,
        role: Option<&str>,
        turn: Option<u64>,
        identity: &str,
        reason: &str,
    ) -> Envelope {
        let mut fields = vec![("identity", json!(identity)), ("reason", json!(reason))];
        if let Some(role) = role {
            fields.push(("role", json!(role)));
        }
        if let Some(turn) = turn {
            fields.push(("turn", json!(turn)));
        }
        let mut envelope = relayed(
            EventKind("fallback-advanced".into()),
            Source::Agentgraph,
            Some("build"),
            &fields,
        );
        envelope.stream = "oneagentgraph-1".into();
        envelope.labels.member = Some(member.into());
        envelope
    }

    /// One invocation that ran, built through the producing library's own
    /// payload type so what is folded is what that library publishes.
    fn invocation(role: oneagentgraph::event::Role, turn: u64, identity: &str) -> Envelope {
        invocation_for("worker", role, turn, identity)
    }

    /// The same, for a named member.
    fn invocation_for(
        member: &str,
        role: oneagentgraph::event::Role,
        turn: u64,
        identity: &str,
    ) -> Envelope {
        let session = oneagentgraph::event::OneharnessSession {
            domain: None,
            role,
            turn,
            identity: identity.to_string(),
            session_id: None,
            history_id: "record-1".into(),
            history_dir: "/store".into(),
            history_project: "project".into(),
            history_session: "record-1".into(),
            truncated: false,
        };
        let mut envelope = relayed(
            EventKind("oneharness-session".into()),
            Source::Agentgraph,
            Some("build"),
            &[],
        );
        envelope.stream = "oneagentgraph-1".into();
        envelope.payload = match serde_json::to_value(&session) {
            Ok(serde_json::Value::Object(payload)) => payload,
            other => panic!("a session is not an object: {other:?}"),
        };
        envelope.labels.member = Some(member.into());
        envelope
    }

    /// What a dispatch that died says about where its work is, in each of the
    /// three shapes a settlement of that kind comes in.
    ///
    /// The e2e journeys drive the two ends of this — a dispatch that left a
    /// branch and a commit, and one that left neither — because those are the two
    /// a run can actually reach. The middle one is a branch `onevcs` recorded no
    /// commit for, which is a settlement rather than a scenario: it is what a
    /// dispatch that opened a session and committed nothing leaves, and the
    /// sentence has to stay true of it. The fourth is a record an **older build**
    /// wrote, carrying the word and no classification, which no run this build
    /// drives can produce at all.
    #[test]
    fn a_dispatch_that_died_says_where_its_work_is_in_every_shape_a_settlement_has() {
        let root = scratch("died");
        let died = |node: &str, fields: &[(&str, serde_json::Value)]| {
            let mut all = vec![
                ("status", json!("failed")),
                ("outcome", json!(crate::engine::DISPATCH_DIED)),
            ];
            all.extend(fields.iter().cloned());
            event(crate::journal::PipelineKind::NodeSettled, Some(node), &all)
        };
        let mut plan = plan();
        for id in ["branchless", "uncommitted", "unclassified"] {
            plan.tasks.push(Node {
                id: id.into(),
                task: Some("## What\ndo it".into()),
                ..Node::default()
            });
        }
        write_run(
            &root,
            "died",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan))],
                ),
                died(
                    "build",
                    &[
                        ("cause", json!("rate_limit")),
                        ("branch", json!("b/one")),
                        ("head", json!("abc123")),
                    ],
                ),
                died("branchless", &[("cause", json!("spawn-error"))]),
                died(
                    "uncommitted",
                    &[("cause", json!("auth")), ("branch", json!("b/two"))],
                ),
                died("unclassified", &[("branch", json!("b/three"))]),
            ],
        );

        let survey = Survey::of(&root);
        let rendered = results(&survey.views[0]);
        for said in [
            "(rate_limit) rather than failing its task; b/one may carry finished work, at abc123",
            "(spawn-error) rather than failing its task; it left no branch",
            "(auth) rather than failing its task; b/two may carry finished work",
            // No classification at all: the word still says what happened, and
            // nothing here invents a reason the producer did not give.
            "the dispatch died rather than failing its task; b/three may carry finished work",
        ] {
            assert!(rendered.contains(said), "{said:?} is not in:{rendered}");
        }
        // And the same sentences reach the view a supervisor decides from.
        let standing = status(&survey);
        assert!(
            standing.contains("the dispatch died (rate_limit) rather than failing its task"),
            "{standing}"
        );
    }

    /// Where the run recorded no base for a died dispatch's work, its landing and
    /// its retirement are named against the base its plan states, or else against
    /// "its base" — never against a base nobody named.
    ///
    /// The journeys reach the base `onevcs` names on the session's stream; these
    /// are the records that carry none: a change-request landing names no base,
    /// and a node whose session record was lost still names the one it asked for.
    /// The provider death keeps its own opening in both forms.
    #[test]
    fn a_died_dispatch_names_its_landing_and_its_retirement_against_the_base_it_has() {
        let root = scratch("died-bases");
        let landed = "e".repeat(40);
        let died = |node: &str, outcome: &str, branch: &str| {
            event(
                crate::journal::PipelineKind::NodeSettled,
                Some(node),
                &[
                    ("status", json!("failed")),
                    ("outcome", json!(outcome)),
                    ("cause", json!("quota")),
                    ("branch", json!(branch)),
                ],
            )
        };
        let mut plan = plan();
        for (id, base) in [
            ("landed", None),
            ("planned", Some("develop")),
            ("provider", None),
        ] {
            plan.tasks.push(Node {
                id: id.into(),
                task: Some("## What\ndo it".into()),
                base_branch: base.map(str::to_owned),
                ..Node::default()
            });
        }
        let retired = |branch: &str| {
            json!({
                "identity": "github.com/owner/service",
                "branch": branch,
                "class": "retirable",
                "proof": {"kind": "content-identical", "base_commit": "f".repeat(40)},
                "trigger": "pass",
            })
        };
        write_run(
            &root,
            "died",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan))],
                ),
                relayed(
                    EventKind("merge-completed".into()),
                    Source::Vcs,
                    Some("landed"),
                    &[("sha", json!(landed))],
                ),
                died("landed", crate::engine::DISPATCH_DIED, "b/landed"),
                died("planned", crate::engine::DISPATCH_DIED, "b/planned"),
                died("provider", crate::engine::PROVIDER_FAILED, "b/provider"),
                event(
                    crate::journal::PipelineKind::BranchesRetired,
                    None,
                    &[
                        (
                            "retired",
                            json!([retired("b/planned"), retired("b/provider")]),
                        ),
                        ("failed", json!([])),
                    ],
                ),
            ],
        );

        let survey = Survey::of(&root);
        let rendered = results(&survey.views[0]);
        for said in [
            format!("the dispatch died (quota) after its work landed on its base at {landed}"),
            "the dispatch died (quota) rather than failing its task; b/planned was retired as \
             holding no work beyond develop"
                .to_owned(),
            "the provider killed the dispatch (quota), so nothing here is the work's fault; \
             b/provider was retired as holding no work beyond its base"
                .to_owned(),
        ] {
            assert!(rendered.contains(&said), "{said:?} is not in:{rendered}");
        }
        assert!(
            !rendered.contains("may carry finished work"),
            "a landed or retired branch was offered as recoverable:{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A node that failed says which chain **ran out** and which merely fell
    /// through and was served — and never the second under the first's word.
    ///
    /// Both sides, because they are the point: a two-party member runs one chain
    /// per side and they prefer different identities, so a fix aimed at the wrong
    /// one changes nothing and the run fails the same way again. And a fix aimed
    /// at a chain that recovered changes nothing at all.
    #[test]
    fn a_failed_node_tells_a_recovered_chain_from_one_that_ran_out() {
        // The reason is a stranger's word on the line, but the stranger is
        // oneharness: a producer writes that library's `FallThroughReason`
        // spelling, so the record here carries one it could have written.
        let rate_limited = oneharness_core::domain::fallback::FallThroughReason::RateLimit.as_str();
        let root = scratch("refusal");
        write_run(
            &root,
            "refused",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
                advanced(Some("agent"), Some(1), "claude-code", "quota"),
                // The agent side's turn went on to run under the next candidate,
                // so its chain recovered and nothing about it failed this node.
                invocation(
                    oneagentgraph::event::Role::Agent,
                    1,
                    "claude-code:alternate",
                ),
                advanced(Some("judge"), Some(1), "codex", rate_limited),
                // The same side refusing the same way again is one fact
                // recorded twice, not two facts.
                advanced(Some("judge"), Some(1), "codex", rate_limited),
                event(
                    crate::journal::PipelineKind::NodeSettled,
                    Some("build"),
                    &[
                        ("status", json!("failed")),
                        ("outcome", json!("task-failed")),
                    ],
                ),
            ],
        );

        let survey = Survey::of(&root);
        let rendered = results(&survey.views[0]);
        assert!(
            rendered.contains(
                "fallback: the agent side fell through 'claude-code' (quota) → served by \
                 'claude-code:alternate'"
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains(&format!(
                "provider: the judge side: identity 'codex' refused ({rate_limited}), recorded 2 \
                 times"
            )),
            "{rendered}"
        );
        assert!(
            !rendered.contains("provider: the agent side"),
            "a recovered chain was reported as a refusal:\n{rendered}"
        );

        // The same attribution on the view a planner reads first.
        let rendered = status(&survey);
        assert!(
            rendered.contains("build: failed — the judge side: identity 'codex' refused"),
            "{rendered}"
        );
        assert!(
            rendered.contains("build: fallback — the agent side fell through 'claude-code'"),
            "{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A record that names no side is rendered without one, and a chain that
    /// named no identity is not rendered at all: an attribution nobody can act
    /// on is what this whole line exists to replace.
    #[test]
    fn an_unattributed_refusal_is_never_given_a_side_it_did_not_carry() {
        let advance = |reason: &str| oneagentgraph::event::FallbackAdvanced {
            domain: None,
            identity: "codex".into(),
            reason: reason.into(),
            role: None,
            turn: None,
            truncated: false,
        };
        let single = Refusal {
            advanced: advance("auth"),
            member: MemberLabel::Named("worker".into()),
            records: std::num::NonZeroU64::MIN,
        };
        // A record carrying neither side nor turn has nothing to pair with, so
        // it is neither a recovery nor a refusal — and saying "refused" over it
        // would be naming a subscription that was never the problem.
        assert_eq!(
            chain_phrase(&ChainRecord {
                refusal: &single,
                became: Fallthrough::Unrecorded,
                records: std::num::NonZeroU64::MIN,
            }),
            "member 'worker' fell through 'codex' (auth); nothing this run recorded names what \
             served that turn"
        );
        let bare = Refusal {
            advanced: advance(""),
            member: MemberLabel::Unstamped,
            records: std::num::NonZeroU64::MIN,
        };
        let phrase = chain_phrase(&ChainRecord {
            refusal: &bare,
            became: Fallthrough::Refused,
            records: std::num::NonZeroU64::MIN,
        });
        assert!(
            phrase.contains("a side the record does not name"),
            "{phrase}"
        );
        assert!(
            phrase.contains("for a reason the record does not carry"),
            "{phrase}"
        );
        // An advance carrying no identity names nothing to act on. It is not an
        // advance the producing library's own type accepts, so nothing here
        // assembles an attribution out of what is left of it.
        let mut nameless = relayed(
            EventKind("fallback-advanced".into()),
            Source::Agentgraph,
            Some("build"),
            &[("reason", json!("quota"))],
        );
        nameless.stream = "oneagentgraph-1".into();
        assert!(crate::projection::fold(&[nameless]).refusals.is_empty());
    }

    /// One chain, two turns, two endings: the recovered turn and the one that
    /// ran out are two facts, and each is rendered as itself.
    ///
    /// The fold keeps them apart by turn for exactly this — a record that had
    /// collapsed them could only ever be rendered as one of the two, and which
    /// one it picked would decide where a reader went.
    #[test]
    fn one_chain_that_recovers_and_then_runs_out_says_both() {
        let state = crate::projection::fold(&[
            advanced(Some("agent"), Some(1), "claude-code", "quota"),
            invocation(
                oneagentgraph::event::Role::Agent,
                1,
                "claude-code:alternate",
            ),
            // A second turn that ended the same way. Two records of one fact, so
            // they are counted rather than repeated — the collapsing the fold
            // cannot do, because it does not yet know how either ended.
            advanced(Some("agent"), Some(2), "claude-code", "quota"),
            invocation(
                oneagentgraph::event::Role::Agent,
                2,
                "claude-code:alternate",
            ),
            // And a third that ran out of candidates, which is a different fact
            // about the same chain and says so on its own line.
            advanced(Some("agent"), Some(3), "claude-code", "quota"),
        ]);
        let records = chain_records(&state, "build");
        let phrases = records.iter().map(chain_phrase).collect::<Vec<_>>();
        assert_eq!(
            phrases,
            vec![
                "the agent side fell through 'claude-code' (quota) → served by \
                 'claude-code:alternate', recorded 2 times"
                    .to_string(),
                "the agent side: identity 'claude-code' refused (quota)".to_string(),
            ]
        );

        // An invocation of the *other* side, or of another member, never answers
        // for this one: each numbers its own turns, so pairing across either
        // would name an identity that served somebody else's chain. A dispatch
        // runs more than one member, and the double every journey here drives
        // labels every envelope with the one it runs — so the second member is
        // stated at this level, where a record can carry the label the producer
        // stamps on a member of its own.
        for crossing in [
            invocation(oneagentgraph::event::Role::Agent, 1, "claude-code"),
            invocation_for("reviewer", oneagentgraph::event::Role::Judge, 1, "codex-2"),
        ] {
            let crossed = crate::projection::fold(&[
                advanced(Some("judge"), Some(1), "codex", "quota"),
                crossing,
            ]);
            assert_eq!(
                chain_records(&crossed, "build")
                    .iter()
                    .map(chain_phrase)
                    .collect::<Vec<_>>(),
                vec!["the judge side: identity 'codex' refused (quota)".to_string()]
            );
        }

        // And the member's *own* invocation still answers for it, so the
        // isolation above is a boundary rather than a chain nothing can pair.
        let paired = crate::projection::fold(&[
            advanced_for("reviewer", Some("judge"), Some(1), "codex", "quota"),
            invocation_for("reviewer", oneagentgraph::event::Role::Judge, 1, "codex-2"),
        ]);
        assert_eq!(
            chain_records(&paired, "build")
                .iter()
                .map(chain_phrase)
                .collect::<Vec<_>>(),
            vec!["the judge side fell through 'codex' (quota) → served by 'codex-2'".to_string()]
        );
    }

    /// A judge verdict that failed a node is rendered from the settlement's own
    /// inline copy, so the reason reaches a reader without a file being opened.
    #[test]
    fn a_verdict_that_failed_a_node_names_its_criterion_and_its_reason() {
        let root = scratch("verdict");
        let settled = |verdicts: serde_json::Value| {
            let mut envelope = relayed(
                EventKind("member-settled".into()),
                Source::Agentgraph,
                Some("build"),
                &[("completed", json!(false)), ("verdict", verdicts)],
            );
            envelope.stream = "oneagentgraph-1".into();
            envelope
        };
        write_run(
            &root,
            "verdict",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
                settled(json!([
                    // Passed, so it failed nothing and is not the reason.
                    {"criterion": "the branch is pushed", "kind": "boolean",
                     "verdict": {"value": true, "reason": "it is"}},
                    {"criterion": "the change builds", "kind": "boolean",
                     "verdict": {"value": false, "reason": "cargo build fails in src/views.rs"}},
                    // Numeric, which onejudge reports and fails nothing over.
                    {"criterion": "how readable it is", "kind": "numeric",
                     "verdict": {"value": 2.0, "reason": "dense"}},
                    // A record that names neither half. It still says the node
                    // failed on its judge, which is the fact a provider line
                    // above it would otherwise be read as — and an empty string
                    // is a criterion nobody wrote, not one worth a bare pair of
                    // quotes on a line.
                    {"criterion": "", "kind": "boolean", "verdict": {"value": false}},
                    // Not one of the producing library's verdicts at all: it
                    // names no kind. Dropped whole rather than mined for the
                    // fields it does carry — a sentence lifted out of a record
                    // this build cannot read would be attributed to a criterion
                    // nobody scored.
                    {"criterion": "the tests pass",
                     "verdict": {"value": false, "reason": "the suite is red"}},
                ])),
                event(
                    crate::journal::PipelineKind::NodeSettled,
                    Some("build"),
                    &[
                        ("status", json!("failed")),
                        ("outcome", json!("task-failed")),
                    ],
                ),
            ],
        );

        let rendered = results(&Survey::of(&root).views[0]);
        assert!(
            rendered.contains(
                "verdict: 'the change builds' failed — cargo build fails in src/views.rs"
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains(
                "verdict: a criterion the record does not name failed — the record carries no \
                 reason"
            ),
            "{rendered}"
        );
        for absent in [
            "the branch is pushed",
            "how readable it is",
            "the suite is red",
        ] {
            assert!(
                !rendered.contains(absent),
                "a verdict that failed nothing, or that this build cannot read, was named as \
                 the failure:\n{rendered}"
            );
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// A run nothing drives that ended over a failed node reads `ENDED failed`,
    /// with its unfinished nodes in plan order, and is given no advice — whether
    /// a judge failed the node or its own task did.
    ///
    /// The run-end hook judge's verdict is the reading: the failure hook's `nodes`
    /// reason is this ending. The journeys an operator takes are in
    /// `tests/e2e/run_ending.rs`; what is held here is the reading over a fold.
    #[test]
    fn a_run_that_ended_over_a_failed_node_reads_its_ending_and_is_given_no_advice() {
        let root = scratch("ended-advice");
        let failing = |node: &str, verdicts: Option<serde_json::Value>| {
            let mut events = vec![event(
                crate::journal::PipelineKind::NodeDispatched,
                Some(node),
                &[],
            )];
            if let Some(verdicts) = verdicts {
                let mut settled = relayed(
                    EventKind("member-settled".into()),
                    Source::Agentgraph,
                    Some(node),
                    &[("completed", json!(false)), ("verdict", verdicts)],
                );
                settled.stream = "oneagentgraph-1".into();
                events.push(settled);
            }
            events.push(event(
                crate::journal::PipelineKind::NodeSettled,
                Some(node),
                &[
                    ("status", json!("failed")),
                    ("outcome", json!(crate::engine::TASK_FAILED)),
                ],
            ));
            events
        };
        let rejection = json!([
            {"criterion": "the change builds", "kind": "boolean",
             "verdict": {"value": false, "reason": "cargo build fails"}},
        ]);
        let held_up = Plan {
            tasks: vec![
                Node {
                    id: "build".into(),
                    ..Node::default()
                },
                Node {
                    id: "later".into(),
                    deps: vec!["build".into()],
                    ..Node::default()
                },
            ],
            ..plan()
        };
        for (run, verdicts) in [("judged", Some(rejection)), ("brokeoff", None)] {
            let mut events = vec![event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(held_up))],
            )];
            events.extend(failing("build", verdicts));
            write_run(&root, run, dead_pid(), &events);
        }

        let listing = runs(&root, false, "session-a");
        for run in ["judged", "brokeoff"] {
            let view = RunView::open(&RunPaths::under(&root, run)).expect("the run reads back");
            let rendered = status(&Survey {
                root: root.clone(),
                views: vec![RunView::open(&view.paths).expect("the run reads back")],
                skipped: Vec::new(),
            });
            assert!(
                rendered.starts_with(&format!("{run}  ENDED failed")),
                "a run that ended over a failed node does not read as ended:\n{rendered}"
            );
            // The ending is the whole reading: no driver is prescribed for it, and
            // no judgement either, whether a judge failed the node or its own task
            // did.
            for rendered in [&listing, &rendered] {
                for advice in ["adopt", "a judge rejected", "superseding the node"] {
                    assert!(
                        !rendered.contains(advice),
                        "an ended run was given advice naming `{advice}`:\n{rendered}"
                    );
                }
            }
            let reading = reading(&view);
            assert_eq!(reading.word, "ENDED failed");
            assert!(!reading.driven);
            assert_eq!(reading.paused, None);
            let ending = reading.ending.expect("the run ended");
            assert_eq!(ending.kind, EndingKind::Failed);
            assert_eq!(
                ending
                    .nodes
                    .iter()
                    .map(|node| (node.id.as_str(), node.status, node.outcome.as_deref()))
                    .collect::<Vec<_>>(),
                [
                    ("build", "failed", Some(crate::engine::TASK_FAILED)),
                    ("later", "skipped", None)
                ]
            );
        }
        assert_eq!(
            listing.matches("ENDED failed").count(),
            2,
            "the listing does not read both ended runs as ended:\n{listing}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// Every value relayed from a sibling's record reaches a rendered line
    /// through the same strip: an identity that served a turn is a stranger's
    /// string exactly as the one that refused is.
    #[test]
    fn a_relayed_value_never_carries_a_control_character_onto_a_line() {
        let refusal = Refusal {
            advanced: oneagentgraph::event::FallbackAdvanced {
                domain: None,
                identity: "codex".into(),
                reason: "quota".into(),
                role: Some(oneagentgraph::event::Role::Agent),
                turn: Some(1),
                truncated: false,
            },
            member: MemberLabel::Named("worker".into()),
            records: std::num::NonZeroU64::MIN,
        };
        let phrase = chain_phrase(&ChainRecord {
            refusal: &refusal,
            became: Fallthrough::PassedTo("codex\r\nprovider: forged".into()),
            records: std::num::NonZeroU64::MIN,
        });
        assert!(!phrase.contains('\n') && !phrase.contains('\r'), "{phrase}");
        let phrase = verdict_phrase(&crate::report::FailedVerdict {
            criterion: Some("it builds".into()),
            reason: Some("no\nit does not".into()),
        });
        assert!(!phrase.contains('\n'), "{phrase}");
    }

    #[test]
    fn every_view_renders_from_the_merged_stream() {
        let root = scratch("render");
        let mut agent = relayed(
            EventKind("turn-finished".into()),
            Source::Agentgraph,
            Some("build"),
            &[("message", json!("ran the gate"))],
        );
        agent.stream = "oneagentgraph-1".into();
        let mut vcs = relayed(
            EventKind("session-opened".into()),
            Source::Vcs,
            Some("build"),
            &[("branch", json!("feature"))],
        );
        vcs.stream = "onevcs-tok".into();

        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(crate::journal::PipelineKind::NodeReady, Some("build"), &[]),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
                agent,
                vcs,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");

        let stream = monitor(&view, &EventFilter::default());
        assert!(stream.starts_with("Concise graph events;"), "{stream}");
        assert!(stream.contains("agent:oneagentgraph-1"), "{stream}");
        assert!(stream.contains("vcs:onevcs-tok"), "{stream}");
        assert!(stream.contains("graph:build"), "{stream}");
        // The run's own state has no node, so it has no typed id: it reaches the
        // reader as a trailer, naming the run it belongs to.
        assert!(stream.contains("-- demo  0/1 done"), "{stream}");
        assert!(
            !stream.contains("round"),
            "a round reached a view: {stream}"
        );

        // The dispatch's own registry entry is what makes it a live one to the
        // host view.
        let paths = RunPaths::under(&root, "demo");
        register(&paths, &dispatched_here("build"));
        let survey = Survey::of(&root);
        assert!(status(&survey).contains("build: running"));
        assert!(host(&survey).contains("build"));
        assert!(goals(&survey).contains("close the coverage gap"));
        assert!(results(&survey.views[0]).contains("build"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_node_the_ledger_calls_running_that_nothing_drives_is_undriven() {
        let root = scratch("undriven");
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
            ],
        );
        let rendered = status(&Survey::of(&root));
        assert!(rendered.contains("UNDRIVEN"), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// What the line says while a node is in flight, which is the whole of what
    /// an operator has to decide between cancel, retry, and wait on.
    #[test]
    fn a_live_dispatch_reports_what_it_is_doing_now_with_a_count_and_an_age() {
        let root = scratch("activity");
        let mut turn = relayed(
            EventKind("turn-activity".into()),
            Source::Agentgraph,
            Some("build"),
            &[
                ("kind", json!("tool_call")),
                ("name", json!("Bash")),
                ("detail", json!("cargo llvm-cov --workspace")),
            ],
        );
        turn.stream = "oneagentgraph-1".into();
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                event(
                    crate::journal::PipelineKind::NodeDispatched,
                    Some("build"),
                    &[],
                ),
                turn,
            ],
        );
        let rendered = status(&Survey::of(&root));
        assert!(
            rendered.contains("now Bash cargo llvm-cov --workspace"),
            "{rendered}"
        );
        assert!(rendered.contains("1 event(s)"), "{rendered}");
        assert!(rendered.contains("ago"), "{rendered}");
        assert!(
            !rendered.contains(DriverLiveness::Undriven.as_str()),
            "a dispatch that is recording was reported as driving nothing: {rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// One node's progress record, built through the transitions the fold builds
    /// it through rather than assembled: `events` arrivals, the last of them at
    /// `last_at`.
    ///
    /// Started from nothing and advanced one arrival at a time, exactly as
    /// `fold_activity` advances it — so no arrivals is no record, which is the
    /// answer the fold gives too.
    fn recorded(events: u64, last_at: u64) -> Option<crate::projection::Progress> {
        (0..events).fold(None, |progress, _| match progress {
            None => crate::projection::Progress::first(Some(last_at)),
            Some(progress) => Some(progress.and(Some(last_at))),
        })
    }

    /// A sealed dispatch says its domain and its shape's counts, and never a word of
    /// what it did, whatever its fold last held.
    #[test]
    fn a_sealed_dispatch_reports_its_domain_and_counts_and_nothing_it_said() {
        let rendered = working(&crate::projection::NodeActivity {
            domain: Some("vault".into()),
            sealed: Some(crate::projection::SealedActivity {
                turns: 2,
                tool_calls: 3,
                messages: 4,
                chars: 50,
                last_at: Some(sys::now_millis()),
            }),
            doing: Some(crate::projection::Doing::Said("SECRET".into())),
            progress: recorded(9, sys::now_millis()),
            last_heartbeat_at: None,
        });
        assert_eq!(
            rendered,
            "sealed in vault: 2 turn(s), 3 tool call(s), 4 message(s), 50 char(s), 0s ago"
        );
    }

    /// A dispatch that has recorded something without naming a tool claims the
    /// count and the age and nothing more.
    #[test]
    fn a_dispatch_that_has_named_no_tool_reports_its_count_rather_than_a_guess() {
        let rendered = working(&crate::projection::NodeActivity {
            domain: None,
            sealed: None,
            doing: None,
            progress: recorded(3, sys::now_millis()),
            last_heartbeat_at: None,
        });
        assert_eq!(rendered, "3 event(s), 0s ago");
        assert!(!rendered.contains("now"), "{rendered}");
    }

    /// A dispatch heartbeating over work it did long ago reports both, and the
    /// age it reports is the work's.
    #[test]
    fn a_heartbeat_is_reported_beside_the_age_of_the_work_rather_than_as_work() {
        let now = sys::now_millis();
        let rendered = working(&crate::projection::NodeActivity {
            domain: None,
            sealed: None,
            doing: Some(crate::projection::Doing::Said("Bash red-green.sh".into())),
            progress: recorded(4, now - 600_000),
            last_heartbeat_at: Some(now),
        });
        assert!(
            rendered.contains("4 event(s), 10m00s ago"),
            "the age of the work was taken from the heartbeat: {rendered}"
        );
        assert!(
            rendered.contains("alive 0s ago"),
            "a dispatch that is alive and doing nothing is not reported as alive: {rendered}"
        );
    }

    /// A dispatch that has only ever heartbeated has produced nothing, and says
    /// so — rather than claiming an age for work it has not done, and rather
    /// than reading as a node nothing is driving.
    #[test]
    fn a_dispatch_that_has_only_heartbeated_reports_no_work_and_still_reads_as_alive() {
        let rendered = working(&crate::projection::NodeActivity {
            domain: None,
            sealed: None,
            doing: None,
            progress: None,
            last_heartbeat_at: Some(sys::now_millis()),
        });
        assert_eq!(rendered, "nothing recorded yet; alive 0s ago");
    }

    /// Both halves of a transcript: the tools the store carries as the turn
    /// runs, and the words out of the report the member settled with.
    #[test]
    fn a_transcript_renders_the_turns_tools_and_the_report_it_settled_with() {
        let root = scratch("transcript");
        let paths = RunPaths::under(&root, "demo");
        // This run's own copy, at the name ingest gives it: the reader derives
        // that name from the settlement rather than following the path on it.
        let stored = paths.report_for("s", 0);
        std::fs::create_dir_all(paths.reports_dir()).expect("the run's report storage");
        std::fs::write(
            &stored,
            json!({
                "schema_version": 7,
                "transcript": {"messages": [
                    {"role": "assistant", "content": "Ran the gate.\nIt passed.", "events": [
                        {"kind": "tool_call", "name": "bash", "input": {"command": "just check"}},
                    ]},
                ]},
            })
            .to_string(),
        )
        .expect("a stored report");

        let mut started = relayed(
            EventKind("turn-started".into()),
            Source::Agentgraph,
            Some("build"),
            &[("turn", json!(1))],
        );
        started.stream = "oneagentgraph-1".into();
        let mut activity = relayed(
            EventKind("turn-activity".into()),
            Source::Agentgraph,
            Some("build"),
            &[
                ("kind", json!("tool_call")),
                ("name", json!("bash")),
                ("detail", json!("just check")),
            ],
        );
        activity.stream = "oneagentgraph-1".into();
        let settled = relayed(
            EventKind(crate::report::MEMBER_SETTLED.into()),
            Source::Agentgraph,
            Some("build"),
            &[(crate::report::REPORT_PATH, json!("/elsewhere/report.json"))],
        );

        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                started,
                activity,
                settled,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = transcript(&view, None);
        assert!(rendered.contains("demo  build"), "{rendered}");
        assert!(rendered.contains("turn 1"), "{rendered}");
        assert!(
            rendered.contains("tool_call bash  just check"),
            "{rendered}"
        );
        assert!(rendered.contains("assistant"), "{rendered}");
        assert!(rendered.contains("Ran the gate."), "{rendered}");
        assert!(rendered.contains("It passed."), "{rendered}");

        // Scoped to a node that dispatched nothing, there is nothing to render.
        assert!(transcript(&view, Some("elsewhere")).contains("no dispatch"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Two records off a run this crate drove on 2026-08-22, verbatim: a
    /// `tool_call` and the `tool_result` that answered it.
    ///
    /// Recorded rather than composed here, because the payload under test is a
    /// producer's shape and not this crate's. A fixture written beside the
    /// renderer proves the renderer agrees with the fixture — which is exactly
    /// what the defect below had, since a `tool_result` carries its text under
    /// `output` and carries no `detail` at all.
    const RECORDED_ACTIVITY: &str = include_str!("../tests/recorded/turn-activity.jsonl");
    /// The `member-settled` a real dispatch relayed, and the report this run
    /// kept its own copy of. Same run, same seq: the reader derives the copy's
    /// name from the settlement.
    const RECORDED_SETTLEMENT: &str = include_str!("../tests/recorded/member-settled.json");
    const RECORDED_REPORT: &str = include_str!("../tests/recorded/settled-report.json");

    /// The evidence a run recorded, read back off the verb an operator is sent
    /// to when a settlement's evidence looks missing.
    ///
    /// The third column used to be `detail` for every activity, and a
    /// `tool_result`'s `detail` is the empty string — so every observation a
    /// dispatch made rendered blank while its own journal carried the whole
    /// text. A node was failed for want of a measurement its journal held.
    #[test]
    fn a_recorded_tool_results_own_output_is_what_the_transcript_renders() {
        let root = scratch("transcript-recorded-journal");
        let mut events = vec![event(
            crate::journal::PipelineKind::RunStarted,
            None,
            &[("plan", json!(plan()))],
        )];
        events.extend(RECORDED_ACTIVITY.lines().map(|line| {
            serde_json::from_str::<Envelope>(line).expect("a recorded envelope reads back")
        }));
        write_run(&root, "demo", sys::pid(), &events);
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = transcript(&view, None);

        assert!(
            rendered.contains("tool_call Bash  gh issue view 28"),
            "{rendered}"
        );
        assert!(
            rendered.contains("**Accepted fix.** Four parts:"),
            "the recorded output is not on the line that answered for it:\n{rendered}"
        );
        // Not a prefix of it: the end of what the producer recorded is there
        // too, so a reader is not looking at a silently shortened output.
        assert!(
            rendered.contains("the gate then passed without it."),
            "the recorded output was cut before its end:\n{rendered}"
        );
        // And the producer had already cut it short, which the line says rather
        // than leaving a reader to conclude the tool returned nothing further.
        assert!(
            rendered.contains("… [already cut short by the producer]"),
            "an output the producer marked truncated is rendered as a whole \
             one:\n{rendered}"
        );
        assert!(
            !rendered.lines().any(|line| line.trim() == "tool_result"),
            "an observation still renders as an empty column:\n{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// The same evidence out of the other source this verb reads: the report a
    /// settled member left behind, which is what a reader gets once the dispatch
    /// is over.
    ///
    /// A retained report's outputs are the harness's raw bytes and nothing
    /// bounds them, so this is also where the view's own ceiling is proven: the
    /// one output past it is cut, and the line counts out loud how much of it a
    /// reader is looking at.
    #[test]
    fn a_recorded_reports_tool_output_is_rendered_and_bounded() {
        let root = scratch("transcript-recorded-report");
        let settled: Envelope =
            serde_json::from_str(RECORDED_SETTLEMENT.trim()).expect("a recorded settlement");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        std::fs::create_dir_all(paths.reports_dir()).expect("the run's report storage");
        std::fs::write(
            paths.report_for(&settled.stream, settled.seq),
            RECORDED_REPORT,
        )
        .expect("this run's own copy of the report");
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                settled,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = transcript(&view, None);

        assert!(
            rendered.contains("tool_result   ///"),
            "the report's first observation renders as an empty column:\n{rendered}"
        );
        assert!(
            rendered.contains("// the second, because every family below it is the"),
            "the report's longest observation is not rendered at all:\n{rendered}"
        );
        assert!(
            rendered.contains("… [4096 of 4350 characters]"),
            "an unbounded output was printed whole, or cut without saying \
             so:\n{rendered}"
        );
        assert!(
            !rendered.contains("Verdict::Reclaim(lease) => reclaim(&mut report"),
            "the ceiling printed the tail of an output past it:\n{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A `tool_result` a producer recorded with **no output at all**, which is a
    /// shape the store really carries — two of the 525 results one run relayed.
    ///
    /// It renders with an empty third column, and that is the honest answer: the
    /// payload holds no text under any key, so there is nothing to show. Pinned
    /// because the blank line it produces looks exactly like the defect this
    /// renderer was fixed for, and the two have opposite fixes — one is the
    /// reader looking under the wrong key, this one is a producer that recorded
    /// nothing. A reader meeting it should not go looking for text that was
    /// never there, and nobody should invent any.
    const RECORDED_WITHOUT_OUTPUT: &str =
        include_str!("../tests/recorded/turn-activity-no-output.json");

    #[test]
    fn a_recorded_result_carrying_no_output_renders_empty_because_it_is_empty() {
        let root = scratch("transcript-recorded-outputless");
        let recorded: Envelope =
            serde_json::from_str(RECORDED_WITHOUT_OUTPUT.trim()).expect("a recorded envelope");
        // The premise, checked against the record rather than assumed: nothing in
        // this payload carries text, under the key the renderer reads or any
        // other.
        assert_eq!(recorded.payload.get("output"), None, "{recorded:?}");
        assert_eq!(
            recorded
                .payload
                .get("detail")
                .and_then(serde_json::Value::as_str),
            Some(""),
            "{recorded:?}"
        );

        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                recorded,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = transcript(&view, None);
        assert!(
            rendered.lines().any(|line| line.trim() == "tool_result"),
            "{rendered}"
        );
        assert!(!rendered.contains('…'), "{rendered}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A stranger's output cannot rewrite the line it is printed on, and the
    /// note about what was left out cannot be forged into looking like the
    /// view's own.
    #[test]
    fn a_control_character_in_an_output_is_stripped_like_every_other_value() {
        let rendered = activity_text(
            &ActivityText::Returned {
                output: "first\r\nsecond\u{1b}[2K".to_string(),
                truncated: Truncation::Whole,
            },
            MAX_TOOL_OUTPUT_CHARS,
        );
        assert_eq!(rendered, "first  second [2K");
    }

    /// What a producer says about having cut an output short, in each of the
    /// three things it can say — including the one that is neither answer.
    ///
    /// A flag this build cannot read used to be read as `false`, which is a
    /// claim that the output is whole made on behalf of a producer that claimed
    /// nothing of the sort. It is the same claim this view was corrected for
    /// making, so it is said rather than assumed.
    #[test]
    fn a_truncation_flag_this_build_cannot_read_is_said_rather_than_assumed() {
        let text = |flag: Option<serde_json::Value>| {
            activity_text(
                &ActivityText::Returned {
                    output: "what it returned".to_string(),
                    truncated: Truncation::of(flag.as_ref()),
                },
                MAX_TOOL_OUTPUT_CHARS,
            )
        };
        assert_eq!(text(None), "what it returned");
        assert_eq!(text(Some(json!(false))), "what it returned");
        assert_eq!(text(Some(json!(null))), "what it returned");
        assert_eq!(
            text(Some(json!(true))),
            "what it returned … [already cut short by the producer]"
        );
        for unreadable in [json!("true"), json!(1), json!({"cut": true})] {
            assert_eq!(
                text(Some(unreadable.clone())),
                "what it returned … [the producer's truncation flag is unreadable]",
                "{unreadable}"
            );
        }
    }

    /// A settlement whose report this run kept no copy of is said to be
    /// unretained, and the path it named is printed and not opened. An absent
    /// transcript and an unread one are different facts.
    #[test]
    fn a_report_this_run_did_not_keep_is_named_as_unretained_and_never_opened() {
        let root = scratch("transcript-unread");
        let settled = relayed(
            EventKind(crate::report::MEMBER_SETTLED.into()),
            Source::Agentgraph,
            Some("build"),
            &[(
                crate::report::REPORT_PATH,
                json!("/nowhere/onepipeline/report.json"),
            )],
        );
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                settled,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = transcript(&view, None);
        assert!(rendered.contains("not retained by this run"), "{rendered}");
        assert!(
            rendered.contains("/nowhere/onepipeline/report.json"),
            "the path that was not read is not named: {rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A report that carries no transcript says so, rather than reading as a
    /// dispatch that did nothing.
    #[test]
    fn a_report_without_a_transcript_says_so() {
        let root = scratch("transcript-none");
        let paths = RunPaths::under(&root, "demo");
        std::fs::create_dir_all(paths.reports_dir()).expect("the run's report storage");
        std::fs::write(
            paths.report_for("s", 0),
            json!({"usage": {"input_tokens": 1}}).to_string(),
        )
        .expect("a stored report");
        let settled = relayed(
            EventKind(crate::report::MEMBER_SETTLED.into()),
            Source::Agentgraph,
            Some("build"),
            &[(crate::report::REPORT_PATH, json!("/elsewhere/report.json"))],
        );
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(plan()))],
                ),
                settled,
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        assert!(transcript(&view, None).contains("carries no transcript"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_run_that_dispatched_nothing_has_no_transcript_to_render() {
        let root = scratch("transcript-empty");
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        assert_eq!(
            transcript(&view, None),
            "no dispatch has recorded a transcript\n"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_waiting_human_reports_its_action_and_what_it_unblocks() {
        let root = scratch("waiting");
        let mut waiting_plan = plan();
        waiting_plan.tasks = vec![
            Node {
                id: "approve".into(),
                kind: crate::plan::NodeKind::Human,
                task: Some("approve the release".into()),
                ..Node::default()
            },
            Node {
                id: "ship".into(),
                persona: Some("engineer".into()),
                task: Some("## What\nship".into()),
                deps: vec!["approve".into()],
                ..Node::default()
            },
        ];
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[
                event(
                    crate::journal::PipelineKind::RunStarted,
                    None,
                    &[("plan", json!(waiting_plan))],
                ),
                event(
                    crate::journal::PipelineKind::NodeSettled,
                    Some("approve"),
                    &[("status", json!("waiting"))],
                ),
            ],
        );
        let view = RunView::open(&RunPaths::under(&root, "demo")).expect("the run reads");
        let rendered = results(&view);
        assert!(rendered.contains("approve the release"), "{rendered}");
        assert!(rendered.contains("unblocks: ship"), "{rendered}");
        assert!(
            rendered.contains("ship") && rendered.contains("blocked"),
            "{rendered}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A manager about to replace an amendment can read the one they are
    /// replacing, from either view.
    ///
    /// `amend` replaces rather than appends, so a ruling that is not readable
    /// *before* the replacement lands is a ruling nobody can weigh against the
    /// one taking its place. Both views, because deciding to replace one is made
    /// from either.
    #[test]
    fn both_views_render_the_amendment_a_node_is_currently_judged_against() {
        let root = scratch("amendment");
        let mut amended = plan();
        amended.tasks[0].amendment =
            Some("The four comment lines are out of scope: leave them.".into());
        write_run(
            &root,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(amended))],
            )],
        );
        let paths = RunPaths::under(&root, "demo");
        let view = RunView::open(&paths).expect("the run reads");
        let survey = Survey::of(&root);
        for (which, rendered) in [("status", status(&survey)), ("results", results(&view))] {
            assert!(
                rendered.contains("The four comment lines are out of scope: leave them."),
                "`{which}` does not say what `build` is judged against:\n{rendered}"
            );
            assert!(
                rendered.contains("amend"),
                "`{which}` renders the text without naming it an amendment:\n{rendered}"
            );
        }

        // A node carrying none says nothing, so the absence reads as the absence
        // rather than as a blank line somebody has to interpret.
        let plain = scratch("amendment-none");
        write_run(
            &plain,
            "demo",
            sys::pid(),
            &[event(
                crate::journal::PipelineKind::RunStarted,
                None,
                &[("plan", json!(plan()))],
            )],
        );
        let view = RunView::open(&RunPaths::under(&plain, "demo")).expect("the run reads");
        assert!(!results(&view).contains("amendment:"), "{}", results(&view));
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&plain).ok();
    }

    #[test]
    fn a_summary_line_is_capped_and_control_stripped() {
        let long = "x".repeat(500);
        let stripped = summarize(&relayed(
            EventKind("kind".into()),
            Source::Agentgraph,
            None,
            &[("message", json!(format!("a\nb{long}")))],
        ));
        assert!(!stripped.contains('\n'), "{stripped}");
        assert_eq!(stripped.chars().count(), 96);
    }

    #[test]
    fn the_parked_threshold_is_read_from_the_environment_or_defaults() {
        assert!(parked_after_seconds() > 0);
    }

    #[test]
    fn every_liveness_verdict_has_the_word_the_contract_fixes() {
        assert_eq!(DriverLiveness::Driving.as_str(), "ACTIVE");
        assert_eq!(DriverLiveness::DriverDead.as_str(), "DRIVER DEAD");
        assert_eq!(DriverLiveness::Parked.as_str(), "PARKED");
        assert_eq!(DriverLiveness::Undriven.as_str(), "UNDRIVEN");
    }

    /// What a run nothing drives has reached, in the contract's order: complete
    /// outranks a stop, a stop outranks a pending decision, work the driver could
    /// still move outranks a decision, and a driven run has reached neither.
    ///
    /// `tests/e2e/run_ending.rs` drives each of those through the binary but two,
    /// which no run reaches there and are held here instead: a stop over a graph
    /// with no nodes, because a launch refuses a plan with none before any run
    /// exists; and a `complete-but-draft` or `complete-but-held` node as the
    /// movable work, because a
    /// draft is only ever held by a live driver awaiting a release — the run
    /// whose driver dies with one is the `ready` arm the journey drives.
    #[test]
    fn a_run_nothing_drives_is_read_in_the_contracts_order() {
        use std::collections::BTreeSet;
        let holding = |statuses: &[NodeStatus]| -> BTreeSet<NodeStatus> {
            statuses.iter().copied().collect()
        };
        let decided = || Paused {
            human_actions: vec!["approve".into()],
            blocking_surface: false,
        };
        let undriven = |statuses: &[NodeStatus], stopped: bool, decision: bool| {
            Reached::of(false, &holding(statuses), stopped, || decision, decided)
        };
        use NodeStatus::{
            Blocked, CompleteDraft, CompleteHeld, Done, Failed, Parked, Ready, Running, Skipped,
            Waiting,
        };

        assert_eq!(
            undriven(&[Done], true, true),
            Reached::Ended(EndingKind::Complete)
        );
        assert_eq!(
            undriven(&[Done, Waiting], true, true),
            Reached::Ended(EndingKind::Stopped)
        );
        // A stop recorded over a graph nothing recorded is still the run's ending.
        assert_eq!(
            undriven(&[], true, false),
            Reached::Ended(EndingKind::Stopped)
        );
        for movable in [Ready, Running, CompleteDraft, CompleteHeld] {
            assert_eq!(undriven(&[Failed, movable], false, true), Reached::Neither);
        }
        assert_eq!(
            undriven(&[Failed, Waiting], false, true),
            Reached::Paused(decided())
        );
        assert_eq!(
            undriven(&[Done, Skipped], false, false),
            Reached::Ended(EndingKind::Failed)
        );
        assert_eq!(
            undriven(&[Done, Parked, Blocked], false, false),
            Reached::Ended(EndingKind::Unfinished)
        );
        assert_eq!(undriven(&[], false, false), Reached::Neither);
        // Driven, whatever the graph holds.
        assert_eq!(
            Reached::of(true, &holding(&[Done]), true, || true, decided),
            Reached::Neither
        );
    }

    /// The run reading's schema allows exactly the words this build prints: every
    /// liveness word for `liveness`, and for `word` those, every ending's, and
    /// `PAUSED`.
    ///
    /// The schema is generated from `RunReading`, and the words it allows are
    /// written on that type for the generator to read; this holds them to the
    /// types they restate. Each list is **walked** by an exhaustive `match`, so a
    /// verdict or an ending this build grows has to be named here to compile.
    #[test]
    fn the_run_readings_schema_allows_every_word_this_build_prints() {
        fn liveness_after(liveness: DriverLiveness) -> Option<DriverLiveness> {
            match liveness {
                DriverLiveness::Driving => Some(DriverLiveness::DriverDead),
                DriverLiveness::DriverDead => Some(DriverLiveness::Parked),
                DriverLiveness::Parked => Some(DriverLiveness::Undriven),
                DriverLiveness::Undriven => None,
            }
        }
        fn ending_after(kind: EndingKind) -> Option<EndingKind> {
            match kind {
                EndingKind::Complete => Some(EndingKind::Failed),
                EndingKind::Failed => Some(EndingKind::Unfinished),
                EndingKind::Unfinished => Some(EndingKind::Stopped),
                EndingKind::Stopped => None,
            }
        }
        let liveness: std::collections::BTreeSet<String> =
            std::iter::successors(Some(DriverLiveness::Driving), |at| liveness_after(*at))
                .map(|liveness| liveness.as_str().to_string())
                .collect();
        let mut word = liveness.clone();
        word.extend(
            std::iter::successors(Some(EndingKind::Complete), |at| ending_after(*at))
                .map(|kind| kind.word().to_string()),
        );
        word.insert(PAUSED_WORD.to_string());

        let schema = schemars::generate::SchemaSettings::draft2020_12()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<RunReading>()
            .to_value();
        let allowed = |field: &str| -> std::collections::BTreeSet<String> {
            serde_json::from_value(schema["properties"][field]["enum"].clone())
                .unwrap_or_else(|_| panic!("the schema names the words `{field}` takes"))
        };
        assert_eq!(allowed("liveness"), liveness);
        assert_eq!(allowed("word"), word);
    }

    /// A listing row whose document counts a status word this build cannot read
    /// is a graph it cannot judge: it reads as neither ended nor paused, so its
    /// word is the liveness verdict and its advice the one that verdict gives.
    ///
    /// Held here rather than driven, because no verb writes such a document: a
    /// summary at another schema version is refused and refolded, and this build
    /// counts only the words `NodeStatus::as_str` spells. The same document with
    /// its words intact reads as the ending it records, so the fallback is what
    /// moves the word.
    #[test]
    fn a_row_counting_a_status_word_this_build_cannot_read_is_judged_by_its_driver_alone() {
        let root = scratch("unknown-status-word");
        let mut summary: RunSummary =
            serde_json::from_str(include_str!("../tests/golden/run-summary-v11.json"))
                .expect("the summary golden reads");
        // Naming a driver this host proves gone: nothing drives the run, so what
        // its graph holds is what decides its word.
        summary.host = Some(sys::hostname());
        summary.pid = std::num::NonZeroU32::new(dead_pid());
        assert_eq!(summary_standing_word(&root, &summary), "ENDED failed");

        let mut unreadable = summary.clone();
        let failed = unreadable
            .node_counts
            .remove("failed")
            .expect("the golden counts a failed node");
        unreadable
            .node_counts
            .insert("reviewing".to_string(), failed);
        let row = Row::of(&root, &unreadable);
        let standing = Standing::of_row(&row);
        assert_eq!(standing.reached, Reached::Neither);
        assert_eq!(standing.word(), DriverLiveness::DriverDead.as_str());
        assert!(matches!(standing.intervention(), Some(Intervention::Adopt)));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Each ending prints the word the contract fixes for it.
    #[test]
    fn every_ending_has_the_word_the_contract_fixes() {
        assert_eq!(EndingKind::Complete.word(), "SETTLED");
        assert_eq!(EndingKind::Failed.word(), "ENDED failed");
        assert_eq!(EndingKind::Unfinished.word(), "ENDED unfinished");
        assert_eq!(EndingKind::Stopped.word(), "ENDED stopped");
    }
}

#[cfg(test)]
#[path = "views_refresh_tests.rs"]
mod refresh_tests;
