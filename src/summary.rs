//! The per-run **summary document**: what a listing reads instead of a journal.
//!
//! One `summary.json` beside each run's `plan.json` and `result.json`, holding
//! the row a listing renders and the launch record's own account of the run. It
//! exists because the only constructor for a run — [`views::RunView::open`] —
//! folds the run's *entire* merged event store into memory, and a listing builds
//! one per run root: so asking a host what is running read every byte every run
//! had ever recorded, and asking it for one row cost more than asking it for
//! fifty.
//!
//! # Who writes it, and why that one
//!
//! **The journal writer**, folding each appended record into the summary as it
//! appends it — [`Maintainer`], held by [`journal::Journal`]. Two properties
//! come from that and from nothing else: the document is current for a run that
//! is *still recording*, which is the run a listing most needs to be right
//! about; and it costs O(1) per record rather than a pass over the store.
//!
//! # What a reader does when it is not there
//!
//! Folds, once, and caches what it folded. A run recorded by a build that
//! predates this document lists exactly as it does today and only more slowly —
//! which is what makes this landing non-breaking — and a run whose summary is
//! **stale** against the journal's own length or modification time is refolded
//! rather than served. Neither answer differs from the other: the same
//! derivation runs over both paths, so the row a listing serves and the row a
//! full fold produces are one row.
//!
//! # What is deliberately not in it
//!
//! **Liveness.** How a run is being driven is read from the host at the moment
//! of the question — a stored answer is stale the instant it is written, and a
//! stored `ACTIVE` is exactly the reading that sends nobody to a run whose
//! driver died. What this document carries is what
//! [`views::liveness`](crate::views::liveness) takes as *input*: the launch
//! record's pid, host, and start token, and the run's last recorded write. The
//! answer stays computed.
//!
//! **The observer.** Not even its inputs, and for a sharper reason: a driver
//! *rewrites* them under a live run without a record following. One that finds
//! its observer gone starts another and records the new graph run, and one that
//! stops starting another records why — both in the launch record, and neither
//! is a journal append, so this document would go on naming a graph run that
//! ended and saying nothing about a run nobody will watch again. The launch
//! record is where that question is asked, at the moment it is asked.
//!
//! [`views::RunView::open`]: crate::views::RunView::open

// llmlint: ignore-file[invalid_states_unrepresentable] every identifier and timestamp on
// `RunSummary` is a `String` for the reason `src/ledger.rs`'s own file-level suppression
// states, and this document is that file's records read back: a run id, a project id, a
// launching session and an instant are *serialized* fields a consumer parses and an older
// build wrote, so every reader has to accept what is there rather than what this build
// would mint. `docs/contract.md` names no `RunId` and no timestamp type, so a newtype here
// would be a public vocabulary the contract did not ask for — and the contract that does
// exist is enforced where it can be: `schema_version` is refused by the deserializer, and
// the one value that could be a nonsense pid is `NonZeroU32` rather than a checked `u32`.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::aim::Aim;
use crate::event::Envelope;
use crate::graph;
use crate::journal;
use crate::ledger::{self, LaunchRecord, LaunchedBy, RunPaths, Skipped};
use crate::projection::{self, RunState};
use crate::telemetry::RunTelemetry;

/// The schema version of the summary document.
///
/// The whole compatibility statement: a reader that met a document it does not
/// understand and served it anyway would report a run's state out of fields that
/// mean something else. A version this build does not write is **refused**, and
/// a refused document is not an error — it is a run that folds, which is the
/// answer every run had before this document existed.
///
/// The version is why this document is read **closed** —
/// `deny_unknown_fields` — while the launch record beside it is read
/// permissively. That record has no version and no fallback: refusing it takes
/// the whole run away from every view, which is the incident the ledger's own
/// module documentation records. This one has both, so a key this build does not
/// know costs a fold and nothing else, and the alternative — reading a document
/// half of whose meaning is a build's this one is not — is exactly what the
/// version exists to refuse.
///
/// **3** since a row reads whether the driver its record names let go of the run
/// to fire a run-end hook: `let_go_by` is a field version 2 never had, and a
/// version-2 document carries no answer to that question rather than "no".
///
/// **4** since the fold reads a settle's stated landing as the node's landing: a
/// [`NodeLanding`] keeps its shape, but a version-3 document written over a
/// journal holding one says what a build that did not read it made of that node —
/// work nobody landed — and serving it would contradict every view beside it.
///
/// **5** since `driver-adopted` clears the run's recorded stop in the fold
/// (`RunState::stop`): `stop_recorded` keeps its name, but a version-4 document
/// written over a journal holding a stop and then an adoption says the run is
/// stopped, and serving it would report the adopting driver dead and the run
/// settled — the reading the fold change exists to end.
///
/// **6** since a row carries the plan's [`name`](RunSummary::name), read off the
/// run's own `plan.json`: a grouped listing labels each project by it, and a
/// version-5 document carries no name at all rather than a run whose plan stated
/// none — so it is refolded once rather than served as a project nobody named.
///
/// **7** since a row carries
/// [`oneharness_sessions`](RunSummary::oneharness_sessions), the run's pointer
/// file as the launch record names it: a reader that finds a run's agents holds
/// the row and not the record, and a version-6 document carries no answer to
/// where the run's sessions are rather than a run that recorded none — so it is
/// refolded once rather than served as a run nothing wrote a pointer line for.
///
/// **8** since a row carries the closure rule's three facts —
/// [`owed_until_closed`](RunSummary::owed_until_closed),
/// [`completion_requested`](RunSummary::completion_requested) and
/// [`reopened_at`](RunSummary::reopened_at): `unwatched` decides whether a run is
/// still owed from this document alone, and a version-7 document carries no
/// answer to whether its run was driven under that rule rather than a run that
/// was not — so it is refolded once rather than served as a run nobody owes.
///
/// **9** since a row carries [`waiting`](RunSummary::waiting), the human actions
/// a paused run is held on: `runs` names each one in the advice under a `PAUSED`
/// row, and a version-8 document carries no answer to which nodes wait rather
/// than none — so it is refolded once rather than served as a pause naming nothing.
///
/// **10** since a row carries [`preserved`](RunSummary::preserved), each kept
/// branch with the commit it stands at and what putting it on its origin found
/// to do: a version-9 document carries no answer to where a node settled
/// `preserved` kept its work rather than a run that kept none — so it is refolded
/// once rather than served as a run whose kept branches nobody can find.
///
/// **11** adds effective labels and project grouping, including copy origins and overlays.
///
/// A document is still written at 11 wherever its every label value fits the 64 characters
/// that version holds; a document holding a longer value is written at 12, which is 11's shape,
/// and one carrying [`launched_by`](RunSummary::launched_by) at 13.
pub const SUMMARY_SCHEMA_VERSION: u32 = 11;

/// **12** is 11 holding a label value longer than 64 characters — one as long as any run id,
/// so a child run's `parent` label can name its parent.
///
/// The shape is 11's; what moves is what a value may hold, and a build reading 11 alone
/// refuses such a value, so the document says so by its version: that build then refuses it
/// by number and folds, rather than failing on one of its values. Written only where a value
/// needs it ([`summary_version_for`]), so every document a build reading 11 could read is
/// still written at 11.
pub(crate) const SUMMARY_LONG_LABEL_SCHEMA_VERSION: u32 = 12;

/// **13** is 12 carrying [`launched_by`](RunSummary::launched_by), a key a build reading 12
/// refuses. Written only for a run started from inside another.
pub(crate) const SUMMARY_LAUNCHED_BY_SCHEMA_VERSION: u32 = 13;

/// The version a summary carrying `labels` and `launched_by` is written at: the lowest that
/// holds both.
pub(crate) fn summary_version_for(
    labels: &BTreeMap<String, String>,
    launched_by: Option<&LaunchedBy>,
) -> u32 {
    if launched_by.is_some() {
        SUMMARY_LAUNCHED_BY_SCHEMA_VERSION
    } else if crate::labels::outgrows_v1(labels.values().map(String::as_str)) {
        SUMMARY_LONG_LABEL_SCHEMA_VERSION
    } else {
        SUMMARY_SCHEMA_VERSION
    }
}

/// Read the version, refusing a document this build cannot honestly read.
fn this_version<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<u32, D::Error> {
    let found = u32::deserialize(reader)?;
    if !(SUMMARY_SCHEMA_VERSION..=SUMMARY_LAUNCHED_BY_SCHEMA_VERSION).contains(&found) {
        return Err(serde::de::Error::custom(format!(
            "summary schema_version {found}, and this build reads \
             {SUMMARY_SCHEMA_VERSION} to {SUMMARY_LAUNCHED_BY_SCHEMA_VERSION}"
        )));
    }
    Ok(found)
}

/// The version a document *declares*, where it declares one this build has
/// **moved past**.
///
/// Asked only where the strict read above has already refused, so a document at
/// this build's own version is still parsed exactly once. What it answers is a
/// **decision** rather than the absence of one: the file is there, it is
/// well-formed, and it says outright that its fields mean what an earlier build
/// meant by them. That settles the one thing `unwatched` ever asks a document —
/// whether it proves the run stopped — in the negative, because nothing in it may
/// be read as this build's `stop_recorded` or `graph_complete`.
///
/// **Only backwards.** A version *ahead* of this build was written by a build
/// that knows things this one does not, and this one has no reading of it at all,
/// not even that negative one. It stays what every other reader here makes of it:
/// refused, and reported as a document that could not be read.
pub(crate) fn version_this_build_moved_past(text: &str) -> Option<u32> {
    /// The version field on its own, read **open** — every other key ignored,
    /// because the whole point is to read a document whose other keys are another
    /// build's to mean.
    #[derive(Deserialize)]
    struct Declared {
        schema_version: u32,
    }

    serde_json::from_str::<Declared>(text)
        .ok()
        .map(|declared| declared.schema_version)
        .filter(|declared| *declared < SUMMARY_SCHEMA_VERSION)
}

/// One node's change, as the **inputs** a listing decides its landing from.
///
/// Everything here is a record of what the run observed; the decision itself is
/// taken when a view renders. See [`RunSummary::landings`], which states why the
/// answer is deliberately not stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeLanding {
    /// What the node's own settlement observed: `landed` or `unlanded`, in the
    /// run's own words.
    ///
    /// A word rather than a closed set, on the terms this file's own suppression
    /// states: it is a serialized field an older build wrote and a newer one may
    /// spell differently, and `docs/contract.md` names no type for it.
    pub landing: String,
    /// The branch the dispatch reported, which is the only spelling of this work
    /// a repository can resolve. Absent for a node that published none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The repository the question is narrowed to. Absent for a node whose plan
    /// names none — and a node with no repository publishes nothing, so asking
    /// after its branch would search every identity this host knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Whether the run is holding this change back on a release: as a **draft**
    /// change request (`complete-but-draft`), or, where its publication opens
    /// none, as a finished branch held unlanded on its origin
    /// (`complete-but-held`).
    ///
    /// The serialized name predates the second case and is kept so a document
    /// already written reads the same; both cases answer
    /// `NodeStatus::awaits_release`.
    ///
    /// Counted under neither of a listing's two headings: either is a change
    /// this run is deliberately holding and will lift itself, not one nobody
    /// merged, and it has a line of its own saying what it waits on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drafted: bool,
}

/// One node that kept its branch rather than landing it, as the run recorded it.
///
/// Where the work is, which is the whole of what such a node leaves a reader to
/// act on: the branch, the commit it stands at, and what putting it on its
/// identity's origin found to do. Every field is the settlement's own, carried
/// as the run's own words for the reason [`NodeLanding::landing`] is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodePreserved {
    /// The outcome the node settled under — `preserved` — carried rather than
    /// implied by the map this sits in, so a reader holding one entry reads the
    /// settlement's own word rather than inferring it from where it was found.
    pub outcome: String,
    /// The branch the work was kept on. Absent only where the settlement named
    /// none, which no build of this crate writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit that branch stands at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// What putting it on the origin found to do: `pushed`, `already-on-origin`
    /// or `no-remote`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
}

/// One run, as a listing reads it: a bounded read that does not grow with the
/// run's journal.
///
/// Everything here is a **record of what the store said**, never a reading of
/// the host: see the module's note on liveness. Every field the launch record
/// contributes carries that record's own absence policy — a value the record
/// does not state is absent here rather than invented, because a listing that
/// fabricated a launch instant, a host, or a pid would be the more expensive
/// mistake by far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSummary {
    /// Effective opaque labels.
    #[serde(deserialize_with = "crate::labels::launch_labels")]
    pub labels: BTreeMap<String, String>,
    /// Effective project group.
    #[serde(deserialize_with = "crate::labels::launch_group")]
    pub group: Option<String>,
    /// The run whose process started this one, and its node where one did, as the launch
    /// record states it. Absent for a run started outside any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_by: Option<LaunchedBy>,
    /// The document's own version, so a reader can refuse one it does not
    /// understand. See [`SUMMARY_SCHEMA_VERSION`].
    #[serde(deserialize_with = "this_version")]
    pub schema_version: u32,
    /// The run.
    pub run_id: String,
    /// The run's last recorded write, in milliseconds since the epoch.
    ///
    /// **The ordering key.** A listing orders by it, and it is stored rather
    /// than derived for exactly that reason: an order taken from the journal
    /// would drag the whole fold back in for every row on the list. Absent for a
    /// run whose store carries no record this build can date, which is not the
    /// same fact as a run last written at the epoch.
    pub last_write_at: Option<u64>,
    /// The wire string of the last record in the run's merged store, or absent
    /// for a run that has recorded none.
    ///
    /// A wire string rather than a kind of this crate's own: the merged store
    /// interleaves three producers and two of the three spell their kinds in
    /// their own vocabulary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_kind: Option<String>,
    /// How many records the run's merged store holds.
    pub event_count: u64,
    /// Each recorded status word to the number of nodes carrying it, in the
    /// run's own words.
    ///
    /// Derived by the **same precedence [`views`](crate::views) uses** — the
    /// projection's own `statuses`, which recomputes the derived gates against
    /// the graph as it stands — so a row and the graph it opens cannot describe
    /// different graphs. A word no node carries is absent rather than present
    /// and zero.
    pub node_counts: BTreeMap<String, u64>,
    /// Whether a stop has been recorded at all, however it went — and no
    /// adoption has driven the run since, which is what the fold's
    /// `RunState::stop` answers.
    pub stop_recorded: bool,
    /// Whether every node of the graph reached a state the loop is finished
    /// with, so no further pass is coming.
    ///
    /// Every node settled, over the same statuses
    /// [`node_counts`](Self::node_counts) is counted from, and `false` for a run
    /// whose graph has no nodes at all: a run that has recorded no plan has not
    /// converged, it has not started. With [`stop_recorded`](Self::stop_recorded)
    /// this is what a settled-run filter and a timing-quality reading are decided
    /// from — telemetry over a run still moving is a partial measurement.
    pub graph_complete: bool,
    /// How many decision points are reported as holding dependents back and not
    /// yet reported as released.
    pub decisions_pending: u64,
    /// How many surfaces the run has sent.
    pub surfaces_queued: u64,
    /// How many a planner has consumed.
    pub surfaces_read: u64,
    /// Whether a ready human action is outstanding: one nobody has attested.
    ///
    /// The **graph's** half of a decision point. The other half is a blocking
    /// surface, which lives in the channel rather than the store and is not a
    /// fact this document records — see
    /// [`views::decision_outstanding`](crate::views::decision_outstanding),
    /// which is the whole question.
    pub awaiting_human_action: bool,
    /// The qualified onetaskgraph project id the run was launched with. Empty on
    /// a record written before the store was where a plan came from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The plan's name — `onepipeline.name`, or else the project's own title, as
    /// the plan reader resolves it — read off the run's `plan.json`. What a
    /// grouped listing labels the project by, beside its id.
    ///
    /// Absent for a run whose plan stated none, and for one whose `plan.json`
    /// this build cannot read: a name nobody recorded is not an empty name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The launcher, as the launch record states it.
    pub launcher: String,
    /// The launching session, or **empty** for an unattributed launch — which is
    /// what a record carrying no session, and one carrying a blank one, both
    /// mean, and what a view labels `[unknown]`.
    pub session: String,
    /// When the run was launched, when the record says.
    ///
    /// Absent, and never an instant standing in for one: a launch instant nobody
    /// recorded is a different fact from one recorded at the epoch, and only the
    /// second is a measurement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// The driver process, when the record names one a reader may act on.
    ///
    /// Absent for the `0` a record naming none defaults to. A pid is one third
    /// of a claim — which process, on which host, and the
    /// [`started`](Self::started) stamp saying it is still that process — and a
    /// pid nobody wrote has no stamp beside it by construction, so nothing that
    /// acts on a pid may act on this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<NonZeroU32>,
    /// The host that pid is meaningful on, when the record names one.
    ///
    /// Absent rather than claimed: a pid means nothing across machines, so a
    /// host the record does not name resolves toward *not this one*.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The driver's own process start token, when the record carries one.
    ///
    /// The proof that the pid beside it is still the process it was written for.
    /// Absent on a record that predates the stamp — and an absent stamp never
    /// matches, so a reader of this row acts on the pid above exactly as far as
    /// this field lets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// The driver that let go of this run to fire its run-end hook, while no
    /// adoption has driven it since.
    ///
    /// What the listing reads its liveness through beside the claim above, for
    /// the reason the fold carries it: that driver is alive while it awaits the
    /// hook and holds nothing. Absent for every run that fired no hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub let_go_by: Option<crate::projection::DriverClaim>,
    /// Whether a driver of the release that wrote the closure rule has driven
    /// this run, so its launching session owes it attention until it is closed
    /// rather than until it settles.
    ///
    /// The rule and its migration are entry 98 of `docs/contract-divergences.md`.
    /// Absent — `false` — for a run no such driver drove, which is decided by the
    /// rule it was driven under.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owed_until_closed: bool,
    /// Whether a `completion-requested` has been recorded since the run last
    /// re-opened — one of the three ways a run is closed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub completion_requested: bool,
    /// When the run last re-opened — its latest `driver-adopted` or
    /// `edit-committed` — in epoch milliseconds, so an acknowledgement made
    /// before it is told from one made after. Absent for a run neither re-opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_at: Option<u64>,
    /// The run's aggregate wall clock and usage.
    ///
    /// The **whole of [`RunTelemetry`](crate::views::RunTelemetry)**, referenced
    /// rather than restated: its fields are declared once, on the type this
    /// crate already aggregates, so there are not two accounts of one run's
    /// clock to drift apart. It is here so that listing a host's runs no longer
    /// costs a process per row to get it.
    pub timing: RunTelemetry,
    /// The nodes a planner's `cancel` idled, which no later pass dispatches
    /// until a `requeue`.
    ///
    /// The **names**, rather than a count, because the one thing a reader says
    /// about them is what to requeue. Recorded whatever the run's convergence —
    /// a reader decides for itself whether a park is holding a settled run back,
    /// which is a question about the run rather than about the node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parked: Vec<String>,
    /// The human actions waiting on a person, by node id.
    ///
    /// The **names**, rather than a count, because the one thing a view says
    /// about them is how each is completed or retired, under a run paused on them. [`awaiting_human_action`](Self::awaiting_human_action)
    /// is whether this is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<String>,
    /// The nodes that failed on a judge's own verdict, which nothing dispatches
    /// as they stand.
    ///
    /// **Three records at once**, and the reason this is stored rather than
    /// derived: a failed status and a task-failed outcome are on this document
    /// already, and the verdict itself is in the run's merged store — so a
    /// listing that had to open the store to tell a rejected node from one whose
    /// task simply failed would be the fold this document exists to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judge_rejected: Vec<String>,
    /// What each node that recorded a landing published, as the **inputs** to
    /// the landing question rather than as its answer.
    ///
    /// Deliberately not a stored verdict. Whether a change has reached its base
    /// is decided when a view renders — a change merged after its node settled is
    /// not work nobody landed, and a count that said it was is what sent a
    /// supervisor to re-dispatch work that was already on the base. So this
    /// carries what the run *observed* and where to ask again, and every reader
    /// re-asks; a node whose settlement already recorded `landed` is the one that
    /// is never asked again, because a base does not stop carrying what it
    /// carries.
    ///
    /// A node a rework replaced is not here: its change is its replacement's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub landings: BTreeMap<String, NodeLanding>,
    /// Every node that settled `preserved`, by node, with where its work was
    /// kept. A kept branch is never a landing, so it has no place in
    /// [`landings`](Self::landings); this is where a listing — or a consumer that
    /// reads this document and not the journal — finds it. Omitted when empty,
    /// which is every run that kept no branch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub preserved: BTreeMap<String, NodePreserved>,
    /// The run's oneharness pointer file, as the launch record names it — where
    /// every harness run under this run's launches appended a line saying which
    /// session it wrote. See [`crate::agents`].
    ///
    /// Absent where the record names none: a run an earlier build launched, or
    /// a record this build could not read. Never the path this build would have
    /// composed, because a record that does not name the file is a run nothing
    /// was told to write it for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oneharness_sessions: Option<PathBuf>,
    /// The journal's length in bytes when this document was written.
    ///
    /// Half of the stamp a stale summary is detected by. The journal is
    /// append-only, so a length that has moved is a record this document does
    /// not know about.
    pub journal_len: u64,
    /// The journal's modification time when this document was written, in
    /// milliseconds since the epoch.
    ///
    /// The other half, for the change a length cannot see: a store rewritten to
    /// the same size — healed of a torn tail, or edited by hand — is a store
    /// this document no longer describes.
    pub journal_mtime_ms: u64,
}

/// The plan's name, off the run's own `plan.json`, read leniently.
///
/// Through the published loader, so the document a consumer reads a run's plan
/// with is the one this row is labelled from. A plan this build cannot read — a
/// run root with none, or one a later build wrote — leaves the row unnamed rather
/// than refusing it: the name is a label, and every other field of the row is
/// still the run's own.
fn plan_name(paths: &RunPaths) -> Option<String> {
    crate::views::plan_of(paths).ok().and_then(|plan| plan.name)
}

/// The journal's length and modification time, as it stands.
///
/// A journal that is not there stamps as `(0, 0)`: a run with no store yet is a
/// real state — a directory and a launch record, written before the first record
/// — and it is one a summary describes exactly as well as any other.
pub(crate) fn journal_stamp(paths: &RunPaths) -> (u64, u64) {
    let Ok(about) = std::fs::metadata(paths.journal()) else {
        return (0, 0);
    };
    let modified = about
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        });
    (about.len(), modified)
}

/// What a summary stamps: the bytes of the journal it **accounted for**, and
/// when the file was last written.
///
/// The length is the writer's own count rather than whatever the file holds at
/// the moment of the stat, and the difference is the whole safety of the stamp.
/// A run's journal has several appenders — the launcher relaying its driver's
/// stream, and the engine loop's own writer — so one landing between our append
/// and our stat would have us declare a document fresh for a record it does not
/// carry, and a reader would serve a row one record behind with nothing saying
/// so. Counting what was folded can only ever fall *short* of the file, and a
/// stamp that falls short reads as stale, which costs a fold and never an
/// answer.
type Stamp = (u64, u64);

/// What a run's **merged store** contributed to its summary.
///
/// One value rather than five parameters side by side, because they are read
/// together and only ever together: both producers of this document — the
/// journal writer folding a record at a time, and the reader folding a whole
/// store — hand over exactly these, and a caller that took four of the five
/// would be describing a store nobody recorded.
struct Store<'a> {
    /// The run's journal, folded into the plan of record.
    state: &'a RunState,
    /// The plan's name, off the run's own `plan.json`.
    name: Option<String>,
    /// How many records that store holds.
    event_count: u64,
    /// The wire string of the record the merge order ends with.
    last_event_kind: Option<String>,
    /// The run's aggregate wall clock and usage.
    timing: &'a RunTelemetry,
    /// The nodes some record carries a failing judge verdict for.
    judged: &'a BTreeSet<String>,
}

impl RunSummary {
    /// One run's summary: the stored document where it is current, and a fold
    /// where it is not.
    ///
    /// The **only** public way to this document, so no caller decides for itself
    /// whether a stored one may be served. A run with no summary, or one whose
    /// summary is stale against the journal's recorded length or modification
    /// time, is folded exactly as [`views::RunView::open`](crate::views::RunView::open)
    /// folds it and the fold is cached — so the next reader of that run pays a
    /// bounded read, and a run recorded by an older build answers identically
    /// and only more slowly.
    ///
    /// The cache is written best-effort and its failure is never reported: a
    /// read-only runs root, or a directory this reader may not write, costs the
    /// next reader a fold and costs this one nothing. A cache written beside a
    /// live driver may be overtaken by that driver's own next append, which is
    /// the same staleness this document is read through in the first place.
    ///
    /// A stored document with no [`aim.json`](crate::aim) of the same journal beside it
    /// is one a build before that file wrote, whose landings include those of the nodes a
    /// rework replaced: it is folded once, and both are written.
    pub fn of(paths: &RunPaths) -> crate::Result<Self> {
        Self::with_aim(paths).map(|(summary, _)| summary)
    }

    /// [`of`](Self::of), with what the run is for: what `goals` lists a run by.
    pub(crate) fn with_aim(paths: &RunPaths) -> crate::Result<(Self, Aim)> {
        if !paths.exists() {
            return Err(crate::Error::NoSuchRun {
                run: paths.run.clone(),
                root: paths.dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            });
        }
        let stamp = journal_stamp(paths);
        if let Some(stored) = ledger::read_json_opt::<Self>(&paths.summary()) {
            if (stored.journal_len, stored.journal_mtime_ms) == stamp && stored.run_id == paths.run
            {
                // A journal nothing can read has no fold to correct the document with, and
                // what the document says is then all there is of the run.
                let readable =
                    || paths.journal().is_file() && std::fs::File::open(paths.journal()).is_ok();
                let aim = Aim::current(paths, stamp)
                    .or_else(|| (!readable()).then(|| Aim::of_plan(paths, stamp)));
                if let Some(aim) = aim {
                    return stored
                        .with_the_report_the_run_left(paths)
                        .with_labels(paths)
                        .map(|summary| (summary, aim));
                }
            }
        }
        // Stamped with what the store held **before** the fold, for the reason
        // [`Stamp`] states: a record appended while this read was folding is one
        // this row may not claim to carry.
        let (folded, aim) = Self::folded(paths, stamp)?;
        aim.write(paths);
        let _ = ledger::write_json(&paths.summary(), &folded);
        Ok((folded.with_labels(paths)?, aim))
    }

    fn with_labels(mut self, paths: &RunPaths) -> crate::Result<Self> {
        (self.labels, self.group) = crate::labels::apply(paths, self.labels, self.group)?;
        // The document served is the effective one, so it states the version its own labels
        // need — an overlay can lengthen a value the stored launch labels did not.
        self.schema_version = summary_version_for(&self.labels, self.launched_by.as_ref());
        Ok(self)
    }

    /// Take the landings the run's **own settled report** re-read, where they say
    /// more than its journal did.
    ///
    /// The reader's half of a document that is complete about the journal and one
    /// step behind the report beside it. A driver re-reads every unlanded change
    /// as it closes out — `engine`'s `landings_after_asking_again` — and writes
    /// what it found to `result.json` **before** the last record it appends — its
    /// `driver-exited` — and before [`seal`]: so a version written before the
    /// report exists is still current for its journal until that record lands, and
    /// would be served in between without what the report says. A fold takes the report
    /// ([`views::landings_the_run_re_read`](crate::views::landings_the_run_re_read)),
    /// so a served row that did not would be the two accounts of one run this
    /// document exists to keep as one — and it is the account that costs, because
    /// the listing would then go and ask a repository about a change the run had
    /// already watched land.
    ///
    /// **Only ever `unlanded` → `landed`, and only where there is an `unlanded`
    /// to move.** A base does not stop carrying what it carries, so the later
    /// answer in that direction alone cannot un-land anything; and a run with
    /// nothing unlanded has the same row either way, which keeps this read off the
    /// listing path for every run with nothing to gain from it.
    fn with_the_report_the_run_left(mut self, paths: &RunPaths) -> Self {
        let unlanded = graph::Landing::Unlanded.as_str();
        if !self.landings.values().any(|node| node.landing == unlanded) {
            return self;
        }
        // Read leniently: a report this build cannot parse — one a newer build
        // wrote, at a version this one refuses — leaves the row exactly as the
        // journal left it, which is the answer it always had.
        let Some(result) = ledger::read_json_opt::<crate::engine::RunResult>(&paths.result())
        else {
            return self;
        };
        for node in result.nodes {
            if node.landing != Some(graph::Landing::Landed) {
                continue;
            }
            if let Some(held) = self.landings.get_mut(&node.id) {
                if held.landing == unlanded {
                    held.landing = graph::Landing::Landed.as_str().to_string();
                }
            }
        }
        self
    }

    /// The same summary, by folding the store from its checkpoint.
    ///
    /// What the fallback runs, and what the writer's own account is held equal
    /// to: one derivation, so the two accounts of a run cannot drift apart. It
    /// reads what the checkpoint does not cover and nothing else — the fallback a
    /// listing takes for a stale row is the same bounded read a driver's writer
    /// opens with.
    fn folded(paths: &RunPaths, stamp: Stamp) -> crate::Result<(Self, Aim)> {
        let launch = ledger::read_json(&paths.launch())?;
        // A reader that folds once, so what it folded is written back: a cold run's
        // next reader resumes from it rather than folding the same history again.
        let (maintainer, _) = Maintainer::opened(paths, crate::checkpoint::Persist::Yes);
        Ok((
            maintainer.derived(&launch, stamp),
            Aim::of_state(&maintainer.folded.state, stamp),
        ))
    }

    /// Compose the document out of a run's launch record and its folded state.
    ///
    /// The one place either producer builds a row, which is what makes the two
    /// the same row.
    fn derive(
        run: &str,
        launch: &LaunchRecord,
        store: &Store<'_>,
        (journal_len, journal_mtime_ms): Stamp,
    ) -> Self {
        let Store {
            state,
            name,
            event_count,
            last_event_kind,
            timing,
            judged,
        } = store;
        let (event_count, last_event_kind, timing) =
            (*event_count, last_event_kind.clone(), *timing);
        let statuses = state.statuses();
        let mut node_counts: BTreeMap<String, u64> = BTreeMap::new();
        for status in statuses.values() {
            *node_counts.entry(status.as_str().to_string()).or_insert(0) += 1;
        }
        let with_status = |wanted: graph::NodeStatus| -> Vec<String> {
            statuses
                .iter()
                .filter(|(_, status)| **status == wanted)
                .map(|(id, _)| id.clone())
                .collect()
        };
        Self {
            schema_version: summary_version_for(&launch.labels, launch.launched_by.as_ref()),
            run_id: run.to_string(),
            last_write_at: state.last_write_at,
            last_event_kind,
            event_count,
            node_counts,
            stop_recorded: state.stop_recorded(),
            graph_complete: !statuses.is_empty() && graph::is_terminal(&statuses),
            decisions_pending: state.decisions_pending.len() as u64,
            surfaces_queued: state.surfaces_queued,
            surfaces_read: state.surfaces_read,
            awaiting_human_action: state.awaiting_human_action(),
            labels: launch.labels.clone(),
            group: crate::labels::resolved_group(launch),
            launched_by: launch.launched_by.clone(),
            project: launch.project.clone(),
            name: name.clone(),
            launcher: launch.launcher.clone(),
            session: launch.session.clone(),
            started_at: launch.launched_at().map(str::to_string),
            pid: launch.driver_pid(),
            host: launch.recorded_host().map(str::to_string),
            started: launch.driver_stamp().map(str::to_string),
            let_go_by: state.let_go_by.clone(),
            owed_until_closed: state.closure.owed_until_closed.is_some(),
            completion_requested: state.closure.completion_requested,
            reopened_at: state.closure.reopened_at,
            timing: timing.clone(),
            oneharness_sessions: launch.oneharness_sessions.clone(),
            parked: with_status(graph::NodeStatus::Parked),
            waiting: with_status(graph::NodeStatus::Waiting),
            // Three records, taken where all three are in hand: the derived status, the settlement's
            // own outcome, and the verdict the store carries. Either record alone
            // names the wrong nodes — a node that simply failed its task is not a
            // node a judge turned down.
            judge_rejected: with_status(graph::NodeStatus::Failed)
                .into_iter()
                .filter(|id| {
                    matches!(
                        state.outcomes.get(id).map(String::as_str),
                        Some(crate::engine::TASK_FAILED | crate::engine::TASK_FAILED_CHANGE_OPEN)
                    )
                })
                .filter(|id| judged.contains(id))
                .collect(),
            // A reworked node's change is its replacement's now — the same branch and the
            // same change request — so it is under the replacement alone, as the views
            // that fold the run count it.
            landings: state
                .landings
                .iter()
                .filter(|(node, _)| !state.reworks.contains_key(*node))
                .map(|(node, landing)| {
                    (
                        node.clone(),
                        NodeLanding {
                            landing: landing.as_str().to_string(),
                            branch: state.branches.get(node).cloned(),
                            repo: state.graph.get(node).and_then(|node| node.repo.clone()),
                            drafted: statuses
                                .get(node)
                                .is_some_and(|status| status.awaits_release()),
                        },
                    )
                })
                .collect(),
            preserved: state
                .outcomes
                .iter()
                .filter(|(_, outcome)| outcome.as_str() == crate::engine::PRESERVED)
                .map(|(node, outcome)| {
                    (
                        node.clone(),
                        NodePreserved {
                            outcome: outcome.clone(),
                            branch: state.branches.get(node).cloned(),
                            head: state.heads.get(node).cloned(),
                            remote: state
                                .remotes
                                .get(node)
                                .map(|remote| crate::vcs::preservation_word(*remote).to_owned()),
                        },
                    )
                })
                .collect(),
            journal_len,
            journal_mtime_ms,
        }
    }
}

/// What a bounded listing over a whole runs root read, and what it refused.
///
/// The second half is why this type has one: a listing that reported only what
/// it could read would reintroduce, at the cheap surface, the silent omission
/// [`Survey`](crate::views::Survey) exists to remove — a host with thirty run
/// roots on it rendering as nothing at all. A refused root is a fact about the
/// root, and it arrives on the same terms
/// [`Survey::skipped`](crate::views::Survey::skipped) already states.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    /// The runs root this listing read. Named on the output, because it is the
    /// scope of every claim made from it.
    pub root: PathBuf,
    /// The runs that read, **most recently written first** — the order
    /// [`RunSummary::last_write_at`] is stored to make answerable without a
    /// fold. A run whose store carries nothing datable sorts last, then by id,
    /// so the order is total and stable.
    pub summaries: Vec<RunSummary>,
    /// The run roots that did not, each with the reason it was refused.
    pub skipped: Vec<Skipped>,
}

impl Listing {
    /// Read every run under a root, keeping what could not be read.
    ///
    /// The bounded counterpart of [`Survey::of`](crate::views::Survey::of), and
    /// the same account of a refusal: a root the ledger refused and a run this
    /// build could neither read nor fold are the same fact to a reader — one
    /// directory that claimed to be a run and is not being reported as one — so
    /// they arrive on one list.
    pub fn of(root: &Path) -> Self {
        Self::with_aims(root).0
    }

    /// [`of`](Self::of), with what each run it read is for, by run id.
    pub(crate) fn with_aims(root: &Path) -> (Self, BTreeMap<String, Aim>) {
        let index = ledger::all_runs(root);
        let mut summaries = Vec::new();
        let mut aims = BTreeMap::new();
        let mut skipped = index.skipped;
        let read = crate::vcs::side_by_side(
            &index.runs,
            crate::vcs::listing_helpers(index.runs.len()),
            RunSummary::with_aim,
        );
        for (paths, read) in index.runs.into_iter().zip(read) {
            match read {
                Ok((summary, aim)) => {
                    aims.insert(summary.run_id.clone(), aim);
                    summaries.push(summary);
                }
                // The refusal as the folding reader already words it. Nothing is
                // added to it here — a second wording of one refusal is a second
                // thing to keep true.
                Err(error) => skipped.push(Skipped {
                    path: paths.dir,
                    reason: error.to_string(),
                }),
            }
        }
        summaries.sort_by(|a, b| {
            b.last_write_at
                .cmp(&a.last_write_at)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        (
            Self {
                root: root.to_path_buf(),
                summaries,
                skipped,
            },
            aims,
        )
    }
}

/// A run's store folded: everything the summary is derived from except the
/// launch record.
///
/// One value rather than its parts side by side, because it is carried forward
/// as a unit — the state, and the [`Tally`](crate::checkpoint::Tally) the
/// checkpoint carries beside it over the same records.
#[derive(Debug, Clone)]
struct Folded {
    state: RunState,
    tally: crate::checkpoint::Tally,
}

impl Folded {
    /// Take one record that belongs at the end of what is folded.
    fn take(&mut self, paths: &RunPaths, event: &Envelope) {
        projection::fold_one(&mut self.state, event);
        self.tally.take(paths, event);
    }
}

/// One run's summary, kept current a record at a time by the process appending
/// to its journal.
///
/// Held by [`journal::Journal`], which is the only writer of a run's merged
/// store, so the document is written by whatever wrote the record it describes
/// and is current for a live run rather than as of some later pass.
///
/// # What it costs
///
/// Opening it costs what [`crate::checkpoint::Projected`] costs — the checkpoint
/// and the records past it, or one streaming read where there is no checkpoint to
/// resume from — and each record after that costs the record. A record stamped
/// behind one already folded, or published out of its stream's own `seq` order,
/// is folded where it arrives rather than by reading the store again: the
/// checkpoint's module note says why no writer goes back over the history it has
/// folded, and why that moves nothing a settlement turns on.
#[derive(Debug)]
pub(crate) struct Maintainer {
    paths: RunPaths,
    /// The plan's name, read once: `plan.json` is the run's launch record and is
    /// never rewritten, so what it said when this writer opened is what it says.
    name: Option<String>,
    /// The fold of every record accounted for.
    folded: Folded,
    /// How many bytes of the journal this state has accounted for. See
    /// [`Stamp`].
    accounted: u64,
}

impl Maintainer {
    /// Build the state of a run's store as it stands, from its checkpoint and the
    /// records past it.
    pub(crate) fn of(paths: &RunPaths) -> Self {
        Self::opened(paths, crate::checkpoint::Persist::No).0
    }

    /// [`of`](Self::of), with the greatest `seq` `stream` claims among the records
    /// it read — what a journal writer opening on this run takes its own above.
    pub(crate) fn opened_for(paths: &RunPaths, stream: &str) -> (Self, Option<u64>) {
        let (maintainer, projected) = Self::opened(paths, crate::checkpoint::Persist::No);
        let claimed = projected.seq_claimed(stream);
        (maintainer, claimed)
    }

    /// Open on the run's checkpoint and the records past it.
    ///
    /// A journal writer opens with [`Persist::No`](crate::checkpoint::Persist::No):
    /// a checkpoint is the reconcile loop's to write, once a pass, and a writer
    /// that rewrote it per record would pay the whole fold's serialization for
    /// every line it appends.
    fn opened(
        paths: &RunPaths,
        persist: crate::checkpoint::Persist,
    ) -> (Self, crate::checkpoint::Projected) {
        let projected = crate::checkpoint::Projected::open_with(paths, persist);
        let maintainer = Self {
            paths: paths.clone(),
            name: plan_name(paths),
            folded: Folded {
                state: (*projected).clone(),
                tally: projected.tally().clone(),
            },
            accounted: projected.read_through(),
        };
        (maintainer, projected)
    }

    /// Take one appended record, and write the run's summary.
    ///
    /// Called after the record has reached the file, so the count it moves is a
    /// boundary the file holds.
    ///
    /// `bytes` is the record's own size, terminator included. This state's count is
    /// always a record boundary — it never counts a line whose writer had not
    /// finished it — and that is what makes the arithmetic below sound. A store
    /// shorter than the count plus this record is not the store this state was
    /// holding, and is opened again rather than folded from an offset nothing can
    /// place.
    pub(crate) fn appended(&mut self, event: &Envelope, bytes: u64) {
        let len = journal_stamp(&self.paths).0;
        if len == self.accounted + bytes {
            // Ours alone: the file grew by exactly this record, so what is folded
            // here and what the file holds are the same store.
            self.folded.take(&self.paths, event);
            self.accounted += bytes;
        } else if len > self.accounted + bytes {
            // Somebody else appended beside us, which is the ordinary shape of a
            // run being driven: the relay thread writes the dispatches' envelopes
            // while the engine thread writes the graph's. What the store grew by
            // is read **from where this state left off**.
            self.catch_up();
        } else {
            // The file is not the file this state was holding: it is shorter than
            // what was accounted for and the record just written to it — replaced,
            // or cut back past a boundary this state counted.
            *self = Self::of(&self.paths);
        }
        self.write();
    }

    /// Fold every finished record the store has grown by since this state last
    /// accounted for it, in the merge order of what arrived.
    ///
    /// Bounded by what arrived rather than by what the run has ever recorded: the
    /// tail is read from the byte this state stopped at. One this build cannot read
    /// still advances the count, because it is still a line the file holds. A
    /// final line whose writer has not finished it does not: the count stays at
    /// the boundary in front of it, which is where the next read resumes once its
    /// newline lands.
    // llmlint: ignore[changed_behavior_has_e2e] a record landing behind what this writer folded needs two producers' clocks to cross under one append, which no invocation places on purpose; the late arrival's fold is driven end to end on the checkpoint's side by `journal_scaling::a_run_whose_covered_history_is_overwritten_is_driven_viewed_and_answered`, and this writer's by `a_record_stamped_behind_the_newest_instant_is_folded_without_reading_the_store_again`.
    fn catch_up(&mut self) {
        let grown = journal::finished_records_from(&self.paths.journal(), self.accounted);
        self.accounted += grown.iter().map(|(_, bytes)| bytes).sum::<u64>();
        let mut arrived: Vec<Envelope> =
            grown.into_iter().filter_map(|(record, _)| record).collect();
        journal::merge_order(&mut arrived);
        for event in &arrived {
            self.folded.take(&self.paths, event);
        }
    }

    /// The summary this state derives, under `launch`, stamped `stamp`.
    fn derived(&self, launch: &LaunchRecord, stamp: Stamp) -> RunSummary {
        let mut state = self.folded.state.clone();
        // Cross-DAG edges are resolved the way a view resolves them, so a row
        // and the graph it opens cannot describe different graphs. A graph
        // naming no other run pays a walk of its own nodes and nothing else; one
        // that does names pays that edge's read, which is what any reader of it
        // already pays.
        state.cross_dag = crate::crossdag::resolve_quietly(
            &self
                .paths
                .dir
                .parent()
                .map_or_else(ledger::runs_root, Path::to_path_buf),
            &state.graph,
        );
        // The landings a closing driver re-read and wrote to its result, taken
        // exactly where a folding reader takes them. Without it the two accounts
        // of one run would disagree on the one field that outlives the journal:
        // a change the run watched reach its base after the record that said it
        // had not.
        //
        // Asked only where there is something for it to move. That re-read only
        // ever turns `unlanded` into `landed`, so a run with no unlanded change
        // has the same state either way — and this runs on the **append path**,
        // where a file opened per record is a cost the whole run pays to answer
        // a question almost every record has no stake in.
        if state
            .landings
            .values()
            .any(|landing| *landing == graph::Landing::Unlanded)
        {
            crate::views::landings_the_run_re_read(&mut state, &self.paths);
        }
        let tally = &self.folded.tally;
        RunSummary::derive(
            &self.paths.run,
            launch,
            &Store {
                state: &state,
                name: self.name.clone(),
                event_count: tally.events,
                last_event_kind: tally.last_event_kind.clone(),
                timing: &tally.aggregate.finish(&self.paths.run, &state),
                judged: &tally.judged,
            },
            stamp,
        )
    }

    /// Write what the run stands at now.
    ///
    /// Best effort, and its failure is never reported: a summary that could not
    /// be written costs the next reader a fold, and a journal append that
    /// refused because the document beside it could not be written would be this
    /// cache taking a run's own record down with it.
    fn write(&mut self) {
        // No row at all rather than one whose attribution is made up. A launcher
        // appends the run's first records before it writes the launch record, so
        // a row written then would name nobody — and it would be stamped current
        // against the journal, and so served, `[unknown]`, until the next append:
        // on a Windows runner, after the driver had long since started and a
        // reader had asked whose run it was. Without a row a reader folds, and a
        // fold reads the launch record it needs or says it cannot.
        //
        // llmlint: ignore[changed_behavior_has_e2e] the launcher's window is driven through `runs` by `driver::a_run_listed_while_its_driver_is_on_its_way_up_is_the_launching_sessions`; a record torn under a live driver has no journey because the driver's two appenders each stamp only what they folded, so a reader refolds and reads the record strictly with or without this arm.
        let Some(launch) = self.launch() else {
            return;
        };
        let stamp = (self.accounted, journal_stamp(&self.paths).1);
        let summary = self.derived(&launch, stamp);
        // First, so a reader holding the summary of a journal finds the aim of that journal.
        Aim::of_state(&self.folded.state, stamp).write(&self.paths);
        let _ = ledger::write_json_derived(&self.paths.summary(), &summary);
    }

    /// The run's launch record, as the row's attribution needs it — or `None`
    /// where there is none this build can read, and so no row to write.
    ///
    /// Read from the file on each write rather than held: the record is rewritten
    /// under a live run — an adoption claims the run for a fresh driver, and the
    /// observer's graph run is recorded after the launch that made it — and a
    /// copy taken once would go on naming the driver that died.
    fn launch(&self) -> Option<LaunchRecord> {
        ledger::read_json_opt::<LaunchRecord>(&self.paths.launch())
    }
}

/// Fold a run's store as it stands and write its summary document, stamped for
/// the journal as it stands now.
///
/// The driver's closeout calls this once **every appender it holds has made its
/// last append** — the engine loop, the observer relay, the lifecycle relay,
/// observer teardown and an adopted driver included — so a run this engine drove
/// to settlement leaves a document that accounts for its journal by construction,
/// without any reader having to refresh it. That is clause 2 of the verb's rule
/// (entry 68 of `docs/contract-divergences.md`): `onepipeline start` handing back
/// at settlement never leaves a settled run that `unwatched` reports.
///
/// A full read rather than one more incremental append, and that is the point:
/// the two `Maintainer`s a driven run keeps over one journal each stamp only what
/// **they** folded, so a document left by whichever of them wrote last can be
/// stamped short of the file the other grew. This reads the whole store once,
/// with nothing left appending to it, so the length it stamps is the file's own.
/// Best effort like every write on this path — a document that could not be
/// written costs the next reader a fold, exactly as [`Maintainer::write`] says.
// llmlint: ignore[changed_behavior_has_e2e] a closeout that leaves a *current* document is
// read off the files by the three `unwatched::*_leaves_a_current_document` journeys, and what
// this write does to a document left behind its journal — the state no offline closeout
// reaches — is held by `the_seal_leaves_a_document_current_for_the_journal_as_it_stands`
// below. The only untested branch is the write failing, which is not new: `seal` inherits
// [`Maintainer::write`]'s discard-on-failure, whose recovery a reader re-folds and which
// inducing needs host sabotage rather than a user journey.
pub(crate) fn seal(paths: &RunPaths) {
    Maintainer::of(paths).write();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{EventKind, Labels, Source, ENVELOPE_VERSION};
    use crate::journal::{Journal, PipelineKind};
    use crate::plan::{Node, Plan, PLAN_SCHEMA_VERSION};
    use crate::sys;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onepipeline-summary-{name}-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch root");
        dir
    }

    fn plan(nodes: &[&str]) -> Plan {
        Plan {
            schema_version: PLAN_SCHEMA_VERSION,
            goal: Some(crate::plan::Goal {
                text: "list a host without folding it".into(),
            }),
            name: Some("demo".into()),
            concurrency: 4,
            tasks: nodes
                .iter()
                .map(|id| Node {
                    id: (*id).to_string(),
                    persona: Some("engineer".into()),
                    task: Some("## What\ndo it".into()),
                    ..Node::default()
                })
                .collect(),
            export_edges: Vec::new(),
        }
    }

    /// A run root with a launch record, as `start` leaves one.
    fn a_run(root: &Path, run: &str) -> RunPaths {
        let paths = RunPaths::under(root, run);
        paths.create().expect("the run directory");
        let mut record = LaunchRecord {
            schema_version: None,
            run_id: run.to_string(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: String::new(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: String::new(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: "e2e".into(),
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
        };
        record.driven_by_this_process();
        ledger::write_json(&paths.launch(), &record).expect("a launch record");
        paths
    }

    /// One of this crate's own records, as its writer emits it.
    fn emit(journal: &mut Journal, kind: PipelineKind, node: Option<&str>, run: &str) {
        journal
            .emit(
                kind,
                crate::journal::labels(run, node),
                crate::journal::payload(&[("status", json!("done"))]),
            )
            .expect("appended");
    }

    /// A run whose store holds `records` of this crate's own, written through
    /// the real journal writer — which is what keeps the summary current.
    fn recorded(root: &Path, run: &str, records: usize) -> RunPaths {
        let paths = a_run(root, run);
        let mut journal = Journal::open(&paths);
        journal
            .emit(
                PipelineKind::RunStarted,
                crate::journal::labels(run, None),
                crate::journal::payload(&[("plan", json!(plan(&["build", "ship"])))]),
            )
            .expect("appended");
        for nth in 0..records {
            emit(
                &mut journal,
                PipelineKind::NodeReady,
                Some(if nth % 2 == 0 { "build" } else { "ship" }),
                run,
            );
        }
        paths
    }

    /// The same store as [`recorded`], without a summary rewrite and sync per record,
    /// which cost a Windows runner minutes at ten thousand: the records between the
    /// first and the last arrive in one append, and the real writer appends the last
    /// and writes the summary over all of them.
    fn recorded_in_bulk(root: &Path, run: &str, records: usize) -> RunPaths {
        use std::io::Write as _;
        let paths = a_run(root, run);
        Journal::open(&paths)
            .emit(
                PipelineKind::RunStarted,
                crate::journal::labels(run, None),
                crate::journal::payload(&[("plan", json!(plan(&["build", "ship"])))]),
            )
            .expect("appended");
        let node = |nth: usize| {
            if nth.is_multiple_of(2) {
                "build"
            } else {
                "ship"
            }
        };
        let mut bulk = String::new();
        for nth in 0..records - 1 {
            let mut record = event(PipelineKind::NodeReady, run, "bulk-appender", nth as u64);
            record.labels.node = Some(node(nth).into());
            bulk.push_str(&serde_json::to_string(&record).expect("a record serializes"));
            bulk.push('\n');
        }
        std::fs::OpenOptions::new()
            .append(true)
            .open(paths.journal())
            .and_then(|mut journal| journal.write_all(bulk.as_bytes()))
            .expect("the records are appended");
        emit(
            &mut Journal::open(&paths),
            PipelineKind::NodeReady,
            Some(node(records - 1)),
            run,
        );
        paths
    }

    /// What one read of a run's summary cost, in bytes off the ledger.
    fn cost_of(paths: &RunPaths) -> (RunSummary, u64) {
        let before = ledger::bytes_read();
        let summary = RunSummary::of(paths).expect("the run reads");
        (summary, ledger::bytes_read() - before)
    }

    /// A launcher appends a run's first records **before** it writes the launch
    /// record, and what the run is read as once that record exists is whose it
    /// says the run is. The order is the launcher's own, through the real
    /// journal writer.
    #[test]
    fn a_record_appended_before_the_launch_record_leaves_no_row_attributed_to_nobody() {
        let root = scratch("attributed");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        journal
            .emit(
                PipelineKind::RunStarted,
                crate::journal::labels("demo", None),
                crate::journal::payload(&[("plan", json!(plan(&["build"])))]),
            )
            .expect("appended");
        a_run(&root, "demo");

        let row = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(
            row.session, "a-session",
            "the run was read as nobody's after its launch record said whose it was"
        );
        assert_eq!(row.launcher, "e2e");
        assert_eq!(row.event_count, 1);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The whole point of the document: a listing's cost does not grow with the
    /// journals it is listing.
    ///
    /// Two runs three orders of magnitude apart, measured on **bytes read off
    /// the ledger** rather than on a clock — a wall-clock ratio says nothing
    /// about why it was fast, and this says exactly what was opened. The fold
    /// beside it is the control: it reads the whole store, and it is the reading
    /// every listing did before this document existed.
    #[test]
    fn a_summary_read_is_bounded_and_the_fold_it_replaces_is_not() {
        let root = scratch("bounded");
        let small = recorded_in_bulk(&root, "small", 10);
        let large = recorded_in_bulk(&root, "large", 10_000);
        assert!(
            std::fs::metadata(large.journal()).expect("a store").len()
                > 100 * std::fs::metadata(small.journal()).expect("a store").len(),
            "the two stores are not orders of magnitude apart"
        );

        let (small_row, small_cost) = cost_of(&small);
        let (large_row, large_cost) = cost_of(&large);
        assert_eq!(small_row.event_count, 11);
        assert_eq!(large_row.event_count, 10_001);
        // Both read one document each and stat one journal, so the cost is the
        // document's — which is the graph's size and not the store's.
        assert!(
            large_cost < 2 * small_cost,
            "reading the larger run's summary cost {large_cost} bytes against \
             {small_cost} for a store a thousandth the size"
        );

        // And the reading it replaces, over the same two stores: proportional,
        // which is what makes the measurement above mean something.
        let folded = |paths: &RunPaths| {
            std::fs::remove_file(paths.summary()).expect("the document");
            cost_of(paths).1
        };
        let small_fold = folded(&small);
        let large_fold = folded(&large);
        assert!(
            large_fold > 100 * small_fold,
            "the fold this replaces cost {large_fold} against {small_fold}, so the \
             measurement above is not measuring what a listing reads"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A run with no summary answers identically, folding once, and the next
    /// reader of it pays a bounded read.
    #[test]
    fn a_run_with_no_summary_folds_once_and_caches_what_it_folded() {
        let root = scratch("fallback");
        let paths = recorded(&root, "demo", 40);
        let maintained = RunSummary::of(&paths).expect("the run reads");

        std::fs::remove_file(paths.summary()).expect("the document");
        let (folded, fold_cost) = cost_of(&paths);
        assert_eq!(
            folded, maintained,
            "the row a fold produces differs from the row the writer maintained"
        );
        assert!(
            paths.summary().is_file(),
            "the fold was not cached, so every later reader folds again"
        );

        let (again, cached_cost) = cost_of(&paths);
        assert_eq!(again, folded);
        assert!(
            cached_cost < fold_cost,
            "the cached read cost {cached_cost} against a fold's {fold_cost}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// The fold a reader takes for a missing summary leaves the checkpoint beside
    /// it as well, so the next reader of the run's state — a `status`, a `watch`, a
    /// driver adopting it — resumes from what was folded rather than folding the
    /// same history again.
    #[test]
    fn a_reader_folding_a_missing_summary_leaves_the_checkpoint_it_folded() {
        let root = scratch("fallback-checkpoint");
        let paths = recorded(&root, "demo", 40);
        std::fs::remove_file(paths.summary()).expect("the document");
        std::fs::remove_file(paths.checkpoint()).ok();

        RunSummary::of(&paths).expect("the run reads");

        assert!(
            paths.checkpoint().is_file(),
            "the fold left no checkpoint, so every later reader folds the whole journal"
        );
        let resumed =
            crate::checkpoint::Projected::open_with(&paths, crate::checkpoint::Persist::No);
        assert!(
            resumed.read_through() > 0 && resumed.took() < 40,
            "the next reader folded {} records rather than resuming",
            resumed.took()
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// An append rewrites the summary and the append receipt beside the journal
    /// and asks the disk to sync neither: both are checked against the journal
    /// before they are trusted, and the append itself syncs nothing, so a sync per
    /// record was only latency on the relay that writes them one at a time.
    #[test]
    fn an_append_rewrites_what_it_derives_without_syncing_it() {
        let root = scratch("derived-unsynced");
        let paths = recorded(&root, "demo", 1);
        let before = RunSummary::of(&paths).expect("the run reads");

        let watch = crate::ledger::disk::watching(None);
        emit(
            &mut Journal::open(&paths),
            PipelineKind::NodeReady,
            Some("ship"),
            "demo",
        );
        let asked = watch.asked();
        drop(watch);

        assert!(
            asked.contains(&crate::ledger::disk::Step::Publish),
            "the append rewrote nothing beside the journal: {asked:?}"
        );
        assert!(
            !asked.iter().any(|step| matches!(
                step,
                crate::ledger::disk::Step::Contents | crate::ledger::disk::Step::Entry
            )),
            "an append asked the disk to sync what it derives: {asked:?}"
        );
        let after = RunSummary::of(&paths).expect("the run reads");
        assert_ne!(
            after, before,
            "the summary did not take the appended record"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A summary that no longer describes the store beside it is refolded.
    ///
    /// Both halves of the stamp, because they catch different things: a record
    /// appended behind the writer's back moves the journal's **length**, and a
    /// store rewritten to the same size — healed of a torn tail, or edited by
    /// hand — moves only its **modification time**.
    #[test]
    fn a_stale_summary_is_refolded_rather_than_served() {
        let root = scratch("stale");
        let paths = recorded(&root, "demo", 6);
        let served = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(served.event_count, 7);

        // A record appended by something that is not this writer: the length
        // moves, and the document no longer describes the store.
        let mut appended = event(PipelineKind::NodeReady, "demo", "other-stream", 0);
        appended.ts = sys::now_rfc3339();
        ledger::append_line(
            &paths.journal(),
            &serde_json::to_string(&appended).expect("a record"),
        )
        .expect("appended");
        let refolded = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(
            refolded.event_count, 8,
            "a summary that predates a record in the store was served anyway"
        );

        // And the same size, rewritten: only the modification time says so.
        let store = std::fs::read(paths.journal()).expect("the store");
        let len = store.len();
        // Far enough ahead that no filesystem's timestamp granularity hides it.
        std::thread::sleep(std::time::Duration::from_millis(1_100));
        std::fs::write(paths.journal(), &store[..len - 1]).expect("a store rewritten in place");
        std::fs::write(paths.journal(), [&store[..len - 1], b"\n"].concat())
            .expect("a store rewritten to its own length");
        assert_eq!(
            std::fs::metadata(paths.journal()).expect("the store").len() as usize,
            len,
            "the rewrite changed the length, so this is not the case under test"
        );
        let served = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(
            (served.journal_len, served.journal_mtime_ms),
            journal_stamp(&paths),
            "a summary written against a store that has since been rewritten was served"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A run that is **still recording** is listed at bounded cost, because the
    /// document is kept current as the store grows rather than written once.
    ///
    /// Several rounds, and after each one both halves: the served row says what
    /// the run now is, and serving it cost what it cost the round before.
    #[test]
    fn a_run_still_recording_stays_current_and_stays_bounded() {
        let root = scratch("growing");
        let paths = a_run(&root, "demo");
        let mut journal = Journal::open(&paths);
        journal
            .emit(
                PipelineKind::RunStarted,
                crate::journal::labels("demo", None),
                crate::journal::payload(&[("plan", json!(plan(&["build"])))]),
            )
            .expect("appended");

        let mut costs = Vec::new();
        let mut written = 1;
        for round in 1..=4 {
            for _ in 0..(round * 500) {
                emit(&mut journal, PipelineKind::NodeReady, Some("build"), "demo");
                written += 1;
            }
            let (row, cost) = cost_of(&paths);
            assert_eq!(
                row.event_count, written,
                "the served summary is behind the store it describes"
            );
            assert_eq!(
                row.last_event_kind.as_deref(),
                Some(PipelineKind::NodeReady.as_str())
            );
            costs.push(cost);
        }
        let (first, last) = (costs[0], costs[costs.len() - 1]);
        assert!(
            last < 2 * first,
            "serving the summary grew with the journal: {costs:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A record that arrives **behind** the newest instant recorded is folded onto
    /// the end of what is folded, and nothing already folded is read again.
    ///
    /// Two producers relay their own timestamps into this store, so a record
    /// landing out of order is a case rather than a hypothetical. The bytes the
    /// writer has already folded are overwritten before it arrives, so a writer
    /// that went back over them to place it would serve a row of nothing.
    #[test]
    fn a_record_stamped_behind_the_newest_instant_is_folded_without_reading_the_store_again() {
        let root = scratch("out-of-order");
        let paths = recorded(&root, "demo", 4);
        let mut journal = Journal::open(&paths);
        let before = RunSummary::of(&paths).expect("the run reads");

        let store = paths.journal();
        // Every byte but the terminators, which an append heals a store back to.
        let held: Vec<u8> = std::fs::read(&store)
            .expect("the run's journal")
            .into_iter()
            .map(|byte| if byte == b'\n' { byte } else { b'#' })
            .collect();
        std::fs::write(&store, &held).expect("the folded bytes are overwritten");

        // A sibling's record, stamped before everything already in the store.
        let mut behind = event(PipelineKind::NodeReady, "demo", "a-sibling", 7);
        behind.source = Source::Agentgraph;
        behind.kind = EventKind("turn-completed".into());
        behind.ts = "2020-01-01T00:00:00.000Z".into();
        behind
            .payload
            .insert("usage".into(), json!({"input_tokens": 11}));
        journal.relay(&behind).expect("relayed");

        let served = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(served.event_count, before.event_count + 1);
        assert_eq!(served.node_counts, before.node_counts);
        assert_eq!(served.last_event_kind.as_deref(), Some("turn-completed"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// A producer that publishes its records out of its own `seq` order.
    ///
    /// Not a hypothetical: `oneagentgraph` relays an `oneharness-session` record
    /// out of band, stamped when the session opened and carrying a `seq` far past
    /// the turn records around it — so one stream arrives `2, 3, 10, 4, 5` with
    /// `10` stamped *before* `5`. The merge orders a stream by its own `seq` and
    /// by nothing else, so `10` belongs after `5` however it is stamped, and
    /// there is no instant a state folding forward can hold it at. What the
    /// writer does is read the store again — and what this holds is that it does,
    /// by holding its row equal to the fold's.
    ///
    /// **Both ways the record can be reached**, because they are caught by
    /// different readings and only one of them was: the out-of-order `seq` can
    /// arrive while the instant it belongs behind is still open, and it can
    /// arrive after something else has already closed that instant.
    #[test]
    fn a_producer_publishing_out_of_its_own_seq_order_leaves_one_account_not_two() {
        let root = scratch("out-of-seq");
        // The stream, exactly as it arrives, and then the same stream with a
        // record of *another* producer closing the instant in between.
        let closed_by_another = |also: bool| -> Vec<(&'static str, u64, &'static str, bool)> {
            let mut relayed = vec![
                ("a-sibling", 2, "turn-activity", false),
                ("a-sibling", 3, "turn-message", false),
                // The record out of `seq` order, and one that means something: it
                // opens the judge side's turn, so where it is folded decides
                // whose the run's last stretch of clock is.
                ("a-sibling", 10, "member-started", true),
                ("a-sibling", 4, "turn-completed", false),
            ];
            if also {
                relayed.push(("b-sibling", 0, "turn-activity", false));
            }
            relayed.push(("a-sibling", 5, crate::report::MEMBER_SETTLED, false));
            relayed
        };

        for (run, relayed) in [
            ("still-open", closed_by_another(false)),
            ("already-closed", closed_by_another(true)),
        ] {
            let paths = a_run(&root, run);
            let mut engine = Journal::open(&paths);
            engine
                .emit(
                    PipelineKind::RunStarted,
                    crate::journal::labels(run, None),
                    crate::journal::payload(&[("plan", json!(plan(&["build"])))]),
                )
                .expect("appended");
            emit(
                &mut engine,
                PipelineKind::NodeDispatched,
                Some("build"),
                run,
            );

            let mut relay = Journal::open(&paths);
            let base = sys::now_millis();
            let instant = sys::rfc3339_from_millis(base);
            let later = sys::rfc3339_from_millis(base + 5);
            for (stream, seq, kind, judge) in relayed {
                let mut record = event(PipelineKind::NodeReady, run, stream, seq);
                record.source = Source::Agentgraph;
                record.kind = EventKind(kind.into());
                // The two records past the burst are stamped at the later
                // instant; everything in the burst shares the first one.
                record.ts = if seq == 5 || stream == "b-sibling" {
                    later.clone()
                } else {
                    instant.clone()
                };
                if judge {
                    record.payload.insert("role".into(), json!("judge"));
                }
                relay.relay(&record).expect("relayed");
            }
            // Far enough after that the span the run's clock ends on is a real
            // one: the record out of `seq` order is stamped *before* the one
            // merged in front of it, so where the two orders leave the clock is
            // where they differ — and a span of nought would hide it.
            std::thread::sleep(std::time::Duration::from_millis(30));
            emit(&mut engine, PipelineKind::NodeSettled, Some("build"), run);

            let served = RunSummary::of(&paths).expect("the run reads");
            std::fs::remove_file(paths.summary()).expect("the document");
            assert_eq!(
                served,
                RunSummary::of(&paths).expect("the run folds"),
                "on '{run}' a producer's out-of-order `seq` left the maintained row \
                 and the folded row apart"
            );
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// Two writers on one run's journal, which is the ordinary shape of a run
    /// being driven: the relay thread appends the observer's envelopes while the
    /// engine thread appends the graph's.
    ///
    /// Both keep the document current, and neither re-reads the store to do it.
    /// Reading the store again per append is the obvious answer to "somebody
    /// else appended", and it makes recording a run quadratic in its own length
    /// — which is the cost this document exists to remove, reintroduced at the
    /// writer.
    #[test]
    fn two_writers_on_one_journal_keep_the_summary_current_without_rereading_the_store() {
        let root = scratch("two-writers");
        let paths = recorded(&root, "demo", 400);
        let store = std::fs::metadata(paths.journal()).expect("a store").len();

        let mut engine = Journal::open(&paths);
        let mut relay = Journal::open(&paths);
        let before = ledger::bytes_read();
        const ROUNDS: usize = 40;
        for nth in 0..ROUNDS {
            emit(&mut engine, PipelineKind::NodeReady, Some("build"), "demo");
            let mut relayed = event(PipelineKind::NodeReady, "demo", "a-sibling", nth as u64);
            relayed.source = Source::Agentgraph;
            relayed.kind = EventKind("turn-completed".into());
            relay.relay(&relayed).expect("relayed");
        }
        let maintaining = ledger::bytes_read() - before;
        // Reading the store again for each of these would cost the store's whole
        // length every time. What keeping the document current may cost is the
        // tails that arrived, plus the launch record each row's attribution is
        // read from — both real reads, and neither proportional to the run's
        // length. The bound rules out the one that is proportional to both.
        let rereading = store * (ROUNDS as u64) * 2;
        assert!(
            maintaining * 4 < rereading,
            "keeping the document current across {} interleaved appends read {maintaining} \
             bytes, against {rereading} for reading a store of {store} again each time: \
             the writer is re-reading what it already holds",
            ROUNDS * 2
        );

        // And what it kept is what the store says: the two accounts of a run
        // written by two processes at once are still one account.
        let served = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(served.event_count as usize, 401 + ROUNDS * 2);
        std::fs::remove_file(paths.summary()).expect("the document");
        assert_eq!(
            served,
            RunSummary::of(&paths).expect("the run folds"),
            "two writers left the maintained row and the folded row apart"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A bounded listing names the roots it could not read, on the same terms
    /// the folding survey does.
    #[test]
    fn a_listing_reports_the_roots_it_could_not_read() {
        let root = scratch("listing");
        recorded(&root, "readable", 3);
        recorded(&root, "also-readable", 3);
        std::fs::create_dir_all(root.join("half-written")).expect("a run root with no launch");

        let listing = Listing::of(&root);
        let named: Vec<&str> = listing
            .summaries
            .iter()
            .map(|row| row.run_id.as_str())
            .collect();
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(named.contains(&"readable"));
        let survey = crate::views::Survey::of(&root);
        assert_eq!(
            listing
                .skipped
                .iter()
                .map(|root| (root.path.clone(), root.reason.clone()))
                .collect::<Vec<_>>(),
            survey
                .skipped
                .iter()
                .map(|root| (root.path.clone(), root.reason.clone()))
                .collect::<Vec<_>>(),
            "the bounded listing and the survey report different refusals"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// The checked-in shape of a document at [`SUMMARY_SCHEMA_VERSION`].
    ///
    /// Read rather than restated: this is the wire a consumer parses, and the
    /// only thing that stops a field being renamed, an absence becoming a zero,
    /// or the version moving without anyone deciding to move it.
    const GOLDEN: &str = include_str!("../tests/golden/run-summary-v11.json");

    /// The documents earlier builds wrote, kept exactly as those builds wrote them.
    ///
    /// What proves each growth is a version and not a quiet widening: a real
    /// schema 1 document, which the bounded listing's build grew five fields past,
    /// and a real schema 2 document, which carries no answer to whether a driver
    /// let go of its run — a real schema 3 document, written by a build that did
    /// not read a stated landing as the node's landing — and a real schema 4
    /// document, written by a build whose `stop_recorded` outlived the adoption
    /// that answered it — a real schema 5 document, which carries no plan
    /// name — and a real schema 6 document, which carries no answer to where
    /// the run's oneharness sessions are — and a real schema 7 document, which
    /// carries no answer to whether its run was driven under the closure rule —
    /// and a real schema 8 document, which carries no answer to which human
    /// actions wait — and a real schema 9 document, which carries no answer to
    /// where a kept branch is. The reader below has to refuse all nine rather
    /// than read any as one of its own.
    const GOLDEN_EARLIER: [(u32, &str); 10] = [
        (1, include_str!("../tests/golden/run-summary-v1.json")),
        (2, include_str!("../tests/golden/run-summary-v2.json")),
        (3, include_str!("../tests/golden/run-summary-v3.json")),
        (4, include_str!("../tests/golden/run-summary-v4.json")),
        (5, include_str!("../tests/golden/run-summary-v5.json")),
        (6, include_str!("../tests/golden/run-summary-v6.json")),
        (7, include_str!("../tests/golden/run-summary-v7.json")),
        (8, include_str!("../tests/golden/run-summary-v8.json")),
        (9, include_str!("../tests/golden/run-summary-v9.json")),
        (10, include_str!("../tests/golden/run-summary-v10.json")),
    ];

    /// The document the golden pins, built through the types.
    ///
    /// Every absence policy the launch record establishes is on it at least
    /// once, because the wire is where an absence either survives or becomes a
    /// zero: this run's record named no host, no pid, no stamp, and no launch
    /// instant, and it is the record 141 roots on one host actually hold.
    fn golden() -> RunSummary {
        RunSummary {
            schema_version: SUMMARY_SCHEMA_VERSION,
            run_id: "golden".into(),
            last_write_at: Some(1_786_000_000_000),
            last_event_kind: Some("node-settled".into()),
            event_count: 42,
            node_counts: BTreeMap::from([("done".to_string(), 2), ("failed".to_string(), 1)]),
            stop_recorded: false,
            graph_complete: true,
            decisions_pending: 0,
            surfaces_queued: 2,
            surfaces_read: 1,
            awaiting_human_action: false,
            labels: BTreeMap::new(),
            group: Some("plans:golden".into()),
            launched_by: None,
            project: "plans:golden".into(),
            name: Some("Golden".into()),
            launcher: "claude-code".into(),
            // Unattributed: the launch record named no session, which is the
            // `[unknown]` owner every view has always printed for one.
            session: String::new(),
            started_at: None,
            pid: None,
            host: None,
            started: None,
            let_go_by: Some(
                crate::projection::DriverClaim::of_stream("golden-host-4242")
                    .expect("the golden stream names a driver"),
            ),
            // Driven under the closure rule, closed by a completion request, and
            // re-opened once before it: all three present, so none of the three
            // names can move without the version.
            owed_until_closed: true,
            completion_requested: true,
            reopened_at: Some(1_785_999_000_000),
            timing: serde_json::from_str(include_str!("../tests/golden/telemetry-v2.json"))
                .expect("the telemetry golden reads back into the types"),
            oneharness_sessions: Some(PathBuf::from("/runs/golden/oneharness-sessions.jsonl")),
            // Nothing parked, which is an absent key rather than an empty list on
            // the wire.
            parked: Vec::new(),
            // One action waiting, so the key is on the wire and cannot move
            // without the version.
            waiting: vec!["approve".into()],
            judge_rejected: vec!["publish".into()],
            landings: BTreeMap::from([
                // Observed landed, and with nothing to ask again about: a base
                // does not stop carrying what it carries.
                (
                    "build".to_string(),
                    NodeLanding {
                        landing: "landed".into(),
                        branch: None,
                        repo: None,
                        drafted: false,
                    },
                ),
                // The inputs to the question, not its answer.
                (
                    "publish".to_string(),
                    NodeLanding {
                        landing: "unlanded".into(),
                        branch: Some("onepipeline/golden".into()),
                        repo: Some("nickderobertis/onepipeline".into()),
                        drafted: false,
                    },
                ),
            ]),
            // One node that kept its branch, so the key and each of its fields are
            // on the wire and cannot move without the version.
            preserved: BTreeMap::from([(
                "spike".to_string(),
                NodePreserved {
                    outcome: "preserved".into(),
                    branch: Some("onepipeline/spike".into()),
                    head: Some("0123456789abcdef0123456789abcdef01234567".into()),
                    remote: Some("pushed".into()),
                },
            )]),
            journal_len: 8_192,
            journal_mtime_ms: 1_786_000_000_100,
        }
    }

    #[test]
    fn a_schema_11_document_is_the_shape_the_golden_pins() {
        let rendered = serde_json::to_string_pretty(&golden()).expect("it serialises");
        assert_eq!(
            rendered.trim(),
            GOLDEN.trim(),
            "the summary document changed shape. If that was deliberate, bump \
             SUMMARY_SCHEMA_VERSION and update tests/golden/run-summary-v11.json together"
        );
    }

    /// A summary holding a label value past 64 characters: version 11's shape at 12.
    const GOLDEN_LONG_LABEL: &str = include_str!("../tests/golden/run-summary-v12.json");

    #[test]
    fn a_schema_12_document_is_the_golden_and_is_what_a_long_label_writes() {
        let long = BTreeMap::from([("parent".to_string(), "r".repeat(255))]);
        assert_eq!(
            summary_version_for(&long, None),
            SUMMARY_LONG_LABEL_SCHEMA_VERSION
        );
        assert_eq!(
            summary_version_for(
                &BTreeMap::from([("parent".to_string(), "r".repeat(64))]),
                None
            ),
            SUMMARY_SCHEMA_VERSION
        );
        let pinned = RunSummary {
            schema_version: summary_version_for(&long, None),
            labels: long,
            ..golden()
        };
        assert_eq!(
            serde_json::to_string_pretty(&pinned)
                .expect("it serialises")
                .trim(),
            GOLDEN_LONG_LABEL.trim(),
            "the version-12 summary changed shape. If that was deliberate, bump its version \
             and update tests/golden/run-summary-v12.json together"
        );
        let read: RunSummary = serde_json::from_str(GOLDEN_LONG_LABEL).expect("12 reads");
        assert_eq!(read, pinned);
    }

    /// A summary of a run another run's node started.
    const GOLDEN_LAUNCHED_BY: &str = include_str!("../tests/golden/run-summary-v13.json");

    #[test]
    fn a_schema_13_document_is_the_golden_and_is_what_a_launching_run_writes() {
        let launched_by = Some(LaunchedBy {
            run_id: "parent".into(),
            node_id: Some("spikes".into()),
        });
        let pinned = RunSummary {
            schema_version: summary_version_for(&BTreeMap::new(), launched_by.as_ref()),
            launched_by,
            ..golden()
        };
        assert_eq!(pinned.schema_version, SUMMARY_LAUNCHED_BY_SCHEMA_VERSION);
        assert_eq!(
            serde_json::to_string_pretty(&pinned)
                .expect("it serialises")
                .trim(),
            GOLDEN_LAUNCHED_BY.trim(),
            "the version-13 summary changed shape. If that was deliberate, bump its version \
             and update tests/golden/run-summary-v13.json together"
        );
        let read: RunSummary = serde_json::from_str(GOLDEN_LAUNCHED_BY).expect("13 reads");
        assert_eq!(read, pinned);
    }

    /// The document a build before the bounded listing wrote is **refused**.
    ///
    /// The whole compatibility statement, exercised on a real document rather
    /// than on a number: schema 1 carries none of the five fields a listing
    /// answers a row out of, so reading it as one of this build's would report a
    /// run with no observer, nothing parked, nothing a judge turned down, and
    /// nothing outstanding — every one of them an absence standing in for a fact
    /// nobody recorded. A refusal costs a fold and nothing else.
    #[test]
    fn the_documents_earlier_builds_wrote_are_refused_rather_than_read() {
        for (version, earlier) in GOLDEN_EARLIER {
            let refused = serde_json::from_str::<RunSummary>(earlier).expect_err("it is refused");
            assert!(
                refused
                    .to_string()
                    .contains(&format!("schema_version {version}")),
                "the refusal does not name the version it met: {refused}"
            );
        }
    }

    #[test]
    fn a_schema_10_document_round_trips_and_a_version_this_build_does_not_read_is_refused() {
        let read: RunSummary =
            serde_json::from_str(GOLDEN).expect("the golden reads back into the types");
        assert_eq!(read, golden());
        // Every absence survives the round trip as an absence, which is the one
        // thing the wire can quietly turn into a measurement.
        assert_eq!(read.started_at, None);
        assert_eq!(read.pid, None);
        assert_eq!(read.host, None);
        assert_eq!(read.started, None);
        assert!(read.session.is_empty());
        assert!(read.parked.is_empty());
        // And the one field a listing must never read as a stored verdict is on
        // the wire as the inputs it is decided from.
        assert_eq!(read.landings["build"].branch, None);
        assert_eq!(
            read.landings["publish"].branch.as_deref(),
            Some("onepipeline/golden")
        );

        // And a document from a schema this build does not read is refused
        // rather than read as one it does — which is a run that folds, not a run
        // that vanishes.
        let mut later: serde_json::Value = serde_json::from_str(GOLDEN).expect("it parses");
        later["schema_version"] = json!(SUMMARY_LAUNCHED_BY_SCHEMA_VERSION + 1);
        let refused = serde_json::from_value::<RunSummary>(later).expect_err("it is refused");
        assert!(
            refused.to_string().contains("schema_version"),
            "the refusal does not name the version: {refused}"
        );
    }

    /// A run whose summary is a version this build does not read folds, and the
    /// fold replaces the document it could not read.
    #[test]
    fn a_summary_from_a_schema_this_build_does_not_read_folds_rather_than_vanishes() {
        let root = scratch("later-schema");
        let paths = recorded(&root, "demo", 5);
        let mut document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(paths.summary()).expect("the document"))
                .expect("a summary");
        document["schema_version"] = json!(SUMMARY_LAUNCHED_BY_SCHEMA_VERSION + 1);
        std::fs::write(paths.summary(), document.to_string()).expect("a later build's summary");

        let served = RunSummary::of(&paths).expect("the run reads");
        assert_eq!(served.schema_version, SUMMARY_SCHEMA_VERSION);
        assert_eq!(served.event_count, 6);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The closeout seal writes a document that accounts for the journal as it
    /// stands, whatever the incremental writers left.
    ///
    /// The state staged is the one the seal exists for and no offline journey
    /// can reach: a record on the file that no document followed — what one of
    /// two maintainers over one journal leaves when its write lands after the
    /// other's append. Before the seal the document is behind the journal; after
    /// it the document is current and records the settlement, and the listing
    /// serves it without a fold.
    #[test]
    fn the_seal_leaves_a_document_current_for_the_journal_as_it_stands() {
        let root = scratch("sealed");
        let paths = recorded(&root, "demo", 2);
        let mut journal = Journal::open(&paths);
        emit(
            &mut journal,
            PipelineKind::NodeSettled,
            Some("build"),
            "demo",
        );
        emit(
            &mut journal,
            PipelineKind::NodeSettled,
            Some("ship"),
            "demo",
        );
        let stray = event(PipelineKind::PlannerSurfaced, "demo", "another-writer", 0);
        let line = serde_json::to_string(&stray).expect("a record");
        ledger::append_line_healed(&paths.journal(), &line).expect("appended");
        let behind: RunSummary =
            serde_json::from_str(&std::fs::read_to_string(paths.summary()).expect("the document"))
                .expect("a summary");
        assert_ne!(
            (behind.journal_len, behind.journal_mtime_ms),
            journal_stamp(&paths),
            "the staged document is not behind its journal, so the seal has nothing to prove"
        );

        seal(&paths);

        let sealed: RunSummary =
            serde_json::from_str(&std::fs::read_to_string(paths.summary()).expect("the document"))
                .expect("a summary");
        assert_eq!(
            (sealed.journal_len, sealed.journal_mtime_ms),
            journal_stamp(&paths)
        );
        assert!(sealed.graph_complete, "{sealed:?}");
        assert_eq!(sealed.event_count, 6);
        let (served, bytes) = cost_of(&paths);
        assert_eq!(served, sealed);
        let documents = [paths.summary(), paths.aim()]
            .map(|path| std::fs::metadata(path).expect("a derived document").len());
        assert_eq!(
            bytes,
            documents.iter().sum::<u64>(),
            "the sealed document was folded rather than served"
        );
        use crate::verbs::{LabelGroup, LabelKey, LabelRequest, LabelValue};
        let labels = BTreeMap::from([(
            LabelKey::try_from("kind".to_owned()).unwrap(),
            LabelValue::try_from("spikes".to_owned()).unwrap(),
        )]);
        let cached = std::fs::read(paths.summary()).unwrap();
        crate::verbs::label(
            &paths,
            LabelRequest {
                labels: &labels,
                unlabel: &[],
                group: LabelGroup::Clear,
                force: false,
                launcher: "test",
                session: "a-session",
            },
        )
        .expect("the public label verb writes an overlay");
        let (effective, bytes) = cost_of(&paths);
        assert_eq!(effective.labels["kind"], "spikes");
        assert_eq!(effective.group, None);
        assert_eq!(bytes, documents.iter().sum::<u64>() + std::fs::metadata(paths.dir.join("labels.json")).unwrap().len(),
            "a cache hit must read only summary.json, aim.json and labels.json, never launch.json or the journal");
        assert_eq!(
            std::fs::read(paths.summary()).unwrap(),
            cached,
            "serving an overlay must not cache its effective values as launch inputs"
        );

        std::fs::remove_dir_all(&root).ok();
    }

    /// One record of a run's own, built by hand where the writer's own stream
    /// would not do — a relayed record, or one stamped out of order.
    fn event(kind: PipelineKind, run: &str, stream: &str, seq: u64) -> Envelope {
        Envelope {
            v: ENVELOPE_VERSION,
            ts: sys::now_rfc3339(),
            stream: stream.to_string(),
            seq,
            source: Source::Pipeline,
            kind: EventKind(kind.as_str().into()),
            dimensions: Default::default(),
            labels: Labels {
                run_id: Some(run.to_string()),
                node: Some("build".into()),
                ..Labels::default()
            },
            payload: crate::journal::payload(&[("status", json!("done"))]),
            artifacts: Vec::new(),
        }
    }
}
