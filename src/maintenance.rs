//! The **pool-maintenance schedule**: a persistent schedule a launch names, run
//! by an idle driver over the sibling's worktree pool.
//!
//! `onevcs` keeps warm worktree slots per identity and, since 0.27.0, carries
//! `pool_maintain`: run the host's own `maintain` command in each idle slot and
//! stamp the attempt on the slot as `last_maintained`. That library holds **no
//! schedule** — when maintenance runs is the caller's — and this crate holds **no
//! state**: the schedule here is a pure function of a host file and the
//! sibling's recorded stamp, so a slot is due exactly when
//! `last_maintained < now − every`, and the sibling decides it. That is what makes
//! late fine, never twice, and two drivers on one host safe by the same fact: a
//! sweep meeting another inside an identity is answered `Claimed`, and one that
//! has the identity to itself after the stamp is answered `NotDue`. `Claimed`
//! is not only a sweep that is running a command: the sibling takes the
//! identity's lock before it asks whether any slot is due, so a sweep that finds
//! nothing due holds it too, and two drivers pacing one host meet each other
//! that way long after the slot was maintained. Between runs nothing runs and
//! nothing needs to — a per-run timer would sweep on every run of a busy host
//! and never on a quiet one, and maintenance intervals are usually longer than a
//! DAG run.
//!
//! [`MaintenanceConfig`] is the file, handed to every launch the way
//! `--bus-config` is and retained in the launch record as its parsed document.
//! Its grammar is the sibling's: `every` is a `onevcs::Span` and `match` is a
//! `onevcs::rules::RuleMatch`, resolved through `onevcs::first_matching`, so the
//! span grammar and the match vocabulary have one implementation each and this
//! crate restates neither. `Sweep` is the **one** thread an idle driver starts:
//! it visits every registered identity in sorted order, resolves `every` (rule,
//! else default) and calls `onevcs::pool_maintain(Scope::Repo(identity),
//! Some(every))`. It is bounded by construction — every command runs under the
//! identity's own `timeout` — and a driver closing out stops it at the next
//! identity boundary: the identity in progress is finished, none is begun after
//! it, and the record says the sweep was cut short and names the identities it
//! never reached (divergence entry 97). Which identities
//! exist is [`onevcs::registered_identities`], the library form of the unindented
//! lines `onevcs repos` prints: the registry is keyed by normalized origin, so
//! what it answers is already the sorted order a sweep visits in, and a registry
//! this host cannot read is an error rather than a host with nothing registered.
//!
//! What reaches the run's record is **one** `pool-maintenance` entry per sweep
//! that did something — a slot ran, a due slot could not be maintained, an
//! identity was `Claimed`, one's `onevcs.toml` could not be read
//! (`MaintenanceUnreadable`), or one failed — carrying per identity and slot what
//! ran, how it ended, and the slot's `disk` before and after it, as the sibling
//! reports them. Which command runs is the sibling's to resolve: the repository's
//! own declaration, else the host's `maintain`. A sweep on which every identity answered
//! `NoMaintainCommand`, `NoSlots`, `NotDue` or `InUse` writes nothing: those are
//! the schedule and the pool working, they are the common case on a schedule
//! measured in days, and a record of them would be a record of nothing.
//!
//! **The same sweep retires finished branches** through `onevcs::retire_finished`,
//! excluding what this run's live nodes name; divergence entry 92 states the pass
//! and its `branches-retired` record.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use onevcs::rules::RuleMatch;
use onevcs::{IdentityOutcome, Scope, SlotOutcome, Span};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};

use crate::engine::Message;
use crate::error::{Error, Result};
use crate::graph::NodeStatus;
use crate::ledger::RunPaths;
use crate::payload::{
    BranchesRetired, CutReason, CutShort, RetiredBranch, RetirementTrigger, Unreached,
    UnretiredIdentity,
};
use crate::projection::RunState;

/// The flag a launch names the schedule with.
pub const FLAG: &str = "--maintenance-config";

/// The launch-config key a launch names the schedule with.
pub const KEY: &str = "maintenance_config";

/// The one version of the schedule document this build reads.
pub const SCHEDULE_VERSION: u32 = 1;

/// The environment variable bounding how often an idle driver starts a sweep.
///
/// In-memory pacing and nothing more: what decides whether a slot is maintained
/// is the sibling's own stamp, so the pace only bounds how often an idle driver
/// asks. Read from the environment of the process driving the run, as every
/// other bound this crate takes is, so a journey about it can move it.
pub const PACE_ENV: &str = "ONEPIPELINE_MAINTENANCE_PACE_SECONDS";

/// How often an idle driver starts a sweep when nothing overrides it.
///
/// Ten minutes. A sweep on a schedule measured in days answers `NotDue` for
/// every slot almost every time it is asked, and each ask is a survey of every
/// identity's records on this host — cheap, but not free, and not worth paying
/// on every idle pass of a loop that otherwise waits on its channel alone.
pub const DEFAULT_PACE_SECONDS: u64 = 600;

/// How long a driver whose pace has come due but whose pass was not idle waits
/// before it asks itself again.
///
/// The bound every other answer the loop owes on a clock is held to: a driver
/// at its concurrency ceiling or on a host with no free slot re-asks on this
/// cadence rather than on every pass, and a dispatch settling wakes it sooner.
const RECHECK: Duration = Duration::from_secs(60);

/// The test failpoint a driver's first sweep meets inside its first identity,
/// before asking the sibling about it, so a journey can hold a sweep in progress.
const IDENTITY_GATE_ENV: &str = "ONEPIPELINE_TEST_MAINTENANCE_IDENTITY_GATE";

/// The test failpoint a driver meets the first time it raises a sweep's stop, before
/// it waits for the sweep, so a journey knows the stop is up.
const STOP_GATE_ENV: &str = "ONEPIPELINE_TEST_MAINTENANCE_STOP_GATE";

/// The test failpoint a retirement pass meets at every identity, once it has begun
/// reading what the run names there and before it retires anything, so a journey can
/// order what the run comes to name against that read.
const NAMES_GATE_ENV: &str = "ONEPIPELINE_TEST_RETIREMENT_NAMES_GATE";

/// How often a retirement pass waiting on the loop for what the run names looks
/// at its sweep's `stop`: the loop that would answer may be the one joining it.
const NAMES_STOP_POLL: Duration = Duration::from_millis(50);

/// The longest a closing driver waits for a joined sweep's last report to come
/// through the loop's journal relay: the thread has sent it, so what is left is
/// one hop through a thread with nothing else in flight.
const LAST_REPORT_WAIT: Duration = Duration::from_secs(30);

/// Meet `variable`'s failpoint the first time `met` is asked, and never again.
fn meet_once(met: &AtomicBool, variable: &str) {
    if !met.swap(true, Ordering::SeqCst) {
        let _ = crate::ordering::meet(variable);
    }
}

/// The schedule document a launch names: how often each identity's idle slots
/// are maintained.
///
/// External input — a file an operator wrote — so it is versioned and closed:
/// an unknown key is refused by name rather than dropped, a `version` this
/// build does not read is refused by its number, a rule naming no match field
/// is refused as one, and a malformed span is refused by the sibling's own
/// grammar. All of it before a run is minted, so a launch that could not be
/// honoured never cuts a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceConfig {
    /// Schema version; [`SCHEDULE_VERSION`] is the one this build reads.
    // llmlint: ignore[invalid_states_unrepresentable] the number the document declares, as `LaunchConfig::schema_version` and `Plan::schema_version` carry theirs: the contract's own block fixes this field as `version: 1`, a refusal by number is the loader's — `load` turns down every other value before anything reads the document — and a version enum here would be a public shape the contract does not name, refusing a later document by failing to parse rather than by naming the number it declares.
    pub version: u32,
    /// The cadence every identity no rule matches is maintained on.
    pub default: MaintenanceDefault,
    /// The rules, first match wins. Omitted when empty, so a document naming
    /// none round-trips as the file wrote it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<MaintenanceRule>,
}

/// The cadence for every identity no rule matches.
///
/// `every` is the only key it carries: no `at`, no cron shape. A schedule whose
/// only state is the sibling's recorded stamp has nothing to say about *when*
/// beyond how long ago is too long.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceDefault {
    /// How old a slot's `last_maintained` may be before it is due, as the
    /// sibling spells a span: digits then `s`, `m`, `h` or `d`, nothing else.
    #[serde(deserialize_with = "every")]
    pub every: Span,
}

/// One rule: which identities it applies to, and their cadence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceRule {
    /// What this rule applies to, in the sibling's own rules vocabulary. At
    /// least one of its fields is named; the ones that are must all match.
    #[serde(rename = "match", deserialize_with = "matching")]
    pub r#match: RuleMatch,
    /// The cadence for the identities it matches.
    #[serde(deserialize_with = "every")]
    pub every: Span,
}

impl MaintenanceConfig {
    /// Read a schedule file: JSON, or the YAML the document is written in, of
    /// which JSON is a subset.
    ///
    /// `spelling` is what carried the path — the flag or the launch-config key
    /// — and every refusal opens with it and the path, so an operator reads
    /// which of the two documents to fix.
    ///
    /// # Errors
    ///
    /// [`Error::Ledger`] for a file that cannot be read, and [`Error::Invalid`]
    /// for a document this schema does not accept: an unknown key, a `version`
    /// other than [`SCHEDULE_VERSION`], a rule naming no match field, or a span
    /// the sibling's grammar refuses — each naming the key at fault.
    pub fn load(spelling: &str, path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Ledger {
            path: path.to_path_buf(),
            source,
        })?;
        let named = |why: String| Error::Invalid(format!("{spelling} {}: {why}", path.display()));
        let config: Self = crate::yaml::from_str(&text).map_err(named)?;
        if config.version != SCHEDULE_VERSION {
            return Err(named(format!(
                "`version` is {}, and this build reads {SCHEDULE_VERSION} — set `version: \
                 {SCHEDULE_VERSION}`",
                config.version
            )));
        }
        Ok(config)
    }

    /// The cadence one identity is maintained on: its first matching rule's,
    /// else the default's.
    ///
    /// Matched by the sibling's own matcher over the sibling's own resolution of
    /// the identity, so `match:` here reads exactly as it does in that library's
    /// rules, releases and workspaces files.
    ///
    /// # Errors
    ///
    /// The sibling's own refusal, where `identity` resolves to nothing it has
    /// registered.
    pub fn every_for(&self, identity: &str) -> std::result::Result<Span, String> {
        let criteria: Vec<RuleMatch> = self.rules.iter().map(|rule| rule.r#match.clone()).collect();
        let matched =
            onevcs::first_matching(&criteria, identity).map_err(|failure| failure.to_string())?;
        Ok(matched.map_or(self.default.every, |index| self.rules[index].every))
    }
}

/// Read a span as the sibling's grammar reads one, refused by this key's name.
///
/// Through `Span`'s own `FromStr`, so what may spell a span is that library's
/// list and never a second one here; the refusal carries its sentence, which
/// ends with the grammar.
fn every<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Span, D::Error> {
    let value = Value::deserialize(deserializer)?;
    let text = match &value {
        Value::String(text) => text.as_str(),
        other => {
            return Err(serde::de::Error::custom(format!(
                "`every` holds {other}, which is not a span — write digits then one of s, m, h \
                 or d, such as 7d"
            )))
        }
    };
    text.parse::<Span>()
        .map_err(|why| serde::de::Error::custom(format!("`every`: {why}")))
}

/// Read a `match` as the sibling's own [`RuleMatch`], refusing a field it does
/// not have and a rule that names none.
///
/// The sibling's type drops a key it does not know rather than refusing it, so
/// the document's keys are compared against what that type kept: a key that
/// did not survive the round trip is one the vocabulary has no field for. That
/// asks the sibling which fields exist rather than keeping a list here.
fn matching<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<RuleMatch, D::Error> {
    let written = Map::<String, Value>::deserialize(deserializer)?;
    let read: RuleMatch = serde_json::from_value(Value::Object(written.clone()))
        .map_err(|why| serde::de::Error::custom(format!("`match`: {why}")))?;
    let kept = serde_json::to_value(&read)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    if let Some(unknown) = written.keys().find(|key| !kept.contains_key(*key)) {
        let known: Vec<String> = kept.keys().cloned().collect();
        return Err(serde::de::Error::custom(format!(
            "`match` names `{unknown}`, which is not a field a match has{}",
            if known.is_empty() {
                String::new()
            } else {
                format!("; it names {}", known.join(", "))
            }
        )));
    }
    if kept.is_empty() {
        return Err(serde::de::Error::custom(
            "`match` names no field — a rule matches on at least one of the identity's host, \
             owner, name or path",
        ));
    }
    Ok(read)
}

/// The pace an idle driver starts sweeps at, from the environment or the default.
fn pace() -> Duration {
    Duration::from_secs(
        std::env::var(PACE_ENV)
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(DEFAULT_PACE_SECONDS),
    )
}

/// Whether this host has room for a sweep: the local executor reports a free
/// slot.
///
/// The executor's own report, read the way `start_ready` reads it before a
/// dispatch — cores less the load, or what [`crate::executor::LOAD1_ENV`]
/// states for a host whose load average is not this process's measure.
pub(crate) fn host_has_room() -> bool {
    crate::executor::Executor::capacity(&crate::executor::LocalExecutor).slots_free > 0
}

/// One identity, as one sweep left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Maintained {
    /// The identity key.
    pub(crate) identity: String,
    /// The cadence it was maintained on.
    pub(crate) every: Span,
    /// What the sibling answered, or why it could not be asked.
    pub(crate) outcome: std::result::Result<IdentityOutcome, String>,
}

impl Maintained {
    fn is_recorded(&self) -> bool {
        match &self.outcome {
            Err(_)
            | Ok(IdentityOutcome::Claimed { .. } | IdentityOutcome::MaintenanceUnreadable { .. }) => {
                true
            }
            Ok(IdentityOutcome::Slots(slots)) => slots.iter().any(|slot| {
                matches!(
                    slot.outcome,
                    SlotOutcome::Ran { .. }
                        | SlotOutcome::Unavailable { .. }
                        | SlotOutcome::Broken { .. }
                )
            }),
            Ok(IdentityOutcome::NoMaintainCommand | IdentityOutcome::NoSlots) => false,
        }
    }

    /// The record's entry for this identity: the sibling's outcome as the
    /// sibling serializes it, or the reason there is none — an outcome the
    /// sibling's own `Serialize` refused is recorded as that refusal rather than
    /// dropped or panicked over.
    fn payload(&self) -> Value {
        let mut entry = json!({
            "identity": self.identity,
            "every": self.every.to_string(),
        });
        let answer = match &self.outcome {
            Ok(outcome) => serde_json::to_value(outcome)
                .map_err(|why| format!("the sibling's outcome could not be recorded: {why}")),
            Err(why) => Err(why.clone()),
        };
        match answer {
            Ok(outcome) => entry["outcome"] = outcome,
            Err(why) => entry["error"] = json!(crate::engine::bounded(&why)),
        }
        entry
    }
}

/// One branch a live node of this run names, which the sweep's retirement pass is
/// told to leave alone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Named {
    /// The repository the node names, as it names it; `None` for a node naming a
    /// branch and no repository, which is left alone in every identity.
    pub(crate) repo: Option<String>,
    /// The branch name as the node, its `resume` or its session carries it, which
    /// `onevcs` compares an exclusion by exactly.
    pub(crate) branch: String,
}

/// Every branch a node of this run in a live state names: its `branch`, its
/// `resume.branch`, and its current dispatch session's branch.
///
/// Live is every status a node can still move out of — pending, ready and running,
/// and the held ones: waiting, blocked, parked, complete-but-draft and
/// complete-but-held — and one
/// more: a lifecycle node settled `done` whose change is unlanded, which is a
/// draft awaiting review that a `rework` continues and a restack moves, so the
/// branch it settled on is named too. Every other settled node's branch is
/// `onevcs`'s to judge like any other.
pub(crate) fn live_branches(
    state: &RunState,
    statuses: &std::collections::BTreeMap<String, NodeStatus>,
) -> Vec<Named> {
    let mut named = std::collections::BTreeSet::new();
    for (id, status) in statuses {
        // llmlint: ignore[changed_behavior_has_e2e] what it changes is a name handed to
        // `onevcs`'s retirement, which retires only a branch whose content its base already
        // carries — a draft in review carries work its base does not, so a journey's idle
        // pass would keep it with or without this name, and the exclusion cannot be told
        // apart end to end. `a_done_unlanded_lifecycle_node_names_the_branch_it_settled_on`
        // holds that the engine names it, as `a_running_node_names_its_open_sessions_branch`
        // holds the session cell for the same reason.
        let in_review = *status == NodeStatus::Done
            && state.landings.get(id) == Some(&crate::graph::Landing::Unlanded);
        if !in_review
            && matches!(
                status,
                NodeStatus::Done | NodeStatus::Failed | NodeStatus::Skipped | NodeStatus::Cancelled
            )
        {
            continue;
        }
        let Some(node) = state.graph.get(id) else {
            continue;
        };
        if in_review && node.repo.is_none() {
            continue;
        }
        if in_review {
            if let Some(branch) = state.branches.get(id).filter(|branch| !branch.is_empty()) {
                named.insert(Named {
                    repo: node.repo.clone(),
                    branch: branch.clone(),
                });
            }
        }
        let session = state
            .sessions
            .get(id)
            .map(|s| s.branch().as_str().to_owned());
        let resumed = node.resume.as_ref().map(|resume| resume.branch.clone());
        for branch in [node.branch.clone(), resumed, session]
            .into_iter()
            .flatten()
        {
            if !branch.is_empty() {
                named.insert(Named {
                    repo: node.repo.clone(),
                    branch,
                });
            }
        }
    }
    named.into_iter().collect()
}

/// Folded from every identity's `retire_finished` answer, and journalled as one
/// `branches-retired` only where it holds a retirement or a failure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Retirements {
    pub(crate) retired: Vec<RetiredBranch>,
    /// Every identity whose pass failed, and every branch whose deletion did not
    /// finish.
    pub(crate) failed: Vec<UnretiredIdentity>,
    /// Every identity the pass never began because the driver was closing out,
    /// in visiting order; empty for a pass that reached them all.
    pub(crate) unreached: Vec<String>,
}

impl Retirements {
    /// Fold one identity's `retire_finished` answer in: a call that failed is one
    /// failure against the identity, a retired branch an entry, and a branch some
    /// copy of which a deletion did not reach a failure naming it and each such
    /// copy. A branch kept, or already retired, is nothing to record.
    fn take(&mut self, identity: &str, pass: onevcs::Result<onevcs::RetirementPassReport>) {
        let report = match pass {
            Ok(report) => report,
            Err(error) => {
                self.failed.push(UnretiredIdentity {
                    identity: identity.to_owned(),
                    branch: None,
                    error: crate::engine::bounded(&error.to_string()),
                });
                return;
            }
        };
        for examined in report.examined {
            let retirement = &examined.retirement;
            match examined.outcome {
                onevcs::RetireOutcome::Retired => self.retired.push(RetiredBranch {
                    identity: retirement.identity.clone(),
                    branch: retirement.branch.clone(),
                    class: retirement.class,
                    proof: serde_json::to_value(&retirement.proof).unwrap_or(Value::Null),
                    trigger: RetirementTrigger::Pass,
                }),
                onevcs::RetireOutcome::Incomplete => self.failed.push(UnretiredIdentity {
                    identity: retirement.identity.clone(),
                    branch: Some(retirement.branch.clone()),
                    error: crate::engine::bounded(
                        &examined
                            .failed
                            .iter()
                            .map(|holder| {
                                format!(
                                    "{} {}: {}",
                                    holder.kind.as_str(),
                                    holder.location,
                                    holder.error
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("; "),
                    ),
                }),
                onevcs::RetireOutcome::WouldRetire
                | onevcs::RetireOutcome::AlreadyRetired
                | onevcs::RetireOutcome::Kept => {}
            }
        }
    }

    /// The pass a sweep never began, its maintenance having been cut short:
    /// every identity it would have visited is unreached.
    fn never_begun(keys: Vec<String>) -> Self {
        Self {
            unreached: keys,
            ..Self::default()
        }
    }

    /// A sweep that retired nothing and failed nowhere is the common case on an
    /// idle host, and writes no record; one cut short writes one regardless,
    /// because the cut is itself news.
    fn is_recorded(&self) -> bool {
        !self.retired.is_empty() || !self.failed.is_empty() || !self.unreached.is_empty()
    }

    /// The `branches-retired` record's payload.
    fn payload(&self) -> Map<String, Value> {
        match serde_json::to_value(BranchesRetired {
            retired: self.retired.clone(),
            failed: self.failed.clone(),
            cut_short: cut_short(&self.unreached),
        }) {
            Ok(Value::Object(payload)) => payload,
            // llmlint: ignore[changed_behavior_has_e2e] unreachable by construction: a
            // struct of strings and serialized values serializes to an object.
            _ => Map::new(),
        }
    }
}

/// The exclusions one identity's pass is told, out of what the run names:
/// every branch named against a repository resolving to that identity, and every
/// branch [`resolved`] left alone in every identity.
fn excluded_in(identity: &str, named: &[(Option<String>, String)]) -> Vec<onevcs::BranchRef> {
    named
        .iter()
        .filter(|(key, _)| key.as_deref().is_none_or(|key| key == identity))
        .map(|(_, branch)| onevcs::BranchRef {
            identity: identity.to_owned(),
            branch: branch.clone(),
        })
        .collect()
}

/// Resolve each named branch's repository to the identity key `onevcs` compares
/// an exclusion by, through `resolve`: `None` where it is to be left alone in
/// every identity.
///
/// A repository that does not resolve is one of those, and is said on stderr. Which
/// identity it meant is exactly what is unknown, so leaving its branch alone
/// everywhere is the one answer that cannot retire a branch a live node needs.
// llmlint: ignore-block[changed_behavior_has_e2e] the refusal arm is unreachable from the
// binary: `start` and every verb that adds a node refuse a repository `onevcs` does not
// resolve, and `onevcs` has no verb that unregisters one under a live run.
// `tests::a_repository_that_does_not_resolve_is_left_alone_in_every_identity` holds it.
fn resolved(
    named: &[Named],
    resolve: impl Fn(&str) -> std::result::Result<String, String>,
) -> Vec<(Option<String>, String)> {
    let mut keys: std::collections::BTreeMap<String, Option<String>> =
        std::collections::BTreeMap::new();
    named
        .iter()
        .map(|one| {
            let key = one.repo.as_ref().and_then(|repo| {
                keys.entry(repo.clone())
                    .or_insert_with(|| match resolve(repo) {
                        Ok(key) => Some(key),
                        Err(error) => {
                            eprintln!(
                                "onepipeline: the retirement pass could not resolve repository \
                                 {repo} ({error}), so the branches this run's live nodes name \
                                 against it are left alone in every identity"
                            );
                            None
                        }
                    })
                    .clone()
            });
            (key, one.branch.clone())
        })
        .collect()
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// What one sweep's maintenance did: every identity it visited, and how the
/// enumeration went. The sweep's retirement pass reports apart, as [`Retirements`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PoolsMaintained {
    /// When the sweep started, RFC3339, stamped by `sys::now_rfc3339` and carried
    /// to the record as the record's own document spells it.
    // llmlint: ignore[invalid_states_unrepresentable] the instant is a `String` on every record this crate writes — `LaunchRecord::started_at`, the envelope's `ts` — and on the sibling's `SlotStatus::last_maintained` beside it; the one writer is `sys::now_rfc3339`, and `payload::PoolMaintenance` declares the same shape.
    pub(crate) started_at: String,
    /// Every identity it visited, in sorted order; or why the identities could
    /// not be enumerated at all, where they could not.
    pub(crate) identities: std::result::Result<Vec<Maintained>, String>,
    /// Every identity the pass never began because the driver was closing out,
    /// in visiting order; empty for a pass that reached them all, and for one
    /// that could not enumerate them.
    pub(crate) unreached: Vec<String>,
}

impl PoolsMaintained {
    /// Whether this sweep is written into the record at all: one cut short is,
    /// whatever it visited, because the cut is itself news.
    fn is_recorded(&self) -> bool {
        !self.unreached.is_empty()
            || self.identities.as_ref().map_or(true, |identities| {
                identities.iter().any(Maintained::is_recorded)
            })
    }

    /// The `pool-maintenance` record's payload.
    fn payload(&self) -> Map<String, Value> {
        let mut payload = crate::journal::payload(&[
            ("started_at", json!(self.started_at)),
            (
                "identities",
                Value::Array(
                    self.identities
                        .iter()
                        .flatten()
                        .filter(|identity| identity.is_recorded())
                        .map(Maintained::payload)
                        .collect(),
                ),
            ),
        ]);
        if let Err(failure) = &self.identities {
            payload.insert("error".to_owned(), json!(crate::engine::bounded(failure)));
        }
        if let Some(cut) = cut_short(&self.unreached) {
            payload.insert("cut_short".to_owned(), json!(cut));
        }
        payload
    }
}

/// A record's `cut_short`, where the pass left any identity unreached.
fn cut_short(unreached: &[String]) -> Option<CutShort> {
    Unreached::new(unreached.to_vec()).map(|unreached| CutShort {
        reason: CutReason::DriverClosing,
        unreached,
    })
}

/// Visit each key in order until `stop` is raised, and answer the keys never
/// begun.
///
/// `stop` is read before each key and only there: a key once begun runs to
/// completion, so nothing is abandoned inside a call into the sibling.
fn visit(keys: &[String], stop: &AtomicBool, mut each: impl FnMut(&String)) -> Vec<String> {
    for (at, key) in keys.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            return keys[at..].to_vec();
        }
        each(key);
    }
    Vec::new()
}

fn identities() -> std::result::Result<Vec<String>, String> {
    crate::spans::within("onevcs:registered_identities", || {
        onevcs::registered_identities()
    })
    .map_err(|error| format!("the host's registered identities could not be read: {error}"))
}

/// Maintain every registered identity once, on the schedule, stopping at the
/// next identity boundary once `stop` is raised; and every registered key, which
/// the retirement pass then walks.
fn maintain_pools(config: &MaintenanceConfig, stop: &AtomicBool) -> (PoolsMaintained, Vec<String>) {
    let started_at = crate::sys::now_rfc3339();
    let keys = match identities() {
        Ok(keys) => keys,
        Err(failure) => {
            return (
                PoolsMaintained {
                    started_at,
                    identities: Err(failure),
                    unreached: Vec::new(),
                },
                Vec::new(),
            )
        }
    };
    let mut identities = Vec::with_capacity(keys.len());
    let unreached = visit(&keys, stop, |identity| {
        static MET: AtomicBool = AtomicBool::new(false);
        meet_once(&MET, IDENTITY_GATE_ENV);
        identities.push(maintain(config, identity.clone()));
    });
    (
        PoolsMaintained {
            started_at,
            identities: Ok(identities),
            unreached,
        },
        keys,
    )
}

/// Retire each identity's finished branches, leaving alone every branch the run
/// names as the pass reaches that identity.
///
/// Asked of the loop at each identity rather than once for the sweep, so a node
/// that came to name a branch after the sweep started — a retry pinned to it, a
/// node added naming it — is left alone by every identity the pass has yet to
/// reach. Asked rather than read off a copy the loop refreshes: the loop answers
/// on its own thread, which applies an edit before it answers the edit's
/// envelope, so every edit answered before the pass reached an identity is in
/// what that identity is told — however far the rest of the loop's pass has got.
///
/// A pass of its own once every identity is maintained, rather than one
/// interleaved with them, so the maintenance is recorded when it is done: a
/// retirement pass costs several times what a pool maintenance does, and a
/// record held back behind it reaches a reader only after the next sweep may
/// already have maintained the same slots again.
///
/// An identity is begun once the loop has answered for it, and the one in
/// progress runs its whole `retire_finished`, every deletion and record in it
/// included. Once `stop` is raised no further identity is: the loop raising it is
/// closing, and answers nothing more.
fn retire(keys: &[String], tx: &Sender<Message>, stop: &AtomicBool) -> Retirements {
    let mut retirements = Retirements::default();
    if keys.is_empty() {
        return retirements;
    }
    let providers = onevcs::Providers::real();
    for (at, identity) in keys.iter().enumerate() {
        let Some(current) = named_now(tx, stop) else {
            retirements.unreached = keys[at..].to_vec();
            break;
        };
        let named = resolved(&current, |repo| {
            providers
                .vcs
                .resolve_identity(repo)
                .map(|identity| identity.origin)
                .map_err(|error| error.to_string())
        });
        retirements.take(
            identity,
            crate::vcs::moving_branches(|| {
                crate::spans::within("onevcs:retire_finished", || {
                    onevcs::retire_finished(
                        &providers,
                        &onevcs::RetirePass {
                            scope: Scope::Repo(identity.clone()),
                            exclude: excluded_in(identity, &named),
                            dry_run: false,
                        },
                    )
                })
            }),
        );
    }
    retirements
}

/// Every branch a live node of this run names, as the loop answers on its own
/// thread; `None` where it never will — `stop` is raised, because the loop that
/// would answer is closing and joining this thread, or the loop has gone.
fn named_now(tx: &Sender<Message>, stop: &AtomicBool) -> Option<Vec<Named>> {
    let (answer, answered) = mpsc::channel();
    // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
    // reaches the two `None`s for a loop that has gone — the send refused, the answer
    // dropped unanswered: the loop keeps its receiver, and with it every queued
    // request's answer, until it has joined this thread, because `close`, `retired`
    // and the sweep's `Drop` join it first and `converge` drops its `Maintenance`
    // before its receiver. The unit test
    // `a_pass_waits_on_the_loop_for_what_the_run_names_and_no_longer` holds that a
    // gone loop begins nothing. A closing loop's stop, the arm below, is driven by
    // `maintenance::a_closing_driver_cuts_a_retirement_pass_waiting_on_what_the_run_names`.
    tx.send(Message::Naming(answer)).ok()?;
    let _ = crate::ordering::meet(NAMES_GATE_ENV);
    loop {
        match answered.recv_timeout(NAMES_STOP_POLL) {
            Ok(named) => return Some(named),
            Err(RecvTimeoutError::Disconnected) => return None,
            // llmlint: ignore-end[changed_behavior_has_e2e]
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::SeqCst) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn maintain(config: &MaintenanceConfig, identity: String) -> Maintained {
    let every = match config.every_for(&identity) {
        Ok(every) => every,
        Err(why) => {
            return Maintained {
                identity,
                every: config.default.every,
                outcome: Err(why),
            }
        }
    };
    let outcome = crate::vcs::moving_branches(|| {
        crate::spans::within("onevcs:pool_maintain", || {
            onevcs::pool_maintain(Scope::Repo(identity.clone()), Some(every))
        })
    })
    .map_err(|failure| failure.to_string())
    .and_then(|report| {
        report
            .identities
            .into_iter()
            .next()
            .map(|maintained| maintained.outcome)
            .ok_or_else(|| "the sibling answered for no identity".to_owned())
    });
    Maintained {
        identity,
        every,
        outcome,
    }
}

/// The one maintenance thread a driver runs at a time.
///
/// Started on an idle pass, it hands its [`PoolsMaintained`] and then its
/// [`Retirements`] back over the loop's own channel, and is joined where the
/// loop takes up the second — or, where the loop ends first, by
/// [`Maintenance::close`] or when this is dropped. A join first raises `stop`, so
/// a driver closing out waits for the identity in progress and no more: the
/// sweep begins no further identity, in either pass, and a pool pass cut short
/// begins no retirement pass at all. That wait is bounded by construction: every
/// command the sweep runs is under its identity's own `timeout`. What the cut
/// left due, other drivers' idle passes and the host's own sweep pick up.
///
/// While it is live the run root carries a marker, which is what lets `status`
/// — another process — say a maintenance is in progress.
pub(crate) struct Sweep {
    handle: Option<JoinHandle<()>>,
    paths: RunPaths,
    /// Raised when the driver stops waiting on the sweep; read by the thread
    /// before it begins each identity.
    stop: Arc<AtomicBool>,
}

impl Sweep {
    /// Start one sweep. `None` where this host will not start a thread, which
    /// is reported and costs nothing else: the schedule is asked again at the
    /// next pace.
    fn start(config: MaintenanceConfig, paths: &RunPaths, tx: Sender<Message>) -> Option<Self> {
        let started_at = crate::sys::now_rfc3339();
        // The marker before the thread, so no reader meets a live sweep with
        // nothing on disk saying so. A marker that could not be written costs
        // the sweep nothing: `status` then says nothing about it, which is the
        // safe direction.
        // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
        // reaches a marker the run root refuses to take: the run's own journal is
        // written beside it by the same process a moment later, so a root that refuses
        // this write refuses the sweep's record too and the loop fails on *that*, with
        // its reason — which `driver.rs`'s unwritable-root journeys drive. What is
        // decided here is only that the marker is not what stops a sweep.
        let _ = crate::ledger::write_json(
            &paths.maintenance(),
            &json!({"started_at": started_at, "pid": crate::sys::pid()}),
        ); // llmlint: ignore-end[changed_behavior_has_e2e]
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("pool-maintenance".to_owned())
            .spawn(move || {
                let (swept, keys) = maintain_pools(&config, &stopping);
                let cut = !swept.unreached.is_empty();
                // A loop that has gone has nobody to record it; the slots keep
                // their own stamps regardless.
                let _ = tx.send(Message::Maintained(Box::new(swept)));
                let retirements = if cut {
                    Retirements::never_begun(keys)
                } else {
                    retire(&keys, &tx, &stopping)
                };
                let _ = tx.send(Message::Retired(Box::new(retirements)));
            });
        match handle {
            Ok(handle) => {
                // Counted here rather than above, so the count is of sweeps this
                // driver **started**: a host that would not give it a thread did
                // not sweep, and the arm below says so. Still before the thread is
                // joined, because what a reader of the counts is asking is whether
                // the driver asked at all, not whether the asking has finished.
                crate::loopstats::maintenance_sweep_started();
                Some(Self {
                    handle: Some(handle),
                    paths: paths.clone(),
                    stop,
                })
            }
            // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can
            // type reaches this arm: it is a host that will not start a thread at all,
            // which no plan, flag or environment of this crate's decides. What it does
            // when reached is the safe direction — no sweep, the marker taken back, and
            // the schedule asked again at the next pace.
            Err(error) => {
                eprintln!("onepipeline: cannot start the pool-maintenance sweep: {error}");
                let _ = std::fs::remove_file(paths.maintenance());
                None
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        }
    }

    /// Stop the thread at its next identity boundary, wait for it, and take the
    /// marker back.
    ///
    /// Where the thread has already sent its last report — the loop taking up
    /// its retirement pass — the stop reaches nothing and the wait is its exit.
    ///
    /// Whether this join is what saw the thread end normally, which is the one
    /// case its last report was sent and not yet taken up.
    fn join(&mut self) -> bool {
        self.stop.store(true, Ordering::SeqCst);
        static MET: AtomicBool = AtomicBool::new(false);
        meet_once(&MET, STOP_GATE_ENV);
        let ended = self
            .handle
            .take()
            .is_some_and(|handle| handle.join().is_ok());
        let _ = std::fs::remove_file(self.paths.maintenance());
        ended
    }
}

impl Drop for Sweep {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

/// What `status` says about a sweep in progress, or nothing.
///
/// Read off the marker the driver keeps while its sweep thread is live, and
/// only while something is driving the run: a marker a dead driver left names
/// a sweep nothing is running, and the driver that next adopts the run takes it
/// back before its first pass.
pub(crate) fn status_line(view: &crate::views::RunView) -> String {
    if view.liveness() == crate::views::DriverLiveness::Driving {
        if let Some(marker) = crate::ledger::read_json_opt::<Value>(&view.paths.maintenance()) {
            let since = marker["started_at"]
                .as_str()
                .unwrap_or("an unrecorded time");
            return format!(
                "  pool maintenance: a sweep of the host's worktree pools is in progress, \
                 started {since}\n"
            );
        }
    }
    String::new()
}

/// What `results` says about the last sweep that did something, or nothing.
///
/// The record's own words: each identity's outcome is read back through the
/// sibling's type, so what a slot's ending is called here is what `onevcs pool
/// maintain` calls it. Under the graph, because maintenance is the host's
/// rather than any node's.
pub(crate) fn results_lines(view: &crate::views::RunView) -> String {
    let Some(record) = view.events.iter().rev().find(|event| {
        crate::journal::PipelineKind::from_wire(&event.kind)
            == Some(crate::journal::PipelineKind::PoolMaintenance)
    }) else {
        return String::new();
    };
    let mut out = format!(
        "  pool maintenance: last sweep that did something started {}\n",
        record
            .payload
            .get("started_at")
            .and_then(Value::as_str)
            .map_or_else(
                || "at an unrecorded time".to_owned(),
                crate::views::one_line
            )
    );
    out.push_str(&freed_line(&record.payload));
    if let Some(error) = record.payload.get("error").and_then(Value::as_str) {
        out.push_str(&format!(
            "      the host's identities could not be enumerated: {}\n",
            crate::views::one_line(error)
        ));
    }
    for entry in record
        .payload
        .get("identities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let identity = entry
            .get("identity")
            .and_then(Value::as_str)
            .map_or_else(|| "an unnamed identity".to_owned(), crate::views::one_line);
        let every = entry
            .get("every")
            .and_then(Value::as_str)
            .map_or_else(|| "?".to_owned(), crate::views::one_line);
        let what = match (
            entry.get("error").and_then(Value::as_str),
            entry.get("outcome"),
        ) {
            (Some(error), _) => format!("failed — {}", crate::views::one_line(error)),
            (None, Some(outcome)) => {
                match serde_json::from_value::<IdentityOutcome>(outcome.clone()) {
                    // Not on a cadence: nothing was due or run, because the
                    // repository's own declaration could not be read.
                    Ok(outcome @ IdentityOutcome::MaintenanceUnreadable { .. }) => {
                        out.push_str(&format!(
                            "      {identity} — {}\n",
                            identity_phrase(&outcome)
                        ));
                        continue;
                    }
                    Ok(outcome) => identity_phrase(&outcome),
                    Err(_) => "an outcome this build does not read".to_owned(),
                }
            }
            (None, None) => "no outcome recorded".to_owned(),
        };
        out.push_str(&format!("      {identity} (every {every}): {what}\n"));
    }
    if let Some(cut) = record
        .payload
        .get("cut_short")
        .and_then(|cut| serde_json::from_value::<CutShort>(cut.clone()).ok())
    {
        let why = match cut.reason {
            CutReason::DriverClosing => "as the driver closed",
        };
        out.push_str(&format!(
            "      the sweep was cut short {why}, and did not reach: {}\n",
            cut.unreached
                .identities()
                .iter()
                .map(|identity| crate::views::one_line(identity))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out
}

/// The record's `freed` summary line, or nothing where no slot freed bytes.
///
/// A slot frees `before_bytes - after_bytes` of the `disk` the sibling measured
/// around its command, where that is above zero: one that grew, or whose `disk`
/// is `null` because a measure failed, frees nothing and is not counted. Each
/// identity is named by its key's last path segment with its slots summed,
/// largest first, equal figures in the record's own order.
fn freed_line(payload: &Map<String, Value>) -> String {
    let mut by_identity: Vec<(String, u64)> = Vec::new();
    let mut slots = 0usize;
    for entry in payload
        .get("identities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(Ok(IdentityOutcome::Slots(maintained))) = entry
            .get("outcome")
            .map(|outcome| serde_json::from_value::<IdentityOutcome>(outcome.clone()))
        else {
            continue;
        };
        let freed: Vec<u64> = maintained
            .iter()
            .filter_map(|slot| match &slot.outcome {
                SlotOutcome::Ran {
                    disk: Some(disk), ..
                } => disk
                    .before_bytes
                    .checked_sub(disk.after_bytes)
                    .filter(|freed| *freed > 0),
                _ => None,
            })
            .collect();
        if freed.is_empty() {
            continue;
        }
        slots += freed.len();
        let name = entry.get("identity").and_then(Value::as_str).map_or_else(
            || "an unnamed identity".to_owned(),
            |identity| crate::views::one_line(identity.rsplit('/').next().unwrap_or(identity)),
        );
        by_identity.push((
            name,
            freed
                .iter()
                .fold(0u64, |sum, bytes| sum.saturating_add(*bytes)),
        ));
    }
    if by_identity.is_empty() {
        return String::new();
    }
    by_identity.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    let total = by_identity
        .iter()
        .fold(0u64, |sum, (_, bytes)| sum.saturating_add(*bytes));
    format!(
        "  pool maintenance: freed {} across {slots} slot(s) ({})\n",
        crate::freespace::gib(total),
        by_identity
            .iter()
            .map(|(name, bytes)| format!("{name} {}", crate::freespace::gib(*bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// One identity's outcome, in the sibling's own words.
fn identity_phrase(outcome: &IdentityOutcome) -> String {
    match outcome {
        IdentityOutcome::NoMaintainCommand => "no maintain command".to_owned(),
        IdentityOutcome::MaintenanceUnreadable { reason } => {
            format!("maintenance unreadable: {}", crate::views::one_line(reason))
        }
        IdentityOutcome::NoSlots => "no slots".to_owned(),
        IdentityOutcome::Claimed { by_pid } => {
            format!("claimed — another pool maintain (pid {by_pid}) was maintaining it")
        }
        IdentityOutcome::Slots(slots) => slots
            .iter()
            .map(|slot| format!("slot {} {}", slot.number, slot_phrase(&slot.outcome)))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

/// One slot's outcome, in the sibling's own words.
///
/// **Busy is not broken.** A slot the sibling answers `unavailable` for is a
/// healthy one something else holds right now — a live maintenance claim, an
/// occupancy this run could not take, a process still working inside it — and a
/// later sweep finds it clear; `broken` is the slot whose clone, worktree or
/// record is not usable, which nothing waiting clears. So the two are phrased
/// apart here rather than both rendered as a reason a reader has to classify, and
/// a supervisor reading a busy pool is not told its worktrees are damaged.
// llmlint: ignore-block[changed_behavior_has_e2e] `in-use` and a command ended by a signal
// are answered by the sibling under conditions a journey cannot schedule from this
// crate's interface — a session opened into the slot between the survey and the claim, a
// process the host killed — and a fixture that forged the record would prove the
// fixture; each phrase is held by the unit test the doc names, over the sibling's own
// type. `unavailable` and `broken` are not in that list: a journey drives each,
// `a_slot_another_process_holds_is_busy_and_one_whose_worktree_is_gone_is_broken`.
fn slot_phrase(outcome: &SlotOutcome) -> String {
    match outcome {
        SlotOutcome::NotDue { last_maintained } => {
            format!(
                "not due, last maintained {}",
                crate::views::one_line(last_maintained)
            )
        }
        SlotOutcome::InUse { session } => {
            format!(
                "kept: session {} is working in it",
                crate::views::one_line(&session.0)
            )
        }
        SlotOutcome::Unavailable { holder } => {
            format!("kept: busy — {}", crate::views::one_line(holder))
        }
        SlotOutcome::Broken { reason } => {
            format!("kept: broken — {}", crate::views::one_line(reason))
        }
        SlotOutcome::Ran {
            outcome,
            duration_ms,
            log,
            ..
        } => {
            let ended = match outcome {
                onevcs::MaintenanceOutcome::Succeeded => "succeeded".to_owned(),
                onevcs::MaintenanceOutcome::Failed { exit: Some(exit) } => {
                    format!("failed (exit {exit})")
                }
                onevcs::MaintenanceOutcome::Failed { exit: None } => {
                    "failed (ended by a signal, or never started)".to_owned()
                }
                onevcs::MaintenanceOutcome::TimedOut => "timed out".to_owned(),
            };
            let log = log
                .as_ref()
                .map(|log| format!(", log {}", crate::views::one_line(&log.0)))
                .unwrap_or_default();
            format!("ran — {ended} in {duration_ms} ms{log}")
        }
    }
} // llmlint: ignore-end[changed_behavior_has_e2e]

/// The schedule as one driver runs it: when it last started a sweep, and the
/// sweep it is running now.
///
/// In-memory and this driver's alone. A fresh driver — an `adopt`, a relaunch —
/// starts with no last sweep and asks on its first idle pass, which is exactly
/// right: what stops it maintaining a slot twice is the slot's own stamp, and
/// never anything remembered here.
pub(crate) struct Maintenance {
    config: Option<MaintenanceConfig>,
    pace: Duration,
    /// A reading of [`crate::timescale::now`], so the pace is a wait a journey's clock can
    /// carry a driver past.
    last_started: Option<Instant>,
    sweep: Option<Sweep>,
}

impl Maintenance {
    /// The schedule the launch record names, or none.
    pub(crate) fn of_launch(config: Option<MaintenanceConfig>, paths: &RunPaths) -> Self {
        // A marker a driver that died left behind names a sweep nothing is
        // running: taken back here, before this driver's own first pass, so a
        // `status` between the two does not report the dead driver's.
        let _ = std::fs::remove_file(paths.maintenance());
        Self {
            config,
            pace: pace(),
            last_started: None,
            sweep: None,
        }
    }

    /// Whether the launch named a schedule at all.
    fn is_scheduled(&self) -> bool {
        self.config.is_some()
    }

    /// Start a sweep on this pass, where the pass was idle and one is due.
    ///
    /// **Idle** is the caller's to say — it dispatched nothing, nothing became
    /// ready, the run is below its own concurrency ceiling, and the host has
    /// room — and what this adds is the pacing: no sweep of this driver's is
    /// running, and the pace has elapsed since it last started one. A launch
    /// naming no schedule starts nothing, ever.
    ///
    /// What the run names, which the sweep's retirement pass leaves alone, the
    /// pass asks of the loop over `tx` as it reaches each identity — see
    /// [`Message::Naming`].
    pub(crate) fn consider(&mut self, idle: bool, paths: &RunPaths, tx: &Sender<Message>) {
        let Some(config) = &self.config else {
            return;
        };
        if self.sweep.is_some() || !idle || !crate::engine::due(self.last_started, self.pace) {
            return;
        }
        self.last_started = Some(crate::timescale::now());
        self.sweep = Sweep::start(config.clone(), paths, tx.clone());
    }

    /// How long until this driver could next start a sweep, for the loop's wait.
    ///
    /// [`Duration::MAX`] where it never will — no schedule, or a sweep already
    /// running, whose ending is a message on the channel and wakes the wait by
    /// itself. A pace already due is re-asked on [`RECHECK`] rather than at
    /// once, because a pass that reached here with the pace due was not idle,
    /// and asking again on the next pass would be asking forty times a second.
    pub(crate) fn next_due(&self) -> Duration {
        if !self.is_scheduled() || self.sweep.is_some() {
            return Duration::MAX;
        }
        let until = self.last_started.map_or(Duration::ZERO, |last| {
            self.pace.saturating_sub(crate::timescale::since(last))
        });
        if until.is_zero() {
            RECHECK
        } else {
            until
        }
    }

    /// Take up a sweep's maintenance, and write the one record it earned, if
    /// it earned one. The sweep goes on to its retirement pass, and is over
    /// only at [`Self::retired`].
    ///
    /// # Errors
    ///
    /// The reason the run's journal could not be written.
    pub(crate) fn record(
        &mut self,
        paths: &RunPaths,
        journal: &mut crate::journal::Journal,
        swept: &PoolsMaintained,
    ) -> Result<()> {
        if let Err(failure) = &swept.identities {
            eprintln!("onepipeline: the pool-maintenance sweep could not enumerate this host's identities: {failure}");
        }
        if swept.is_recorded() {
            journal.emit(
                crate::journal::PipelineKind::PoolMaintenance,
                crate::journal::labels(&paths.run, None),
                swept.payload(),
            )?;
        }
        Ok(())
    }

    /// Take up a finished sweep's retirement pass: join its thread, take the
    /// marker back, and write the record the pass earned, if it earned one.
    ///
    /// # Errors
    ///
    /// The reason the run's journal could not be written.
    pub(crate) fn retired(
        &mut self,
        paths: &RunPaths,
        journal: &mut crate::journal::Journal,
        retirements: &Retirements,
    ) -> Result<()> {
        if let Some(mut sweep) = self.sweep.take() {
            sweep.join();
        }
        crate::hostreads::trim();
        if retirements.is_recorded() {
            journal.emit(
                crate::journal::PipelineKind::BranchesRetired,
                crate::journal::labels(&paths.run, None),
                retirements.payload(),
            )?;
        }
        Ok(())
    }

    /// Stop a sweep still running as the driver closes out at its next identity
    /// boundary, wait for the identity in progress, and record what it did —
    /// with the identities it never reached, where it was cut short.
    ///
    /// The thread hands its reports over the loop's channel, which the loop has
    /// stopped reading; so it is joined here and the channel drained for
    /// whichever of its two reports the loop had not taken up. Nothing else can
    /// be queued there by then — the loop closes out with nothing in flight,
    /// and every dispatch thread has settled — so the drain takes the sweep's
    /// reports and nothing of consequence with it.
    ///
    /// # Errors
    ///
    /// The reason the run's journal could not be written.
    pub(crate) fn close(
        mut self,
        paths: &RunPaths,
        journal: &mut crate::journal::Journal,
        rx: &std::sync::mpsc::Receiver<Message>,
    ) -> Result<()> {
        let Some(mut sweep) = self.sweep.take() else {
            return Ok(());
        };
        let reported = sweep.join();
        drop(sweep);
        // The thread's reports reach `rx` through the loop's journal relay, a
        // thread of its own, so a joined sweep's `Retired` may still be on its
        // way: a thread that ended normally sent it, and it is waited for rather
        // than lost to a drain that ran first.
        let deadline = Instant::now() + LAST_REPORT_WAIT;
        let mut owed = reported;
        loop {
            let message = if owed {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(message) => message,
                    // A relay that has gone or stalled past the wait: what the
                    // pass did is lost to the record, and said so.
                    // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user
                    // can type reaches this arm: the relay forwards every message while the
                    // loop holds its receiver, which it does until this returns, so a report
                    // the sweep thread sent always arrives. The arm is the bound on a relay
                    // that died, and the unit test
                    // `a_closing_driver_records_the_retirement_its_relay_hands_on_late` drives
                    // it through a relay that closes without handing the report on.
                    Err(why) => {
                        eprintln!(
                            "onepipeline: run '{}': the pool-maintenance sweep's retirement \
                             pass ended, and its report never reached the driver ({why}); \
                             its branches-retired record is not written",
                            paths.run
                        );
                        break;
                    } // llmlint: ignore-end[changed_behavior_has_e2e]
                }
            } else {
                match rx.try_recv() {
                    Ok(message) => message,
                    Err(_) => break,
                }
            };
            match message {
                Message::Maintained(swept) => self.record(paths, journal, &swept)?,
                Message::Retired(retirements) => {
                    owed = false;
                    self.retired(paths, journal, &retirements)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether a sweep of this driver's is running now.
    #[cfg(test)]
    pub(crate) fn is_sweeping(&self) -> bool {
        self.sweep.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onevcs::{IdentityMaintenance, MaintenanceOutcome, SlotMaintenance};
    use std::collections::BTreeMap;

    fn written(text: &str) -> Result<MaintenanceConfig> {
        static NTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "onepipeline-maintenance-{}-{}",
            std::process::id(),
            NTH.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let path = dir.join("maintenance.yml");
        std::fs::write(&path, text).expect("the schedule is written");
        let read = MaintenanceConfig::load(FLAG, &path);
        let _ = std::fs::remove_dir_all(&dir);
        read
    }

    fn refused(text: &str) -> String {
        match written(text) {
            Err(Error::Invalid(why)) => why,
            other => panic!("{text:?} was not refused as invalid: {other:?}"),
        }
    }

    /// The contract's own example parses through the sibling's types and comes
    /// back out as the file wrote it.
    #[test]
    fn the_schedule_reads_through_the_siblings_span_and_match_and_round_trips() {
        let config = written(
            "version: 1\ndefault:\n  every: 7d\nrules:\n  - match: {host: github.com, owner: \
             nickderobertis, name: onevcs}\n    every: 3d\n",
        )
        .expect("the schedule reads");
        assert_eq!(config.version, SCHEDULE_VERSION);
        assert_eq!(config.default.every.to_string(), "7d");
        assert_eq!(config.rules.len(), 1);
        assert_eq!(config.rules[0].every.to_string(), "3d");
        assert_eq!(
            config.rules[0].r#match,
            RuleMatch {
                host: Some("github.com".into()),
                owner: Some("nickderobertis".into()),
                name: Some("onevcs".into()),
                path: None,
            }
        );
        let text = serde_json::to_string(&config).expect("it serializes");
        assert_eq!(
            serde_json::from_str::<MaintenanceConfig>(&text).expect("it re-parses"),
            config
        );
        // A document naming no rule writes none.
        let bare = written("version: 1\ndefault:\n  every: 36h\n").expect("it reads");
        assert!(bare.rules.is_empty());
        assert_eq!(
            serde_json::to_string(&bare).expect("serializes"),
            r#"{"version":1,"default":{"every":"36h"}}"#
        );
    }

    /// Each refusal names the key at fault and the spelling that carried the
    /// path, before anything downstream reads the document.
    #[test]
    fn a_schedule_is_refused_by_the_key_at_fault() {
        let why = refused("version: 1\ndefault:\n  every: 7d\nat: \"03:00\"\n");
        assert!(why.starts_with(FLAG), "{why}");
        assert!(why.contains("unknown field `at`"), "{why}");

        let why = refused("version: 2\ndefault:\n  every: 7d\n");
        assert!(why.contains("`version` is 2"), "{why}");
        assert!(why.contains("this build reads 1"), "{why}");

        let why =
            refused("version: 1\ndefault:\n  every: 7d\nrules:\n  - match: {}\n    every: 1d\n");
        assert!(why.contains("`match` names no field"), "{why}");

        let why = refused(
            "version: 1\ndefault:\n  every: 7d\nrules:\n  - match: {repo: onevcs}\n    every: 1d\n",
        );
        assert!(why.contains("`match` names `repo`"), "{why}");

        let why = refused("version: 1\ndefault:\n  every: 7x\n");
        assert!(why.contains("`every`"), "{why}");
        assert!(why.contains("not a unit letter"), "{why}");

        let why = refused("version: 1\ndefault:\n  every: 7\n");
        assert!(why.contains("`every` holds 7"), "{why}");

        let why = refused("version: 1\ndefault:\n  every: 7d\n  at: never\n");
        assert!(why.contains("unknown field `at`"), "{why}");

        let why = refused("version: 1\ndefault:\n  every: 7d\nrules:\n  - every: 1d\n");
        assert!(why.contains("missing field `match`"), "{why}");
    }

    /// The pace is read from the environment as every other bound is, and an
    /// unusable value takes the default rather than a pace of nothing.
    #[test]
    fn the_pace_is_read_from_the_environment() {
        let _held = crate::vcs::scratch_home_held();
        for unusable in ["", "0", "-1", "soon"] {
            std::env::set_var(PACE_ENV, unusable);
            assert_eq!(
                pace(),
                Duration::from_secs(DEFAULT_PACE_SECONDS),
                "{PACE_ENV}={unusable:?}"
            );
        }
        std::env::set_var(PACE_ENV, "7");
        assert_eq!(pace(), Duration::from_secs(7));
        std::env::remove_var(PACE_ENV);
        assert_eq!(pace(), Duration::from_secs(DEFAULT_PACE_SECONDS));
    }

    fn ran(identity: &str) -> Maintained {
        Maintained {
            identity: identity.into(),
            every: "7d".parse().expect("a span"),
            outcome: Ok(IdentityOutcome::Slots(vec![
                SlotMaintenance {
                    number: 1,
                    outcome: SlotOutcome::Ran {
                        outcome: MaintenanceOutcome::Succeeded,
                        duration_ms: 12,
                        log: None,
                        disk: None,
                    },
                },
                SlotMaintenance {
                    number: 2,
                    outcome: SlotOutcome::NotDue {
                        last_maintained: "2026-09-19T00:00:00.000Z".into(),
                    },
                },
            ])),
        }
    }

    fn quiet(identity: &str, outcome: IdentityOutcome) -> Maintained {
        Maintained {
            identity: identity.into(),
            every: "7d".parse().expect("a span"),
            outcome: Ok(outcome),
        }
    }

    /// A run whose graph holds one node per status given, each naming the branch
    /// `<id>/branch` pinned, `<id>/resume.branch` resumed and `<id>/session` as its
    /// current dispatch session's — one per word of entry 92's `excluded_by` —
    /// against `service`, and one direct node naming a branch and no repository.
    fn named_by(statuses: &[(&str, NodeStatus)]) -> (RunState, BTreeMap<String, NodeStatus>) {
        let mut state = crate::projection::fold(&[]);
        let mut derived = BTreeMap::new();
        for (id, status) in statuses {
            let node: crate::plan::Node = serde_json::from_value(json!({
                "id": id, "repo": "service", "task": "## What\nShip.",
                "branch": format!("{id}/branch"),
                "resume": {"branch": format!("{id}/resume.branch")},
            }))
            .expect("a node parses");
            state.graph.insert(node);
            state.sessions.insert(
                (*id).to_owned(),
                serde_json::from_value(
                    json!({"token": format!("s-{id}"), "branch": format!("{id}/session")}),
                )
                .expect("a session reads"),
            );
            derived.insert((*id).to_owned(), *status);
        }
        let direct: crate::plan::Node = serde_json::from_value(json!({
            "id": "direct", "task": "## What\nShip.", "branch": "direct/branch",
        }))
        .expect("a node parses");
        state.graph.insert(direct);
        derived.insert("direct".to_owned(), NodeStatus::Running);
        (state, derived)
    }

    /// Every live status names all three of a node's branches — its pin, its
    /// resume and its current dispatch session's — and a settled one names none.
    /// The session means is held here as well as end to end, because a running
    /// node's session is open under a live owner and `onevcs` keeps its branch on
    /// that alone, so a journey cannot tell this exclusion from that hold.
    #[test]
    fn a_live_node_names_its_pin_its_resume_and_its_session_and_a_settled_one_names_nothing() {
        let live = [
            ("pending", NodeStatus::Pending),
            ("ready", NodeStatus::Ready),
            ("running", NodeStatus::Running),
            ("parked", NodeStatus::Parked),
            ("waiting", NodeStatus::Waiting),
            ("blocked", NodeStatus::Blocked),
            ("draft", NodeStatus::CompleteDraft),
            ("held", NodeStatus::CompleteHeld),
        ];
        let settled = [
            ("done", NodeStatus::Done),
            ("failed", NodeStatus::Failed),
            ("skipped", NodeStatus::Skipped),
            ("cancelled", NodeStatus::Cancelled),
        ];
        let (state, statuses) = named_by(&[&live[..], &settled[..]].concat());
        let named = live_branches(&state, &statuses);
        // Every means entry 92 names, and no other: each live node names exactly
        // one branch per word.
        let means = crate::supersession::proposed("excluded_by");
        for (id, _) in live {
            assert_eq!(
                named
                    .iter()
                    .filter(|one| one.branch.starts_with(&format!("{id}/")))
                    .count(),
                means.len(),
                "{id} names other than entry 92's means: {named:?}"
            );
            for means in &means {
                assert!(
                    named.contains(&Named {
                        repo: Some("service".to_owned()),
                        branch: format!("{id}/{means}"),
                    }),
                    "{id}'s {means} is not excluded: {named:?}"
                );
            }
        }
        for (id, _) in settled {
            assert!(
                !named
                    .iter()
                    .any(|one| one.branch.starts_with(&format!("{id}/"))),
                "settled {id} is excluded: {named:?}"
            );
        }
        assert!(named.contains(&Named {
            repo: None,
            branch: "direct/branch".to_owned(),
        }));
    }

    /// A lifecycle node settled `done` whose change is unlanded is a draft awaiting
    /// review, and the branch it settled on is named however its definition and
    /// its last session read; one whose change landed, and a direct node, name none.
    #[test]
    fn a_done_unlanded_lifecycle_node_names_the_branch_it_settled_on() {
        let (mut state, statuses) =
            named_by(&[("review", NodeStatus::Done), ("landed", NodeStatus::Done)]);
        for id in ["review", "landed"] {
            let node = state.graph.get_mut(id).expect("the node");
            node.branch = None;
            node.resume = None;
            state.sessions.remove(id);
            state
                .branches
                .insert(id.to_owned(), format!("{id}/settled"));
        }
        state
            .landings
            .insert("review".to_owned(), crate::graph::Landing::Unlanded);
        state
            .landings
            .insert("landed".to_owned(), crate::graph::Landing::Landed);
        let named = live_branches(&state, &statuses);
        assert!(
            named.contains(&Named {
                repo: Some("service".to_owned()),
                branch: "review/settled".to_owned(),
            }),
            "{named:?}"
        );
        assert!(
            !named.iter().any(|one| one.branch.starts_with("landed/")),
            "{named:?}"
        );
    }

    /// The one cell of the exclusion matrix a journey cannot isolate: a running
    /// node's session is open under a live owner, which `onevcs` keeps its branch
    /// for on that alone, so
    /// `retirement::an_idle_pass_keeps_the_branch_a_running_nodes_session_is_on`
    /// shows the branch survives and this holds that the engine names it.
    #[test]
    fn a_running_node_names_its_open_sessions_branch() {
        let (mut state, statuses) = named_by(&[("running", NodeStatus::Running)]);
        let node = state.graph.get_mut("running").expect("the node");
        node.branch = None;
        node.resume = None;
        let named = live_branches(&state, &statuses);
        assert!(
            named.contains(&Named {
                repo: Some("service".to_owned()),
                branch: "running/session".to_owned(),
            }),
            "{named:?}"
        );
        assert!(
            !named
                .iter()
                .any(|one| one.branch.starts_with("running/") && one.branch != "running/session"),
            "{named:?}"
        );
    }

    /// An identity's pass is told the branches named against it and the ones
    /// named against no repository, and none named against another identity.
    #[test]
    fn an_identity_is_told_its_own_exclusions_and_the_unscoped_ones() {
        let named = vec![
            (Some("github.com/owner/service".to_owned()), "a".to_owned()),
            (Some("github.com/owner/other".to_owned()), "b".to_owned()),
            (None, "c".to_owned()),
        ];
        let told: Vec<String> = excluded_in("github.com/owner/service", &named)
            .into_iter()
            .map(|excluded| {
                assert_eq!(excluded.identity, "github.com/owner/service");
                excluded.branch
            })
            .collect();
        assert_eq!(told, ["a", "c"]);
    }

    /// Entry 92 tells a planner the fields `branches-retired` and each of its
    /// retired entries carry; these are the types that write them.
    #[test]
    fn entry_92_names_the_fields_a_retirement_record_carries() {
        use crate::supersession::{declared, proposed};
        assert_eq!(
            proposed("branches_retired_fields"),
            declared::<BranchesRetired>()
        );
        assert_eq!(
            proposed("retired_entry_fields"),
            declared::<RetiredBranch>()
        );
    }

    /// A branch named against a repository that does not resolve is left alone in
    /// every identity, as one named against no repository is; one that resolves is
    /// left alone in its own identity alone.
    #[test]
    fn a_repository_that_does_not_resolve_is_left_alone_in_every_identity() {
        let named = [
            Named {
                repo: Some("service".to_owned()),
                branch: "a".to_owned(),
            },
            Named {
                repo: Some("gone".to_owned()),
                branch: "b".to_owned(),
            },
        ];
        let keyed = resolved(&named, |repo| match repo {
            "service" => Ok("github.com/owner/service".to_owned()),
            other => Err(format!("{other} is not a registered repository")),
        });
        assert_eq!(
            keyed,
            [
                (Some("github.com/owner/service".to_owned()), "a".to_owned()),
                (None, "b".to_owned()),
            ]
        );
        let told = |identity: &str| -> Vec<String> {
            excluded_in(identity, &keyed)
                .into_iter()
                .map(|excluded| excluded.branch)
                .collect()
        };
        assert_eq!(told("github.com/owner/service"), ["a", "b"]);
        assert_eq!(told("github.com/owner/other"), ["b"]);
    }

    /// A failed pass is recorded against its identity, and a pass that retired
    /// nothing writes nothing.
    #[test]
    fn a_failed_pass_is_recorded_and_an_empty_one_is_not() {
        let mut retirements = Retirements::default();
        retirements.take(
            "github.com/owner/service",
            Ok(onevcs::RetirementPassReport {
                dry_run: false,
                examined: Vec::new(),
            }),
        );
        assert!(!retirements.is_recorded());
        retirements.take(
            "github.com/owner/service",
            Err(onevcs::Error::Invalid {
                reason: "the registry could not be read".to_owned(),
            }),
        );
        assert!(retirements.is_recorded());
        let payload = retirements.payload();
        assert_eq!(payload["retired"], json!([]));
        assert_eq!(payload["failed"][0]["identity"], "github.com/owner/service");
        assert!(payload["failed"][0].get("branch").is_none(), "{payload:?}");
        assert!(payload["failed"][0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("the registry could not be read")));
    }

    /// A slot frees only what its `disk` shows it shrank by: one that grew, one
    /// whose measure failed and one whose `disk` is absent free nothing, and do not
    /// stop the others being summed, counted and ordered.
    #[test]
    fn the_freed_line_sums_only_the_slots_that_shrank_largest_identity_first() {
        let gib = 1024 * 1024 * 1024;
        let slot = |number, disk: Option<(u64, u64)>| SlotMaintenance {
            number,
            outcome: SlotOutcome::Ran {
                outcome: MaintenanceOutcome::Succeeded,
                duration_ms: 1,
                log: None,
                disk: disk.map(|(before_bytes, after_bytes)| onevcs::SlotDisk {
                    before_bytes,
                    after_bytes,
                }),
            },
        };
        let sweep = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![
                quiet(
                    "github.com/owner/small",
                    IdentityOutcome::Slots(vec![
                        slot(1, Some((gib, gib / 2))),
                        slot(2, Some((0, gib))),
                        slot(3, None),
                    ]),
                ),
                quiet(
                    "github.com/owner/large",
                    IdentityOutcome::Slots(vec![slot(1, Some((3 * gib, gib)))]),
                ),
                quiet(
                    "github.com/owner/grew",
                    IdentityOutcome::Slots(vec![slot(1, Some((gib, gib)))]),
                ),
            ]),
            unreached: Vec::new(),
        };
        assert_eq!(
            freed_line(&sweep.payload()),
            "  pool maintenance: freed 2.5 GiB across 2 slot(s) (large 2.0 GiB, small 0.5 GiB)\n"
        );

        let nothing = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![quiet(
                "github.com/owner/grew",
                IdentityOutcome::Slots(vec![slot(1, Some((1, 2))), slot(2, None)]),
            )]),
            unreached: Vec::new(),
        };
        assert_eq!(freed_line(&nothing.payload()), "");
    }

    /// A sweep on which nothing was due and nothing was wrong writes nothing; one
    /// on which a slot ran, a due slot could not be maintained, an identity was
    /// claimed, one's declaration was unreadable or one failed writes one record carrying exactly those identities,
    /// each with the sibling's own outcome shape.
    #[test]
    fn a_sweep_is_recorded_where_something_ran_or_a_due_slot_could_not_and_never_otherwise() {
        let nothing = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![
                quiet("a", IdentityOutcome::NoMaintainCommand),
                quiet("b", IdentityOutcome::NoSlots),
                quiet(
                    "c",
                    IdentityOutcome::Slots(vec![
                        SlotMaintenance {
                            number: 1,
                            outcome: SlotOutcome::NotDue {
                                last_maintained: "2026-09-19T00:00:00.000Z".into(),
                            },
                        },
                        SlotMaintenance {
                            number: 2,
                            outcome: SlotOutcome::InUse {
                                session: onevcs::SessionToken("s-working".into()),
                            },
                        },
                    ]),
                ),
            ]),
            unreached: Vec::new(),
        };
        assert!(!nothing.is_recorded());

        // A **due** slot the sweep could not maintain is news on its own, with
        // nothing beside it that ran: something else held it, or it is not
        // usable.
        for kept in [
            SlotOutcome::Unavailable {
                holder: "a command is working in it right now".into(),
            },
            SlotOutcome::Broken {
                reason: "its worktree is not a repository".into(),
            },
        ] {
            let held = PoolsMaintained {
                started_at: "2026-09-20T00:00:00.000Z".into(),
                identities: Ok(vec![quiet(
                    "a",
                    IdentityOutcome::Slots(vec![SlotMaintenance {
                        number: 1,
                        outcome: kept.clone(),
                    }]),
                )]),
                unreached: Vec::new(),
            };
            assert!(held.is_recorded(), "{kept:?} was not recorded");
        }

        // So is a repository whose own declaration could not be read: its
        // maintenance has stopped, and nothing else would say so.
        let unreadable = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![quiet(
                "a",
                IdentityOutcome::MaintenanceUnreadable {
                    reason: "onevcs.toml: invalid type".into(),
                },
            )]),
            unreached: Vec::new(),
        };
        assert!(unreadable.is_recorded());
        assert_eq!(
            Value::Object(unreadable.payload())["identities"][0]["outcome"],
            json!({"maintenance-unreadable": {"reason": "onevcs.toml: invalid type"}})
        );

        let something = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![
                quiet("a", IdentityOutcome::NoMaintainCommand),
                ran("b"),
                quiet("c", IdentityOutcome::Claimed { by_pid: 42 }),
                Maintained {
                    identity: "d".into(),
                    every: "1d".parse().expect("a span"),
                    outcome: Err("the registry could not be read".into()),
                },
            ]),
            unreached: Vec::new(),
        };
        assert!(something.is_recorded());
        let payload = Value::Object(something.payload());
        assert_eq!(payload["started_at"], "2026-09-20T00:00:00.000Z");
        assert!(payload.get("error").is_none());
        let identities = payload["identities"].as_array().expect("an array");
        assert_eq!(
            identities
                .iter()
                .map(|entry| entry["identity"].as_str().expect("a key"))
                .collect::<Vec<_>>(),
            ["b", "c", "d"],
            "{payload}"
        );
        assert_eq!(identities[0]["every"], "7d");
        assert_eq!(
            identities[0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
            "succeeded"
        );
        assert_eq!(
            identities[0]["outcome"]["slots"][1]["outcome"]["not-due"]["last_maintained"],
            "2026-09-19T00:00:00.000Z"
        );
        assert_eq!(identities[1]["outcome"]["claimed"]["by_pid"], 42);
        assert_eq!(identities[2]["error"], "the registry could not be read");
        assert!(identities[2].get("outcome").is_none());
        // The sibling's shape, as the sibling reads it back.
        let read: IdentityOutcome = serde_json::from_value(identities[0]["outcome"].clone())
            .expect("the sibling reads its own outcome back");
        assert_eq!(read, ran("b").outcome.expect("an outcome"));
        let _ = IdentityMaintenance {
            identity: "b".into(),
            outcome: read,
        };

        let failed = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Err("the host's registered identities could not be read".into()),
            unreached: Vec::new(),
        };
        assert!(failed.is_recorded());
        let payload = Value::Object(failed.payload());
        assert_eq!(
            payload["error"],
            "the host's registered identities could not be read"
        );
        assert_eq!(payload["identities"], json!([]));
    }

    /// Every outcome the sibling can answer for a slot or an identity has a
    /// phrase of its own in the sibling's own words, and none is left as the
    /// unreadable case.
    #[test]
    fn every_slot_outcome_has_a_phrase() {
        let phrases = [
            (
                SlotOutcome::NotDue {
                    last_maintained: "2026-09-19T00:00:00.000Z".into(),
                },
                "not due, last maintained 2026-09-19T00:00:00.000Z",
            ),
            (
                SlotOutcome::InUse {
                    session: onevcs::SessionToken("s-abc".into()),
                },
                "kept: session s-abc is working in it",
            ),
            (
                SlotOutcome::Unavailable {
                    holder: "a command is working in it right now".into(),
                },
                "kept: busy — a command is working in it right now",
            ),
            (
                SlotOutcome::Broken {
                    reason: "its record could not be read".into(),
                },
                "kept: broken — its record could not be read",
            ),
            (
                SlotOutcome::Ran {
                    outcome: MaintenanceOutcome::Succeeded,
                    duration_ms: 12,
                    log: Some(onevcs::ArtifactId("a-1".into())),
                    disk: None,
                },
                "ran — succeeded in 12 ms, log a-1",
            ),
            (
                SlotOutcome::Ran {
                    outcome: MaintenanceOutcome::Failed { exit: Some(3) },
                    duration_ms: 12,
                    log: None,
                    disk: None,
                },
                "ran — failed (exit 3) in 12 ms",
            ),
            (
                SlotOutcome::Ran {
                    outcome: MaintenanceOutcome::Failed { exit: None },
                    duration_ms: 12,
                    log: None,
                    disk: None,
                },
                "ran — failed (ended by a signal, or never started) in 12 ms",
            ),
            (
                SlotOutcome::Ran {
                    outcome: MaintenanceOutcome::TimedOut,
                    duration_ms: 1_000,
                    log: None,
                    disk: None,
                },
                "ran — timed out in 1000 ms",
            ),
        ];
        for (outcome, phrase) in phrases {
            assert_eq!(slot_phrase(&outcome), phrase);
        }
        assert_eq!(
            identity_phrase(&IdentityOutcome::Claimed { by_pid: 7 }),
            "claimed — another pool maintain (pid 7) was maintaining it"
        );
        assert_eq!(
            identity_phrase(&IdentityOutcome::NoMaintainCommand),
            "no maintain command"
        );
        assert_eq!(identity_phrase(&IdentityOutcome::NoSlots), "no slots");
        assert_eq!(
            identity_phrase(&IdentityOutcome::MaintenanceUnreadable {
                reason: "onevcs.toml\nline 4".into()
            }),
            "maintenance unreadable: onevcs.toml line 4"
        );
        assert_eq!(
            identity_phrase(&IdentityOutcome::Slots(vec![
                SlotMaintenance {
                    number: 1,
                    outcome: SlotOutcome::NotDue {
                        last_maintained: "t".into()
                    },
                },
                SlotMaintenance {
                    number: 2,
                    outcome: SlotOutcome::Broken { reason: "r".into() },
                },
            ])),
            "slot 1 not due, last maintained t; slot 2 kept: broken — r"
        );
    }

    /// A slot the sibling reports **busy** reads as a slot something holds, and a
    /// stored record written before that vocabulary existed still reads.
    ///
    /// Two facts about the same boundary. `unavailable` is the transient state —
    /// a live claim, an occupancy, a process inside the slot — that a later sweep
    /// finds clear, and reporting it as breakage is what would send a supervisor
    /// looking for a damaged worktree on a merely busy host; so the two phrases
    /// are held apart here rather than only held to exist. And the payload a
    /// driver wrote at the previous pin carries only the variants that pin had, so
    /// this parses one of those documents verbatim — no round trip through
    /// today's type, which would prove the type and not the record — and reads its
    /// phrase, because `results` renders a run's stored history and a record it
    /// cannot read renders as an outcome this build does not read.
    #[test]
    fn busy_is_not_broken_and_a_record_written_before_the_vocabulary_still_reads() {
        let busy = slot_phrase(&SlotOutcome::Unavailable {
            holder: "a maintenance run this one did not start (pid 7) has claimed it since t"
                .to_owned(),
        });
        let broken = slot_phrase(&SlotOutcome::Broken {
            reason: "its worktree is not a repository".to_owned(),
        });
        assert!(busy.contains("busy"), "{busy}");
        assert!(!busy.contains("broken"), "{busy}");
        assert!(broken.contains("broken"), "{broken}");
        assert_ne!(busy, broken);

        // The `outcome` object of a `pool-maintenance` record as a driver at the
        // previous pin wrote it: every variant that pin could answer, and none of
        // the one it could not.
        let stored = json!({
            "slots": [
                {"number": 1, "outcome": {"ran": {
                    "outcome": "succeeded", "duration_ms": 12, "log": "a-1"
                }}},
                {"number": 2, "outcome": {"not-due": {"last_maintained": "2026-09-19T00:00:00.000Z"}}},
                {"number": 3, "outcome": {"in-use": {"session": "s-old"}}},
                {"number": 4, "outcome": {"broken": {"reason": "its record could not be read"}}},
            ]
        });
        let read: IdentityOutcome = serde_json::from_value(stored)
            .expect("a record written before this change still reads");
        assert_eq!(
            identity_phrase(&read),
            "slot 1 ran — succeeded in 12 ms, log a-1; \
             slot 2 not due, last maintained 2026-09-19T00:00:00.000Z; \
             slot 3 kept: session s-old is working in it; \
             slot 4 kept: broken — its record could not be read"
        );

        // And one written by this build, read back the same way.
        let now = json!({"slots": [
            {"number": 1, "outcome": {"unavailable": {"holder": "a command is working in it right now"}}}
        ]});
        let read: IdentityOutcome =
            serde_json::from_value(now).expect("the vocabulary this build writes reads back");
        assert_eq!(
            identity_phrase(&read),
            "slot 1 kept: busy — a command is working in it right now"
        );
    }

    /// A stop is read before each identity and only there: the identity whose
    /// visit raised it runs to its end, no later one is begun, and every one not
    /// begun is answered in visiting order. A stop never raised leaves nothing
    /// unreached, and one raised before the first leaves every identity.
    #[test]
    fn a_stop_is_honoured_at_the_next_identity_boundary_and_names_what_it_never_began() {
        let keys: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).to_vec();

        let stop = AtomicBool::new(false);
        let mut finished = Vec::new();
        let unreached = visit(&keys, &stop, |key| {
            if key == "b" {
                // Raised mid-identity, as a driver closing out raises it.
                stop.store(true, Ordering::SeqCst);
            }
            finished.push(key.clone());
        });
        assert_eq!(finished, ["a", "b"]);
        assert_eq!(unreached, ["c", "d"]);

        let running = AtomicBool::new(false);
        let mut all = Vec::new();
        assert!(visit(&keys, &running, |key| all.push(key.clone())).is_empty());
        assert_eq!(all, keys);

        let stopped = AtomicBool::new(true);
        let mut none = Vec::new();
        assert_eq!(visit(&keys, &stopped, |key| none.push(key.clone())), keys);
        assert!(none.is_empty());
    }

    /// A pass cut short writes its record even where it would otherwise record
    /// nothing, carrying `cut_short` with the reason and exactly the identities
    /// it never began; the identity in progress is an ordinary entry. A pass that
    /// visited every identity carries no `cut_short` key at all, and one that
    /// could not enumerate the identities carries its `error` and no cut.
    #[test]
    fn a_pass_cut_short_is_recorded_with_what_it_never_reached_and_a_whole_one_is_not_marked() {
        let cut = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![quiet("a", IdentityOutcome::NoMaintainCommand)]),
            unreached: vec!["b".into(), "c".into()],
        };
        assert!(cut.is_recorded(), "a cut sweep is news on its own");
        let payload = Value::Object(cut.payload());
        assert_eq!(
            payload["cut_short"],
            json!({"reason": "driver-closing", "unreached": ["b", "c"]})
        );
        assert_eq!(payload["identities"], json!([]), "{payload}");

        let midway = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![ran("a")]),
            unreached: vec!["b".into()],
        };
        let payload = Value::Object(midway.payload());
        assert_eq!(payload["identities"][0]["identity"], "a");
        assert_eq!(payload["cut_short"]["unreached"], json!(["b"]));

        let whole = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Ok(vec![ran("a")]),
            unreached: Vec::new(),
        };
        assert!(whole.payload().get("cut_short").is_none());

        let unlisted = PoolsMaintained {
            started_at: "2026-09-20T00:00:00.000Z".into(),
            identities: Err("the host's registered identities could not be read".into()),
            unreached: Vec::new(),
        };
        let payload = unlisted.payload();
        assert!(payload.get("error").is_some());
        assert!(payload.get("cut_short").is_none(), "{payload:?}");

        // The retirement pass a cut maintenance never began names every
        // enumerated identity, with nothing retired and nothing failed.
        let never = Retirements::never_begun(vec!["a".into(), "b".into()]);
        assert!(never.is_recorded());
        assert_eq!(
            Value::Object(never.payload()),
            json!({
                "retired": [],
                "failed": [],
                "cut_short": {"reason": "driver-closing", "unreached": ["a", "b"]},
            })
        );
        assert!(Retirements::default().payload().get("cut_short").is_none());
    }

    /// A retirement pass is told what the loop answers it at the moment it asks,
    /// and begins no identity the loop does not answer for: not where the stop is
    /// raised while it waits — the loop that would answer is the one joining it —
    /// and not where the loop has gone.
    #[test]
    fn a_pass_waits_on_the_loop_for_what_the_run_names_and_no_longer() {
        let named = vec![Named {
            repo: Some("tail".to_owned()),
            branch: "keep/late".to_owned(),
        }];
        let (tx, rx) = mpsc::channel();
        let stop = AtomicBool::new(false);
        let answering = {
            let named = named.clone();
            std::thread::spawn(move || match rx.recv() {
                Ok(Message::Naming(answer)) => answer.send(named).is_ok(),
                _ => false,
            })
        };
        assert_eq!(named_now(&tx, &stop), Some(named));
        assert!(answering.join().expect("the loop answers"));

        // Asked, and never answered, until the stop is up.
        let (tx, rx) = mpsc::channel::<Message>();
        let stop = Arc::new(AtomicBool::new(false));
        let raising = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let asked = rx.recv();
                stop.store(true, Ordering::SeqCst);
                asked.is_ok_and(|message| matches!(message, Message::Naming(_)))
            })
        };
        let keys = vec![
            "github.com/owner/service".to_owned(),
            "github.com/owner/tail".to_owned(),
        ];
        assert_eq!(retire(&keys, &tx, &stop).unreached, keys);
        assert!(raising.join().expect("the loop raised the stop"));

        // The loop has gone: nothing begun, nothing waited on.
        let (tx, rx) = mpsc::channel::<Message>();
        drop(rx);
        let stop = AtomicBool::new(false);
        assert_eq!(named_now(&tx, &stop), None);
        let gone = retire(&keys, &tx, &stop);
        assert_eq!(gone.unreached, keys);
        assert!(gone.retired.is_empty() && gone.failed.is_empty());
    }

    /// A closing driver records a joined sweep's last report even where the
    /// loop's journal relay hands it on only after the join: the thread sent it,
    /// so it is waited for rather than lost to a drain that ran first.
    #[test]
    fn a_closing_driver_records_the_retirement_its_relay_hands_on_late() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-maintenance-late-report-{}",
            std::process::id()
        ));
        let paths = RunPaths::under(&root, "late");
        paths.create().expect("the run directory");
        let (to_loop, rx) = mpsc::channel::<Message>();
        let (tx, relayed) = mpsc::channel::<Message>();
        // The relay: one hop, slower than the join.
        let relay = std::thread::spawn(move || {
            for message in relayed {
                std::thread::sleep(Duration::from_millis(300));
                if to_loop.send(message).is_err() {
                    break;
                }
            }
        });
        let keys = vec!["github.com/owner/service".to_owned()];
        let handle = std::thread::spawn({
            let keys = keys.clone();
            move || {
                let _ = tx.send(Message::Retired(Box::new(Retirements::never_begun(keys))));
            }
        });
        let mut maintenance = Maintenance::of_launch(None, &paths);
        maintenance.sweep = Some(Sweep {
            handle: Some(handle),
            paths: paths.clone(),
            stop: Arc::new(AtomicBool::new(false)),
        });
        let mut journal = crate::journal::Journal::open(&paths);
        maintenance
            .close(&paths, &mut journal, &rx)
            .expect("the record is written");
        let kinds: Vec<String> = crate::journal::read(&paths.journal())
            .into_iter()
            .map(|event| event.kind.to_string())
            .collect();
        assert_eq!(kinds, ["branches-retired"]);
        drop(rx);
        relay.join().expect("the relay ends");

        // A relay that goes without handing the report on ends the wait at
        // once: nothing is recorded, and the close still succeeds.
        let (to_loop, rx) = mpsc::channel::<Message>();
        let (tx, relayed) = mpsc::channel::<Message>();
        let relay = std::thread::spawn(move || {
            let _ = relayed.recv();
            drop(to_loop);
        });
        let handle = std::thread::spawn(move || {
            let _ = tx.send(Message::Retired(Box::new(Retirements::never_begun(keys))));
        });
        let mut maintenance = Maintenance::of_launch(None, &paths);
        maintenance.sweep = Some(Sweep {
            handle: Some(handle),
            paths: paths.clone(),
            stop: Arc::new(AtomicBool::new(false)),
        });
        let started = Instant::now();
        maintenance
            .close(&paths, &mut journal, &rx)
            .expect("a lost report is not a failed close");
        assert!(
            started.elapsed() < LAST_REPORT_WAIT,
            "{:?}",
            started.elapsed()
        );
        assert_eq!(crate::journal::read(&paths.journal()).len(), 1);
        relay.join().expect("the relay ends");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A driver with no schedule starts nothing and waits on nothing; one with a
    /// schedule waits until its pace, and — where the pace is due but the pass
    /// was not idle — asks again on the recheck rather than at once.
    #[test]
    fn the_pace_decides_the_wait_and_only_an_idle_pass_starts_a_sweep() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-maintenance-pace-{}",
            std::process::id()
        ));
        let paths = RunPaths::under(&root, "paced");
        let (tx, _rx) = std::sync::mpsc::channel();

        let none = Maintenance::of_launch(None, &paths);
        assert_eq!(none.next_due(), Duration::MAX);
        assert!(!none.is_sweeping());

        let config = MaintenanceConfig {
            version: SCHEDULE_VERSION,
            default: MaintenanceDefault {
                every: "7d".parse().expect("a span"),
            },
            rules: Vec::new(),
        };
        let mut scheduled = Maintenance::of_launch(Some(config), &paths);
        scheduled.pace = Duration::from_secs(3_600);
        // Due now, and the pass was not idle: nothing starts, and the wait is
        // the recheck rather than zero.
        assert_eq!(scheduled.next_due(), RECHECK);
        scheduled.consider(false, &paths, &tx);
        assert!(!scheduled.is_sweeping());
        assert_eq!(scheduled.next_due(), RECHECK);
        // Started once: the wait is then the pace, and a second idle pass
        // inside it starts nothing more.
        scheduled.last_started = Some(crate::timescale::now());
        scheduled.consider(true, &paths, &tx);
        assert!(!scheduled.is_sweeping());
        let until = scheduled.next_due();
        assert!(
            until > Duration::from_secs(3_500) && until <= Duration::from_secs(3_600),
            "{until:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
