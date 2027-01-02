//! The live human-item store: the host-owned journal every item is recorded in,
//! the read index that keeps a warm list from replaying it, and the actions.
//!
//! **The journal is the authority.** `human-items/events.ndjson` beneath the runs
//! root holds one existing journal envelope per item event, on one host stream
//! whose `seq` is allocated under the journal's append lock — the same lock every
//! appender takes — so two processes raising or resolving at once are serialized
//! rather than one lost. A mutation is acknowledged only after its record has
//! been synced; a record the host would not keep is refused out loud.
//!
//! **The index is a cache of the journal, never a second source.** It records the
//! byte position it has folded to and a digest of the record that ends there and
//! of the record that begins the file; a journal replaced, truncated or rewritten
//! under it fails one of those and the index is rebuilt from the journal. An index
//! that is missing, of another version, or whose checksum does not hold is
//! likewise rebuilt — never trusted and never silently partial. A trailing record
//! with no terminator is one a writer is still writing: it is left for the next
//! read rather than parsed or cut.
//!
//! The run DAGs a blocked-step summary is computed from are cached in the same
//! index, each keyed to its own run journal's length and final bytes, under the
//! run's own key: a host stream and a run cannot collide because they are kept in
//! different maps.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    HumanItem, HumanItemAction, HumanItemBatchAnswer, HumanItemBatchReceipt, HumanItemBatchRefused,
    HumanItemBlock, HumanItemBlocked, HumanItemBlockedPlan, HumanItemDetail, HumanItemEventAction,
    HumanItemEventBatch, HumanItemEventBy, HumanItemEventPayload, HumanItemFilter,
    HumanItemHistoryEntry, HumanItemInput, HumanItemKind, HumanItemNode, HumanItemReceipt,
    HumanItemRefusal, HumanItemResolution, HumanItemState, HumanItemView, Priority, JOURNAL_PATH,
};
use crate::event::{Envelope, Source, ENVELOPE_VERSION};

/// The one stream every host human-item event is written on.
pub(crate) const STREAM: &str = "human-items";
/// The read index's own format version; any other is rebuilt. Version 2 keeps
/// each item's history beside it; version 3 keeps how each run's nodes settled and
/// how the run ended, which expiry conditions are read off.
const INDEX_VERSION: u32 = 3;
/// How much of a run journal's end its cache key digests.
const RUN_TAIL: u64 = 512;
/// The reason every item a run's end retires carries.
pub const RUN_ENDED: &str = "the run ended";
/// The definitive host outages the engine raises an item for, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostCondition {
    /// The human-item journal's filesystem has no space.
    JournalNoSpace,
    /// A dispatch found no space to start in.
    DispatchNoSpace,
    /// Every identity of a dispatched side was refused definitively.
    IdentitiesRefused,
}

impl HostCondition {
    /// The word its items' dedup keys and probe records name it by.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::JournalNoSpace => "journal-no-space",
            Self::DispatchNoSpace => "dispatch-no-space",
            Self::IdentitiesRefused => "identities-refused",
        }
    }
}

/// The host condition the journal running out of space raises.
pub(crate) const JOURNAL_NO_SPACE: HostCondition = HostCondition::JournalNoSpace;
/// The host condition a dispatch refused for want of space raises.
pub(crate) const DISPATCH_NO_SPACE: HostCondition = HostCondition::DispatchNoSpace;
/// The host condition every identity of a dispatched side being refused raises.
pub(crate) const IDENTITIES_REFUSED: HostCondition = HostCondition::IdentitiesRefused;
/// How often an identity outage is probed, at most.
const IDENTITY_PROBE_EVERY_MS: u64 = 10_000;
/// The dedup-key prefixes only the engine raises under: a run's human step, a
/// configured phase, and a host condition.
const ENGINE_KEYS: [&str; 3] = ["run:", super::phases::PHASE_PREFIX, HOST_CONDITION_PREFIX];
/// The dedup-key prefix of every host condition item, followed by the condition.
pub const HOST_CONDITION_PREFIX: &str = "host:";
/// The environment variable naming a file a read appends its telemetry line to.
pub const TELEMETRY_ENV: &str = "ONEPIPELINE_HUMAN_ITEMS_TELEMETRY";

/// What resolving an item as its approval consults: `None` to record it, a
/// replacement when the reference moved on, or a refusal.
pub(crate) type Approve<'a> =
    dyn FnMut(&HumanItem, &Actor) -> Result<Option<HumanItemInput>, HumanItemRefusal> + 'a;

fn conflict(reason: impl Into<String>) -> HumanItemRefusal {
    HumanItemRefusal::Conflict {
        reason: reason.into(),
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The stable, host-unique item id a dedup key names: the same key always
/// mints the same id, so a raise retried after a crash finds its own item.
pub fn item_id_for(dedup_key: &str) -> String {
    format!("hi-{}", &hex(dedup_key.as_bytes())[..20])
}

/// Who an action was taken by: the human directly, or a manager session
/// recording the human's chat input on their behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
// llmlint: ignore-block[invalid_states_unrepresentable] the approved resolution records `actor` and `on_behalf_of` as strings on the published HumanItemResolution; this carries exactly those two values to it, minted only by `from_environment` (a nonblank session and login) and the engine's own `engine` actor.
pub struct Actor {
    /// Who took the action.
    pub actor: String,
    /// The human a manager acted for, when one did.
    pub on_behalf_of: Option<String>,
    /// Whose words the action is: the manager's own, or the user's relayed.
    pub provenance: super::Provenance,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl Actor {
    /// The actor this process acts as: a manager session when
    /// `ONEPIPELINE_LAUNCHER_SESSION` names one, acting on behalf of the login
    /// user; otherwise the login user directly.
    pub fn from_environment() -> Self {
        let user = ["USER", "USERNAME", "LOGNAME"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
            .unwrap_or_else(|| "operator".to_owned());
        match std::env::var(crate::sys::LAUNCHER_SESSION_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            Some(session) => Self {
                actor: format!("session:{session}"),
                on_behalf_of: Some(format!("user:{user}")),
                provenance: super::Provenance::Manager,
            },
            None => Self {
                actor: format!("user:{user}"),
                on_behalf_of: None,
                provenance: super::Provenance::Manager,
            },
        }
    }
}

// llmlint: ignore-block[invalid_states_unrepresentable] the private read index's cache of a run's DAG, rebuilt from the run journal through `checkpoint::current` whenever its key moves and checksummed with the index; its ids are the graph's own validated node ids and the run's launch project, and the two flags are what the derivation read off the node's kind and status.
/// One node of a run's DAG as the blocked-step derivation reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DagNode {
    pub id: String,
    pub title: String,
    pub deps: Vec<String>,
    pub human: bool,
    /// Not yet dispatched: pending, ready, waiting or blocked.
    pub undispatched: bool,
    /// The node's settlement, once it has one.
    pub settled: Option<super::expiry::Settlement>,
}

/// One run's DAG, cached under its journal's position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunDag {
    journal_len: u64,
    tail: String,
    pub plan: String,
    pub nodes: Vec<DagNode>,
    /// How the run ended, once it has.
    pub ending: Option<super::expiry::Ending>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Where the index's fold of the host journal stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    consumed: u64,
    records: u64,
    next_seq: u64,
    head: String,
    tail: String,
    tail_len: u64,
}

/// The read index: private, versioned, checksummed and rebuildable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u32,
    journal: Position,
    items: BTreeMap<String, HumanItem>,
    events: BTreeMap<String, String>,
    /// Every item's history, oldest first, folded with the item: what a detail
    /// read serves without reading the journal again.
    histories: BTreeMap<String, Vec<HumanItemHistoryEntry>>,
    runs: BTreeMap<String, RunDag>,
    checksum: String,
}

impl Index {
    fn sealed(mut self) -> Self {
        self.checksum = String::new();
        let body = serde_json::to_vec(&self).unwrap_or_default();
        self.checksum = hex(&body);
        self
    }
    fn intact(&self) -> bool {
        let mut copy = self.clone();
        copy.checksum = String::new();
        let body = serde_json::to_vec(&copy).unwrap_or_default();
        self.version == INDEX_VERSION && hex(&body) == self.checksum
    }
}

/// How a read reached its state, for the telemetry a budget reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadMode {
    /// Nothing new: the index answered alone.
    Warm,
    /// Only records appended past the index were read.
    Tail,
    /// The index was absent or untrustworthy and the journal was replayed.
    Cold,
}

/// What one read cost, recorded per process for the human-items budget.
#[derive(Debug, Clone, Serialize)]
pub struct ReadTelemetry {
    /// Warm, tail or cold.
    pub mode: ReadMode,
    /// Why a cold read was cold, where it was.
    pub rebuilt_because: Option<String>,
    /// Host journal records folded by this read.
    pub item_events_replayed: u64,
    /// Host journal bytes folded by this read.
    pub item_bytes_replayed: u64,
    /// Run journals whose DAG this read derived again.
    pub runs_rederived: u64,
    /// Run journal records folded to derive them.
    pub run_events_replayed: u64,
    /// Runs discovered under the root.
    pub runs_discovered: u64,
    /// Discovered runs whose blocked steps could not be derived, each reported
    /// on stderr and left uncounted rather than served from a stale cache.
    pub runs_unreadable: u64,
    /// Milliseconds spent discovering runs and checking their cache keys, the
    /// rederivation of any run excluded (it is replay).
    pub discovery_ms: f64,
    /// Milliseconds spent replaying journals.
    pub replay_ms: f64,
    /// Milliseconds spent reading and writing the index.
    pub index_io_ms: f64,
    /// Milliseconds spent computing blocked work.
    pub blocker_ms: f64,
    /// Why the caught-up index could not be written back, where it could not.
    pub index_unwritten: Option<String>,
    /// Milliseconds spent sweeping expiry conditions, the checks it ran included.
    pub sweep_ms: f64,
    /// Expiry conditions the sweep read.
    pub conditions_evaluated: u64,
    /// Checks the sweep ran.
    pub checks_run: u32,
}

impl ReadTelemetry {
    fn new() -> Self {
        Self {
            mode: ReadMode::Warm,
            rebuilt_because: None,
            item_events_replayed: 0,
            item_bytes_replayed: 0,
            runs_rederived: 0,
            run_events_replayed: 0,
            runs_discovered: 0,
            runs_unreadable: 0,
            discovery_ms: 0.0,
            replay_ms: 0.0,
            index_io_ms: 0.0,
            blocker_ms: 0.0,
            index_unwritten: None,
            sweep_ms: 0.0,
            conditions_evaluated: 0,
            checks_run: 0,
        }
    }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// What one approval's authority answered, asked before the journal's lock is taken so that
/// no other writer waits for it.
struct Asked {
    /// The item as it was asked about.
    item: HumanItem,
    actor: Actor,
    answer: Answered,
}

/// What an item's authority did when it was asked to approve it.
enum Answered {
    /// Nothing: the item names no approval, and is completed as it stands.
    Unasked,
    /// It recorded the approval, which is owed an undo where the item does not take it.
    Approved,
    /// It holds another version than the item names, which this task asks for.
    Replaced(Box<HumanItemInput>),
    Refused(HumanItemRefusal),
}

impl Asked {
    fn of(config: &super::config::EffectiveConfig, item: HumanItem, actor: &Actor) -> Self {
        Self {
            answer: match super::approval::complete(config, &item, actor) {
                Ok(None) if item.approval.is_some() => Answered::Approved,
                Ok(None) => Answered::Unasked,
                Ok(Some(replacement)) => Answered::Replaced(Box::new(replacement)),
                Err(why) => Answered::Refused(why),
            },
            item,
            actor: actor.clone(),
        }
    }
}

/// What the authority said of `item`, judged under the journal's lock: an item that is not
/// what it was asked about is refused, and nothing is recorded as approved.
fn asked_of(asked: &[Asked], item: &HumanItem) -> Result<Option<HumanItemInput>, HumanItemRefusal> {
    let Some(one) = asked.iter().find(|one| same_request(&one.item, item)) else {
        return Err(conflict(format!(
            "{} changed while its approval was being asked for, so nothing was approved: read it \
             again",
            item.id
        )));
    };
    match &one.answer {
        Answered::Unasked | Answered::Approved => Ok(None),
        Answered::Replaced(replacement) => Ok(Some(HumanItemInput::clone(replacement))),
        Answered::Refused(why) => Err(why.clone()),
    }
}

/// Whether two readings of an item ask a person the same thing: all of it but where the
/// board holds its copy and when it was last written.
fn same_request(asked: &HumanItem, now: &HumanItem) -> bool {
    let plain = |item: &HumanItem| HumanItem {
        tracker: None,
        updated_at: String::new(),
        ..item.clone()
    };
    plain(asked) == plain(now)
}

/// The item an approving or reopening action names, and the choice it makes.
fn named(action: &HumanItemAction) -> (&str, Option<&str>) {
    match action {
        HumanItemAction::Answer { id, choice, .. } => (id, choice.as_deref()),
        HumanItemAction::Complete { id, .. } | HumanItemAction::Reopen { id, .. } => (id, None),
        _ => ("", None),
    }
}

/// The kind of item `action` may ask an authority about: none for a reopening, which asks
/// for its undo itself, and for an action that is refused whatever the item is.
fn asks(action: &HumanItemAction) -> Option<HumanItemKind> {
    match action {
        HumanItemAction::Answer {
            choice,
            text,
            actor,
            ..
        } => (!actor.trim().is_empty()
            && super::answer_refusal(choice.as_deref(), text.as_deref()).is_none())
        .then_some(HumanItemKind::Question),
        HumanItemAction::Complete { actor, .. } => {
            (!actor.trim().is_empty()).then_some(HumanItemKind::Task)
        }
        _ => None,
    }
}

/// Who takes an approving or reopening action.
fn acting(action: &HumanItemAction) -> Actor {
    match action {
        HumanItemAction::Answer {
            actor,
            on_behalf_of,
            provenance,
            ..
        }
        | HumanItemAction::Complete {
            actor,
            on_behalf_of,
            provenance,
            ..
        }
        | HumanItemAction::Reopen {
            actor,
            on_behalf_of,
            provenance,
            ..
        } => Actor {
            actor: actor.clone(),
            on_behalf_of: on_behalf_of.clone(),
            provenance: *provenance,
        },
        _ => Actor::from_environment(),
    }
}

/// A refusal's own words.
fn reason_of(refusal: &HumanItemRefusal) -> String {
    match refusal {
        HumanItemRefusal::Conflict { reason } => reason.clone(),
        other => other.to_string(),
    }
}

/// A failure reading or writing the store, carried as the typed refusal every
/// caller already handles.
fn storage(what: &str, path: &Path, error: impl std::fmt::Display) -> HumanItemRefusal {
    conflict(format!(
        "the human-item store could not {what} {}: {error}",
        path.display()
    ))
}

/// The live human-item store under one runs root, acting under one effective
/// configuration.
#[derive(Debug, Clone)]
pub struct HumanItems {
    root: PathBuf,
    config: super::config::EffectiveConfig,
    /// Where the store `task_source` names is configured from: the checkout a
    /// command runs in, or a run's launch directory.
    dir: PathBuf,
}

/// The state a read or a write works from: every item, every run DAG, and the last
/// run of each item's checks.
pub(crate) struct Snapshot {
    pub items: BTreeMap<String, HumanItem>,
    events: BTreeMap<String, String>,
    histories: BTreeMap<String, Vec<HumanItemHistoryEntry>>,
    pub runs: BTreeMap<String, RunDag>,
    checks: BTreeMap<String, Vec<super::HumanItemCheckStatus>>,
}

/// Which run DAGs a read brings up to their journals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runs {
    /// None: what a driver's pass reads the items alone for.
    None,
    /// Every run under the root: what a listing counts blocked work over.
    All,
    /// The runs an open item's expiry condition names: what a sweep alone reads.
    Referenced,
}

impl HumanItems {
    /// The store under `root`, the runs root this process reads and writes,
    /// acting under `config` — one the effective loader produced and validated.
    pub(crate) fn at(root: impl Into<PathBuf>, config: super::config::EffectiveConfig) -> Self {
        Self {
            root: root.into(),
            config,
            dir: std::env::current_dir().unwrap_or_default(),
        }
    }

    /// This store, projecting through the plan store configured from `dir`.
    #[must_use]
    pub fn in_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = dir.into();
        self
    }

    /// The store under `root` for a consumer working in `dir`: the effective
    /// configuration for `dir` is loaded, and a configuration that does not
    /// enable human items is refused as unavailable.
    ///
    /// # Errors
    ///
    /// [`HumanItemRefusal::Unavailable`] when disabled, and a conflict naming
    /// the file when the configuration is malformed.
    pub fn open(root: impl Into<PathBuf>, dir: &Path) -> Result<Self, HumanItemRefusal> {
        let config = super::config::effective(dir).map_err(conflict)?;
        if !config.human_items.enabled {
            return Err(HumanItemRefusal::Unavailable);
        }
        Ok(Self::at(root, config).in_dir(dir))
    }

    /// The effective configuration this store acts under.
    pub fn config(&self) -> &super::config::EffectiveConfig {
        &self.config
    }

    /// `session` and the runs and plans it owns: every run under this root
    /// whose launch record names it, judged as the run views judge `[mine]`. A
    /// run whose launch record cannot be read is nobody's here, as it is there.
    pub(crate) fn asker(&self, session: String) -> super::present::Asker {
        let mut asker = super::present::Asker {
            session,
            ..Default::default()
        };
        for paths in crate::ledger::all_runs(&self.root).runs {
            let Ok(launch) =
                crate::ledger::read_json::<crate::ledger::LaunchRecord>(&paths.launch())
            else {
                continue;
            };
            if launch.owned_by(&asker.session) {
                asker.plans.insert(launch.project.clone());
                asker.runs.insert(paths.run.clone());
            }
        }
        asker
    }

    /// Every session an item concerns, as `report` scopes it — the session that raised
    /// it, the one that launched the run it was raised by, and those that launched a run
    /// or plan it holds — and, for an item holding all work on the host or one the host
    /// itself raised, every session this runs root names: by its runs' launch records
    /// and by `items`' raisers.
    pub(crate) fn concerned(
        &self,
        item: &HumanItem,
        items: &BTreeMap<String, HumanItem>,
    ) -> BTreeSet<String> {
        let mut askers: BTreeMap<String, super::present::Asker> = BTreeMap::new();
        let mut named = |session: &str| {
            askers
                .entry(session.to_owned())
                .or_insert_with(|| super::present::Asker {
                    session: session.to_owned(),
                    ..Default::default()
                })
                .session
                .clone()
        };
        let mut launched = Vec::new();
        for paths in crate::ledger::all_runs(&self.root).runs {
            let Ok(launch) =
                crate::ledger::read_json::<crate::ledger::LaunchRecord>(&paths.launch())
            else {
                continue;
            };
            if crate::ledger::attributed(&launch.session) {
                named(&launch.session);
                launched.push((launch.session, launch.project, paths.run));
            }
        }
        for raised in items.values().chain(std::iter::once(item)) {
            if crate::ledger::attributed(&raised.owner.session) {
                named(&raised.owner.session);
            }
        }
        for (session, plan, run) in launched {
            if let Some(asker) = askers.get_mut(&session) {
                asker.plans.insert(plan);
                asker.runs.insert(run);
            }
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] the `host:` half states the definition of an
        // item the host raised, and no answer reaches it alone: every `host:` item is a
        // condition task blocking all work on the host (`Writer::condition`), never an answerable
        // question, and that block already concerns every session through `Asker::sees`. The
        // unattributed-owner half is driven by `a_users_answers_are_recorded_*`.
        let host_raised = (!crate::ledger::attributed(&item.owner.session)
            && item.owner.run.is_none())
            || item.dedup_key.starts_with(HOST_CONDITION_PREFIX);
        // llmlint: ignore-end[changed_behavior_has_e2e]
        askers
            .into_values()
            .filter(|asker| host_raised || asker.sees(item))
            .map(|asker| asker.session)
            .collect()
    }

    /// Raise what a configured phase's hook expands to against `context`.
    /// Answers the receipt of the item raised, or `None` when the phase raised
    /// nothing (a review with no tickets).
    ///
    /// # Errors
    ///
    /// An unconfigured phase, an expansion that is not a valid item, or a
    /// refusal of the raise itself.
    pub fn raise_phase(
        &self,
        phase: &str,
        context: &super::phases::PhaseContext,
    ) -> Result<Option<HumanItemReceipt>, HumanItemRefusal> {
        let expanded = super::phases::expand(&self.config, phase, context).map_err(conflict)?;
        let engine = Actor {
            actor: "engine".into(),
            on_behalf_of: None,
            provenance: super::Provenance::Manager,
        };
        let mut writer = Writer::open(self)?;
        let (receipt, retired) = match expanded {
            super::phases::Expanded::Raise {
                item,
                findings,
                retired,
            } => {
                let receipt = writer.raise(*item)?;
                for finding in findings {
                    writer.raise(finding)?;
                }
                (Some(receipt), retired)
            }
            super::phases::Expanded::Retire(retired) => (None, retired),
        };
        for (dedup_key, reason) in retired {
            let id = item_id_for(&dedup_key);
            if let Some(item) = writer.snapshot.items.get(&id).cloned() {
                if item.state == HumanItemState::Open {
                    writer.resolve(
                        &item,
                        HumanItemState::Dismissed,
                        HumanItemEventAction::AutoResolved,
                        &engine,
                        None,
                        Some(reason),
                    )?;
                }
            }
        }
        writer.finish();
        Ok(receipt)
    }

    fn dir(&self) -> PathBuf {
        self.journal()
            .parent()
            .map_or_else(|| self.root.clone(), Path::to_path_buf)
    }
    pub(crate) fn journal(&self) -> PathBuf {
        self.root.join(JOURNAL_PATH)
    }
    fn index(&self) -> PathBuf {
        self.dir().join("index.json")
    }
    fn index_lock(&self) -> PathBuf {
        self.dir().join("index.lock")
    }

    /// Every matching item, ordered blocking first, then by priority, then by
    /// creation and id; state defaults to open.
    pub fn query(&self, filter: &HumanItemFilter) -> Result<Vec<HumanItemView>, HumanItemRefusal> {
        let (snapshot, mut telemetry) = self.swept()?;
        let started = Instant::now();
        let views = query(&self.config, &snapshot, filter);
        telemetry.blocker_ms += ms(started);
        self.report(&telemetry);
        Ok(views)
    }

    /// One item with every blocked step.
    pub fn show(&self, id: &str) -> Result<HumanItemDetail, HumanItemRefusal> {
        let (snapshot, mut telemetry) = self.swept()?;
        let started = Instant::now();
        let item = snapshot
            .items
            .get(id)
            .ok_or_else(|| conflict(format!("no such human item {id}")))?;
        let detail = detail(&self.config, &snapshot, item);
        telemetry.blocker_ms += ms(started);
        self.report(&telemetry);
        Ok(detail)
    }

    /// Apply one action, durably, and answer its receipt. A raise naming an
    /// approval reference is refused: only a configured phase may raise a task
    /// that completes through an approval authority.
    pub fn apply(&self, action: HumanItemAction) -> Result<HumanItemReceipt, HumanItemRefusal> {
        if let HumanItemAction::Raise(input) = &action {
            // The engine's own namespaces: a run's human step, a configured phase and
            // a host condition each act on what their key names, so no caller mints one.
            if let Some(reserved) = ENGINE_KEYS
                .iter()
                .find(|prefix| input.dedup_key.starts_with(*prefix))
            {
                return Err(conflict(format!(
                    "dedup keys beginning {reserved:?} are the engine's own; raise under another key"
                )));
            }
            if input.approval.is_some() {
                return Err(conflict(
                    "an approval reference is accepted only from a configured phase: raise it \
                     with --phase, whose hook names the approval adapter",
                ));
            }
        }
        let config = self.config.clone();
        // A reopen or a note takes nothing further to the step an item stands for.
        let resolves = !matches!(
            action,
            HumanItemAction::Reopen { .. } | HumanItemAction::Note { .. }
        );
        // One approval at a time on this host, and a reopening, which undoes one, is one of
        // them: what the board holds of an item then follows the order they were made in.
        // Nothing else waits for it.
        let mut asked = Vec::new();
        let approving = match &action {
            HumanItemAction::Complete { .. }
            | HumanItemAction::Answer { .. }
            | HumanItemAction::Reopen { .. } => {
                let actor = acting(&action);
                let (id, choice) = named(&action);
                let approvable = || match asks(&action) {
                    Some(kind) => self.approvable(id, kind, choice),
                    None => Ok(None),
                };
                let item = approvable()?;
                let held = (item.is_some() || matches!(action, HumanItemAction::Reopen { .. }))
                    .then(|| self.approving())
                    .transpose()?;
                // Read again: another approval of it may have been the one waited for.
                if let Some(item) = item.map_or(Ok(None), |_| approvable())? {
                    asked.push(Asked::of(&config, item, &actor));
                }
                held
            }
            _ => None,
        };
        let receipt = self.apply_with(action, &mut |item, _| asked_of(&asked, item));
        let receipt = self.settled(&config, &mut asked, receipt)?;
        // Let go before the step is released, which waits on its run's driver.
        drop(approving);
        if !resolves {
            return Ok(receipt);
        }
        // The resolution is durable; the human step it stands for is released
        // through its run's own commands. One that cannot be released now is
        // released by the run's driver, so this is said and the receipt stands.
        if let Err(why) = super::runtime::release(self, &receipt.item.item) {
            eprintln!("onepipeline: {why}");
        }
        Ok(receipt)
    }

    /// The item of `kind` resolving `id` with `choice` would ask an authority to approve, as
    /// it stands: none where that asks nobody, or is refused before it would.
    fn approvable(
        &self,
        id: &str,
        kind: HumanItemKind,
        choice: Option<&str>,
    ) -> Result<Option<HumanItem>, HumanItemRefusal> {
        Ok(self.items()?.remove(id).filter(|item| {
            item.state == HumanItemState::Open && item.kind == kind && item.approves(choice)
        }))
    }

    /// The lock one approval on this host holds from before its authority is asked until
    /// what it said is recorded or taken back.
    fn approving(&self) -> Result<std::fs::File, HumanItemRefusal> {
        let path = self.dir().join("approving.lock");
        crate::sys::open_locked_append(&path).map_err(|e| storage("lock", &path, e))
    }

    /// `outcome`, with every approval among `asked` that was recorded for nothing taken back.
    fn settled<T>(
        &self,
        config: &super::config::EffectiveConfig,
        asked: &mut Vec<Asked>,
        outcome: Result<T, HumanItemRefusal>,
    ) -> Result<T, HumanItemRefusal> {
        outcome.map_err(|why| self.taken_back(config, asked, why))
    }

    /// The refusal `why` of what `asked` was approved for, once each approval the authority
    /// recorded for it is undone — but for one the item now carries, which another person's
    /// completion of it recorded. Says what was undone, and what could not be.
    fn taken_back(
        &self,
        config: &super::config::EffectiveConfig,
        asked: &mut Vec<Asked>,
        why: HumanItemRefusal,
    ) -> HumanItemRefusal {
        let mut said = Vec::new();
        let approved = |one: &Asked| matches!(one.answer, Answered::Approved);
        for Asked { item, actor, .. } in asked.drain(..).filter(approved) {
            let now = self
                .items()
                .ok()
                .and_then(|mut items| items.remove(&item.id));
            if now.is_some_and(|now| now.approved() && now.approval == item.approval) {
                continue;
            }
            said.push(
                match super::approval::undo(config, &item, &actor, "the board keeps it") {
                    Ok(()) => format!(
                        "the approval of {} recorded on the board a moment before was taken back",
                        item.id
                    ),
                    Err(kept) => format!(
                        "the board still holds the approval of {} recorded a moment before, which \
                     could not be taken back: {}",
                        item.id,
                        reason_of(&kept)
                    ),
                },
            );
        }
        if said.is_empty() {
            return why;
        }
        conflict(format!("{}; {}", reason_of(&why), said.join("; ")))
    }

    /// Answer several open questions as one batch. A malformed batch is refused whole;
    /// otherwise each entry is judged on its own, the accepted ones are recorded under one
    /// hold of the journal's lock with consecutive sequences, and each refused one is reported
    /// without being written.
    ///
    /// # Errors
    ///
    /// A conflict for a malformed batch or a journal that would not keep it.
    pub fn apply_batch(
        &self,
        answers: Vec<HumanItemBatchAnswer>,
        actor: Actor,
    ) -> Result<HumanItemBatchReceipt, HumanItemRefusal> {
        if let Some(why) = super::batch_refusal(&answers, &actor.actor) {
            return Err(conflict(why));
        }
        let config = self.config.clone();
        let mut asked = Vec::new();
        let mut approving = None;
        for entry in &answers {
            let choice = entry.choice.as_deref();
            let question = HumanItemKind::Question;
            if super::answer_refusal(choice, entry.text.as_deref()).is_some()
                || self.approvable(&entry.id, question, choice)?.is_none()
            {
                continue;
            }
            if approving.is_none() {
                approving = Some(self.approving()?);
            }
            if let Some(item) = self.approvable(&entry.id, question, choice)? {
                asked.push(Asked::of(&config, item, &actor));
            }
        }
        let answered = Writer::open(self).and_then(|mut writer| {
            let answered =
                writer.answer_batch(answers, &actor, &mut |item, _| asked_of(&asked, item));
            writer.finish();
            answered
        });
        let mut receipt = match answered {
            Ok(receipt) => receipt,
            Err(why) => {
                return Err(self.taken_back(&config, &mut asked, why));
            }
        };
        // An entry refused after the board recorded its approval has it taken back.
        for refused in &mut receipt.refused {
            let (mut of_entry, rest): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut asked)
                .into_iter()
                .partition(|one| one.item.id == refused.id);
            asked = rest;
            refused.refusal = self.taken_back(&config, &mut of_entry, refused.refusal.clone());
        }
        drop(approving);
        // As a single answer's: durable already, and what cannot be released now is
        // released by the run's driver.
        for answer in &receipt.answered {
            if let Err(why) = super::runtime::release(self, &answer.item.item) {
                eprintln!("onepipeline: {why}");
            }
        }
        Ok(receipt)
    }

    /// Apply one action, consulting `complete` for a task carrying an approval
    /// reference: it answers `Ok(None)` to complete, `Ok(Some(replacement))` for
    /// changed evidence (the obsolete task is dismissed and the replacement
    /// raised), or a refusal that leaves the item open.
    pub(crate) fn apply_with(
        &self,
        action: HumanItemAction,
        complete: &mut Approve<'_>,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let mut writer = Writer::open(self)?;
        // Finished whatever the action answered: a refusal can follow records it
        // made — a stale design's replacement and its dismissal — which are
        // caught up and projected like any other.
        let answered = writer.apply(action, complete);
        writer.finish();
        answered
    }

    /// Dismiss every open item holding the work of `run` — its work and its plan
    /// holds — with the reason [`RUN_ENDED`]. Host holds and items held by
    /// nothing are left open. Answers how many were retired.
    pub fn run_ended(&self, run: &str) -> Result<usize, HumanItemRefusal> {
        // A reopened approval whose step an earlier approval attested holds no work: it
        // waits for its approval to be given again, which the run's end does not take away.
        let attested = crate::checkpoint::current(&crate::ledger::RunPaths::under(&self.root, run))
            .attestations;
        let mut writer = Writer::open(self)?;
        let targets: Vec<HumanItem> = writer
            .snapshot
            .items
            .values()
            .filter(|item| item.state == HumanItemState::Open)
            .filter(|item| {
                item.approval_action.is_none()
                    || super::runtime::node_of(item)
                        .is_none_or(|(_, node)| !attested.contains(node))
            })
            .filter(|item| match &item.block {
                HumanItemBlock::Work { run: held, .. } => held == run,
                // A plan hold the run raised is that run's; one raised outside
                // it, or by another run of the plan, outlives it.
                HumanItemBlock::Plan { .. } => item.owner.run.as_deref() == Some(run),
                HumanItemBlock::Host | HumanItemBlock::Nothing => false,
            })
            .cloned()
            .collect();
        for item in &targets {
            writer.resolve(
                item,
                HumanItemState::Dismissed,
                HumanItemEventAction::AutoResolved,
                &Actor {
                    actor: "engine".into(),
                    on_behalf_of: None,
                    provenance: super::Provenance::Manager,
                },
                None,
                Some(RUN_ENDED.to_owned()),
            )?;
        }
        writer.finish();
        Ok(targets.len())
    }

    /// Raise one urgent host item for a definitive host condition, owned by
    /// `session`, unless one is already open for that condition.
    pub(crate) fn raise_condition(
        &self,
        condition: HostCondition,
        session: &str,
        title: &str,
        body: &str,
        probe: Probe,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let mut known = probes(self);
        known.insert(condition.as_str().to_owned(), probe);
        keep_probes(self, &known);
        let mut writer = Writer::open(self)?;
        let receipt = writer.condition(condition, session, title, body)?;
        writer.finish();
        Ok(receipt)
    }

    /// The caught-up snapshot, after sweeping its expiry conditions: what every read
    /// answers from, so none answers an open item whose condition is known to hold. A due
    /// check is waited for [`super::expiry::READ_WAITS`] at most, and its item is otherwise
    /// answered by its last result.
    fn swept(&self) -> Result<(Snapshot, ReadTelemetry), HumanItemRefusal> {
        let (snapshot, mut telemetry) = self.recovered()?;
        let started = Instant::now();
        let swept = super::expiry::sweep(
            self,
            &snapshot.items,
            &snapshot.runs,
            super::expiry::Checks::Left(super::expiry::READ_WAITS),
        )?;
        telemetry.conditions_evaluated = swept.evaluated;
        telemetry.checks_run = swept.sweep.checks_run;
        self.release_expired(&swept.expired);
        // An expiry, or a check that answered: what it came to is read from the store.
        let snapshot = if !swept.expired.is_empty() || swept.sweep.checks_run > 0 {
            self.read()?.0
        } else {
            snapshot
        };
        telemetry.sweep_ms = ms(started);
        Ok((snapshot, telemetry))
    }

    /// The caught-up snapshot with the runs an open item's expiry condition names
    /// brought up to their journals: what a sweep outside a listing reads.
    pub(super) fn read_referenced(&self) -> Result<(Snapshot, ReadTelemetry), HumanItemRefusal> {
        self.read_with(Runs::Referenced)
    }

    /// The runs root this store lives under.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// The directory the journal and its private records live in.
    pub(super) fn store_dir(&self) -> PathBuf {
        self.dir()
    }

    /// Where the store `task_source` names is configured from.
    pub(super) fn working_dir(&self) -> &Path {
        &self.dir
    }

    /// The lock every reader of the index, and every claim of a check, takes.
    pub(super) fn index_lock_path(&self) -> PathBuf {
        self.index_lock()
    }

    /// Record each held condition's expiry, under the journal's append lock and against
    /// the item's open state: an item resolved, or no longer declaring that condition,
    /// since the sweep read it is left as it is. Answers the items expired.
    pub(super) fn expire(
        &self,
        held: Vec<super::expiry::Held>,
    ) -> Result<Vec<HumanItem>, HumanItemRefusal> {
        let mut writer = Writer::open(self)?;
        let mut expired = Vec::new();
        let mut written = Ok(());
        for held in held {
            match writer.expire(held) {
                Ok(Some(item)) => expired.push(item),
                Ok(None) => {}
                Err(why) => {
                    written = Err(why);
                    break;
                }
            }
        }
        writer.finish();
        written.map(|()| expired)
    }

    fn report(&self, telemetry: &ReadTelemetry) {
        record_telemetry(&serde_json::json!({"pid": std::process::id(), "read": telemetry}));
    }

    /// The caught-up snapshot, after probing a journal outage it records as
    /// open: a writer's open allocates the reserve again, and that allocation is
    /// the probe. Only the failed capability is asked; nothing is dispatched.
    fn recovered(&self) -> Result<(Snapshot, ReadTelemetry), HumanItemRefusal> {
        let (snapshot, telemetry) = self.read()?;
        let open = snapshot.items.values().any(|i| {
            i.state == HumanItemState::Open && i.dedup_key.starts_with(HOST_CONDITION_PREFIX)
        });
        if !open {
            return Ok((snapshot, telemetry));
        }
        self.probe();
        Ok((self.read()?.0, telemetry))
    }

    /// Have the board catch up with the tasks a write wrote, after the write: by the one
    /// process a command leaves running, or here where none can be left.
    fn project_written(&self, written: &BTreeSet<String>) {
        if written.is_empty() || self.config.human_items.task_source.is_none() || projecting() {
            return;
        }
        if !super::finishing::held(written) {
            self.finish_later(written.clone(), false);
        }
    }

    /// Leave one process running that has the board catch up with `written` and, with
    /// `recover`, runs this host's recovery pass. Nothing is started for neither.
    pub(crate) fn finish_later(&self, written: BTreeSet<String>, recover: bool) {
        if written.is_empty() && !recover {
            return;
        }
        let left = super::finishing::Left {
            written,
            recover,
            checks: false,
        };
        if !super::finishing::leave(self, &left) {
            self.project_now(&left.written);
            if recover {
                self.recover();
            }
        }
    }

    /// Whether a recovery pass is due on this host, into a board it has.
    pub(crate) fn pass_due(&self) -> bool {
        self.config.human_items.task_source.is_some()
            && super::projection::pass_due(&self.journal())
    }

    /// Project the tasks among `written` whose state is ahead of what was last projected
    /// into the configured `task_source`, outside the journal's lock: the tasks a write
    /// wrote, and none other. A refusal is said; the local item and its hold stand, and it
    /// is tried again by its own next write or by a recovery pass ([`Self::recover`]).
    pub(super) fn project_now(&self, written: &BTreeSet<String>) {
        if written.is_empty() {
            return;
        }
        self.projecting(|store, projector| {
            for id in written {
                store.caught_up_on_board(projector, id);
            }
        });
    }

    /// Project the task `id` as it stands, where the board is behind it, alone on this host:
    /// what it is now is read once every earlier board write is over, so its states reach
    /// the board in order and one another process delivered is not sent again.
    fn caught_up_on_board(
        &self,
        projector: &mut super::projection::Projector<'_>,
        id: &str,
    ) -> Option<super::projection::FailureKind> {
        let journal = self.journal();
        super::projection::one_at_a_time(&journal, || {
            let items = self.items().ok()?;
            let item = super::projection::pending(&journal, items.get(id).into_iter()).pop()?;
            self.attempted(projector, &item)
        })
    }

    /// Run this host's recovery pass, if one is due: at most one every interval across every
    /// process sharing this journal, trying at most [`super::projection::PASS_TAKES`] owed
    /// tasks due longest, and ending at a rate limit, which leaves the rest to a later pass.
    pub(crate) fn recover(&self) {
        self.projecting(|store, projector| {
            let Ok(items) = store.items() else {
                return;
            };
            let items: Vec<HumanItem> = items.into_values().collect();
            let Some(due) = super::projection::claim_pass(projector.journal(), &items) else {
                return;
            };
            for item in due.iter().take(super::projection::PASS_TAKES) {
                if store.caught_up_on_board(projector, &item.id)
                    == Some(super::projection::FailureKind::RateLimited)
                {
                    break;
                }
            }
        });
    }

    /// The open tasks among `views` the board does not hold: none where no board is
    /// configured.
    pub(super) fn unheld(&self, views: &[HumanItemView]) -> Vec<super::present::Unheld> {
        if self.config.human_items.task_source.is_none() {
            return Vec::new();
        }
        super::projection::unheld(&self.journal(), views.iter().map(|view| &view.item))
    }

    /// The checks of `views`' open items that are due and have not answered.
    pub(super) fn unanswered_checks(&self, views: &[HumanItemView]) -> super::present::Waiting {
        super::expiry::unanswered(self, views.iter().map(|view| &view.item))
    }

    /// Run `project` with a projector into the configured `task_source`, unless none is
    /// configured or this thread is already projecting: a tracker bound by a projection is a
    /// write of its own, which projects nothing again.
    fn projecting(&self, project: impl FnOnce(&Self, &mut super::projection::Projector<'_>)) {
        let Some(source) = self.config.human_items.task_source.clone() else {
            return;
        };
        if projecting() {
            return;
        }
        PROJECTING.with(|p| p.set(true));
        let journal = self.journal();
        let mut projector =
            super::projection::Projector::new(&self.root, &self.dir, &journal, &source);
        project(self, &mut projector);
        PROJECTING.with(|p| p.set(false));
    }

    /// Try `item` once, binding its tracker where the store accepted it and saying why where
    /// it did not. Answers how it failed, and `None` where it was delivered.
    fn attempted(
        &self,
        projector: &mut super::projection::Projector<'_>,
        item: &HumanItem,
    ) -> Option<super::projection::FailureKind> {
        match projector.attempt(item) {
            Ok(tracker) => {
                if item.state == HumanItemState::Open && item.tracker.as_ref() != Some(&tracker) {
                    // llmlint: ignore[changed_behavior_has_e2e] a binding the journal refuses is a refusal of the append every write makes, which the full-disk journeys drive; the item is then open with no tracker, which `projection::pending` owes again, and its next write's re-projection is answered by the store's intent with this same task — the replay `tasks_project_once_into_the_task_source_and_questions_never_do` drives.
                    if let Err(why) = self.bind_tracker(&item.id, tracker) {
                        eprintln!(
                            "onepipeline: {} was projected and its tracker not recorded \
                             ({why}); its next write binds it again",
                            item.id
                        );
                    }
                }
                None
            }
            Err(failure) => {
                let source = projector.source();
                let next = super::projection::next_try(projector.journal(), &item.id);
                eprintln!(
                    "onepipeline: the task {} is recorded and held as it is, and its projection \
                     into {source} failed: {}; {next}",
                    item.id, failure.why
                );
                Some(failure.kind)
            }
        }
    }

    fn bind_tracker(
        &self,
        id: &str,
        tracker: super::HumanItemTracker,
    ) -> Result<(), HumanItemRefusal> {
        let mut writer = Writer::open(self)?;
        if let Some(mut item) = writer.snapshot.items.get(id).cloned() {
            if item.state == HumanItemState::Open {
                item.tracker = Some(tracker);
                item.updated_at = crate::sys::now_rfc3339();
                writer.append(&item, HumanItemEventAction::Raised)?;
            }
        }
        writer.finish();
        Ok(())
    }

    /// Carry whatever the journal holds and delivery has not reached, under the
    /// journal's lock as a writer carries it: what a driver does when the journal moved,
    /// so an event whose writer died before carrying it still reaches a watched run.
    pub(crate) fn carry(&self) {
        super::delivery::carry(&self.root);
    }

    /// Probe every open host condition by the capability that failed; a writer's
    /// open is where each probe is made.
    pub(crate) fn probe(&self) {
        if let Ok(writer) = Writer::open(self) {
            writer.finish();
        }
    }

    /// Every item, caught up with the journal, without reading any run: what a
    /// run's driver asks on its passes.
    pub(crate) fn items(&self) -> Result<BTreeMap<String, HumanItem>, HumanItemRefusal> {
        Ok(self.read_with(Runs::None)?.0.items)
    }

    /// Raise an item a host's registered check supplied beside a refusal of `start`.
    ///
    /// The host's own item, so the engine's reserved key prefixes are refused as a raise
    /// through [`apply`](Self::apply) refuses them; an approval reference is accepted,
    /// because the check is the host's own configured authority and the item binds one of
    /// the host's adapters by name. Raising one dedup key again is the existing raise's:
    /// an unchanged item is the same item, so repeated starts ask nothing twice.
    pub(crate) fn raise_supplied(
        &self,
        input: HumanItemInput,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        if let Some(reserved) = ENGINE_KEYS
            .iter()
            .find(|prefix| input.dedup_key.starts_with(*prefix))
        {
            return Err(conflict(format!(
                "dedup keys beginning {reserved:?} are the engine's own; raise under another key"
            )));
        }
        self.raise_engine(input)
    }

    /// Raise an item under one of the engine's own keys: a run's human step.
    pub(crate) fn raise_engine(
        &self,
        input: HumanItemInput,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let mut writer = Writer::open(self)?;
        let receipt = writer.raise(input)?;
        writer.finish();
        Ok(receipt)
    }

    /// Resolve one open item automatically with `reason`. Answers whether it was open.
    pub(crate) fn auto_resolve_item(
        &self,
        id: &str,
        reason: &str,
    ) -> Result<bool, HumanItemRefusal> {
        let mut writer = Writer::open(self)?;
        let Some(item) = writer.snapshot.items.get(id).cloned() else {
            return Ok(false);
        };
        if item.state != HumanItemState::Open {
            return Ok(false);
        }
        writer.resolve(
            &item,
            HumanItemState::Dismissed,
            HumanItemEventAction::AutoResolved,
            &Actor {
                actor: "engine".into(),
                on_behalf_of: None,
                provenance: super::Provenance::Manager,
            },
            None,
            Some(reason.to_owned()),
        )?;
        writer.finish();
        Ok(true)
    }

    /// Catch the index up under its lock, and answer the snapshot it holds.
    fn read(&self) -> Result<(Snapshot, ReadTelemetry), HumanItemRefusal> {
        self.read_with(Runs::All)
    }

    fn read_with(&self, runs: Runs) -> Result<(Snapshot, ReadTelemetry), HumanItemRefusal> {
        let lock_path = self.index_lock();
        std::fs::create_dir_all(self.dir()).map_err(|e| storage("create", &self.dir(), e))?;
        let _lock = crate::sys::open_locked_append(&lock_path)
            .map_err(|e| storage("lock", &lock_path, e))?;
        let mut telemetry = ReadTelemetry::new();
        let index = self.caught_up(&mut telemetry, runs)?;
        let checks = super::expiry::statuses(self, &index.items);
        Ok((
            Snapshot {
                items: index.items,
                events: index.events,
                histories: index.histories,
                runs: index.runs,
                checks,
            },
            telemetry,
        ))
    }

    /// The index brought up to the journal and to every run journal, written
    /// back when it moved. Called with the index lock held.
    fn caught_up(
        &self,
        telemetry: &mut ReadTelemetry,
        runs: Runs,
    ) -> Result<Index, HumanItemRefusal> {
        let started = Instant::now();
        let stored: Option<Index> = std::fs::read(self.index())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        telemetry.index_io_ms += ms(started);
        let (mut index, mut moved) = match stored {
            Some(index) if index.intact() => match self.still_extends(&index.journal) {
                Ok(()) => (index, false),
                Err(why) => {
                    telemetry.mode = ReadMode::Cold;
                    telemetry.rebuilt_because = Some(why);
                    (fresh(), true)
                }
            },
            Some(_) => {
                telemetry.mode = ReadMode::Cold;
                telemetry.rebuilt_because =
                    Some("the index is of another version or its checksum fails".into());
                (fresh(), true)
            }
            None => {
                telemetry.mode = ReadMode::Cold;
                telemetry.rebuilt_because = Some(if self.index().exists() {
                    "the index cannot be parsed".into()
                } else {
                    "there is no index".into()
                });
                (fresh(), true)
            }
        };
        let replay = Instant::now();
        let folded = self.fold_tail(&mut index)?;
        telemetry.replay_ms += ms(replay);
        if folded.0 > 0 {
            moved = true;
            if telemetry.mode == ReadMode::Warm {
                telemetry.mode = ReadMode::Tail;
            }
        }
        telemetry.item_events_replayed += folded.0;
        telemetry.item_bytes_replayed += folded.1;
        match runs {
            Runs::None => {}
            Runs::All => moved |= self.refresh_runs(&mut index, telemetry),
            Runs::Referenced => {
                let named = super::expiry::referenced_runs(index.items.values());
                moved |= self.refresh_named(&mut index, telemetry, &named);
            }
        }
        if moved {
            let started = Instant::now();
            let sealed = index.clone().sealed();
            let bytes =
                serde_json::to_vec(&sealed).map_err(|e| storage("serialize", &self.index(), e))?;
            // A projection: the journal rebuilds it, so it is renamed into place
            // without the syncs a record takes.
            // Best effort: what this read answers is the journal's, and a host
            // with no room for the index — a full disk among them — costs the
            // next reader a replay, never this reader its answer.
            if let Err(why) = crate::ledger::write_atomic(
                &self.index(),
                &bytes,
                crate::ledger::Durability::Projection,
            ) {
                telemetry.index_unwritten = Some(why.to_string());
            }
            telemetry.index_io_ms += ms(started);
            index = sealed;
        }
        Ok(index)
    }

    /// Whether the journal still holds, unchanged, what the index folded.
    fn still_extends(&self, position: &Position) -> Result<(), String> {
        if position.consumed == 0 {
            return Ok(());
        }
        let path = self.journal();
        let mut file = std::fs::File::open(&path)
            .map_err(|e| format!("the journal the index folded cannot be opened: {e}"))?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        if length < position.consumed {
            return Err(format!(
                "the journal is {length} bytes, shorter than the {} the index folded: it was truncated or replaced",
                position.consumed
            ));
        }
        let mut tail = vec![0u8; usize::try_from(position.tail_len).unwrap_or(0)];
        file.seek(SeekFrom::Start(position.consumed - position.tail_len))
            .and_then(|_| file.read_exact(&mut tail))
            .map_err(|e| e.to_string())?;
        if hex(&tail) != position.tail {
            return Err(
                "the record the index folded last is not where it was: the journal was replaced"
                    .into(),
            );
        }
        let head = first_line(&mut file).map_err(|e| e.to_string())?;
        if hex(&head) != position.head {
            return Err("the journal's first record differs from the one the index folded: the journal was replaced".into());
        }
        Ok(())
    }

    /// Fold every whole record past the index's position. Answers how many
    /// records and bytes were folded.
    fn fold_tail(&self, index: &mut Index) -> Result<(u64, u64), HumanItemRefusal> {
        let path = self.journal();
        let mut file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
            Err(e) => return Err(storage("open", &path, e)),
        };
        file.seek(SeekFrom::Start(index.journal.consumed))
            .map_err(|e| storage("read", &path, e))?;
        let mut rest = Vec::new();
        file.read_to_end(&mut rest)
            .map_err(|e| storage("read", &path, e))?;
        let mut folded = (0, 0);
        let mut offset = 0usize;
        while let Some(end) = rest[offset..].iter().position(|b| *b == b'\n') {
            let line = &rest[offset..offset + end];
            let at = index.journal.consumed;
            let (seq, at, payload) = parse_record_at(line).map_err(|why| {
                conflict(format!(
                    "the human-item journal {} holds a record at byte {at} that cannot be read ({why}); \
                     it is never skipped, so nothing is listed until it is repaired",
                    path.display()
                ))
            })?;
            // One writer at a time allocates each sequence above the last, so a
            // record at or below it is a journal no writer made: refused, never folded.
            if index.journal.records > 0 && seq < index.journal.next_seq {
                return Err(conflict(format!(
                    "the human-item journal {} holds a record at byte {at} numbered {seq}, not \
                     above the {} before it; it is never folded, so nothing is listed until it \
                     is repaired",
                    path.display(),
                    index.journal.next_seq - 1
                )));
            }
            if index.journal.records == 0 {
                index.journal.head = hex(line);
            }
            index.journal.consumed += end as u64 + 1;
            index.journal.records += 1;
            index.journal.tail = hex(&rest[offset..offset + end + 1]);
            index.journal.tail_len = end as u64 + 1;
            let after = seq.checked_add(1).ok_or_else(|| {
                conflict(format!(
                    "the human-item journal {} holds a record at byte {at} numbered {seq}, past \
                     the last a journal can number; it is never folded",
                    path.display()
                ))
            })?;
            index.journal.next_seq = index.journal.next_seq.max(after);
            index.events.insert(payload.item_id.clone(), event_id(seq));
            index
                .histories
                .entry(payload.item_id.clone())
                .or_default()
                .push(history_entry(at, &payload));
            index.items.insert(payload.item_id.clone(), payload.item);
            folded.0 += 1;
            folded.1 += end as u64 + 1;
            offset += end + 1;
        }
        Ok(folded)
    }

    /// Bring the DAG of each run of `named` up to its journal, leaving every other
    /// entry as it stands. Answers whether any entry changed.
    fn refresh_named(
        &self,
        index: &mut Index,
        telemetry: &mut ReadTelemetry,
        named: &BTreeSet<String>,
    ) -> bool {
        let mut moved = false;
        for run in named
            .iter()
            .filter(|run| crate::ledger::is_valid_run_id(run))
        {
            let paths = crate::ledger::RunPaths::under(&self.root, run);
            let journal = paths.journal();
            let Ok((length, tail)) = run_key(&journal) else {
                // A run that does not exist yet holds no condition naming it.
                moved |= index.runs.remove(run).is_some();
                continue;
            };
            if index
                .runs
                .get(run)
                .is_some_and(|dag| dag.journal_len == length && dag.tail == tail)
            {
                continue;
            }
            let replay = Instant::now();
            match derive_dag(&paths, length, tail) {
                Ok(dag) => {
                    index.runs.insert(run.clone(), dag);
                    moved = true;
                }
                Err(why) => {
                    moved |= unreadable(index, telemetry, run, &paths.launch(), &why);
                }
            }
            telemetry.runs_rederived += 1;
            telemetry.replay_ms += ms(replay);
        }
        moved
    }

    /// Bring every discovered run's DAG up to its journal. Answers whether any
    /// entry changed.
    fn refresh_runs(&self, index: &mut Index, telemetry: &mut ReadTelemetry) -> bool {
        let started = Instant::now();
        let mut rederiving = 0.0;
        let runs = crate::ledger::all_runs(&self.root);
        telemetry.runs_discovered = runs.runs.len() as u64;
        let mut moved = false;
        let mut seen = BTreeSet::new();
        for paths in &runs.runs {
            seen.insert(paths.run.clone());
            let journal = paths.journal();
            let (length, tail) = match run_key(&journal) {
                Ok(key) => key,
                Err(why) => {
                    moved |= unreadable(index, telemetry, &paths.run, &journal, &why);
                    continue;
                }
            };
            if index
                .runs
                .get(&paths.run)
                .is_some_and(|dag| dag.journal_len == length && dag.tail == tail)
            {
                continue;
            }
            let replay = Instant::now();
            let before = crate::loopstats::records_folded_total();
            match derive_dag(paths, length, tail) {
                Ok(dag) => {
                    index.runs.insert(paths.run.clone(), dag);
                    moved = true;
                }
                Err(why) => {
                    moved |= unreadable(index, telemetry, &paths.run, &paths.launch(), &why);
                }
            }
            telemetry.run_events_replayed +=
                crate::loopstats::records_folded_total().saturating_sub(before);
            telemetry.runs_rederived += 1;
            let spent = ms(replay);
            rederiving += spent;
            telemetry.replay_ms += spent;
        }
        let before = index.runs.len();
        index.runs.retain(|run, _| seen.contains(run));
        moved |= index.runs.len() != before;
        // Discovery alone: the rederivations inside the walk are replay.
        telemetry.discovery_ms += (ms(started) - rederiving).max(0.0);
        moved
    }
}

/// Where each host condition is probed, kept beside the journal.
fn probes_path(store: &HumanItems) -> PathBuf {
    store.dir().join("probes.json")
}

/// How one open host condition is probed: by the capability that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "probe", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Probe {
    /// A file written in the directory a dispatch could not write.
    Space {
        /// The directory.
        dir: PathBuf,
    },
    /// The harness's zero-turn usage read of the refused identities.
    Identities {
        /// Where the harness configuration is discovered from.
        cwd: Option<PathBuf>,
        /// The identities refused, as the chain named them.
        // llmlint: ignore[invalid_states_unrepresentable] the identity chain's own words as the producer carried them on the exhausted death; the probe hands them to the harness's usage read, whose own selection refuses an id or variant it does not know, which reads as no headroom.
        identities: Vec<String>,
        /// When they were last probed, in epoch milliseconds.
        #[serde(default)]
        probed_at: Option<u64>,
    },
}

/// The probe of each open condition. A document that is not one is said and
/// read as none, so each outage it held is probed again once it is raised again.
fn probes(store: &HumanItems) -> BTreeMap<String, Probe> {
    let path = probes_path(store);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(why) => {
            eprintln!(
                "onepipeline: the probe record {} cannot be read ({why}); its outages are not \
                 probed until they are raised again",
                path.display()
            );
            return BTreeMap::new();
        }
    };
    // llmlint: ignore[changed_behavior_has_e2e] `keep_probes` replaces this record whole through `write_atomic`, so an unreadable one is a hand edit; reading it as none, said, leaves the outage's item open for a person to dismiss, and the next occurrence of the condition records its probe again through the path `a_dispatch_refused_for_space_raises_one_host_item_that_its_probe_resolves` drives.
    serde_json::from_slice(&bytes).unwrap_or_else(|why| {
        eprintln!(
            "onepipeline: {} is not a probe record ({why}); its outages are not probed until \
             they are raised again",
            path.display()
        );
        BTreeMap::new()
    })
}

fn keep_probes(store: &HumanItems, known: &BTreeMap<String, Probe>) {
    if let Err(why) = crate::ledger::write_atomic(
        &probes_path(store),
        &serde_json::to_vec(known).unwrap_or_default(),
        crate::ledger::Durability::Record,
    ) {
        eprintln!("onepipeline: the human-item probe record could not be written: {why}");
    }
}

/// Append one telemetry line to the file [`TELEMETRY_ENV`] names, if it names one.
pub(crate) fn record_telemetry(line: &serde_json::Value) {
    let Some(path) = std::env::var_os(TELEMETRY_ENV).filter(|v| !v.is_empty()) else {
        return;
    };
    if let Err(error) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()))
    {
        eprintln!(
            "onepipeline: cannot record human-item telemetry to {}: {error}",
            Path::new(&path).display()
        );
    }
}

fn fresh() -> Index {
    Index {
        version: INDEX_VERSION,
        ..Index::default()
    }
}

fn first_line(file: &mut std::fs::File) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut line = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(line);
        }
        if let Some(end) = buffer[..read].iter().position(|b| *b == b'\n') {
            line.extend_from_slice(&buffer[..end]);
            return Ok(line);
        }
        line.extend_from_slice(&buffer[..read]);
    }
}

pub(crate) fn event_id(seq: u64) -> String {
    format!("{STREAM}:{seq}")
}

/// The item as the journal first recorded it with a tracker bound: the content
/// its projection was first written with. Read only when the projection record
/// that keeps that content is lost.
pub(crate) fn first_tracked(journal: &Path, id: &str) -> Option<HumanItem> {
    let text = std::fs::read(journal).ok()?;
    text.split(|b| *b == b'\n')
        .filter_map(|line| parse_record(line).ok())
        .map(|(_, payload)| payload.item)
        .find(|item| item.id == id && item.tracker.is_some())
}

/// One record of the host journal: its sequence and the item event it carries.
pub(crate) fn parse_record(line: &[u8]) -> Result<(u64, HumanItemEventPayload), String> {
    parse_record_at(line).map(|(seq, _, payload)| (seq, payload))
}

/// One event of an item's history, read off the record that journalled it at
/// `at`: who took it is what the record says — the actor a reopen or a note
/// names, the resolver of a resolution — and a raise, which names nobody, is its
/// asker's own, the session that owns the item. Whose words it was is what the
/// record says too, and the manager's wherever it says nothing: a raise, an
/// auto-resolution, and every event of schema version 1.
pub(crate) fn history_entry(at: String, payload: &HumanItemEventPayload) -> HumanItemHistoryEntry {
    let asker = || {
        (
            format!("session:{}", payload.owner.session),
            None,
            super::Provenance::Manager,
        )
    };
    let (actor, on_behalf_of, provenance) = match (&payload.by, &payload.resolution) {
        (Some(by), _) => (by.actor.clone(), by.on_behalf_of.clone(), by.provenance),
        (None, _) if payload.action == HumanItemEventAction::Raised => asker(),
        (None, Some(resolution)) => (
            resolution.actor.clone(),
            resolution.on_behalf_of.clone(),
            resolution.provenance,
        ),
        // No event of this kind is written without a resolution or a `by`; one
        // is still an event of the item, and is listed as its asker's.
        (None, None) => asker(),
    };
    HumanItemHistoryEntry {
        action: payload.action,
        at,
        actor,
        on_behalf_of,
        provenance,
    }
}

/// [`parse_record`], with the instant the record was journalled at.
pub(crate) fn parse_record_at(line: &[u8]) -> Result<(u64, String, HumanItemEventPayload), String> {
    let envelope: Envelope = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    if envelope.stream != STREAM {
        return Err(format!("it is on stream {:?}", envelope.stream));
    }
    if !crate::event::written_at_a_known_version(&envelope) {
        return Err(format!(
            "it is written at envelope version {}, which this build does not read",
            envelope.v
        ));
    }
    let payload: HumanItemEventPayload =
        serde_json::from_value(serde_json::Value::Object(envelope.payload))
            .map_err(|e| e.to_string())?;
    let kind = serde_json::to_value(payload.action)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    if envelope.kind.0 != kind {
        return Err(format!(
            "its kind {} differs from its payload's action {kind}",
            envelope.kind.0
        ));
    }
    Ok((envelope.seq, envelope.ts, payload))
}

/// A run journal's cache key: its length and a digest of its final bytes.
fn run_key(journal: &Path) -> std::io::Result<(u64, String)> {
    let mut file = std::fs::File::open(journal)?;
    let length = file.metadata()?.len();
    let from = length.saturating_sub(RUN_TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    Ok((length, hex(&tail)))
}

/// A run whose blocked steps cannot be derived: its cached DAG is dropped, never
/// served stale, and the read says which run it could not count and why. Its
/// items stay listed; what they block in it is counted again once it reads.
/// Answers whether the index lost an entry.
fn unreadable(
    index: &mut Index,
    telemetry: &mut ReadTelemetry,
    run: &str,
    path: &Path,
    why: &dyn std::fmt::Display,
) -> bool {
    eprintln!(
        "onepipeline: the steps run {run} blocks are not counted: {} cannot be read: {why}",
        path.display()
    );
    telemetry.runs_unreadable += 1;
    index.runs.remove(run).is_some()
}

/// A run's DAG off its checkpoint and what was appended past it.
fn derive_dag(
    paths: &crate::ledger::RunPaths,
    journal_len: u64,
    tail: String,
) -> Result<RunDag, String> {
    let launch: crate::ledger::LaunchRecord =
        crate::ledger::read_json(&paths.launch()).map_err(|e| e.to_string())?;
    let state = crate::checkpoint::current(paths);
    let statuses = state.statuses();
    let nodes = state
        .graph
        .iter()
        .map(|node| {
            let status = statuses
                .get(&node.id)
                .copied()
                .unwrap_or(crate::graph::NodeStatus::Pending);
            DagNode {
                id: node.id.clone(),
                title: node
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| node.human_item.as_ref().map(|m| m.title.clone()))
                    .unwrap_or_else(|| node.id.clone()),
                deps: node.deps.clone(),
                human: node.kind == crate::plan::NodeKind::Human,
                undispatched: matches!(
                    status,
                    crate::graph::NodeStatus::Pending
                        | crate::graph::NodeStatus::Ready
                        | crate::graph::NodeStatus::Waiting
                        | crate::graph::NodeStatus::Blocked
                ),
                settled: super::expiry::Settlement::of(status),
            }
        })
        .collect();
    Ok(RunDag {
        journal_len,
        tail,
        plan: launch.project,
        nodes,
        ending: super::expiry::Ending::of(&state),
    })
}

/// The undispatched steps a work hold on `node` keeps from running: the node
/// itself unless it is the human step the item stands for, and everything that
/// depends on it, in plan order.
fn blocked_by_work<'a>(dag: &'a RunDag, node: &str) -> Vec<&'a DagNode> {
    let mut reached = BTreeSet::new();
    let mut frontier = vec![node.to_owned()];
    while let Some(at) = frontier.pop() {
        for dependent in dag.nodes.iter().filter(|n| n.deps.contains(&at)) {
            if reached.insert(dependent.id.clone()) {
                frontier.push(dependent.id.clone());
            }
        }
    }
    dag.nodes
        .iter()
        .filter(|n| n.undispatched)
        .filter(|n| reached.contains(&n.id) || (n.id == node && !n.human))
        .collect()
}

/// Every step an item holds, grouped by plan in plan order.
fn blocked_nodes(snapshot: &Snapshot, item: &HumanItem) -> Vec<(String, Vec<HumanItemNode>)> {
    if !item.is_blocking() {
        return Vec::new();
    }
    let mut groups: Vec<(String, Vec<HumanItemNode>)> = Vec::new();
    let mut push = |plan: &str, run: &str, node: &DagNode| {
        let entry = HumanItemNode {
            run: run.to_owned(),
            node: node.id.clone(),
            title: node.title.clone(),
        };
        match groups.iter_mut().find(|(p, _)| p == plan) {
            Some((_, nodes)) => nodes.push(entry),
            None => groups.push((plan.to_owned(), vec![entry])),
        }
    };
    match &item.block {
        HumanItemBlock::Nothing => {}
        HumanItemBlock::Work { run, node } => {
            if let Some(dag) = snapshot.runs.get(run) {
                for n in blocked_by_work(dag, node) {
                    push(&dag.plan, run, n);
                }
            }
        }
        HumanItemBlock::Plan { plan } => {
            for (run, dag) in snapshot.runs.iter().filter(|(_, d)| d.plan == *plan) {
                for n in dag.nodes.iter().filter(|n| n.undispatched) {
                    push(plan, run, n);
                }
            }
        }
        HumanItemBlock::Host => {
            for (run, dag) in &snapshot.runs {
                for n in dag.nodes.iter().filter(|n| n.undispatched) {
                    push(&dag.plan, run, n);
                }
            }
        }
    }
    groups
}

fn impact(groups: &[(String, Vec<HumanItemNode>)]) -> HumanItemBlocked {
    HumanItemBlocked {
        total: groups.iter().map(|(_, n)| n.len() as u64).sum(),
        plans: groups
            .iter()
            .map(|(plan, nodes)| HumanItemBlockedPlan {
                plan: plan.clone(),
                count: nodes.len() as u64,
                preview: nodes.iter().take(3).cloned().collect(),
            })
            .collect(),
    }
}

/// Whether the human step `item` stands for has yet to be attested, as its run's
/// own record says. An item standing for no step, or for one of a run that cannot
/// be read, has none waiting.
fn step_waits(snapshot: &Snapshot, item: &HumanItem) -> bool {
    super::runtime::node_of(item)
        .and_then(|(run, node)| snapshot.runs.get(run)?.nodes.iter().find(|n| n.id == node))
        .is_some_and(|step| step.undispatched)
}

fn reopen_of(
    config: &super::config::EffectiveConfig,
    snapshot: &Snapshot,
    item: &HumanItem,
) -> super::HumanItemReopen {
    super::reopen_availability(
        item,
        super::approval::undoable(config, item),
        step_waits(snapshot, item),
    )
}

pub(crate) fn view(
    config: &super::config::EffectiveConfig,
    snapshot: &Snapshot,
    item: &HumanItem,
) -> HumanItemView {
    HumanItemView {
        item: item.clone(),
        blocked: impact(&blocked_nodes(snapshot, item)),
        reopen: reopen_of(config, snapshot, item),
        checks: snapshot.checks.get(&item.id).cloned().unwrap_or_default(),
    }
}

pub(crate) fn detail(
    config: &super::config::EffectiveConfig,
    snapshot: &Snapshot,
    item: &HumanItem,
) -> HumanItemDetail {
    let groups = blocked_nodes(snapshot, item);
    HumanItemDetail {
        item: item.clone(),
        blocked: impact(&groups),
        nodes: groups.into_iter().flat_map(|(_, nodes)| nodes).collect(),
        reopen: reopen_of(config, snapshot, item),
        history: snapshot
            .histories
            .get(&item.id)
            .cloned()
            .unwrap_or_default(),
        checks: snapshot.checks.get(&item.id).cloned().unwrap_or_default(),
    }
}

fn rank(priority: Priority) -> u8 {
    match priority {
        Priority::Urgent => 0,
        Priority::High => 1,
        Priority::Medium => 2,
        Priority::Low => 3,
        Priority::None => 4,
    }
}

/// Whether one item is selected by a filter; state defaults to open.
pub(crate) fn selected(item: &HumanItem, filter: &HumanItemFilter) -> bool {
    filter.kind.is_none_or(|kind| item.kind == kind)
        && filter
            .blocking
            .is_none_or(|blocking| item.is_blocking() == blocking)
        && filter.priority.is_none_or(|p| item.priority == p)
        && item.state == filter.state.unwrap_or(HumanItemState::Open)
        && filter
            .session
            .as_ref()
            .is_none_or(|session| &item.owner.session == session)
        && filter
            .run
            .as_ref()
            .is_none_or(|run| item.owner.run.as_ref() == Some(run))
        && filter
            .plan
            .as_ref()
            .is_none_or(|plan| item.owner.plan.as_ref() == Some(plan))
        && filter
            .host
            .is_none_or(|host| (item.block == HumanItemBlock::Host) == host)
}

fn query(
    config: &super::config::EffectiveConfig,
    snapshot: &Snapshot,
    filter: &HumanItemFilter,
) -> Vec<HumanItemView> {
    let mut items: Vec<&HumanItem> = snapshot
        .items
        .values()
        .filter(|item| selected(item, filter))
        .collect();
    items.sort_by_key(|item| {
        (
            !item.is_blocking(),
            rank(item.priority),
            item.created_at.clone(),
            item.id.clone(),
        )
    });
    items
        .into_iter()
        .map(|item| view(config, snapshot, item))
        .collect()
}

/// One serialized writer: the journal's append lock held from the read the
/// action is validated against to the synced append it makes.
/// Whether this process wrote a question: a process that did runs no recovery pass, because
/// a question never touches the board.
static QUESTION_WRITTEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn wrote_a_question() -> bool {
    QUESTION_WRITTEN.load(Ordering::Relaxed)
}

thread_local! {
    /// Whether this thread is projecting: a tracker a projection binds is a write of its own.
    static PROJECTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn projecting() -> bool {
    PROJECTING.with(std::cell::Cell::get)
}

struct Writer<'a> {
    store: &'a HumanItems,
    file: std::fs::File,
    snapshot: Snapshot,
    next_seq: u64,
    last: Option<String>,
    /// Whether an append this writer made went into the emergency reserve.
    reserve_used: bool,
    /// The tasks this writer wrote: the ones its finish projects.
    written: BTreeSet<String>,
}

impl<'a> Writer<'a> {
    fn open(store: &'a HumanItems) -> Result<Self, HumanItemRefusal> {
        let path = store.journal();
        std::fs::create_dir_all(store.dir()).map_err(|e| storage("create", &store.dir(), e))?;
        // The append lock first, so no other writer appends between the read
        // the action is judged against and the record it makes.
        let file = crate::ledger::open_healed_for_append(&path)
            .map_err(|e| storage("open for appending", &path, e))?;
        let (snapshot, telemetry) = store.read()?;
        store.report(&telemetry);
        // The reserve is allocated while there is room; its allocation is also
        // the one probe of a journal outage, so a full disk that has cleared is
        // resolved here — by the capability that failed, and nothing else.
        let reserved = super::durable::ensure_reserve(&path).is_ok();
        let next_seq = snapshot
            .events
            .values()
            .filter_map(|id| id.rsplit(':').next()?.parse::<u64>().ok())
            .max()
            .map_or(0, |seq| seq + 1);
        let mut writer = Self {
            store,
            file,
            snapshot,
            next_seq,
            last: None,
            reserve_used: false,
            written: BTreeSet::new(),
        };
        if reserved {
            writer.clear(
                JOURNAL_NO_SPACE,
                "the human-item journal's filesystem has space again",
            )?;
        }
        writer.probe_dispatch_space()?;
        writer.probe_identities()?;
        Ok(writer)
    }

    /// Probe an open identity outage by the one capability that failed: the
    /// harness's own zero-turn usage read of exactly the identities that were
    /// refused — never a dispatch, never a model turn — at most every ten seconds.
    /// It clears when every one of them reports headroom.
    fn probe_identities(&mut self) -> Result<(), HumanItemRefusal> {
        if self.open_condition(IDENTITIES_REFUSED).is_none() {
            return Ok(());
        }
        let mut known = probes(self.store);
        let Some(Probe::Identities {
            cwd,
            identities,
            probed_at,
        }) = known.get_mut(IDENTITIES_REFUSED.as_str())
        else {
            return Ok(());
        };
        let now = crate::sys::now_millis();
        if probed_at.is_some_and(|at| now.saturating_sub(at) < IDENTITY_PROBE_EVERY_MS) {
            return Ok(());
        }
        *probed_at = Some(now);
        let (identities, cwd) = (identities.clone(), cwd.clone());
        keep_probes(self.store, &known);
        if super::runtime::identities_have_headroom(&identities, cwd) {
            self.clear(
                IDENTITIES_REFUSED,
                &format!("{} report headroom again", identities.join(", ")),
            )?;
        }
        Ok(())
    }

    /// Probe each open dispatch outage by the one capability that failed: a file
    /// created and removed in the directory a dispatch could not write.
    fn probe_dispatch_space(&mut self) -> Result<(), HumanItemRefusal> {
        if self.open_condition(DISPATCH_NO_SPACE).is_none() {
            return Ok(());
        }
        let Some(Probe::Space { dir }) = probes(self.store).remove(DISPATCH_NO_SPACE.as_str())
        else {
            return Ok(());
        };
        let probe = dir.join(format!(".onepipeline-space-probe-{}", crate::sys::pid()));
        let written = std::fs::write(&probe, b"probe");
        let _ = std::fs::remove_file(&probe);
        if written.is_ok() {
            self.clear(
                DISPATCH_NO_SPACE,
                &format!("{} accepts writes again", dir.display()),
            )?;
        }
        Ok(())
    }

    /// Bring the index up to what this writer appended, best effort: the
    /// journal already holds it, so a failure here costs the next reader a
    /// tail read and nothing else.
    fn finish(self) {
        drop(self.file);
        if self.last.is_some() {
            let _ = self.store.read();
        }
        self.store.project_written(&self.written);
    }

    fn append(
        &mut self,
        item: &HumanItem,
        action: HumanItemEventAction,
    ) -> Result<String, HumanItemRefusal> {
        self.append_by(item, action, None)
    }

    fn append_by(
        &mut self,
        item: &HumanItem,
        action: HumanItemEventAction,
        by: Option<HumanItemEventBy>,
    ) -> Result<String, HumanItemRefusal> {
        let (envelope, line) = self.envelope(self.next_seq, item, action, by, None)?;
        let appended = self.write(&line)?;
        let id = self.folded(item);
        self.carried(&envelope, appended, &item.owner.session)?;
        Ok(id)
    }

    /// Record every item as one answer of a batch: one synced write, so the records hold
    /// consecutive sequences and a carry never finds some of them, and one carry after it.
    /// Answers the batch's id and each record's event id.
    fn append_batch(
        &mut self,
        items: &[HumanItem],
    ) -> Result<(String, Vec<String>), HumanItemRefusal> {
        let seed = format!(
            "{}:{}:{}",
            self.next_seq,
            crate::sys::now_rfc3339(),
            crate::sys::pid()
        );
        let batch = HumanItemEventBatch {
            id: format!("hb-{}", &hex(seed.as_bytes())[..20]),
            size: items.len() as u64,
        };
        let mut lines = Vec::with_capacity(items.len());
        let mut last = None;
        for (at, item) in items.iter().enumerate() {
            let (envelope, line) = self.envelope(
                self.next_seq + at as u64,
                item,
                HumanItemEventAction::Answered,
                None,
                Some(batch.clone()),
            )?;
            lines.push(line);
            last = Some(envelope);
        }
        let appended = self.write(&lines.join("\n"))?;
        let events = items.iter().map(|item| self.folded(item)).collect();
        if let (Some(envelope), Some(item)) = (&last, items.first()) {
            self.carried(envelope, appended, &item.owner.session)?;
        }
        Ok((batch.id, events))
    }

    fn write(&mut self, line: &str) -> Result<super::durable::Appended, HumanItemRefusal> {
        let path = self.store.journal();
        super::durable::append(&path, &mut self.file, line)
    }

    /// Note the record just written for `item`, answering its event id.
    fn folded(&mut self, item: &HumanItem) -> String {
        let id = event_id(self.next_seq);
        self.next_seq += 1;
        match item.kind {
            HumanItemKind::Task => {
                self.written.insert(item.id.clone());
            }
            HumanItemKind::Question => QUESTION_WRITTEN.store(true, Ordering::Relaxed),
        }
        self.snapshot.items.insert(item.id.clone(), item.clone());
        self.snapshot.events.insert(item.id.clone(), id.clone());
        self.last = Some(id.clone());
        id
    }

    /// Carry what was just written, and say a full disk on the reserve it was written into.
    fn carried(
        &mut self,
        envelope: &Envelope,
        appended: super::durable::Appended,
        session: &str,
    ) -> Result<(), HumanItemRefusal> {
        let from_reserve = appended == super::durable::Appended::FromReserve;
        if from_reserve {
            self.reserve_used = true;
        }
        super::delivery::deliver(&self.store.root, envelope);
        if from_reserve {
            // The record that tells the host its journal is full is written into
            // the space the reserve released for exactly this.
            let path = self.store.journal();
            self.condition(
                JOURNAL_NO_SPACE,
                session,
                "Free space for the human-item journal",
                &format!(
                    "The filesystem holding {} has no space left. Human items are being \
                     recorded into its emergency reserve, which runs out; free space on it. \
                     This resolves itself once the journal can allocate its reserve again.",
                    path.display()
                ),
            )?;
        }
        Ok(())
    }

    /// The envelope and journal line of one event, numbered `seq`.
    fn envelope(
        &self,
        seq: u64,
        item: &HumanItem,
        action: HumanItemEventAction,
        by: Option<HumanItemEventBy>,
        batch: Option<HumanItemEventBatch>,
    ) -> Result<(Envelope, String), HumanItemRefusal> {
        let payload = HumanItemEventPayload {
            schema_version: super::EVENT_SCHEMA_VERSION,
            item_id: item.id.clone(),
            owner: item.owner.clone(),
            action,
            item: item.clone(),
            resolution: item.resolution.clone(),
            by,
            batch,
        };
        let serde_json::Value::Object(payload) = serde_json::to_value(&payload)
            .map_err(|e| conflict(format!("the item event cannot be serialized: {e}")))?
        else {
            return Err(conflict("the item event is not an object"));
        };
        let mut labels = crate::event::Labels::default();
        if let Some(run) = &item.owner.run {
            labels.run_id = Some(run.clone());
        }
        let kind = serde_json::to_value(action)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let envelope = Envelope {
            v: ENVELOPE_VERSION,
            ts: crate::sys::now_rfc3339(),
            stream: STREAM.to_owned(),
            seq,
            source: Source::Pipeline,
            kind: kind.as_str().into(),
            dimensions: Default::default(),
            labels,
            payload,
            artifacts: Vec::new(),
        };
        let line = serde_json::to_string(&envelope)
            .map_err(|e| conflict(format!("the item event cannot be serialized: {e}")))?;
        Ok((envelope, line))
    }

    /// The open item a host condition raised, if one is open.
    fn open_condition(&self, condition: HostCondition) -> Option<HumanItem> {
        let prefix = format!("{HOST_CONDITION_PREFIX}{}:", condition.as_str());
        self.snapshot
            .items
            .values()
            .find(|item| item.state == HumanItemState::Open && item.dedup_key.starts_with(&prefix))
            .cloned()
    }

    /// Raise one urgent host item for a condition, unless one is open for it.
    fn condition(
        &mut self,
        condition: HostCondition,
        session: &str,
        title: &str,
        body: &str,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        if let Some(open) = self.open_condition(condition) {
            let event = self
                .snapshot
                .events
                .get(&open.id)
                .cloned()
                .unwrap_or_default();
            return Ok(self.receipt(&open, event));
        }
        self.raise(HumanItemInput {
            schema_version: 1,
            dedup_key: format!(
                "{HOST_CONDITION_PREFIX}{}:{}",
                condition.as_str(),
                self.next_seq
            ),
            kind: HumanItemKind::Task,
            title: title.to_owned(),
            body: body.to_owned(),
            choices: Vec::new(),
            priority: Priority::Urgent,
            owner: super::HumanItemOwner {
                session: session.to_owned(),
                run: None,
                plan: None,
            },
            block: HumanItemBlock::Host,
            approval: None,
            approval_action: None,
            expiry: Vec::new(),
        })
    }

    /// Resolve the open item a condition raised, if any, as cleared.
    fn clear(&mut self, condition: HostCondition, reason: &str) -> Result<bool, HumanItemRefusal> {
        let Some(open) = self.open_condition(condition) else {
            return Ok(false);
        };
        self.resolve(
            &open,
            HumanItemState::Dismissed,
            HumanItemEventAction::AutoResolved,
            &Actor {
                actor: "engine".into(),
                on_behalf_of: None,
                provenance: super::Provenance::Manager,
            },
            None,
            Some(reason.to_owned()),
        )?;
        Ok(true)
    }

    fn receipt(&self, item: &HumanItem, event_id: String) -> HumanItemReceipt {
        HumanItemReceipt {
            item: view(&self.store.config, &self.snapshot, item),
            event_id,
        }
    }

    fn raise(&mut self, mut input: HumanItemInput) -> Result<HumanItemReceipt, HumanItemRefusal> {
        validate_input(&input)?;
        let id = item_id_for(&input.dedup_key);
        let raised = crate::sys::now_millis();
        let now = crate::sys::rfc3339_from_millis(raised);
        input.expiry = super::resolve_expiry(
            std::mem::take(&mut input.expiry),
            raised,
            super::expiry::raising_dir,
        )
        .map_err(conflict)?;
        if let Some(existing) = self.snapshot.items.get(&id).cloned() {
            if existing.kind != input.kind
                || existing.owner != input.owner
                || existing.block != input.block
            {
                return Err(conflict(format!(
                    "dedup_key {} already names item {} with another kind, owner or block",
                    input.dedup_key, existing.id
                )));
            }
            let unchanged = existing.title == input.title
                && existing.body == input.body
                && existing.choices == input.choices
                && existing.priority == input.priority
                && existing.approval == input.approval
                && existing.approval_action == input.approval_action
                && existing.expiry == input.expiry;
            if unchanged || existing.state != HumanItemState::Open {
                // A task raised again is written again: what its projection owes is tried.
                if existing.kind == HumanItemKind::Task {
                    self.written.insert(id.clone());
                }
                let event = self.snapshot.events.get(&id).cloned().unwrap_or_default();
                return Ok(self.receipt(&existing, event));
            }
            // The same open item, raised again with what its phase knows now:
            // updated in place, never a second item.
            let mut updated = existing;
            updated.title = input.title;
            updated.body = input.body;
            updated.choices = input.choices;
            updated.priority = input.priority;
            updated.approval = input.approval;
            updated.approval_action = input.approval_action;
            updated.expiry = input.expiry;
            updated.updated_at = now;
            let event = self.append(&updated, HumanItemEventAction::Raised)?;
            return Ok(self.receipt(&updated, event));
        }
        let item = HumanItem {
            schema_version: 1,
            id,
            dedup_key: input.dedup_key,
            kind: input.kind,
            title: input.title,
            body: input.body,
            choices: input.choices,
            priority: input.priority,
            owner: input.owner,
            block: input.block,
            approval: input.approval,
            approval_action: input.approval_action,
            state: HumanItemState::Open,
            resolution: None,
            tracker: None,
            expiry: input.expiry,
            created_at: now.clone(),
            updated_at: now,
        };
        let event = self.append(&item, HumanItemEventAction::Raised)?;
        Ok(self.receipt(&item, event))
    }

    fn resolve(
        &mut self,
        item: &HumanItem,
        state: HumanItemState,
        action: HumanItemEventAction,
        actor: &Actor,
        text: Option<String>,
        reason: Option<String>,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let resolved = resolved(item, state, actor, None, text, reason);
        let event = self.append(&resolved, action)?;
        Ok(self.receipt(&resolved, event))
    }

    /// Expire the item `held` names by its condition, if it is still open and still
    /// declares it. Answers the item as expired, or `None` where nothing was written.
    fn expire(&mut self, held: super::expiry::Held) -> Result<Option<HumanItem>, HumanItemRefusal> {
        let Some(item) = self.snapshot.items.get(&held.id).cloned() else {
            return Ok(None);
        };
        // Judged again under the append lock: a resolution, a reopen or a raise replacing
        // the conditions since the sweep read the item leaves it as that left it.
        // llmlint: ignore[changed_behavior_has_e2e] the window is a sweep's unlocked read and this locked write inside one process, which no journey can land another writer in without a failpoint the engine does not carry; the rule is the one every resolution here keeps — judged against the item under the lock — and a sweep after the change reads the item as it stands, as the rearm journey drives.
        if item.state != HumanItemState::Open || !item.expiry.contains(&held.condition) {
            return Ok(None);
        }
        let mut expired = item;
        expired.state = HumanItemState::Expired;
        expired.resolution = Some(HumanItemResolution {
            actor: "engine".into(),
            on_behalf_of: None,
            text: None,
            choice: None,
            reason: Some(held.reason),
            provenance: super::Provenance::Manager,
            condition: Some(held.condition),
        });
        expired.updated_at = crate::sys::now_rfc3339();
        self.append(&expired, HumanItemEventAction::Expired)?;
        Ok(Some(expired))
    }

    /// The item an after-the-fact action names, and who is taking it.
    fn acted_on(&self, id: &str, actor: &Actor) -> Result<HumanItem, HumanItemRefusal> {
        if actor.actor.trim().is_empty() {
            return Err(conflict("an action names its actor"));
        }
        self.snapshot
            .items
            .get(id)
            .cloned()
            .ok_or_else(|| conflict(format!("no such human item {id}")))
    }

    fn after_the_fact(
        &mut self,
        mut item: HumanItem,
        action: HumanItemEventAction,
        actor: Actor,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        item.updated_at = crate::sys::now_rfc3339();
        let by = HumanItemEventBy {
            actor: actor.actor,
            on_behalf_of: actor.on_behalf_of,
            provenance: actor.provenance,
        };
        let event = self.append_by(&item, action, Some(by))?;
        Ok(self.receipt(&item, event))
    }

    /// Take a resolution back. The refusal is what the item's views already say; a
    /// completed approval's undo runs under the lock, as its completion did, and
    /// nothing is recorded unless it answers that it undid the stored version.
    fn reopen(&mut self, id: &str, actor: Actor) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let mut item = self.acted_on(id, &actor)?;
        let config = &self.store.config;
        if let Some(reason) = super::reopen_refusal(
            &item,
            super::approval::undoable(config, &item),
            step_waits(&self.snapshot, &item),
        ) {
            return Err(conflict(reason));
        }
        // Only what the authority recorded is taken back: a task's completion, or a
        // question's answer with the choice it is bound to.
        if item.approval.is_some() && item.approved() {
            super::approval::undo(config, &item, &actor, super::approval::STAYS_COMPLETED)?;
        }
        item.state = HumanItemState::Open;
        item.resolution = None;
        // A reopened item is one a person wants back: its conditions go with the
        // resolution, so no sweep retires it again until a raise arms it anew. The
        // journal keeps what it held.
        item.expiry.clear();
        self.after_the_fact(item, HumanItemEventAction::Reopened, actor)
    }

    /// Set a completed item's comment or a dismissed item's reason. Who resolved it
    /// stays who resolved it, and the journal keeps every note.
    fn note(
        &mut self,
        id: &str,
        text: String,
        actor: Actor,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        if text.trim().is_empty() {
            return Err(conflict("a note's text must not be blank"));
        }
        let mut item = self.acted_on(id, &actor)?;
        let state = item.state;
        let resolution = item
            .resolution
            .as_mut()
            .filter(|_| matches!(state, HumanItemState::Completed | HumanItemState::Dismissed))
            .ok_or_else(|| conflict(super::NOTE_REFUSED))?;
        if state == HumanItemState::Completed {
            resolution.text = Some(text);
        } else {
            resolution.reason = Some(text);
        }
        self.after_the_fact(item, HumanItemEventAction::Noted, actor)
    }

    fn apply(
        &mut self,
        action: HumanItemAction,
        complete: &mut Approve<'_>,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let (id, actor, state, reason) = match action {
            HumanItemAction::Raise(input) => return self.raise(input),
            HumanItemAction::Reopen {
                id,
                actor,
                on_behalf_of,
                provenance,
            } => {
                let actor = Actor {
                    actor,
                    on_behalf_of,
                    provenance,
                };
                return self.reopen(&id, actor);
            }
            HumanItemAction::Note {
                id,
                text,
                actor,
                on_behalf_of,
                provenance,
            } => {
                let actor = Actor {
                    actor,
                    on_behalf_of,
                    provenance,
                };
                return self.note(&id, text, actor);
            }
            HumanItemAction::Answer {
                id,
                choice,
                text,
                actor,
                on_behalf_of,
                provenance,
            } => {
                let actor = Actor {
                    actor,
                    on_behalf_of,
                    provenance,
                };
                return match self.judge_answer(&id, choice.as_deref(), text.as_deref(), &actor)? {
                    Answerable::Repeat(receipt) => Ok(*receipt),
                    Answerable::Open(item) => {
                        if item.approves(choice.as_deref()) {
                            self.approve(&item, &actor, complete)?;
                        }
                        let answered = answered(&item, &actor, choice, text);
                        let event = self.append(&answered, HumanItemEventAction::Answered)?;
                        self.record_user_words(&item, &answered);
                        Ok(self.receipt(&answered, event))
                    }
                };
            }
            HumanItemAction::AnswerBatch { .. } => return Err(conflict(super::BATCH_ELSEWHERE)),
            HumanItemAction::Complete {
                id,
                actor,
                on_behalf_of,
                provenance,
            } => (
                id,
                Actor {
                    actor,
                    on_behalf_of,
                    provenance,
                },
                HumanItemState::Completed,
                None,
            ),
            HumanItemAction::Dismiss {
                id,
                reason,
                actor,
                on_behalf_of,
                provenance,
            } => (
                id,
                Actor {
                    actor,
                    on_behalf_of,
                    provenance,
                },
                HumanItemState::Dismissed,
                reason
                    .map(|r| r.trim().to_owned())
                    .filter(|r| !r.is_empty()),
            ),
        };
        if actor.actor.trim().is_empty() {
            return Err(conflict("an action names its actor"));
        }
        let item = self
            .snapshot
            .items
            .get(&id)
            .cloned()
            .ok_or_else(|| conflict(format!("no such human item {id}")))?;
        if state == HumanItemState::Completed && item.kind != HumanItemKind::Task {
            return Err(wrong_kind(&item, "completed; answer or dismiss it"));
        }
        if item.state != HumanItemState::Open {
            let held = item.resolution.as_ref();
            let identical =
                item.state == state && held.is_some_and(|r| r.text.is_none() && r.reason == reason);
            if identical {
                let event = self.snapshot.events.get(&id).cloned().unwrap_or_default();
                return Ok(self.receipt(&item, event));
            }
            return Err(already(&item));
        }
        if state == HumanItemState::Completed && item.approves(None) {
            self.approve(&item, &actor, complete)?;
        }
        let action = match state {
            HumanItemState::Completed => HumanItemEventAction::Completed,
            _ => HumanItemEventAction::Dismissed,
        };
        self.resolve(&item, state, action, &actor, None, reason)
    }

    /// Ask the authority to record `item`'s approval, before anything says it was
    /// given. A changed reference replaces the item and refuses: the replacement keeps
    /// its owner, block, choices and adapter, and nothing is recorded as approved.
    fn approve(
        &mut self,
        item: &HumanItem,
        actor: &Actor,
        complete: &mut Approve<'_>,
    ) -> Result<(), HumanItemRefusal> {
        let Some(replacement) = complete(item, actor)? else {
            return Ok(());
        };
        // The replacement first: a process stopped between the two records leaves
        // the obsolete item open beside it, and resolving that item again finds the
        // same changed version, re-raises the replacement as the one item its key
        // names, and dismisses the obsolete one.
        self.raise(replacement)?;
        self.resolve(
            item,
            HumanItemState::Dismissed,
            HumanItemEventAction::Dismissed,
            actor,
            None,
            Some(super::approval::REREAD.to_owned()),
        )?;
        Err(conflict(super::approval::REREAD))
    }

    /// Append a user's answer — `answered`, recorded on the open item `open` — to the
    /// history of every session the item concerns. Every answer path reaches this once
    /// per answer it newly records; an identical repeat records nothing.
    fn record_user_words(&self, open: &HumanItem, answered: &HumanItem) {
        let user = answered
            .resolution
            .as_ref()
            .is_some_and(|resolution| resolution.provenance == super::Provenance::User);
        if user {
            let sessions = self.store.concerned(open, &self.snapshot.items);
            crate::user_words::record_answer(answered, &sessions);
        }
    }

    /// Whether one answer may be recorded: the item it may be recorded on, or the receipt
    /// an identical repeat is answered with.
    fn judge_answer(
        &self,
        id: &str,
        choice: Option<&str>,
        text: Option<&str>,
        actor: &Actor,
    ) -> Result<Answerable, HumanItemRefusal> {
        if let Some(why) = super::answer_refusal(choice, text) {
            return Err(conflict(why));
        }
        if actor.actor.trim().is_empty() {
            return Err(conflict("an action names its actor"));
        }
        let item = self
            .snapshot
            .items
            .get(id)
            .cloned()
            .ok_or_else(|| conflict(format!("no such human item {id}")))?;
        if item.kind != HumanItemKind::Question {
            return Err(wrong_kind(&item, "answered; complete or dismiss it"));
        }
        if let Some(why) = choice.and_then(|c| super::unknown_choice(&item, c)) {
            return Err(conflict(why));
        }
        if item.state != HumanItemState::Open {
            let held = item.resolution.as_ref();
            let identical = item.state == HumanItemState::Answered
                && held.is_some_and(|r| r.text.as_deref() == text && r.choice.as_deref() == choice);
            if identical {
                let event = self.snapshot.events.get(id).cloned().unwrap_or_default();
                return Ok(Answerable::Repeat(Box::new(self.receipt(&item, event))));
            }
            return Err(already(&item));
        }
        Ok(Answerable::Open(Box::new(item)))
    }

    /// Judge each entry on its own, then record the accepted ones as one batch.
    fn answer_batch(
        &mut self,
        answers: Vec<HumanItemBatchAnswer>,
        actor: &Actor,
        complete: &mut Approve<'_>,
    ) -> Result<HumanItemBatchReceipt, HumanItemRefusal> {
        let mut accepted = Vec::new();
        let mut opened = Vec::new();
        let mut slots = Vec::with_capacity(answers.len());
        for entry in answers {
            let judged = self.judge_answer(
                &entry.id,
                entry.choice.as_deref(),
                entry.text.as_deref(),
                actor,
            );
            // An entry that approves asks its authority as a single answer does, and
            // one the authority refuses is refused alone.
            let judged = judged.and_then(|judged| match &judged {
                Answerable::Open(item) if item.approves(entry.choice.as_deref()) => {
                    self.approve(item, actor, complete).map(|()| judged)
                }
                _ => Ok(judged),
            });
            slots.push(match judged {
                Ok(Answerable::Open(item)) => {
                    accepted.push(answered(&item, actor, entry.choice, entry.text));
                    opened.push(*item);
                    Slot::New(accepted.len() - 1)
                }
                Ok(Answerable::Repeat(receipt)) => Slot::Repeat(receipt),
                Err(refusal) => Slot::Refused(entry.id, refusal),
            });
        }
        let (batch, events) = if accepted.is_empty() {
            (None, Vec::new())
        } else {
            let (batch, events) = self.append_batch(&accepted)?;
            for (open, answered) in opened.iter().zip(&accepted) {
                self.record_user_words(open, answered);
            }
            (Some(batch), events)
        };
        let mut receipt = HumanItemBatchReceipt {
            batch,
            answered: Vec::new(),
            refused: Vec::new(),
        };
        for slot in slots {
            match slot {
                Slot::New(at) => receipt
                    .answered
                    .push(self.receipt(&accepted[at], events[at].clone())),
                Slot::Repeat(repeat) => receipt.answered.push(*repeat),
                Slot::Refused(id, refusal) => {
                    receipt.refused.push(HumanItemBatchRefused { id, refusal });
                }
            }
        }
        Ok(receipt)
    }
}

/// What judging one answer found.
enum Answerable {
    /// An open question, which the answer may resolve.
    Open(Box<HumanItem>),
    /// An identical repeat of the answer already recorded.
    Repeat(Box<HumanItemReceipt>),
}

/// One batch entry, in the batch's order, between judging and recording.
enum Slot {
    New(usize),
    Repeat(Box<HumanItemReceipt>),
    Refused(String, HumanItemRefusal),
}

/// `item`, resolved as a person's action would resolve it.
fn resolved(
    item: &HumanItem,
    state: HumanItemState,
    actor: &Actor,
    choice: Option<String>,
    text: Option<String>,
    reason: Option<String>,
) -> HumanItem {
    let mut resolved = item.clone();
    resolved.state = state;
    resolved.resolution = Some(HumanItemResolution {
        actor: actor.actor.clone(),
        on_behalf_of: actor.on_behalf_of.clone(),
        text,
        choice,
        reason,
        provenance: actor.provenance,
        condition: None,
    });
    resolved.updated_at = crate::sys::now_rfc3339();
    resolved
}

fn answered(
    item: &HumanItem,
    actor: &Actor,
    choice: Option<String>,
    text: Option<String>,
) -> HumanItem {
    resolved(item, HumanItemState::Answered, actor, choice, text, None)
}

fn wrong_kind(item: &HumanItem, verb: &str) -> HumanItemRefusal {
    conflict(format!(
        "{} is a {}, which cannot be {verb}",
        item.id,
        match item.kind {
            HumanItemKind::Task => "task",
            HumanItemKind::Question => "question",
        }
    ))
}

fn already(item: &HumanItem) -> HumanItemRefusal {
    conflict(format!(
        "{} is already {}; a different resolution is refused",
        item.id,
        state_word(item.state)
    ))
}

pub(crate) fn state_word(state: HumanItemState) -> &'static str {
    match state {
        HumanItemState::Open => "open",
        HumanItemState::Answered => "answered",
        HumanItemState::Completed => "completed",
        HumanItemState::Dismissed => "dismissed",
        HumanItemState::Expired => "expired",
    }
}

/// Every check a raise holds its input to before it touches the store.
pub(crate) fn validate_input(input: &HumanItemInput) -> Result<(), HumanItemRefusal> {
    input.validate().map_err(conflict)?;
    if input.dedup_key.trim().is_empty() {
        return Err(conflict("dedup_key must not be blank"));
    }
    if input.owner.session.trim().is_empty() {
        return Err(conflict("owner.session must not be blank"));
    }
    match &input.block {
        HumanItemBlock::Work { run, node } if run.trim().is_empty() || node.trim().is_empty() => {
            Err(conflict("a work block names its run and node"))
        }
        HumanItemBlock::Plan { plan } if plan.trim().is_empty() => {
            Err(conflict("a plan block names its plan"))
        }
        _ => Ok(()),
    }
}
