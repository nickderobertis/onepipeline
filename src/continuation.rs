//! Continuing a project from its store alone, and the best-effort claim on who drives it.
//!
//! A project's store is where its last driver left what it settled: each lineage's
//! `onepipeline.settlement`, the `onepipeline.dispatch` of a node whose session was open,
//! and the project's `onepipeline.driver` claim. A launch reads all three before its first
//! dispatch, so a host holding none of the run's local state carries the project on rather
//! than running it again beside itself — the same drafts, the same stack:
//!
//! - a lineage whose settlement is `done` is **continued**: its settlement is journalled
//!   whole, marked `continued`, and nothing is dispatched for it;
//! - a node that left a branch — settled `failed`, `cancelled` or `parked`, or dispatched
//!   with no settlement since — is **pinned** to that branch, as an adoption pins an
//!   abandoned dispatch, so its next dispatch continues the branch and its publication
//!   adopts the change request already open from it;
//! - a node a takeover finds an open change request for follows its publication policy: one
//!   that lands its change with no approval leaves the node pinned to its branch, and one a
//!   person must act on settles it as a review draft;
//! - a node `start --redo` names is not continued although its lineage settled `done`: it
//!   is pinned to the branch that settlement records, as a node that left one is, so it is
//!   dispatched again continuing that branch and its new settlement replaces the stored one.
//!   A redo naming no such settlement is refused before any run exists, and the launch
//!   record keeps the names.
//!
//! The claim is **not atomic**: the store offers no conditional write, so it is a record
//! two launches can both read empty. What it holds is narrower — a launch that finds
//! another run's claim is refused unless told `--take-over`, and a driver that finds its
//! claim replaced stops — and `docs/contract-divergences.md` entry 119 says exactly what it
//! does not.
//!
//! A running driver reads the claim only where it must: on an adoption's first pass, and
//! once immediately before each publication it starts, before writing the fence naming that
//! publication. Nothing reads it on a timer, nothing reads it before a dispatch,
//! and a read that is not answered ends nothing. So the waiting is the adopter's: a
//! `--take-over` writes its claim, and starts nothing until the driver it displaced has
//! acknowledged it — on the claim, once it has read the takeover at a publication, its
//! closeout or its stop — or until [`takeover_wait`] has passed with no publication of that
//! driver's under way. Entry 128 states the contract.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::payload::ClaimLease;
use crate::payload::DriverClaim;
use crate::taskgraph::{
    QualifiedId, Read, Store, DISPATCH_KEY, DRIVER_KEY, PUBLISHING_KEY, SETTLEMENT_KEY,
};

// llmlint: ignore-block[invalid_states_unrepresentable] The store’s existing onepipeline.rework contract uses string identities. This boundary DTO rejects unknown fields; rework_provenance validates its values before continuation or baseline preservation uses them. Changing the serialized fields belongs to the shared contract’s owner.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredRework {
    pub(crate) replaces: String,
    pub(crate) reason: String,
    pub(crate) instruction: String,
    pub(crate) comments: Vec<crate::channel::ReworkComment>,
    /// The superseded node's settled head, absent from a record written before it
    /// was carried (entry 130).
    #[serde(default)]
    pub(crate) replaces_head: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Parse the store's existing rework provenance at either read boundary.
pub(crate) fn rework_provenance(value: &Value) -> Result<StoredRework> {
    let stored: StoredRework = serde_json::from_value(value.clone())
        .map_err(|error| Error::Invalid(format!("rework provenance: {error}")))?;
    if stored.reason.trim().is_empty()
        || stored.instruction.trim().is_empty()
        || stored.replaces.trim().is_empty()
    {
        return Err(Error::Invalid("blank rework provenance".to_owned()));
    }
    if stored.comments.iter().any(|comment| {
        comment.id.trim().is_empty()
            || comment.id.chars().any(char::is_control)
            || !onevcs::Url::parse(&comment.url)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
    }) {
        return Err(Error::Invalid(
            "invalid comment in rework provenance".to_owned(),
        ));
    }
    // A commit id git names in full — SHA-1's 40 hex digits or SHA-256's 64 — and nothing
    // else, because the drafting asks git for the commits after it.
    if stored.replaces_head.as_deref().is_some_and(|head| {
        !matches!(head.len(), 40 | 64) || !head.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err(Error::Invalid(
            "rework provenance names a superseded head that is no full commit id".to_owned(),
        ));
    }
    Ok(stored)
}

/// The claim interval's default. It paces the one read of the claim still made on a timer —
/// a takeover's, while it waits — and is stated in each claim's `lease` for a build that
/// still sizes a takeover's wait by it.
pub(crate) const CLAIM_INTERVAL: Duration = Duration::from_secs(300);

/// The longest claim interval the setting may name, and a claim's `lease` may state: a day.
/// A build that still sizes a takeover's wait by a claim's interval would wait days on a
/// longer one, and arithmetic on the instants it is added to has to stay representable.
pub(crate) const MAX_CLAIM_INTERVAL: Duration = Duration::from_secs(86_400);

/// The setting naming the claim interval, in whole seconds.
///
/// Each host is given its own, and its claim states it. It governs only how often a
/// takeover reads the claim while it waits; no running driver reads its claim on a timer.
pub(crate) const CLAIM_INTERVAL_ENV: &str = "ONEPIPELINE_CLAIM_INTERVAL_SECONDS";

/// The longest one read of the claim may take before the driver goes on without its answer
/// — a publication waiting on it waits for the next: a reconcile pass that waited on a store
/// for longer would hold every settlement behind a board.
pub(crate) const CLAIM_READ_DEADLINE: Duration = Duration::from_secs(20);

/// What [`takeover_wait`] adds to the displaced host's cancel grace.
const TAKEOVER_SLACK: Duration = Duration::from_secs(10);

/// A takeover reads the claim every this-many-th of an interval while it waits, bounded by
/// [`TAKEOVER_POLL_MIN`] and [`TAKEOVER_POLL_MAX`].
const TAKEOVER_POLLS_PER_INTERVAL: u32 = 10;
const TAKEOVER_POLL_MIN: Duration = Duration::from_secs(1);
const TAKEOVER_POLL_MAX: Duration = Duration::from_secs(30);

/// How soon a driver writes its publications under way again after the store refused it,
/// and reads the claim again before a publication after a read that was not answered.
const FENCE_RETRY: Duration = Duration::from_secs(5);

/// How long a driver whose last publication has settled leaves its fence naming it before it
/// clears it: a publication starting inside that time replaces the fence in one write, rather
/// than one clearing it and one naming the next — as each draft of a restack does, one after
/// the other.
const FENCE_LINGER: Duration = Duration::from_secs(10);

/// The test failpoint met before each read a takeover makes once its wait has passed, so a
/// journey can hold that read until the displaced driver has got where it needs it.
const TAKEOVER_PAST_WAIT_GATE_ENV: &str = "ONEPIPELINE_TEST_TAKEOVER_PAST_WAIT_GATE";

/// The test failpoint met before every read a takeover makes while it waits, so a journey can
/// read the store as the displaced driver left it before the takeover has seen it.
const TAKEOVER_READ_GATE_ENV: &str = "ONEPIPELINE_TEST_TAKEOVER_READ_GATE";

/// The test failpoint met before the first read a driver makes ahead of a publication, so a
/// journey can record a takeover between the fence naming that publication landing and the
/// read that clears it.
const BEFORE_PUBLICATION_GATE_ENV: &str = "ONEPIPELINE_TEST_BEFORE_PUBLICATION_CLAIM_GATE";

/// The test failpoint met at the moment a driver would start a dispatch of the node
/// [`BEGIN_GATE_NODE_ENV`] names, so a journey can hold a dispatch being admitted.
const BEGIN_GATE_ENV: &str = "ONEPIPELINE_TEST_DISPATCH_BEGIN_GATE";
const BEGIN_GATE_NODE_ENV: &str = "ONEPIPELINE_TEST_DISPATCH_BEGIN_NODE";

/// Met at the moment a dispatch of `node` would start: [`BEGIN_GATE_ENV`]'s failpoint, where
/// [`BEGIN_GATE_NODE_ENV`] names `node`, and nothing otherwise.
pub(crate) fn before_dispatch(node: &str) {
    if std::env::var(BEGIN_GATE_NODE_ENV).is_ok_and(|named| named == node) {
        let _ = crate::ordering::meet(BEGIN_GATE_ENV);
    }
}

/// The key a displaced driver's acknowledgement is written under, inside the claim it
/// acknowledges.
pub(crate) const ACKNOWLEDGED_KEY: &str = "acknowledged";

/// The keys a claim carries, and the only ones: the store's copy is external input. A
/// claim a displaced driver acknowledged carries [`ACKNOWLEDGED_KEY`] beside them.
const CLAIM_KEYS: [&str; 8] = [
    "run",
    "host",
    "session",
    "pid",
    "claimed_at",
    "lease",
    RECORD_VERSION_KEY,
    RELEASED_KEY,
];

/// The key naming a stored claim's record version, and the key beside it saying whether its
/// driver let the project go: both or neither, since a legacy claim carries neither.
const RECORD_VERSION_KEY: &str = "record_version";
const RELEASED_KEY: &str = "released";

/// The keys a claim's `lease` carries, and the only ones.
const LEASE_KEYS: [&str; 2] = ["interval_seconds", "cancel_grace_seconds"];

/// The terms this host's claim states: the claim interval and the cancel grace it was given,
/// both at least a second, as [`claim_interval`] and the grace's own setting read them. A run
/// taking the project over waits out the grace these state rather than its own.
pub(crate) fn lease_terms() -> ClaimLease {
    let positive =
        |seconds: u64| std::num::NonZeroU64::new(seconds).unwrap_or(std::num::NonZeroU64::MIN);
    ClaimLease {
        interval_seconds: positive(claim_interval().as_secs()),
        cancel_grace_seconds: positive(crate::engine::cancel_grace().as_secs()),
    }
}

/// A driver's publications under way, as the project's [`PUBLISHING_KEY`] holds them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Publishing {
    // llmlint: ignore-block[invalid_states_unrepresentable] a store document's fields, as the
    // claim beside them spells them: a run, a host, node ids and an RFC 3339 instant are
    // strings on the store, and `publishing_of` refuses one that is not each.
    /// The run publishing.
    pub(crate) run: String,
    /// The host it is driven on.
    pub(crate) host: String,
    /// The nodes whose publications are under way.
    pub(crate) nodes: Vec<String>,
    /// When this was written, RFC 3339.
    pub(crate) at: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// The project's publications under way, out of its metadata: `None` where the key is
/// absent or `null`, and a refusal where it holds anything that is not a driver's
/// publications.
pub(crate) fn publishing_of(
    project: &str,
    metadata: &BTreeMap<String, Value>,
) -> Result<Option<Publishing>> {
    let refused = |why: String| {
        Error::Invalid(format!(
            "{project}: the project's record of publications under way cannot be read: \
             `{PUBLISHING_KEY}` is not a driver's publications: {why}. A newer engine or a \
             hand edit may have written it. Update this host's engine, or, once nobody is \
             driving the plan and its open and merged changes have been checked, clear only \
             this key: `onetaskgraph project metadata set {project} {PUBLISHING_KEY} null`"
        ))
    };
    let Some(stored) = metadata
        .get(PUBLISHING_KEY)
        .filter(|stored| !stored.is_null())
    else {
        return Ok(None);
    };
    let read: Publishing =
        serde_json::from_value(stored.clone()).map_err(|why| refused(why.to_string()))?;
    if crate::vcs::usable(&read.run).is_none()
        || crate::vcs::usable(&read.host).is_none()
        || read.nodes.is_empty()
        || read
            .nodes
            .iter()
            .any(|node| crate::vcs::usable(node).is_none())
        || read.at.parse::<onevcs::host_query::Timestamp>().is_err()
    {
        return Err(refused(format!(
            "it names {:?} on {:?} publishing {:?} at {:?}, not a run, a host, the nodes \
             publishing and an instant",
            read.run, read.host, read.nodes, read.at
        )));
    }
    Ok(Some(read))
}

pub(crate) use crate::payload::Acknowledgement;

/// The project's claim, out of its metadata: `None` where the key is absent or `null` —
/// the two read the same, because a release writes `null` — and a refusal naming the key
/// where it holds anything that is not a claim.
pub(crate) fn claim_of(
    project: &str,
    metadata: &BTreeMap<String, Value>,
) -> Result<Option<DriverClaim>> {
    Ok(stored_claim_of(project, metadata)?.map(|(claim, _)| claim))
}

/// Ownership names are printable text, rather than git reference names.
fn claim_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

/// The claim to write where the run `run` on `host`, letting go of its project with nothing
/// of its own in progress, finds another run's claim on it that nothing has acknowledged:
/// that claim, acknowledged by this run. `None` where the claim is this run's, already
/// acknowledged, absent or not a claim.
pub(crate) fn acknowledgement_over(
    project: &str,
    metadata: &BTreeMap<String, Value>,
    run: &str,
    host: &str,
) -> Option<Value> {
    let Ok(Some((claim, None))) = stored_claim_of(project, metadata) else {
        return None;
    };
    // A released record's driver waits on nobody: there is no takeover to acknowledge.
    if claim.names(run, host) || claim.is_released() {
        return None;
    }
    let mut written = serde_json::to_value(&claim).ok()?;
    written[ACKNOWLEDGED_KEY] = json!(Acknowledgement {
        run: run.to_owned(),
        host: host.to_owned(),
        at: crate::sys::now_rfc3339(),
    });
    Some(written)
}

/// The project's claim and the acknowledgement it carries, if a displaced driver wrote one.
fn stored_claim_of(
    project: &str,
    metadata: &BTreeMap<String, Value>,
) -> Result<Option<(DriverClaim, Option<Acknowledgement>)>> {
    let refused =
        |why: String| Error::Invalid(format!("{project}: `{DRIVER_KEY}` is not a claim: {why}"));
    match metadata.get(DRIVER_KEY) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(claim)) => {
            let mut claim = claim.clone();
            // A version this build does not know is a newer build's record, said as such so
            // the host is updated rather than the record rewritten.
            if let Some(version) = claim.get(RECORD_VERSION_KEY) {
                match version.as_u64() {
                    Some(1) => {}
                    Some(newer) => {
                        return Err(Error::Invalid(format!(
                            "{project}: `{DRIVER_KEY}` is a record of version {newer}, which \
                             this onepipeline ({}) cannot read: update onepipeline on this host \
                             to the release every other host driving the project runs, and \
                             launch again",
                            env!("CARGO_PKG_VERSION")
                        )))
                    }
                    None => {
                        return Err(refused(format!(
                            "its `{RECORD_VERSION_KEY}` is {version}, not a whole number"
                        )))
                    }
                }
            }
            let acknowledged = match claim.remove(ACKNOWLEDGED_KEY) {
                None => None,
                Some(written) => {
                    let read: Acknowledgement = serde_json::from_value(written)
                        .map_err(|why| refused(format!("its `{ACKNOWLEDGED_KEY}`: {why}")))?;
                    if !claim_name(&read.run)
                        || !claim_name(&read.host)
                        || read.at.parse::<onevcs::host_query::Timestamp>().is_err()
                    {
                        return Err(refused(format!(
                            "its `{ACKNOWLEDGED_KEY}` names {:?} on {:?} at {:?}, not a run, a \
                             host and an instant",
                            read.run, read.host, read.at
                        )));
                    }
                    Some(read)
                }
            };
            if let Some(key) = claim.keys().find(|key| !CLAIM_KEYS.contains(&key.as_str())) {
                return Err(refused(format!("it carries `{key}`, which no claim does")));
            }
            match (claim.get(RECORD_VERSION_KEY), claim.get(RELEASED_KEY)) {
                (None, None) | (Some(_), Some(Value::Bool(_))) => {}
                (Some(_), Some(released)) => {
                    return Err(refused(format!(
                        "its `{RELEASED_KEY}` is {released}, not true or false"
                    )))
                }
                (Some(_), None) => {
                    return Err(refused(format!(
                        "it carries `{RECORD_VERSION_KEY}` without `{RELEASED_KEY}`"
                    )))
                }
                (None, Some(_)) => {
                    return Err(refused(format!(
                        "it carries `{RELEASED_KEY}` without `{RECORD_VERSION_KEY}`"
                    )))
                }
            }
            if let Some(lease) = claim.get("lease") {
                let Some(lease) = lease.as_object() else {
                    return Err(refused(format!("its `lease` is {lease}, not a mapping")));
                };
                if let Some(key) = lease.keys().find(|key| !LEASE_KEYS.contains(&key.as_str())) {
                    return Err(refused(format!(
                        "its `lease` carries `{key}`, which no lease does"
                    )));
                }
            }
            let mut claim: DriverClaim = serde_json::from_value(Value::Object(claim))
                .map_err(|why| refused(why.to_string()))?;
            // Each name is printed on a refusal's line and compared as an identity, so it has
            // to be one a line can carry: not empty, nothing but what prints.
            for (field, name) in [("run", &claim.run), ("host", &claim.host)] {
                if !claim_name(name) {
                    return Err(refused(format!(
                        "its `{field}` is {name:?}, not a name a line can carry"
                    )));
                }
            }
            if claim
                .claimed_at
                .parse::<onevcs::host_query::Timestamp>()
                .is_err()
            {
                return Err(refused(format!(
                    "its `claimed_at` is {:?}, not an RFC 3339 instant",
                    claim.claimed_at
                )));
            }
            // A lease no driver of this build runs on would size a takeover's wait wrong.
            if let Some(lease) = claim
                .lease
                .filter(|lease| lease.interval_seconds.get() > MAX_CLAIM_INTERVAL.as_secs())
            {
                return Err(refused(format!(
                    "its `lease` names a {}s interval, not one of 1 to {} seconds",
                    lease.interval_seconds,
                    MAX_CLAIM_INTERVAL.as_secs()
                )));
            }
            claim.acknowledged = acknowledged.clone();
            Ok(Some((claim, acknowledged)))
        }
        Some(other) => Err(refused(format!("it holds {other}, not a mapping"))),
    }
}

/// A node's `onepipeline.dispatch`: the branch its open session works on, the base it opened
/// against, and when it opened. The one shape the write-back writes and a launch reads.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredDispatch {
    // llmlint: ignore-block[invalid_states_unrepresentable] a store document's fields, as entry
    // 119 spells them: a branch, a base and an RFC 3339 instant are strings on the store, as on
    // every settlement beside them, and `dispatch_of` refuses one that is not each.
    /// The branch the session works on.
    pub(crate) branch: String,
    /// The base it opened against.
    pub(crate) base: String,
    /// When it opened, RFC 3339.
    pub(crate) opened_at: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// One node's stored dispatch, read at the store boundary: `None` where the task carries
/// none, and a refusal naming the node where it carries anything that is not one.
pub(crate) fn dispatch_of(
    node: &str,
    metadata: &Map<String, Value>,
) -> Result<Option<StoredDispatch>> {
    let refused = |why: String| {
        Error::Invalid(format!(
            "node '{node}': `{DISPATCH_KEY}` is not a dispatch: {why}"
        ))
    };
    let Some(stored) = metadata
        .get(DISPATCH_KEY)
        .filter(|stored| !stored.is_null())
    else {
        return Ok(None);
    };
    let dispatch: StoredDispatch =
        serde_json::from_value(stored.clone()).map_err(|why| refused(why.to_string()))?;
    if crate::vcs::usable(&dispatch.branch).is_none()
        || crate::vcs::usable(&dispatch.base).is_none()
    {
        return Err(refused(format!(
            "its branch {:?} or base {:?} is not one a session can name",
            dispatch.branch, dispatch.base
        )));
    }
    if crate::projection::millis_of(&dispatch.opened_at).is_none() {
        return Err(refused(format!(
            "its `opened_at` is {:?}, not an RFC 3339 instant",
            dispatch.opened_at
        )));
    }
    Ok(Some(dispatch))
}

/// Every key a stored settlement may carry: the registered `node-settled` document's, and
/// `remote`, which the settling writer adds beside them for a node whose branch it put on an
/// origin. `continued` is this build's own record of a launch, and never a stored field.
const SETTLEMENT_KEYS: [&str; 17] = [
    crate::payload::TASK_DIGEST,
    crate::payload::SETTLED_RUN,
    crate::payload::SETTLED_INPUTS,
    crate::payload::SETTLED_HELD_BY,
    "status",
    "outcome",
    "detail",
    "branch",
    "change_url",
    "cause",
    "head",
    "remote",
    "landing",
    "completed_steps",
    "base",
    "stack",
    "awaiting",
];

/// Every key a stored settlement's `stack` carries, and every key one of its parents does.
const STACK_KEYS: [&str; 2] = ["parents", "stack_base"];
const STACK_PARENT_KEYS: [&str; 3] = ["node", "branch", "head"];

/// One node's stored settlement, read at the store boundary: `None` where the task carries
/// none, and a refusal naming the node where it carries anything that is not a settlement —
/// a value that is not a mapping, a key no settlement carries, or a field of the wrong shape.
fn settlement_of(node: &str, metadata: Option<&Map<String, Value>>) -> Result<Option<Stored>> {
    let refused = |why: String| {
        Error::Invalid(format!(
            "node '{node}': `{SETTLEMENT_KEY}` is not a settlement: {why}"
        ))
    };
    let Some(stored) = metadata
        .and_then(|metadata| metadata.get(SETTLEMENT_KEY))
        .filter(|stored| !stored.is_null())
    else {
        return Ok(None);
    };
    let Some(settlement) = stored.as_object() else {
        return Err(refused(format!("it holds {stored}, not a mapping")));
    };
    if let Some(key) = settlement
        .keys()
        .find(|key| !SETTLEMENT_KEYS.contains(&key.as_str()))
    {
        return Err(refused(format!(
            "it carries `{key}`, which no settlement does"
        )));
    }
    if let Some(stack) = settlement.get("stack").and_then(Value::as_object) {
        if let Some(key) = stack.keys().find(|key| !STACK_KEYS.contains(&key.as_str())) {
            return Err(refused(format!(
                "its `stack` carries `{key}`, which no stack does"
            )));
        }
        let parents = stack.get("parents").and_then(Value::as_array);
        for parent in parents.into_iter().flatten().filter_map(Value::as_object) {
            if let Some(key) = parent
                .keys()
                .find(|key| !STACK_PARENT_KEYS.contains(&key.as_str()))
            {
                return Err(refused(format!(
                    "a parent of its `stack` carries `{key}`, which no stack parent does"
                )));
            }
        }
    }
    let read = serde_json::from_value::<crate::payload::NodeSettled>(stored.clone())
        .map_err(|why| refused(why.to_string()))?;
    // What the document cannot say in a type: a stack is at least one usable parent, and a
    // `remote` is one of the words putting a branch on an origin answers with.
    if read.stack.as_ref().is_some_and(|stack| !stack.is_usable()) {
        return Err(refused("its `stack` names no usable parent".to_owned()));
    }
    // Every name it carries is printed on a view's line and handed to a session, so each has
    // to be one a line can carry — the check every name a session reports is held to.
    for (field, name) in [
        ("branch", &read.branch),
        ("base", &read.base),
        ("head", &read.head),
        ("change_url", &read.change_url),
    ] {
        if let Some(name) = name
            .as_ref()
            .filter(|name| crate::vcs::usable(name).is_none())
        {
            return Err(refused(format!(
                "its `{field}` is {name:?}, not a name a line can carry"
            )));
        }
    }
    // A run a settlement names is joined onto a runs root by whoever reads it, and compared as
    // a node's result: each has to be a name a run could carry.
    if let Some(run) = read
        .run
        .as_ref()
        .filter(|run| !crate::ledger::is_valid_run_id(run))
    {
        return Err(refused(format!("its `run` is {run:?}, not a run id")));
    }
    if let Some(inputs) = &read.inputs {
        refuse_unreadable_inputs(inputs).map_err(|why| refused(format!("its `inputs` {why}")))?;
    }
    if let Some(remote) = settlement.get("remote") {
        if remote
            .as_str()
            .and_then(crate::vcs::preservation_of)
            .is_none()
        {
            return Err(refused(format!(
                "its `remote` is {remote}, not a word putting a branch on an origin answers with"
            )));
        }
    }
    Ok(Some(Stored {
        status: read.status,
        run: read.run,
        inputs: read.inputs,
        fields: settlement.clone(),
    }))
}

/// Refuse a record of a node's inputs naming anything but node ids and run ids: each is
/// compared as a node's result, and a run named in one is joined onto a runs root.
fn refuse_unreadable_inputs(inputs: &crate::payload::Inputs) -> std::result::Result<(), String> {
    for (dependency, run) in inputs {
        if dependency.trim().is_empty() || crate::vcs::usable(dependency).is_none() {
            return Err(format!(
                "names the dependency {dependency:?}, not a node id"
            ));
        }
        if let Some(run) = run
            .as_ref()
            .filter(|run| !crate::ledger::is_valid_run_id(run))
        {
            return Err(format!("records {run:?} for '{dependency}', not a run id"));
        }
    }
    Ok(())
}

/// One node's dependencies as its last `done` settlement consumed them, read at the store
/// boundary: its task's [`INPUTS_KEY`](crate::taskgraph::INPUTS_KEY), which the write-back
/// keeps while the node is redone, else its stored settlement's `inputs`, else `None` for a
/// node that never settled `done` or settled it before either was recorded.
fn inputs_of(
    node: &str,
    metadata: Option<&Map<String, Value>>,
    settlement: Option<&Stored>,
) -> Result<Option<crate::payload::Inputs>> {
    let key = crate::taskgraph::INPUTS_KEY;
    match metadata
        .and_then(|metadata| metadata.get(key))
        .filter(|stored| !stored.is_null())
    {
        Some(stored) => {
            let inputs: crate::payload::Inputs = serde_json::from_value(stored.clone())
                .map_err(|why| Error::Invalid(format!("node '{node}': `{key}` {why}")))?;
            refuse_unreadable_inputs(&inputs)
                .map_err(|why| Error::Invalid(format!("node '{node}': `{key}` {why}")))?;
            Ok(Some(inputs))
        }
        None => Ok(settlement.and_then(|settlement| settlement.inputs.clone())),
    }
}

/// Whether the stored settlement on a task says the engine itself settled it `cancelled`:
/// a park, a stopped dispatch or a superseded attempt, each of which a continuing launch
/// resumes. `false` where the task carries none, and a refusal where it carries anything that
/// is not a settlement.
pub(crate) fn cancelled_by_the_engine(task: &str, metadata: &Map<String, Value>) -> Result<bool> {
    Ok(settlement_of(task, Some(metadata))?
        .is_some_and(|settlement| settlement.status == crate::payload::Status::Cancelled))
}

/// A stored settlement as the boundary read it: its status, typed, and every field it
/// carries, verbatim, for a continuation to journal whole.
#[derive(Debug)]
struct Stored {
    status: crate::payload::Status,
    /// The run that wrote it, where it names one.
    // llmlint: ignore[invalid_states_unrepresentable] a run id as `NodeSettled::run` carries it, held to `ledger::is_valid_run_id` by `settlement_of`.
    run: Option<String>,
    /// Each dependency's result as of the node's last `done` settlement, where it records one.
    inputs: Option<crate::payload::Inputs>,
    fields: Map<String, Value>,
}

impl Stored {
    /// The branch a node that ran and did not finish left its work on: a failed, cancelled
    /// or parked one's, and no other's.
    fn left_on(&self) -> Option<crate::vcs::BranchName> {
        use crate::payload::Status;
        matches!(
            self.status,
            Status::Failed | Status::Cancelled | Status::Parked
        )
        .then(|| self.branch())
        .flatten()
    }

    /// The branch the settlement records, whatever it settled.
    fn branch(&self) -> Option<crate::vcs::BranchName> {
        self.fields
            .get("branch")?
            .as_str()
            .and_then(crate::vcs::BranchName::checked)
    }

    /// Whether it records the node's work landed.
    fn landed(&self) -> bool {
        self.fields.get("landing").and_then(Value::as_str)
            == Some(crate::graph::Landing::Landed.as_str())
    }

    /// The digest of the node's task its settling dispatch began with, where it records one:
    /// [`settlement_of`] read it through the settlement's own document, so it is one.
    fn task_digest(&self) -> Option<onetaskgraph_core::Sha256Digest> {
        self.fields
            .get(crate::payload::TASK_DIGEST)
            .and_then(Value::as_str)
            .and_then(|digest| onetaskgraph_core::Sha256Digest::parse(digest).ok())
    }
}

/// What the host's repositories say of a branch a settlement records, asked before a node that
/// did not name itself is redone on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BranchHeld {
    /// Something this host keeps still holds it.
    Held,
    /// Nothing holds it any more.
    Gone,
    /// The question could not be answered, and why.
    Unanswered(String),
}

/// Whether anything this host keeps still holds `branch` of the repository `repo` names, as the
/// linked `onevcs` classifies a retirement of it: a branch with no copy left — only a recorded
/// retirement, or nothing at all — is gone.
pub(crate) fn branch_held(repo: &str, branch: &crate::vcs::BranchName) -> BranchHeld {
    let query = onevcs::RetirementQuery {
        repo: Some(repo.to_owned()),
        branch: branch.as_str().to_owned(),
    };
    match onevcs::classify_retirement(&onevcs::Providers::real(), &query) {
        Ok(retirement) if retirement.holders.is_empty() => BranchHeld::Gone,
        Ok(_) => BranchHeld::Held,
        Err(onevcs::Error::UnresolvableReference { .. }) => BranchHeld::Gone,
        Err(why) => BranchHeld::Unanswered(why.to_string()),
    }
}

/// Why a node a launch would have redone — changed, or a done dependent of a redone node —
/// stays settled instead, which the launch says on stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeptBecause {
    /// Its settlement records its work landed, and redoing landed work would be a new change.
    Landed,
    /// The branch its settlement records is gone, so there is nothing to continue.
    BranchGone(crate::vcs::BranchName),
    /// Whether the branch its settlement records is still held could not be asked.
    BranchUnanswered(crate::vcs::BranchName, String),
}

/// A node a launch would have redone and keeps settled instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    /// The node.
    pub(crate) node: String,
    /// Why the launch would have redone it.
    pub(crate) reason: crate::ledger::RedoReason,
    /// Why it stays settled.
    pub(crate) because: KeptBecause,
}

impl KeptBecause {
    /// The reason, as the launch's stderr line ends.
    pub(crate) fn said(&self) -> String {
        match self {
            Self::Landed => "its work landed, and redoing landed work would be a new change \
                             rather than a continuation"
                .to_owned(),
            Self::BranchGone(branch) => format!(
                "the branch it settled on, {}, is gone, so there is no work to continue",
                branch.as_str()
            ),
            Self::BranchUnanswered(branch, why) => format!(
                "whether the branch it settled on, {}, is still held could not be asked: {why}",
                branch.as_str()
            ),
        }
    }
}

/// Whether a launch may go ahead over the claim its read found: any claim its driver still
/// holds refuses it, by [`Error::ProjectDriven`], unless the launch takes the project over. A
/// released record names the project's last driver and holds nothing: a launch starts over it.
///
/// Every held claim, this host's own included: a run of this host is the one to `adopt`, live or
/// not, rather than to start a second run beside — and a live one is driving the project
/// now. The refusal says which, out of the host it names.
pub(crate) fn admit(claim: Option<&DriverClaim>, take_over: bool) -> Result<()> {
    match claim {
        Some(claim) if !take_over && !claim.is_released() => Err(Error::ProjectDriven {
            run: claim.run.clone(),
            host: claim.host.clone(),
            claimed_at: claim.claimed_at.clone(),
            command: take_over_command(),
        }),
        _ => Ok(()),
    }
}

/// The command that launches the project over its claim: this invocation's own words, as they
/// were given, with `--take-over` after them, each quoted where a shell would split it.
pub(crate) fn take_over_command() -> String {
    let quoted = |word: String| {
        let plain = !word.is_empty()
            && word.chars().all(|character| {
                character.is_ascii_alphanumeric() || "_./:=@%+,-".contains(character)
            });
        if plain {
            word
        } else {
            format!("'{}'", word.replace('\'', "'\\''"))
        }
    };
    std::env::args()
        .filter(|word| word != "--take-over")
        .chain(["--take-over".to_owned()])
        .map(quoted)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Refuse a `--fresh` launch while a lifecycle node's settlement holds a change request
/// nothing has landed, naming each: running the node again would open a second one beside
/// the one its reviewers are reading.
pub(crate) fn refuse_fresh_over_unlanded(project: &str, read: &Read) -> Result<()> {
    let unlanded: Vec<String> = read
        .plan
        .tasks
        .iter()
        .filter(|node| node.repo.is_some())
        .map(|node| {
            let settlement = settlement_of(&node.id, read.metadata.get(&node.id))?;
            Ok(settlement.and_then(|settlement| {
                let url = settlement.fields.get("change_url")?.as_str()?;
                (settlement.fields.get("landing").and_then(Value::as_str) != Some("landed"))
                    .then(|| format!("'{}' ({url})", node.id))
            }))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    if unlanded.is_empty() {
        return Ok(());
    }
    Err(Error::Refused(format!(
        "--fresh refused: {project} holds change requests nothing has landed, on {}; running \
         them afresh would open a second change request beside each. Launch without --fresh to \
         continue them, or land or close them first",
        unlanded.join(", ")
    )))
}

/// Refuse a `--redo` given beside `--fresh`, which already dispatches every node again on a
/// branch of its own, so a redo would name nothing to continue. Read from the flags alone.
pub(crate) fn refuse_redo_beside_fresh(
    redo: &std::collections::BTreeSet<String>,
    fresh: bool,
) -> Result<()> {
    if fresh && !redo.is_empty() {
        return Err(Error::Refused(
            "--redo refused: --fresh already dispatches every node again on a branch of its \
             own, so --redo names nothing to continue; launch without --fresh to redo named \
             nodes on the branches they settled on"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Refuse a `--redo` the store's project cannot honour, naming the node and the reason: each
/// named node must be a node of the plan whose lineage settled `done` on a branch that has
/// not landed. [`continuation_of`] asks it of every read it continues from, so a takeover's
/// read of the project once the driver it displaced has let go is held to it as the first
/// read is.
fn refuse_unredoable(
    project: &str,
    read: &Read,
    redo: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let refused = |node: &str, why: &str| {
        Err(Error::Refused(format!(
            "--redo refused: node '{node}' of {project} {why}"
        )))
    };
    for node in redo {
        if !read.plan.tasks.iter().any(|planned| &planned.id == node) {
            return refused(node, "is not a node of the plan");
        }
        let Some(settlement) = settlement_of(node, read.metadata.get(node))? else {
            return refused(
                node,
                "holds no settlement, so there is nothing to redo: a launch dispatches it anyway",
            );
        };
        if settlement.status != crate::payload::Status::Done {
            return refused(
                node,
                &format!(
                    "settled `{}`, not `done`: a launch without --redo already dispatches it \
                     again, on the branch it left",
                    settlement
                        .fields
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ),
            );
        }
        if settlement.branch().is_none() {
            return refused(
                node,
                "settled `done` on no branch, so there is no branch for its redo to continue",
            );
        }
        if settlement.fields.get("landing").and_then(Value::as_str)
            == Some(crate::graph::Landing::Landed.as_str())
        {
            return refused(
                node,
                "settled `done` and landed: redoing landed work would be a new change rather \
                 than a continuation of its branch",
            );
        }
    }
    Ok(())
}

/// What a launch continues from its project's store.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Continuation {
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id is the plain `String` the
    // plan's own `Node::id` is, which every map of `RunState` keys by and `graph::validate`
    // checked before any of these is read; each is copied from that plan, and a node-id newtype
    // on these two fields alone would disagree with all of them and convert at every use. The
    // halves read off the store are the typed ones: `Continued` and `BranchName`.
    /// Each node continued `done`, in plan order, with the settlement it journals.
    pub(crate) settled: Vec<(String, Continued)>,
    /// Each node pinned to the branch it left, in plan order.
    pub(crate) pinned: Vec<(String, crate::vcs::BranchName)>,
    /// Tasks whose origin has no branch, reported again by status from the takeover record.
    pub(crate) restarting: Vec<String>,
    /// Each node settled `done` that this launch would have redone and keeps settled, in plan
    /// order, with why: said on stderr as the launch goes on.
    pub(crate) kept: Vec<Kept>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Each node redone although its store held it `done`, in plan order, with why.
    pub(crate) redone: Vec<crate::ledger::Redone>,
    /// Each node's dependencies as its last `done` settlement consumed them, read off its
    /// stored settlement whatever that settled, for every node whose settlement records them:
    /// what this run reports a node's changed dependencies against, and what a settlement it
    /// writes short of `done` carries forward.
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the plan's node ids, as `settled` and `pinned` above are.
    pub(crate) inputs: BTreeMap<String, crate::payload::Inputs>,
    /// Each task the plan withdrew whose settlement records a change request and which carries
    /// no record of its close yet, in the order the store answered them: what the launch closes
    /// before its first dispatch.
    pub(crate) withdrawing: Vec<Withdrawing>,
    /// Each withdrawn task whose open change request the launch keeps instead, because a
    /// remaining node continues its branch or took the change over, in the order the store
    /// answered them: see [`crate::withdrawals::retention_of`].
    pub(crate) keeping: Vec<crate::withdrawals::Keeping>,
    /// Each unchanged draft continued `done` and restacked onto a draft reworked in place, in
    /// plan order.
    pub(crate) restacked: Vec<crate::ledger::Restacked>,
    /// Each task put back after its draft was closed as withdrawn, in plan order: new work.
    pub(crate) restored: Vec<crate::ledger::Restored>,
    /// How each node redone because its task changed carries on its published work.
    // llmlint: ignore[invalid_states_unrepresentable] keyed by the plan's node ids, as `inputs` above is.
    pub(crate) carried: BTreeMap<String, crate::ledger::Carried>,
}

impl Continuation {
    /// The node ids carried on as settled, which this launch never dispatches again.
    pub(crate) fn inherited(&self) -> std::collections::BTreeSet<&str> {
        self.settled.iter().map(|(node, _)| node.as_str()).collect()
    }
}

/// A withdrawn task whose stored settlement records a change request, as a continuing launch
/// reads it to close that change request — or to leave it, where its work landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Withdrawing {
    // llmlint: ignore-block[invalid_states_unrepresentable] a node id and a repository are the plain `String`s the plan's own `Node` carries them as, read through the same mapping.
    /// The task's node id.
    pub(crate) node: String,
    /// The repository its node named: the task's first repository.
    pub(crate) repo: Option<String>,
    /// The task's qualified id, which the record of the close is written onto.
    pub(crate) task: QualifiedId,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The head branch its settlement records the change on, where it records one: what a
    /// remaining node continuing that branch keeps the change open by.
    pub(crate) branch: Option<crate::vcs::BranchName>,
    /// Whether its change is open to close, or landed.
    pub(crate) state: WithdrawnState,
}

/// What a withdrawn task's settlement says of its change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WithdrawnState {
    /// Unlanded, on the change request a launch closes.
    Open {
        /// The change request.
        change_url: onevcs::Url,
    },
    /// Landed, said by every landing reference its record holds (ruling a13).
    Landed(LandingReferences),
}

/// The landing references a landed withdrawn task records: at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LandingReferences {
    /// The change request alone.
    Change(onevcs::Url),
    /// The commit it landed at alone: a change landed through its change request settles
    /// naming no URL.
    Commit(onevcs::Sha),
    /// Both.
    Both {
        /// The change request.
        change_url: onevcs::Url,
        /// The commit it landed at.
        commit: onevcs::Sha,
    },
}

impl LandingReferences {
    /// The references `change_url` and `commit` make, or `None` where neither is recorded.
    fn of(change_url: Option<onevcs::Url>, commit: Option<onevcs::Sha>) -> Option<Self> {
        match (change_url, commit) {
            (Some(change_url), Some(commit)) => Some(Self::Both { change_url, commit }),
            (Some(change_url), None) => Some(Self::Change(change_url)),
            (None, Some(commit)) => Some(Self::Commit(commit)),
            (None, None) => None,
        }
    }

    /// The change request, where recorded.
    pub(crate) fn change_url(&self) -> Option<&onevcs::Url> {
        match self {
            Self::Change(change_url) | Self::Both { change_url, .. } => Some(change_url),
            Self::Commit(_) => None,
        }
    }

    /// The landing commit, where recorded.
    pub(crate) fn commit(&self) -> Option<&onevcs::Sha> {
        match self {
            Self::Commit(commit) | Self::Both { commit, .. } => Some(commit),
            Self::Change(_) => None,
        }
    }
}

/// A task's [`WITHDRAWAL_KEY`](crate::taskgraph::WITHDRAWAL_KEY), read at the store boundary:
/// the record a launch wrote of the close it made.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredWithdrawal {
    // llmlint: ignore-block[invalid_states_unrepresentable] the run id and the change request are the wire strings the record carries, held by `withdrawal_of` to `ledger::is_valid_run_id` and to a parseable URL before anything reads them.
    /// The run that closed it.
    pub(crate) run: String,
    /// The change request it closed.
    pub(crate) change_url: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// What the close found to do.
    pub(crate) closed: StoredClose,
    /// What deleting the branch found to do.
    pub(crate) branch: crate::ledger::BranchRemoved,
}

/// What a recorded close found to do: a landed change is never closed, so never recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StoredClose {
    /// It was open, and the launch closed it.
    Closed,
    /// It was closed already.
    AlreadyClosed,
}

/// Task `task`'s withdrawal record: `None` where it carries none, and a refusal naming the task
/// where it carries anything that is not one this build writes — so a stray value neither stops
/// a close nor makes a task restored work.
fn withdrawal_of(task: &str, metadata: &Map<String, Value>) -> Result<Option<StoredWithdrawal>> {
    let key = crate::taskgraph::WITHDRAWAL_KEY;
    let Some(recorded) = metadata.get(key).filter(|recorded| !recorded.is_null()) else {
        return Ok(None);
    };
    let refused =
        |why: String| Error::Invalid(format!("{task}: `{key}` is not a withdrawal: {why}"));
    let read: StoredWithdrawal =
        serde_json::from_value(recorded.clone()).map_err(|why| refused(why.to_string()))?;
    if !crate::ledger::is_valid_run_id(&read.run) {
        return Err(refused(format!(
            "its `run` is {:?}, not a run id",
            read.run
        )));
    }
    if crate::vcs::usable(&read.change_url).is_none()
        || onevcs::Url::parse(&read.change_url).is_err()
    {
        return Err(refused(format!(
            "its `change_url` is {:?}, not a change request",
            read.change_url
        )));
    }
    Ok(Some(read))
}

/// Validate the stored records before an edit augments them with newer journal facts.
pub(crate) fn validate_withdrawal_metadata(
    node: &str,
    metadata: &Map<String, Value>,
) -> Result<()> {
    withdrawal_of(node, metadata)?;
    settlement_of(node, Some(metadata))?;
    Ok(())
}

/// Each withdrawn task of `read` a continuing launch closes the change request of, in store
/// order: one whose stored settlement records a change request, and that carries no
/// [`WITHDRAWAL_KEY`](crate::taskgraph::WITHDRAWAL_KEY) — a close already recorded is never
/// made again, and a record that is not one refuses the launch. A task carrying no node id never
/// ran, and has nothing to close.
pub(crate) fn withdrawing_of(read: &Read) -> Result<Vec<Withdrawing>> {
    withdrawing_tasks(&read.withdrawn)
}

/// Validate the same stored withdrawal records for a launch or an explicit drop.
pub(crate) fn withdrawing_tasks(
    tasks: &[crate::taskgraph::WithdrawnTask],
) -> Result<Vec<Withdrawing>> {
    let mut withdrawing = Vec::new();
    for task in tasks {
        let Some(node) = &task.node else {
            continue;
        };
        if withdrawal_of(task.id.as_str(), &task.metadata)?.is_some() {
            continue;
        }
        let Some(settlement) = settlement_of(node, Some(&task.metadata))? else {
            continue;
        };
        // The settlement's own, else the one the write-back keeps beside it.
        let change_url = settlement
            .fields
            .get("change_url")
            .or_else(|| task.metadata.get(crate::taskgraph::CHANGE_URL_KEY))
            .and_then(Value::as_str)
            .and_then(crate::vcs::usable)
            .map(|change_url| {
                onevcs::Url::parse(&change_url).map_err(|why| {
                    Error::Invalid(format!(
                        "{}: its change request {change_url:?} is not a URL: {why}",
                        task.id.as_str()
                    ))
                })
            })
            .transpose()?;
        let state = if settlement.landed() {
            // A landed change is said by every landing reference its record holds — the change
            // request and the commit it landed at — and one landed through its change request
            // settles naming no URL; one with neither recorded has nothing to say (ruling a13).
            let commit = task
                .metadata
                .get(crate::taskgraph::LANDING_COMMIT_KEY)
                .and_then(Value::as_str)
                .and_then(crate::vcs::usable)
                .map(onevcs::Sha);
            match LandingReferences::of(change_url, commit) {
                Some(references) => WithdrawnState::Landed(references),
                None => continue,
            }
        } else {
            match change_url {
                Some(change_url) => WithdrawnState::Open { change_url },
                None => continue,
            }
        };
        withdrawing.push(Withdrawing {
            node: node.clone(),
            repo: task.repo.clone(),
            task: task.id.clone(),
            branch: settlement.branch(),
            state,
        });
    }
    Ok(withdrawing)
}

/// A `node-settled` a launch journals for a node its store held `done`: the stored settlement
/// whole — every field carried verbatim, which is what restores the node — marked `continued`.
///
/// Built only by [`continuation_of`], from a settlement [`settlement_of`] read through the
/// registered document and its own key set, so a payload of this type is always one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Continued(Map<String, Value>);

impl Continued {
    pub(crate) fn payload(&self) -> Map<String, Value> {
        self.0.clone()
    }
}

/// Read what a launch continues out of the project it read.
///
/// Keyed by the plan's own node ids — a lineage root's, carrying its head's definition and,
/// here, its head's settlement — because those are the nodes the launched plan holds.
/// `claim` is what the read found, named on each continued settlement as the run it is
/// continued from. Each node `redo` names is held by [`refuse_unredoable`] to a lineage
/// settled `done` on an unlanded branch — a launch of `project` naming any other is refused —
/// and is not continued: it is pinned to the branch that settlement records, as a node that
/// left one is, so it dispatches again continuing that branch.
pub(crate) fn continuation_of(
    project: &str,
    read: &Read,
    claim: Option<&DriverClaim>,
    redo: &std::collections::BTreeSet<String>,
    redoing: &Redoing<'_>,
) -> Result<Continuation> {
    refuse_unredoable(project, read, redo)?;
    let mut continued = Continuation {
        withdrawing: withdrawing_of(read)?,
        ..Continuation::default()
    };
    let Decided {
        redone,
        kept,
        restacked,
        carried,
    } = redone_of(read, redo, redoing)?;
    continued.kept = kept;
    continued.restacked = restacked;
    let restored = restored_nodes(read)?;
    let from = json!({"source": "store", "run": claim.map(|claim| claim.run.clone())});
    for node in &read.plan.tasks {
        // A task put back after its draft was closed is new work: its stale settlement is
        // neither continued nor redone, and it is pinned to no branch.
        if let Some(withdrawal) = restored.get(node.id.as_str()) {
            continued.restored.push(crate::ledger::Restored {
                node: node.id.clone(),
                withdrawn_change_url: withdrawal.change_url.clone(),
            });
            continue;
        }
        // Both are external input, read through the shape each is held to before anything
        // of either is journalled or pinned.
        let metadata = read.metadata.get(&node.id);
        let settlement = settlement_of(&node.id, metadata)?;
        let dispatch = match metadata {
            Some(metadata) => dispatch_of(&node.id, metadata)?,
            None => None,
        };
        let redone = redone.iter().any(|redone| redone.node == node.id);
        if let Some(inputs) = inputs_of(&node.id, metadata, settlement.as_ref())? {
            continued.inputs.insert(node.id.clone(), inputs);
        }
        if let Some(done) = settlement
            .as_ref()
            .filter(|settlement| {
                settlement.status == crate::payload::Status::Done
                    || (settlement.status == crate::payload::Status::Parked
                        && settlement.fields.get("outcome").and_then(Value::as_str)
                            == Some("origin-unanswered"))
            })
            .filter(|_| !redone)
        {
            let mut payload = done.fields.clone();
            let mut from = from.clone();
            if let Some(metadata) = metadata {
                if let Some(rework) = metadata.get(crate::taskgraph::REWORK_KEY) {
                    let stored = rework_provenance(rework)
                        .map_err(|error| Error::Invalid(format!("node '{}': {error}", node.id)))?;
                    let replacement = metadata
                        .get(crate::taskgraph::NODE_KEY)
                        .and_then(Value::as_str)
                        .filter(|replacement| !replacement.trim().is_empty())
                        .ok_or_else(|| {
                            Error::Invalid(format!(
                                "node '{}': rework provenance has no replacement",
                                node.id
                            ))
                        })?;
                    from["rework"] = json!(crate::payload::ContinuedRework {
                        replacement: replacement.to_owned(),
                        replaces: stored.replaces,
                        comments: stored.comments,
                        reason: stored.reason,
                        instruction: stored.instruction,
                        replaces_head: stored.replaces_head,
                    });
                }
            }
            payload.insert("continued".to_owned(), from);
            continued
                .settled
                .push((node.id.clone(), Continued(payload)));
            continue;
        }
        // A pin is a lifecycle node's alone — only a session cuts a branch — and one the
        // plan already states is the plan's. A follow-on change cuts a fresh branch.
        if node.repo.is_none()
            || node.branch.is_some()
            || carried.get(&node.id) == Some(&CarriedOn::FollowOn)
        {
            continue;
        }
        // A dispatch the store still holds opened after the settlement beside it, since a
        // settlement removes the key: its branch is the one the work was last on.
        let left = settlement.as_ref().and_then(|settlement| {
            if redone {
                settlement.branch()
            } else {
                settlement.left_on()
            }
        });
        let dispatched =
            dispatch.and_then(|dispatch| crate::vcs::BranchName::checked(&dispatch.branch));
        if let Some(branch) = dispatched.or(left) {
            continued.pinned.push((node.id.clone(), branch));
        }
    }
    for redone in &redone {
        let Some(kind) = carried.get(&redone.node) else {
            continue;
        };
        let (Some(node), Some(settlement)) = (
            read.plan
                .tasks
                .iter()
                .find(|planned| planned.id == redone.node),
            settlement_of(&redone.node, read.metadata.get(&redone.node))?,
        ) else {
            continue;
        };
        continued.carried.insert(
            redone.node.clone(),
            carried_of(
                *kind,
                node,
                &settlement,
                read.metadata.get(&redone.node),
                redoing,
            ),
        );
    }
    // A withdrawn change a remaining node still continues is kept rather than closed. Each
    // node's effective pin is the plan's, else the branch this launch pins it to, else the
    // branch its settlement records; a node redone or not settled `done` is unfinished.
    let continuers: Vec<crate::withdrawals::Continuer> = read
        .plan
        .tasks
        .iter()
        .filter(|node| !restored.contains_key(node.id.as_str()))
        .map(|node| -> Result<crate::withdrawals::Continuer> {
            let metadata = read.metadata.get(&node.id);
            let settlement = settlement_of(&node.id, metadata)?;
            // llmlint: ignore-block[changed_behavior_has_e2e] the fallbacks read the same pin and change request the launch already pins and continues by, for a continuer that is a retry of the withdrawn lineage, one redone, or one landed through its change request with no URL in its settlement; `tests/e2e/withdrawn.rs` drives the plan-pinned replacement through keep, handover and close, and a further two-launch lifecycle per fallback would reach the same `retention_of` decision the unit test drives arm by arm.
            let branch = node
                .branch
                .clone()
                .or_else(|| {
                    continued
                        .pinned
                        .iter()
                        .find(|(id, _)| id == &node.id)
                        .map(|(_, branch)| branch.as_str().to_owned())
                })
                .or_else(|| {
                    settlement
                        .as_ref()
                        .and_then(Stored::branch)
                        .map(|branch| branch.as_str().to_owned())
                });
            let done = settlement.as_ref().filter(|settlement| {
                settlement.status == crate::payload::Status::Done
                    && !redone.iter().any(|redone| redone.node == node.id)
            });
            let change_url = done.and_then(|settlement| {
                settlement
                    .fields
                    .get("change_url")
                    .or_else(|| metadata?.get(crate::taskgraph::CHANGE_URL_KEY))
                    .and_then(Value::as_str)
                    .and_then(crate::vcs::usable)
                    .and_then(|url| onevcs::Url::parse(&url).ok())
            });
            // llmlint: ignore-end[changed_behavior_has_e2e]
            Ok(crate::withdrawals::Continuer {
                node: node.id.clone(),
                repo: node.repo.clone(),
                branch,
                finished: match done {
                    Some(_) => crate::withdrawals::Finished::Done { change_url },
                    None => crate::withdrawals::Finished::Unfinished,
                },
            })
        })
        .collect::<Result<_>>()?;
    let (withdrawing, keeping) =
        crate::withdrawals::retention_of(std::mem::take(&mut continued.withdrawing), &continuers);
    continued.withdrawing = withdrawing;
    continued.keeping = keeping;
    continued.redone = redone;
    Ok(continued)
}

/// Reconcile only the takeover's recorded work, before any worker can be sent.
/// Repository fetches are shared by the whole launch, including failed reads.
pub(crate) fn reconcile_origin(
    continued: &mut Continuation,
    read: &Read,
    previous: Option<&DriverClaim>,
    take_over: bool,
) -> Result<()> {
    let fence = publishing_of(
        read.plan.name.as_deref().unwrap_or("plan"),
        &read.project_metadata,
    )?;
    let old_host = previous
        .map(|claim| claim.host.as_str())
        .or_else(|| fence.as_ref().map(|fence| fence.host.as_str()))
        .unwrap_or("unrecorded host");
    let old_run = previous
        .map(|claim| claim.run.as_str())
        .or_else(|| fence.as_ref().map(|fence| fence.run.as_str()));
    let mut repositories = BTreeMap::new();
    for node in &read.plan.tasks {
        if continued.settled.iter().any(|(id, settled)| {
            id == &node.id && settled.0.get("status").and_then(Value::as_str) == Some("done")
        }) {
            continue;
        }
        let fenced = fence
            .as_ref()
            .is_some_and(|fence| fence.nodes.contains(&node.id));
        if !take_over && !fenced {
            continue;
        }
        let Some(repo) = node.repo.as_deref() else {
            continue;
        };
        let metadata = read.metadata.get(&node.id);
        let settlement = settlement_of(&node.id, metadata)?;
        let dispatch = metadata
            .map(|metadata| dispatch_of(&node.id, metadata))
            .transpose()?
            .flatten();
        if !fenced
            && settlement.is_none()
            && dispatch.is_none()
            && metadata
                .and_then(|metadata| metadata.get(crate::taskgraph::CHANGE_URL_KEY))
                .is_none()
        {
            continue;
        }
        let branch = node
            .branch
            .clone()
            .or_else(|| dispatch.as_ref().map(|dispatch| dispatch.branch.clone()))
            .or_else(|| {
                settlement
                    .as_ref()
                    .and_then(Stored::branch)
                    .map(|branch| branch.as_str().to_owned())
            });
        let change = metadata
            .and_then(|metadata| metadata.get(crate::taskgraph::CHANGE_URL_KEY))
            .and_then(Value::as_str)
            .or_else(|| {
                settlement
                    .as_ref()
                    .and_then(|settled| settled.fields.get("change_url"))
                    .and_then(Value::as_str)
            });
        let base = dispatch
            .as_ref()
            .map(|dispatch| dispatch.base.as_str())
            .or(node.base_branch.as_deref());
        let publication_guidance = || {
            format!("publication of task '{}' was under way on host '{}'; check repository '{repo}', base '{}' and change title '{}' before another delivery", node.id, fence.as_ref().map_or(old_host, |fence| fence.host.as_str()), base.unwrap_or("the default base"), node.title.as_deref().unwrap_or(&node.id))
        };
        let answer = if !take_over {
            Err(format!(
                "{}; reconcile it with {}",
                publication_guidance(),
                take_over_command()
            ))
        } else if branch.is_none() && change.is_none() {
            Err(format!(
                "{}; its dispatch branch was not recorded",
                publication_guidance()
            ))
        } else {
            let resolved = repositories
                .entry(repo.to_owned())
                .or_insert_with(|| crate::vcs::continuation_repository(repo));
            match resolved {
                Ok(resolved) => {
                    let answer = crate::vcs::continue_from_origin(
                        resolved,
                        branch.as_deref().unwrap_or(""),
                        base,
                        change,
                        crate::vcs::OpenChange::of(node, &resolved.policy),
                    );
                    if fenced
                        && !resolved.policy.publication.opens_change_request()
                        && matches!(
                            answer,
                            Ok(crate::vcs::OriginContinuation::Restart
                                | crate::vcs::OriginContinuation::Continue
                                | crate::vcs::OriginContinuation::ContinueOpen { .. })
                        )
                    {
                        Err(publication_guidance())
                    } else {
                        answer
                    }
                }
                Err(why) => Err(why.clone()),
            }
        };
        continued.settled.retain(|(id, _)| id != &node.id);
        if node.branch.is_none() && !continued.pinned.iter().any(|(id, _)| id == &node.id) {
            if let Some(branch) = branch.as_deref().and_then(crate::vcs::BranchName::checked) {
                continued.pinned.push((node.id.clone(), branch));
            }
        }
        let (status, outcome, detail, delivered) = match answer {
            Ok(crate::vcs::OriginContinuation::Restart) => {
                eprintln!("onepipeline: {}", restart_guidance(&node.id, old_host));
                continued.restarting.push(node.id.clone());
                continue;
            }
            Ok(crate::vcs::OriginContinuation::Continue) => continue,
            Ok(crate::vcs::OriginContinuation::ContinueOpen { change }) => {
                eprintln!("onepipeline: continuing task '{}' from host '{old_host}' on its branch: its open change {change} waits on no person, so its next dispatch lands it", node.id);
                continue;
            }
            Ok(crate::vcs::OriginContinuation::Delivered { change, head, landing }) => (
                crate::payload::Status::Done, if landing == crate::graph::Landing::Landed { "merged" } else { "change-review-draft" },
                format!("origin delivery of node '{}' was adopted from host '{}'; no worker or second delivery was started", node.id, old_host),
                Some((change, head, landing)),
            ),
            Err(why) => (crate::payload::Status::Parked, "origin-unanswered", format!("node '{}' from host '{}' remains undecided: {why}; check origin '{repo}' branch '{}'{} before another delivery", node.id, old_host, branch.as_deref().unwrap_or("unrecorded"), change.map_or(String::new(), |url| format!(" and change {url}"))), None),
        };
        eprintln!("onepipeline: {detail}");
        let mut payload = settlement.map_or_else(Map::new, |stored| stored.fields);
        payload.insert("status".to_owned(), json!(status));
        payload.insert("outcome".to_owned(), json!(outcome));
        payload.insert("detail".to_owned(), json!(detail));
        if let Some(branch) = branch {
            payload.insert("branch".to_owned(), json!(branch));
        }
        if let Some(base) = base {
            payload.insert("base".to_owned(), json!(base));
        }
        payload.insert(
            "continued".to_owned(),
            json!({"source": "store", "run": old_run}),
        );
        if let Some((change, head, landing)) = delivered {
            payload.insert("landing".to_owned(), json!(landing.as_str()));
            if let Some(change) = change {
                payload.insert("change_url".to_owned(), json!(change));
            }
            if let Some(head) = head {
                payload.insert("head".to_owned(), json!(head.0));
            }
        }
        continued.pinned.retain(|(id, _)| id != &node.id);
        continued
            .settled
            .push((node.id.clone(), Continued(payload)));
    }
    Ok(())
}

pub(crate) fn inherited_publications(
    paths: &crate::ledger::RunPaths,
) -> Result<std::collections::BTreeSet<String>> {
    let metadata = match crate::writeback::landed_project_metadata(&paths.dir) {
        Ok(metadata) => metadata,
        Err(why) => {
            // A damaged local baseline is no ownership evidence. The writer reads the
            // store afresh and still refuses projections whose rework provenance is lost.
            eprintln!("onepipeline: cannot read inherited publication baseline: {why}; no local publication evidence is trusted");
            BTreeMap::new()
        }
    };
    Ok(publishing_of(&paths.run, &metadata)?
        .map_or_else(std::collections::BTreeSet::new, |fence| {
            fence.nodes.into_iter().collect()
        }))
}

pub(crate) fn restart_guidance(node: &str, old_host: &str) -> String {
    format!("restarting task '{node}' from its task base: its work was not on origin and can still be fetched from host '{old_host}' or its transcript if wanted")
}

/// What a node redone because its task changed carries on, read at the launch: the
/// `## Task change` section up to the net diff, and for a draft reworked in place its change
/// request and the earlier dispatch it continues — or why it continues none.
fn carried_of(
    kind: CarriedOn,
    node: &crate::plan::Node,
    settlement: &Stored,
    metadata: Option<&Map<String, Value>>,
    redoing: &Redoing<'_>,
) -> crate::ledger::Carried {
    let earlier = settlement
        .run
        .as_deref()
        .map(|run| (redoing.earlier)(run, &node.id))
        .unwrap_or_default();
    let now = node.rendered_task();
    match kind {
        CarriedOn::FollowOn => {
            let commit = metadata
                .and_then(|metadata| metadata.get(crate::taskgraph::LANDING_COMMIT_KEY))
                .and_then(Value::as_str)
                .and_then(crate::vcs::usable)
                .map(onevcs::Sha);
            crate::ledger::Carried {
                task_change: crate::edits::task_change_section(
                    crate::edits::TaskChangeOf::Landed {
                        commit: commit.as_ref(),
                    },
                    earlier.task(),
                    &now,
                ),
                on: crate::ledger::CarriedOn::FollowOn,
            }
        }
        CarriedOn::InPlace => {
            use crate::ledger::Conversation;
            let conversation = match (&settlement.run, &earlier) {
                (None, _) => Conversation::Fresh(
                    "the node's settlement names no run that settled it".to_owned(),
                ),
                (Some(run), Earlier::NotHere) => Conversation::Fresh(format!(
                    "the run that settled the node, '{run}', is not on this host"
                )),
                (
                    Some(_),
                    Earlier::Kept {
                        dispatch: Some(resumes),
                        ..
                    },
                ) => Conversation::Resumes(resumes.clone()),
                (Some(run), Earlier::Kept { dispatch: None, .. }) => Conversation::Fresh(format!(
                    "the journal of run '{run}' names no worker dispatch, session or graph \
                         run for the node"
                )),
            };
            crate::ledger::Carried {
                task_change: crate::edits::task_change_section(
                    crate::edits::TaskChangeOf::Draft,
                    earlier.task(),
                    &now,
                ),
                on: crate::ledger::CarriedOn::InPlace {
                    // `reworked_in_place` admitted the node on the change request it records.
                    change_url: settlement
                        .fields
                        .get("change_url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    conversation,
                },
            }
        }
    }
}

/// What a launch is told about redoing `done` nodes beyond the ones `--redo` names.
pub(crate) struct Redoing<'a> {
    /// `--keep-changed`: continue each `done` node whose task changed, as a launch did before
    /// task digests were recorded. A named node's dependents are redone either way.
    pub(crate) keep_changed: bool,
    /// Whether a repository still holds a branch: [`branch_held`] for a real launch.
    pub(crate) held: &'a dyn Fn(&str, &crate::vcs::BranchName) -> BranchHeld,
    /// What the run a stored settlement names keeps of a node on this host: [`earlier_of`] for
    /// a real launch.
    pub(crate) earlier: &'a dyn Fn(&str, &str) -> Earlier,
}

/// What the run that settled a node keeps of it on this host, read for a node redone because
/// its task changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Earlier {
    /// That run's record is not on this host.
    #[default]
    NotHere,
    /// That run's record, and what it keeps of the node.
    Kept {
        /// The node's task as that run launched it, rendered, where its plan holds the node.
        task: Option<String>,
        /// Its last worker dispatch, where its journal names both halves of one.
        dispatch: Option<crate::ledger::Resumes>,
    },
}

impl Earlier {
    /// The node's task as the settling run launched it, where this host keeps it.
    fn task(&self) -> Option<&str> {
        match self {
            Self::Kept { task, .. } => task.as_deref(),
            Self::NotHere => None,
        }
    }
}

/// What run `run` keeps of node `node` under this host's runs root: its launched plan's task for
/// the node, and — off its journal — the session and graph run of the node's last worker
/// dispatch. A run named by its public id is found by that id where no run directory carries
/// it. A record that cannot be read reads as nothing kept.
pub(crate) fn earlier_of(run: &str, node: &str) -> Earlier {
    earlier_under(&crate::ledger::runs_root(), run, node)
}

fn earlier_under(root: &std::path::Path, run: &str, node: &str) -> Earlier {
    if !crate::ledger::is_valid_run_id(run) {
        return Earlier::default();
    }
    let direct = root.join(run);
    let dir = if direct.join("plan.json").is_file() {
        Some(direct)
    } else {
        std::fs::read_dir(root).ok().and_then(|dirs| {
            dirs.flatten().map(|dir| dir.path()).find(|dir| {
                crate::ledger::read_json::<Value>(&dir.join("launch.json"))
                    .ok()
                    .is_some_and(|launch| launch["public_id"] == run)
            })
        })
    };
    let Some(dir) = dir else {
        return Earlier::default();
    };
    let task = crate::ledger::read_json::<crate::plan::Plan>(&dir.join("plan.json"))
        .ok()
        .and_then(|plan| plan.tasks.into_iter().find(|planned| planned.id == node))
        .map(|planned| planned.rendered_task());
    let dispatch = match last_worker_dispatch(&dir.join("events.jsonl"), node) {
        (Some(session), Some(graph_run)) => Some(crate::ledger::Resumes { session, graph_run }),
        _ => None,
    };
    Earlier::Kept { task, dispatch }
}

/// The session token and graph run of `node`'s last worker dispatch, off a run's journal: the
/// `session-opened` after its last `node-dispatched`, and the run id the agent graph's
/// envelopes for it carry — a drafting or reply graph's excluded.
fn last_worker_dispatch(journal: &std::path::Path, node: &str) -> (Option<String>, Option<String>) {
    let Ok(text) = std::fs::read_to_string(journal) else {
        return (None, None);
    };
    let (mut session, mut graph_run) = (None, None);
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let labels = &event["labels"];
        if labels["node"] != node {
            continue;
        }
        match (event["source"].as_str(), event["kind"].as_str()) {
            (Some("pipeline"), Some("node-dispatched")) => {
                (session, graph_run) = (None, None);
            }
            (Some("vcs"), Some("session-opened")) if session.is_none() => {
                session = event["payload"]["token"]
                    .as_str()
                    .and_then(crate::vcs::usable);
            }
            (Some("agentgraph"), _)
                if graph_run.is_none()
                    && !matches!(
                        labels["persona"].as_str(),
                        Some(crate::lifecycle::PR_AUTHOR_PERSONA | crate::reply::PERSONA)
                    ) =>
            {
                graph_run = labels["run_id"].as_str().and_then(crate::vcs::usable);
            }
            _ => {}
        }
    }
    (session, graph_run)
}

/// How a node redone because its task changed carries on the work it already published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CarriedOn {
    /// An unlanded review draft: reworked in place on its branch, onto its change request.
    InPlace,
    /// A change that landed: carried on as a follow-on change on a fresh branch.
    FollowOn,
}

/// Whether a changed node whose stored settlement is `settlement` is carried on as a
/// **follow-on change**: its settlement records its work landed, so redoing it on its branch
/// would repeat landed work and continuing it would leave the change unmade. Kept apart from
/// the eligibility every other redo is held to, because it is the one redo that is a new change
/// rather than a continuation: its own branch, its own change request, from a base that carries
/// what landed. `--redo` naming such a node keeps its refusal: an unchanged task redone would
/// repeat the landed work.
fn carried_on_as_a_follow_on(settlement: &Stored) -> bool {
    settlement.landed()
}

/// Whether a changed lifecycle node is a review draft reworked in place: its settlement is an
/// unlanded review draft (`change-draft` or `change-review-draft`, its checks' verdict read or
/// still deferred) on a branch it records, and
/// it keeps no `preserve` publication — a spike keeps the redo it always had.
fn reworked_in_place(node: &crate::plan::Node, settlement: &Stored) -> bool {
    node.repo.is_some()
        && node.publish != crate::plan::Publish::Preserve
        && !settlement.landed()
        && settlement.branch().is_some()
        && settlement.fields.get("change_url").is_some()
        && matches!(
            settlement.fields.get("outcome").and_then(Value::as_str),
            Some(
                crate::vcs::DRAFTED
                    | crate::vcs::REVIEW_DRAFTED
                    | crate::vcs::REVIEW_DRAFTED_UNCHECKED
            )
        )
}

/// The nodes each stored settlement names as its stack parents.
fn stack_parents(settlement: &Stored) -> Vec<&str> {
    settlement
        .fields
        .get("stack")
        .and_then(|stack| stack.get("parents"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|parent| parent.get("node").and_then(Value::as_str))
        .collect()
}

/// A retained unlanded draft cannot be moved off a parent an edit withdraws.
pub(crate) fn validate_withdrawn_stack(
    candidate: &crate::graph::Graph,
    settlements: &BTreeMap<String, Map<String, Value>>,
    removed: &std::collections::BTreeSet<&str>,
) -> Result<()> {
    for node in candidate.iter() {
        let metadata = settlements.get(&node.id).map(|settlement| {
            Map::from_iter([(SETTLEMENT_KEY.to_owned(), Value::Object(settlement.clone()))])
        });
        if let Some(settlement) = settlement_of(&node.id, metadata.as_ref())? {
            if !settlement.landed() {
                if let Some(parent) = stack_parents(&settlement)
                    .into_iter()
                    .find(|parent| removed.contains(parent))
                {
                    return Err(Error::Refused(format!(
                        "drop: retained draft '{}' is stacked on withdrawn parent '{parent}'; withdraw '{}' too, or keep '{parent}': moving a stacked draft off a removed parent is not supported", node.id, node.id
                    )));
                }
            }
        }
    }
    Ok(())
}

/// What [`redone_of`] decides.
#[derive(Debug, Default)]
struct Decided {
    redone: Vec<crate::ledger::Redone>,
    kept: Vec<Kept>,
    restacked: Vec<crate::ledger::Restacked>,
    /// How each node redone because its task changed carries on its published work.
    carried: BTreeMap<String, CarriedOn>,
}

/// Every node a launch redoes although its store held it `done`, in plan order, with why, and
/// every one it would have and keeps settled instead.
///
/// The redone are the nodes `redo` names — already held by [`refuse_unredoable`] — then, unless
/// changed nodes are kept, each `done` node whose stored `task_digest` is not its task's digest
/// now ([`crate::taskgraph::task_digests`]), and then every transitive dependent of a redone
/// node whose settlement is `done`, attributed to the first redone node it was reached from. A
/// settlement recording no `task_digest` was written before one was recorded and counts as
/// unchanged. A changed node whose work landed is carried on as a follow-on change
/// ([`carried_on_as_a_follow_on`]). A node that did not name itself is otherwise held to two
/// more rules: one whose work landed is kept, and one whose recorded branch is gone — or could
/// not be asked about — is kept; one recording no branch at all, a direct or command node's, is
/// redone afresh.
///
/// A dependent is **restacked** rather than redone where it is an unlanded review draft of the
/// same repository stacked on a draft this launch reworks in place — or on a draft restacked
/// onto one — and its own task did not change: it is continued `done`, and the engine restacks
/// it onto that draft's new head once the draft publishes, as a live `rework` restacks the
/// drafts above it.
fn redone_of(
    read: &Read,
    redo: &std::collections::BTreeSet<String>,
    redoing: &Redoing<'_>,
) -> Result<Decided> {
    use crate::ledger::{RedoReason, Redone, Restacked};
    let restored = restored_nodes(read)?;
    let mut done = BTreeMap::new();
    for node in &read.plan.tasks {
        if restored.contains_key(node.id.as_str()) {
            continue;
        }
        if let Some(settlement) = settlement_of(&node.id, read.metadata.get(&node.id))?
            .filter(|settlement| settlement.status == crate::payload::Status::Done)
        {
            done.insert(node.id.as_str(), settlement);
        }
    }
    let planned = |id: &str| read.plan.tasks.iter().find(|planned| planned.id == id);
    // Whether a node that did not name itself may be redone, by its stored settlement.
    let eligible = |node: &str, settlement: &Stored| -> Option<KeptBecause> {
        if settlement.landed() {
            return Some(KeptBecause::Landed);
        }
        let repo = planned(node).and_then(|planned| planned.repo.as_deref())?;
        let branch = settlement.branch()?;
        // The launch-time read of each settled branch is the node's.
        // llmlint: ignore[changed_behavior_has_e2e] the label is `crate::usage::for_node`'s, which
        // `usage_labels::a_run_in_a_flow_records_every_request_for_what_drove_it_under_its_manager_session`
        // proves on a publication's gh calls; `onevcs::classify_retirement` asks the host only
        // where this host's own records do not decide a branch's change request, which a relaunch
        // redoing a settled node of a hosted repository meets and no offline world stages.
        match crate::usage::for_node(node, || (redoing.held)(repo, &branch)) {
            BranchHeld::Held => None,
            BranchHeld::Gone => Some(KeptBecause::BranchGone(branch)),
            // llmlint: ignore[changed_behavior_has_e2e] onevcs answering a classification with anything but the branch missing needs its registry or a repository unreadable mid-launch — a host fault no journey arranges through either CLI; the line it prints is the kept line the gone-branch journey drives.
            BranchHeld::Unanswered(why) => Some(KeptBecause::BranchUnanswered(branch, why)),
        }
    };

    let mut decided: BTreeMap<String, RedoReason> = BTreeMap::new();
    let mut carried: BTreeMap<String, CarriedOn> = BTreeMap::new();
    let mut kept = Vec::new();
    let mut roots: Vec<String> = Vec::new();
    for node in &read.plan.tasks {
        if redo.contains(&node.id) {
            decided.insert(node.id.clone(), RedoReason::Named);
            roots.push(node.id.clone());
        }
    }
    // Each node's stored settlement, whatever it settled: the result a dependent's `inputs`
    // is compared against is the `run` its dependency's standing settlement names.
    let mut stored = BTreeMap::new();
    for node in &read.plan.tasks {
        if restored.contains_key(node.id.as_str()) {
            continue;
        }
        if let Some(settlement) = settlement_of(&node.id, read.metadata.get(&node.id))? {
            stored.insert(node.id.as_str(), settlement);
        }
    }
    let now = crate::taskgraph::task_digests(read);
    let changed = |node: &str, settlement: &Stored| {
        settlement
            .task_digest()
            .is_some_and(|stored| now.get(node) != Some(&stored))
    };
    if !redoing.keep_changed {
        for node in &read.plan.tasks {
            let Some(settlement) = done.get(node.id.as_str()) else {
                continue;
            };
            if decided.contains_key(&node.id) || !changed(&node.id, settlement) {
                continue;
            }
            if carried_on_as_a_follow_on(settlement) {
                decided.insert(node.id.clone(), RedoReason::Changed);
                carried.insert(node.id.clone(), CarriedOn::FollowOn);
                roots.push(node.id.clone());
                continue;
            }
            match eligible(&node.id, settlement) {
                None => {
                    decided.insert(node.id.clone(), RedoReason::Changed);
                    if reworked_in_place(node, settlement) {
                        carried.insert(node.id.clone(), CarriedOn::InPlace);
                    }
                    roots.push(node.id.clone());
                }
                Some(because) => kept.push(Kept {
                    node: node.id.clone(),
                    reason: RedoReason::Changed,
                    because,
                }),
            }
        }
    }
    // A `done` node whose dependency's result is not the one its settlement consumed: a
    // dependency settled again since — by an earlier launch whose run ended before this node
    // settled `done` over it — counts as changed, and one continued unchanged does not. The
    // node is redone as a dependent of the first such dependency, in the order the node names
    // them; a settlement recording no `inputs` was written before they were and counts as
    // unchanged, as a missing `task_digest` does.
    for node in &read.plan.tasks {
        if decided.contains_key(&node.id) || kept.iter().any(|kept| kept.node == node.id) {
            continue;
        }
        let Some(settlement) = done.get(node.id.as_str()) else {
            continue;
        };
        let Some(inputs) = inputs_of(&node.id, read.metadata.get(&node.id), Some(settlement))?
        else {
            continue;
        };
        // Only what the record names is compared: a dependency it does not name is an export
        // edge's private end, which a public task never names, or an edge added since the node
        // settled, which already changed its task's digest.
        let moved = node.deps.iter().find(|dep| {
            let now = stored
                .get(dep.as_str())
                .and_then(|stored| stored.run.as_ref());
            inputs
                .get(dep.as_str())
                .is_some_and(|consumed| consumed.as_ref() != now)
        });
        let Some(moved) = moved else {
            continue;
        };
        let reason = RedoReason::Dependent { of: moved.clone() };
        match eligible(&node.id, settlement) {
            None => {
                decided.insert(node.id.clone(), reason);
                roots.push(node.id.clone());
            }
            Some(because) => kept.push(Kept {
                node: node.id.clone(),
                reason,
                because,
            }),
        }
    }
    // Every transitive dependent of each redone root, the roots in plan order and each
    // dependent attributed to the first root it is reached from.
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for node in &read.plan.tasks {
        for dep in &node.deps {
            dependents
                .entry(dep.as_str())
                .or_default()
                .push(node.id.as_str());
        }
    }
    let mut reached: Vec<(&str, &str)> = Vec::new();
    let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for root in &roots {
        let mut frontier: Vec<&str> = vec![root.as_str()];
        while let Some(at) = frontier.pop() {
            for &dependent in dependents.get(at).into_iter().flatten() {
                if !seen.insert(dependent) {
                    continue;
                }
                frontier.push(dependent);
                if decided.contains_key(dependent) {
                    continue;
                }
                reached.push((dependent, root.as_str()));
            }
        }
    }
    // The restacked first, to a fixed point: a draft stacked on a draft reworked in place, or on
    // one restacked onto it, of the same repository, unlanded, and unchanged itself. Each is
    // attributed to the draft reworked in place its stack reaches.
    let mut restacked: BTreeMap<&str, String> = BTreeMap::new();
    loop {
        let mut moved = false;
        for &(dependent, _) in &reached {
            if restacked.contains_key(dependent) {
                continue;
            }
            let Some(settlement) = done.get(dependent) else {
                continue;
            };
            let Some(node) = planned(dependent) else {
                continue;
            };
            if !reworked_in_place(node, settlement)
                || changed(dependent, settlement)
                || eligible(dependent, settlement).is_some()
            {
                continue;
            }
            let onto = stack_parents(settlement).into_iter().find_map(|parent| {
                let same_repo = planned(parent).and_then(|parent| parent.repo.as_deref())
                    == node.repo.as_deref();
                if !same_repo {
                    return None;
                }
                if carried.get(parent) == Some(&CarriedOn::InPlace) {
                    Some(parent.to_owned())
                } else {
                    restacked.get(parent).cloned()
                }
            });
            if let Some(of) = onto {
                restacked.insert(dependent, of);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    for &(dependent, root) in &reached {
        if restacked.contains_key(dependent) {
            continue;
        }
        let Some(settlement) = done.get(dependent) else {
            continue;
        };
        let reason = RedoReason::Dependent {
            of: root.to_owned(),
        };
        match eligible(dependent, settlement) {
            None => {
                decided.insert(dependent.to_owned(), reason);
            }
            Some(because) => kept.push(Kept {
                node: dependent.to_owned(),
                reason,
                because,
            }),
        }
    }
    let order = |node: &str| {
        read.plan
            .tasks
            .iter()
            .position(|planned| planned.id == node)
            .unwrap_or(usize::MAX)
    };
    let mut redone: Vec<Redone> = decided
        .into_iter()
        .map(|(node, reason)| Redone {
            follow_on: carried.get(&node) == Some(&CarriedOn::FollowOn),
            node,
            reason,
        })
        .collect();
    redone.sort_by_key(|redone| order(&redone.node));
    kept.sort_by_key(|kept| order(&kept.node));
    let mut restacked: Vec<Restacked> = restacked
        .into_iter()
        .map(|(node, of)| Restacked {
            node: node.to_owned(),
            of,
        })
        .collect();
    restacked.sort_by_key(|restacked| order(&restacked.node));
    Ok(Decided {
        redone,
        kept,
        restacked,
        carried,
    })
}

/// The members of the plan a person put back after a launch closed their draft as withdrawn:
/// each task carrying a [`WITHDRAWAL_KEY`](crate::taskgraph::WITHDRAWAL_KEY), with that record.
/// Each is new work, and its stale settlement is read for nothing. A record that is not one
/// refuses the launch, naming the node.
fn restored_nodes(read: &Read) -> Result<BTreeMap<&str, StoredWithdrawal>> {
    let mut restored = BTreeMap::new();
    for node in &read.plan.tasks {
        let Some(metadata) = read.metadata.get(&node.id) else {
            continue;
        };
        if let Some(withdrawal) = withdrawal_of(&format!("node '{}'", node.id), metadata)? {
            restored.insert(node.id.as_str(), withdrawal);
        }
    }
    Ok(restored)
}

/// What a driver knows about its project's claim.
///
/// Read only where a driver must know: an adoption's first pass, and once immediately before
/// each publication starts, before writing its fence — never on a timer, and
/// never before a dispatch. A project changes driver only where somebody says so with
/// `--take-over`, so a driver reading its claim on a clock would spend the board's quota
/// confirming that nothing changed; and a read that cannot be answered ends nothing.
pub(crate) struct ClaimWatch {
    store: Store,
    project: QualifiedId,
    // llmlint: ignore-block[invalid_states_unrepresentable] a run id is `RunPaths::run`'s own
    // `String` and a host `sys::hostname`'s, each validated where it was minted or read, and
    // compared here only against a claim's — itself a wire document of strings; `src/error.rs`
    // records why this crate carries no `RunId` newtype the contract does not name.
    run: String,
    host: String,
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// The run's own directory, where the store's request to be left alone is kept.
    run_dir: std::path::PathBuf,
    /// The claim this run's launch knowingly took over: still on the store until this
    /// driver's first projection replaces it, and no sign that anybody else drives.
    displaced: Option<DriverClaim>,
    /// Where this driver stands with its claim.
    standing: Standing,
    /// The nodes the project's [`PUBLISHING_KEY`] names as this driver's publications under
    /// way, as far as this driver knows: `None` where it cannot say — an adoption before its
    /// first read, or after a write the store refused.
    fenced: Option<std::collections::BTreeSet<String>>,
    /// When the store last refused that write, so the loop wakes to write it again.
    fence_refused: Option<Instant>,
    /// When this driver's last publication under way settled, while the fence still names
    /// it: cleared once [`FENCE_LINGER`] has passed, unless a publication replaces it first.
    lingering: Option<Instant>,
    /// When the read before a publication last went unanswered, so the loop wakes to read
    /// again.
    read_unanswered: Option<Instant>,
    /// The run's term scope, which a public boundary checks this driver's writes over.
    // llmlint: ignore[invalid_states_unrepresentable] the shape the store takes a scope in, as `writeback::Snapshot::term_scope` says.
    term_scope: Vec<String>,
}

/// Where a driver stands with its project's claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// An adoption whose first read is still to be made: made on its first pass the store
    /// has not asked to be left alone over.
    AdoptionReadDue,
    /// Driving, on the read its launch made or on its adoption's.
    Driving,
    /// A read found another run's claim: the fence this driver clears may since be that
    /// run's, so it reads before it clears.
    Superseded,
}

/// What the read immediately before a publication lets the driver do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BeforePublishing {
    /// The read found the project this driver's — its own claim, the one it took over, or
    /// none: the publications go ahead.
    Publish,
    /// The read failed, outlasted its deadline, or was not made inside a wait the store asked
    /// for: the publications wait, and the read is made again once [`FENCE_RETRY`] has passed.
    Wait,
    /// The read found another run's claim, which supersedes this driver.
    Superseded(DriverClaim),
}

impl ClaimWatch {
    /// The watch over the project `launch` names, or `None` for a run naming none.
    ///
    /// A launch's driver starts on the read that let it launch — its own, or the one its
    /// takeover made once the driver it displaced had let go — and reads nothing more until
    /// a publication. An adoption's first pass reads.
    pub(crate) fn of_run(
        paths: &crate::ledger::RunPaths,
        launch: &crate::ledger::LaunchRecord,
        term_scope: Vec<String>,
    ) -> Option<Self> {
        let project = launch.project.parse().ok()?;
        let launched = launch.adoptions == 0;
        Some(Self {
            store: Store::at(&launch.dir),
            project,
            // As the store names this run: its public id, where the store does not declare
            // the project's source private.
            run: crate::publicid::on_store(launch),
            host: crate::sys::hostname(),
            run_dir: paths.dir.clone(),
            displaced: taken_over(paths),
            standing: if launched {
                Standing::Driving
            } else {
                Standing::AdoptionReadDue
            },
            // A launch minted its run, so nothing on the store names its publications yet.
            fenced: launched.then(std::collections::BTreeSet::new),
            fence_refused: None,
            lingering: None,
            read_unanswered: None,
            term_scope,
        })
    }

    /// The claim this driver writes: this run, this host, the session that launched it,
    /// this process, from `claimed_at`.
    pub(crate) fn claim(&self, session: &str, claimed_at: &str) -> DriverClaim {
        DriverClaim {
            run: self.run.clone(),
            host: self.host.clone(),
            // Only a session a line can carry, which is the only one `claim_of` reads back.
            session: crate::vcs::usable(session),
            pid: crate::sys::pid(),
            claimed_at: claimed_at.to_owned(),
            lease: Some(lease_terms()),
            record: None,
            acknowledged: None,
        }
        .held()
    }

    /// How long until the adoption's first read is due: now, where it is still to be made
    /// and the store has asked for no wait, and `Duration::MAX` once it has been made.
    pub(crate) fn until_adoption_read(&self) -> Duration {
        if self.standing != Standing::AdoptionReadDue {
            return Duration::MAX;
        }
        crate::writeback::store_wait_left(&self.run_dir).unwrap_or(Duration::ZERO)
    }

    /// Make an adoption's first read, once: the claim that supersedes this driver, if one
    /// does. `None` where this driver is no adoption or has read already, and — the read
    /// still due — inside a wait the store asked for.
    ///
    /// A read the store fails is said on standard error and answers nothing: a claim is best
    /// effort, and a store that cannot be read has not said anybody else drives.
    pub(crate) fn adoption_read(&mut self) -> Option<DriverClaim> {
        if self.standing != Standing::AdoptionReadDue {
            return None;
        }
        // A store that asked to be left alone is asked nothing inside the wait: every further
        // call extends a limiter nothing reports. The write-back is waiting it out too, and
        // the first pass after it has passed reads the claim.
        // llmlint: ignore-block[changed_behavior_has_e2e] driven end to end by `tests/e2e/store.rs`'s
        // `a_stop_inside_a_rate_limit_wait_releases_only_once_the_wait_has_passed` and
        // `a_closeout_inside_a_rate_limit_wait_asks_the_store_nothing`, which hold that an adopted
        // driver inside a wait the store asked for makes no store call at all, and that the driver
        // reaches the store again once the wait has passed.
        if crate::writeback::store_wait_left(&self.run_dir).is_some() {
            return None;
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
        self.standing = Standing::Driving;
        match self.read() {
            Ok(Some(claim)) if self.supersedes(&claim) => {
                self.standing = Standing::Superseded;
                Some(claim)
            }
            Ok(_) => None,
            Err(why) => {
                eprintln!(
                    "onepipeline: run '{}' could not read the claim on {}: {why}; it goes on \
                     driving, and reads it again before its next publication",
                    self.run,
                    self.project.as_str()
                );
                None
            }
        }
    }

    /// Read the claim before writing a publication fence: only a claim naming another run holds it back, for good, and a read that was
    /// not answered holds it until a later read is.
    ///
    /// An absent claim cannot prove supersession. A released claim keeps its identity
    /// and supersedes a different driver exactly as an active claim does.
    pub(crate) fn before_publishing(&mut self) -> BeforePublishing {
        if self.read_unanswered.is_none() {
            let _ = crate::ordering::meet(BEFORE_PUBLICATION_GATE_ENV);
        }
        if self
            .read_unanswered
            .is_some_and(|at| crate::timescale::since(at) < crate::timescale::scaled(FENCE_RETRY))
        {
            return BeforePublishing::Wait;
        }
        // Inside a wait the store asked for, as the fence's own write is not made in one.
        if let Some(left) = crate::writeback::store_wait_left(&self.run_dir) {
            eprintln!(
                "onepipeline: run '{}' waits {}s, as the store asked, to read the claim on {} \
                 before it publishes",
                self.run,
                left.as_secs(),
                self.project.as_str()
            );
            self.read_unanswered = Some(crate::timescale::now());
            return BeforePublishing::Wait;
        }
        let answer = if crate::sys::ownership_check_due() {
            crate::storeops::about(crate::storeops::Scope::OwnershipGuard, || self.read())
        } else {
            self.read()
        };
        match answer {
            Ok(Some(claim)) if self.supersedes(&claim) => {
                self.read_unanswered = None;
                self.standing = Standing::Superseded;
                BeforePublishing::Superseded(claim)
            }
            Ok(_) => {
                self.read_unanswered = None;
                BeforePublishing::Publish
            }
            Err(why) => {
                eprintln!(
                    "onepipeline: run '{}' could not read the claim on {} before it publishes: \
                     {why}; the publication waits, and it reads again in {}s",
                    self.run,
                    self.project.as_str(),
                    crate::timescale::scaled(FENCE_RETRY).as_secs()
                );
                self.read_unanswered = Some(crate::timescale::now());
                BeforePublishing::Wait
            }
        }
    }

    /// One read of the project's claim, bounded by [`CLAIM_READ_DEADLINE`], which also
    /// refreshes what this driver knows of its fence.
    ///
    /// A read the store refused naming a wait keeps that wait in the run's directory, so no
    /// read of this driver's, and nothing its write-back sends, asks the store again before it
    /// has passed.
    fn read(&mut self) -> Result<Option<DriverClaim>> {
        crate::loopstats::claim_read();
        let metadata = self
            .store
            .project_metadata_asking(&self.project, crate::timescale::scaled(CLAIM_READ_DEADLINE))
            .map_err(|refused| {
                if let Some(wait) = refused.wait {
                    crate::writeback::record_store_wait(&self.run_dir, wait);
                }
                refused.error
            })?;
        self.fenced = self.fence_on(&metadata);
        let claim = claim_of(self.project.as_str(), &metadata)?;
        if claim.as_ref().is_none_or(|claim| !self.supersedes(claim)) {
            crate::sys::ownership_checked();
        }
        Ok(claim)
    }

    /// Whether `claim` names a run other than this one and other than the one this launch
    /// took the project over from. Run and host are enough to tell a takeover from this
    /// driver's own claim because a launch taking over a driver of its host never mints the
    /// name that driver's claim holds (`driver::mint_over`).
    fn supersedes(&self, claim: &DriverClaim) -> bool {
        !claim.names(&self.run, &self.host) && self.displaced.as_ref() != Some(claim)
    }

    pub(crate) fn fence_retry_due(&self) -> bool {
        self.fence_refused
            .is_none_or(|at| crate::timescale::since(at) >= crate::timescale::scaled(FENCE_RETRY))
    }

    /// A refused fence write owes the event guard even when no publication is pending.
    pub(crate) fn fence_retry_needs_ownership(&self) -> bool {
        self.fence_refused.is_some() && crate::sys::ownership_check_due()
    }

    /// How long until a write of this driver's publications the store refused, a read
    /// before a publication it did not answer, or the clearing of a fence left naming a
    /// settled publication, is due again.
    pub(crate) fn until_fence_retry(&self) -> Duration {
        [
            // A write owing the ownership read cannot be made before that read is, so it is
            // not due before it either: naming the earlier of the two is a wait of nothing.
            self.fence_refused
                .map(|at| match self.read_unanswered {
                    Some(read) if crate::hostreads::on() && self.fence_retry_needs_ownership() => at.max(read),
                    _ => at,
                })
                .map(|at| at + crate::timescale::scaled(FENCE_RETRY)),
            self.read_unanswered
                .map(|at| at + crate::timescale::scaled(FENCE_RETRY)),
            self.lingering.map(|at| at + FENCE_LINGER),
        ]
        .into_iter()
        .flatten()
        .map(|due| due.saturating_duration_since(crate::timescale::now()))
        .min()
        .unwrap_or(Duration::MAX)
    }

    /// [`ClaimWatch::fence`], except that a driver still driving whose fence would go from
    /// naming publications to naming none leaves it standing for [`FENCE_LINGER`] first: a
    /// fence naming a publication that has settled only holds a takeover a little longer.
    pub(crate) fn fence_lingering(&mut self, nodes: &std::collections::BTreeSet<String>) -> bool {
        let standing = self
            .fenced
            .as_ref()
            .is_some_and(|fenced| !fenced.is_empty());
        if nodes.is_empty() && standing && self.standing == Standing::Driving {
            let since = *self.lingering.get_or_insert_with(crate::timescale::now);
            if crate::timescale::since(since) < FENCE_LINGER {
                return true;
            }
        }
        let landed = self.fence(nodes);
        if !landed && self.lingering.is_some() {
            // Not written inside a wait the store asked for: tried again a linger later.
            self.lingering = Some(crate::timescale::now());
        }
        landed
    }

    /// Clear a fence left naming a settled publication now, where one is: no pass follows.
    pub(crate) fn clear_lingering(&mut self) {
        if self.lingering.is_some() {
            self.fence(&std::collections::BTreeSet::new());
        }
    }

    /// The nodes `metadata`'s [`PUBLISHING_KEY`] names as this driver's: none where it is
    /// absent or another run's, and `None` where it is not a driver's publications at all.
    fn fence_on(
        &self,
        metadata: &BTreeMap<String, Value>,
    ) -> Option<std::collections::BTreeSet<String>> {
        match publishing_of(self.project.as_str(), metadata) {
            Ok(Some(publishing)) if publishing.run == self.run && publishing.host == self.host => {
                Some(publishing.nodes.into_iter().collect())
            }
            Ok(_) => Some(std::collections::BTreeSet::new()),
            Err(_) => None,
        }
    }

    /// Make the project's [`PUBLISHING_KEY`] name `nodes` as this driver's publications under
    /// way — `null` for none — and answer whether it does: a publication starts only once the
    /// fence naming it has landed, so a run taking the project over that finds no fence of
    /// this driver's knows none is under way.
    ///
    /// Written only where it differs from what the store is known to hold, bounded by
    /// [`CLAIM_READ_DEADLINE`], and not inside a wait the store asked for. A superseded
    /// driver writes no fence effects; the successor reconciles the inherited fence.
    ///
    /// A driver still driving lets a fence go on naming a publication that has settled
    /// until its next write names one more, or none: a fence standing over every
    /// publication under way and some that have settled holds a takeover exactly as long
    /// as the exact one would, since it is empty only when that is, and each settlement
    /// that is not a write is a write the driver's cost no longer pays per pass.
    pub(crate) fn fence(&mut self, nodes: &std::collections::BTreeSet<String>) -> bool {
        if self.standing == Standing::Superseded {
            self.lingering = None;
            self.fence_refused = None;
            return false;
        }

        let covered = self.fenced.as_ref() == Some(nodes)
            || (self.standing == Standing::Driving
                && !nodes.is_empty()
                && self
                    .fenced
                    .as_ref()
                    .is_some_and(|fenced| nodes.is_subset(fenced)));
        if covered {
            self.lingering = None;
            return true;
        }
        if crate::writeback::store_asked_to_wait(&self.run_dir) {
            return false;
        }
        // A write the store refused is made again when its retry is due, and not on whatever
        // pass something else woke first.
        if self.fence_refused.is_some() && !self.until_fence_retry().is_zero() {
            return false;
        }
        if crate::sys::ownership_check_due() {
            return false;
        }
        let written = if nodes.is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::to_value(Publishing {
                run: self.run.clone(),
                host: self.host.clone(),
                nodes: nodes.iter().cloned().collect(),
                at: crate::sys::now_rfc3339(),
            })
        };
        let landed = written.map_err(|why| why.to_string()).and_then(|value| {
            self.store
                .set_project_metadata_within(
                    &self.project,
                    PUBLISHING_KEY,
                    &value,
                    crate::timescale::scaled(CLAIM_READ_DEADLINE),
                    &self.term_scope,
                )
                .map_err(|why| why.to_string())
        });
        match landed {
            Ok(()) => {
                self.fenced = Some(nodes.clone());
                self.fence_refused = None;
                self.lingering = None;
                true
            }
            Err(why) => {
                crate::sys::require_ownership_check();
                eprintln!(
                    "onepipeline: run '{}' could not write its publications under way on {}: \
                     {why}; it starts no publication until a write lands",
                    self.run,
                    self.project.as_str()
                );
                // What the store holds now is not known: the write may yet land.
                self.fenced = None;
                self.fence_refused = Some(crate::timescale::now());
                self.lingering = None;
                false
            }
        }
    }

    /// Record on the claim that superseded this driver that it has stopped: written once,
    /// best effort, over the claim exactly as it was read, with the acknowledgement beside
    /// it. What could not be written is said on standard error, and the adopter then waits
    /// out [`takeover_wait`] instead.
    pub(crate) fn acknowledge(&self, by: &DriverClaim) {
        let written = serde_json::to_value(by).map(|mut claim| {
            claim[ACKNOWLEDGED_KEY] = json!(Acknowledgement {
                run: self.run.clone(),
                host: self.host.clone(),
                at: crate::sys::now_rfc3339(),
            });
            claim
        });
        let outcome = match written {
            // llmlint: ignore-block[changed_behavior_has_e2e] the store's own wait is the
            // write-back's to keep, as every read of the claim keeps it; the adopter's journeys
            // drive the wait it falls back to (`a_takeover_whose_displaced_driver_died_proceeds_once_its_wait_has_passed`).
            _ if crate::writeback::store_asked_to_wait(&self.run_dir) => {
                Err("the store asked to be left alone".to_owned())
            }
            // llmlint: ignore-end[changed_behavior_has_e2e]
            Ok(claim) => self
                .store
                .set_project_metadata_within(
                    &self.project,
                    DRIVER_KEY,
                    &claim,
                    crate::timescale::scaled(CLAIM_READ_DEADLINE),
                    &self.term_scope,
                )
                .map_err(|why| why.to_string()),
            Err(why) => Err(why.to_string()),
        };
        match outcome {
            Ok(()) => eprintln!(
                "onepipeline: run '{}' acknowledged run '{}' on host '{}' as the driver of {}",
                self.run,
                by.run,
                by.host,
                self.project.as_str()
            ),
            Err(why) => eprintln!(
                "onepipeline: run '{}' could not acknowledge run '{}' on host '{}': {why}; that \
                 run starts once its wait has passed with no publication of this one's under way",
                self.run, by.run, by.host
            ),
        }
    }
}

/// How a `--take-over` came to start: on the displaced driver's acknowledgement, or once
/// the wait for one had passed with none of its publications under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HandedOver {
    /// The displaced driver wrote that it had stopped.
    Acknowledged(Acknowledgement),
    /// Nothing answered within [`takeover_wait`], and the project named none of the
    /// displaced driver's publications under way.
    WaitedOut,
    /// Nothing answered, and the displaced driver's fence named the same publications for
    /// the whole of [`abandoned_fence_bound`] past the wait: retained for origin reconciliation.
    FenceAbandoned(Publishing),
}

/// How long past its [`takeover_wait`] a takeover lets an unchanged fence of the displaced
/// driver hold it, on this host's own clock from the read that first found that fence: the
/// interval plus the takeover wait stated by the displaced claim. Past it the unchanged
/// fence is judged abandoned,
/// since a live driver's publication writes its fence again with each one it starts.
pub(crate) fn abandoned_fence_bound(terms: ClaimLease) -> Duration {
    Duration::from_secs(terms.interval_seconds.get()).saturating_add(takeover_wait(terms))
}

/// Take the project over from the driver its claim named: write `mine`, then start nothing
/// until that driver has acknowledged it on the claim — which it does once it has read `mine`
/// before a publication, at its closeout or at its stop, with nothing of its own in progress —
/// or until [`takeover_wait`], sized by the cancel grace **its own claim** states, has passed
/// since the write landed and a read after that finds no publication of its under way on the
/// project's [`PUBLISHING_KEY`].
///
/// Ownership is read before writing a fence. The store has no atomic exclusion, so an
/// awake displaced driver may still act until its next authorized check. The successor
/// reconciles accepted origin effects before dispatching fenced tasks.
///
/// A claim stating no lease terms — one an older build wrote, or a value that is not a
/// claim — names a driver whose fence this build cannot vouch for: the takeover then starts
/// only on an acknowledgement, which a driver of this build writes once it reads `mine`.
///
/// The store is read every tenth of an interval while it waits, at least a second and at
/// most thirty apart: the adopter carries the cost of a takeover, not every running driver.
///
/// # Errors
///
/// [`Error::Refused`] where the claim cannot be written, and [`Error::ProjectDriven`] where
/// another launch's claim replaces this one while it waits.
pub(crate) fn hand_over(
    store: &Store,
    project: &QualifiedId,
    mine: &DriverClaim,
    displaced: Option<&DriverClaim>,
    term_scope: &[String],
) -> Result<HandedOver> {
    store
        .set_project_metadata_within(
            project,
            DRIVER_KEY,
            &serde_json::to_value(mine).map_err(|why| Error::Invalid(why.to_string()))?,
            crate::timescale::scaled(CLAIM_READ_DEADLINE),
            term_scope,
        )
        .map_err(|why| {
            Error::Refused(format!(
                "--take-over could not write its claim on {}: {why}",
                project.as_str()
            ))
        })?;
    // Measured on the journey's clock where a debug build is on one, as every pacing wait is.
    let written = crate::timescale::now();
    let wait = displaced.and_then(|claim| claim.lease).map(takeover_wait);
    if let Some(wait) = wait {
        crate::timescale::scheduled("takeover-wait", wait);
    }
    let every = takeover_poll(claim_interval());
    let whom = displaced.map_or_else(
        || "the driver its claim named".to_owned(),
        |claim| format!("run '{}' on host '{}'", claim.run, claim.host),
    );
    match (wait, displaced) {
        (Some(wait), _) => eprintln!(
            "onepipeline: --take-over claimed {} for run '{}'; it starts once {whom} has \
             acknowledged, or in {}s once none of its publications is under way",
            project.as_str(),
            mine.run,
            wait.as_secs()
        ),
        (None, displaced) => eprintln!(
            "onepipeline: --take-over claimed {} for run '{}'; {whom} states no lease, so no \
             wait outlasts it: its engine is older than takeover leases. It starts once that \
             driver acknowledges or its own host's records prove it gone{}. Once you know \
             that old host is not running, interrupt this waiting takeover and run {} again; \
             the replacement claim this attempt wrote states a bounded wait",
            project.as_str(),
            mine.run,
            displaced.map_or_else(String::new, |claim| format!(
                ", or — taken over on host '{}' — once that host's records prove its run gone",
                claim.host
            )),
            take_over_command()
        ),
    }
    // What has been said of the displaced driver's publications, so each is said once.
    let mut said: Option<std::result::Result<Publishing, String>> = None;
    // The fence this takeover is waiting out, and when — on this host's clock — it first read
    // it: a change to it is a driver still acting, and starts the bound again.
    let mut abandoning: Option<(Publishing, Instant)> = None;
    let bound = displaced
        .and_then(|claim| claim.lease)
        .map(abandoned_fence_bound);
    loop {
        let left = wait.map_or(every, |wait| {
            wait.saturating_sub(crate::timescale::since(written))
        });
        {
            // A takeover's wait for the displaced driver, recorded under its own span so a
            // profile says how much of a launch was spent waiting one out.
            let _waiting = crate::spans::span("wait:takeover");
            crate::timescale::sleep(
                "wait:takeover",
                if left.is_zero() {
                    every
                } else {
                    every.min(left)
                },
            );
        }
        if wait.is_some_and(|wait| crate::timescale::since(written) >= wait) {
            let _ = crate::ordering::meet(TAKEOVER_PAST_WAIT_GATE_ENV);
        }
        let _ = crate::ordering::meet(TAKEOVER_READ_GATE_ENV);
        let read = store
            .project_metadata_within(project, crate::timescale::scaled(CLAIM_READ_DEADLINE))
            .and_then(|metadata| {
                stored_claim_of(project.as_str(), &metadata)
                    .map(|claim| (claim, publishing_of(project.as_str(), &metadata)))
            });
        let publishing = match read {
            Ok((Some((claim, acknowledged)), publishing))
                if claim.names(&mine.run, &mine.host) && claim.claimed_at == mine.claimed_at =>
            {
                if let Some(acknowledged) = acknowledged {
                    eprintln!(
                        "onepipeline: run '{}' on host '{}' acknowledged the takeover of {}: run \
                         '{}' starts",
                        acknowledged.run,
                        acknowledged.host,
                        project.as_str(),
                        mine.run
                    );
                    return Ok(HandedOver::Acknowledged(acknowledged));
                }
                publishing
            }
            Ok((Some((other, _)), _)) => {
                return Err(Error::ProjectDriven {
                    run: other.run,
                    host: other.host,
                    claimed_at: other.claimed_at,
                    command: take_over_command(),
                })
            }
            // Cleared by somebody else: no answer, and the wait goes on to its end.
            Ok((None, publishing)) => publishing,
            Err(why) => {
                eprintln!(
                    "onepipeline: --take-over could not read the claim on {}: {why}; it goes on \
                     waiting",
                    project.as_str()
                );
                continue;
            }
        };
        let Some(wait) = wait.filter(|wait| crate::timescale::since(written) >= *wait) else {
            continue;
        };
        let Some(bound) = bound else {
            continue;
        };
        // Past the wait the displaced driver can start nothing, and every fence it wrote for
        // a publication it started has landed: one standing names a publication still under
        // way, and one this read cannot make out could be hiding one.
        let standing = match publishing {
            Ok(Some(publishing))
                if displaced
                    .is_some_and(|claim| claim.names(&publishing.run, &publishing.host)) =>
            {
                Some(Ok(publishing))
            }
            Ok(_) => None,
            Err(why) => Some(Err(why.to_string())),
        };
        match standing {
            None => {
                eprintln!(
                    "onepipeline: {whom} has not acknowledged in {}s, and none of its \
                     publications is under way on {}: run '{}' starts",
                    wait.as_secs(),
                    project.as_str(),
                    mine.run
                );
                return Ok(HandedOver::WaitedOut);
            }
            Some(Ok(fence))
                if abandoning.as_ref().is_some_and(|(seen, since)| {
                    *seen == fence && crate::timescale::since(*since) >= bound
                }) =>
            {
                eprintln!(
                    "onepipeline: {whom}'s publication fence on {} has named {} unchanged for \
                     {}s past the wait, so it is judged abandoned: run '{}' starts, and settles \
                     each fenced node from what its origin holds before dispatching it",
                    project.as_str(),
                    quoted_nodes(&fence.nodes),
                    bound.as_secs(),
                    mine.run
                );
                return Ok(HandedOver::FenceAbandoned(fence));
            }
            Some(standing) if said.as_ref() != Some(&standing) => {
                match &standing {
                    Ok(publishing) => {
                        abandoning = Some((publishing.clone(), crate::timescale::now()));
                        crate::timescale::scheduled("takeover-fence", bound);
                        eprintln!(
                            "onepipeline: {whom} has not acknowledged in {}s, and its \
                             publication fence still names {}, set at {}: run '{}' starts once \
                             that fence clears, or once {whom} acknowledges, or — the fence \
                             unchanged — in at most {}s, when it is judged abandoned",
                            wait.as_secs(),
                            quoted_nodes(&publishing.nodes),
                            publishing.at,
                            mine.run,
                            bound.as_secs()
                        );
                    }
                    Err(why) => eprintln!(
                        "onepipeline: {whom} has not acknowledged in {}s, and {why}, so a \
                         publication of its may be under way: run '{}' starts once {whom} \
                         acknowledges",
                        wait.as_secs(),
                        mine.run
                    ),
                }
                said = Some(standing);
            }
            Some(_) => {}
        }
    }
}

/// Node ids as a line names them: each quoted, comma-separated.
fn quoted_nodes(nodes: &[String]) -> String {
    nodes
        .iter()
        .map(|node| format!("'{node}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Release this run's claim on its project directly, where the closeout's own projection —
/// bounded by the closeout window — has not landed the release yet: a store slower than the
/// window would otherwise leave a run that has let go of the project claiming it, and refuse
/// the next host's launch over a run that is over.
///
/// Read first, as every release is, and released only where the stored claim still
/// names this run on this host. A replacement is returned to the closing driver so it
/// retires its writer and reports supersession even when its closeout window has ended.
pub(crate) fn release_left_standing(
    paths: &crate::ledger::RunPaths,
    launch: &crate::ledger::LaunchRecord,
    term_scope: &[String],
) -> Option<DriverClaim> {
    let landed: BTreeMap<String, Value> = crate::writeback::landed_claim(&paths.dir)
        .map(|claim| BTreeMap::from([(DRIVER_KEY.to_owned(), claim)]))
        .unwrap_or_default();
    release_stored(paths, launch, term_scope, Some(&landed))
}

/// Release this run's claim on its project where an edit applied with nothing driving the run
/// has ended it — its remaining work dropped — so no closeout will: a driver that ended while it
/// held the claim, as a crash or a host going down ends one, leaves it standing so that the run
/// stays the one to adopt, and once the run is over there is nothing left to adopt, so a claim
/// left standing would refuse every later launch of the project.
///
/// Called by the process applying the edit, which holds the run's ownership lock, so no driver
/// of this run can be acting: a stored claim naming this run on this host is this run's own,
/// whether or not the write-back's record of what landed got as far as naming it. Read first
/// and bounded as [`release_left_standing`] is, and best effort in the same way.
pub(crate) fn release_ended(
    paths: &crate::ledger::RunPaths,
    launch: &crate::ledger::LaunchRecord,
    term_scope: &[String],
) {
    let _ = release_stored(paths, launch, term_scope, None);
}

/// Mark the project's stored claim released where it is this run's on this host and still
/// held — and, given `landed`, only where the write-back's record of what landed names it too.
fn release_stored(
    paths: &crate::ledger::RunPaths,
    launch: &crate::ledger::LaunchRecord,
    term_scope: &[String],
    landed: Option<&BTreeMap<String, Value>>,
) -> Option<DriverClaim> {
    let Ok(project) = launch.project.parse::<QualifiedId>() else {
        return None;
    };
    let host = crate::sys::hostname();
    // llmlint: ignore[changed_behavior_has_e2e] the name every release uses, `publicid::on_store`; `public_id::a_claim_naming_the_public_id_is_read_back_taken_over_and_released` drives it through the closeout's and the stop's releases, and `continuation::a_reply_ending_a_run_nothing_drives_releases_its_claim_on_the_project` through a reply's.
    let run = crate::publicid::on_store(launch);
    // Both read as the launch reads a claim: one that is not one is nobody's to release.
    let ours = |metadata: &BTreeMap<String, Value>| match claim_of(project.as_str(), metadata) {
        Ok(Some(claim)) if claim.names(&run, &host) && !claim.is_released() => Some(claim),
        _ => None,
    };
    if landed.is_some_and(|landed| ours(landed).is_none())
        || crate::writeback::store_asked_to_wait(&paths.dir)
    {
        return None;
    }
    let store = Store::at(&launch.dir);
    let released = store
        .project_metadata_within(&project, crate::timescale::scaled(CLAIM_READ_DEADLINE))
        .and_then(|metadata| {
            if let Some(other) =
                claim_of(project.as_str(), &metadata)?.filter(|claim| !claim.names(&run, &host))
            {
                return Ok(Some(other));
            }
            let Some(claim) = ours(&metadata) else {
                return Ok(None);
            };
            // The whole identity stays, marked released: a driver this run replaced reads it
            // as the run that superseded it, where a cleared claim would say nobody had.
            let released = serde_json::to_value(claim.released())
                .map_err(|why| Error::Invalid(why.to_string()))?;
            store.set_project_metadata_within(
                &project,
                DRIVER_KEY,
                &released,
                crate::timescale::scaled(CLAIM_READ_DEADLINE),
                term_scope,
            )?;
            crate::sys::ownership_checked();
            Ok(None)
        });
    match released {
        Ok(replacement) => replacement,
        Err(why) => {
            eprintln!(
            "onepipeline: run '{}' could not release its claim on {}: {why}; a launch elsewhere \
             is refused over it until it is taken over",
            paths.run,
            project.as_str()
            );
            None
        }
    }
}

/// The claim this run's `start --take-over` passed, off its own `driver-taken-over` — among
/// the records the run's fold keeps whole, so an adoption reads none of its history for it.
fn taken_over(paths: &crate::ledger::RunPaths) -> Option<DriverClaim> {
    crate::checkpoint::current(paths)
        .recalled
        .into_iter()
        .filter(|event| {
            event.source == crate::event::Source::Pipeline
                && event.kind.0 == crate::journal::PipelineKind::DriverTakenOver.as_str()
        })
        .filter_map(|event| {
            serde_json::from_value::<crate::payload::DriverTakenOver>(Value::Object(event.payload))
                .ok()
        })
        .map(|taken| taken.previous)
        .next_back()
}

/// The claim interval: [`CLAIM_INTERVAL_ENV`]'s whole seconds, or [`CLAIM_INTERVAL`].
pub(crate) fn claim_interval() -> Duration {
    claim_interval_of(std::env::var(CLAIM_INTERVAL_ENV).ok().as_deref())
}

/// The interval the setting's value names: a positive whole number of seconds no longer than
/// [`MAX_CLAIM_INTERVAL`], and the default for anything else — unset, blank, zero, longer or
/// not a number — so a setting written wrong never stalls a takeover's reads or overflows a
/// wait.
// llmlint: ignore[changed_behavior_has_e2e] what a fallback produces is the five-minute default, which a journey could only observe by holding a takeover for minutes; every takeover journey drives a parsed value end to end (`tests/e2e/continuation.rs` sets the setting on each host), and `the_claim_interval_is_five_minutes_unless_set_to_a_positive_whole_number_up_to_a_day` holds every value that falls back.
fn claim_interval_of(setting: Option<&str>) -> Duration {
    setting
        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .filter(|interval| *interval <= MAX_CLAIM_INTERVAL)
        .unwrap_or_else(|| crate::timescale::scaled(CLAIM_INTERVAL))
}

/// How often a takeover reads the claim while it waits: a tenth of the interval, at least
/// a second and at most thirty apart.
// llmlint: ignore[changed_behavior_has_e2e] the thirty-second cap binds only on an interval over five minutes, which no journey waits a takeover through; every takeover journey polls at its short interval's floor end to end, and `a_takeover_polls_a_tenth_of_its_interval_at_least_a_second_and_at_most_thirty_apart` holds both ends of the clamp.
fn takeover_poll(interval: Duration) -> Duration {
    (interval / TAKEOVER_POLLS_PER_INTERVAL).clamp(TAKEOVER_POLL_MIN, TAKEOVER_POLL_MAX)
}

/// How long an adopter waits for a displaced driver that does not acknowledge it, from the
/// moment its own claim landed, before it starts on finding no publication of that driver's
/// under way: the cancel grace the displaced driver's **own** claim states — the time its
/// host gives a dispatch to wind down, since a host is given its grace by itself — and
/// [`TAKEOVER_SLACK`]. No wait proves a driver that reads nothing on a timer has stopped; it
/// gives a live one the moment to answer, and the fence is what keeps the two drivers'
/// publications apart. Saturating: the grace is an operator's setting no smaller bound
/// holds, and a wait that could not be represented is one no takeover outlives anyway.
pub(crate) fn takeover_wait(terms: ClaimLease) -> Duration {
    Duration::from_secs(terms.cancel_grace_seconds.get())
        .saturating_add(crate::timescale::scaled(TAKEOVER_SLACK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_superseded_head_is_read_only_as_a_full_commit_id() {
        let stored = |head: Value| {
            let mut record = json!({"replaces": "a", "reason": "the review asked",
                "instruction": "Rename it", "comments": []});
            if !head.is_null() {
                record["replaces_head"] = head;
            }
            rework_provenance(&record)
        };
        let sha1 = "1234567890abcdef1234567890abcdef12345678";
        let sha256 = "ab".repeat(32);
        assert_eq!(stored(Value::Null).unwrap().replaces_head, None);
        assert_eq!(
            stored(json!(sha1)).unwrap().replaces_head.as_deref(),
            Some(sha1)
        );
        assert_eq!(
            stored(json!(sha256)).unwrap().replaces_head,
            Some(sha256.clone())
        );
        for refused in [
            json!("main"),
            json!("1234567"),
            json!(format!("{sha1}0")),
            json!("g234567890abcdef1234567890abcdef12345678"),
            json!(format!("{sha1}\n")),
            json!(""),
        ] {
            let why = stored(refused.clone()).expect_err("refused");
            assert!(
                why.to_string().contains("no full commit id"),
                "{refused}: {why}"
            );
        }
    }

    /// Lease terms of `interval` and `grace` seconds, each positive.
    fn terms(interval: u64, grace: u64) -> ClaimLease {
        ClaimLease {
            interval_seconds: std::num::NonZeroU64::new(interval).expect("a positive interval"),
            cancel_grace_seconds: std::num::NonZeroU64::new(grace).expect("a positive grace"),
        }
    }

    fn claim(run: &str, host: &str) -> Value {
        json!({"run": run, "host": host, "session": null, "pid": 7,
               "claimed_at": "2026-10-11T00:00:00.000Z"})
    }

    #[test]
    fn the_claim_interval_is_five_minutes_unless_set_to_a_positive_whole_number_up_to_a_day() {
        assert_eq!(CLAIM_INTERVAL, Duration::from_secs(300));
        assert_eq!(claim_interval_of(Some(" 5 ")), Duration::from_secs(5));
        assert_eq!(claim_interval_of(Some("1200")), Duration::from_secs(1200));
        assert_eq!(claim_interval_of(Some("86400")), MAX_CLAIM_INTERVAL);
        for unusable in [
            None,
            Some(""),
            Some("0"),
            Some("-5"),
            Some("soon"),
            Some("86401"),
            Some("18446744073709551615"),
        ] {
            assert_eq!(claim_interval_of(unusable), CLAIM_INTERVAL, "{unusable:?}");
        }
    }

    /// A claim's lease reads only as this build writes one — a positive interval no longer
    /// than a day, a positive grace, and nothing else — and a driver's publications only as
    /// a run, a host, the nodes publishing and an instant.
    #[test]
    fn a_claims_lease_and_a_drivers_publications_read_only_as_this_build_writes_them() {
        let with = |lease: Value| {
            let mut written = claim("a", "h");
            written["lease"] = lease;
            BTreeMap::from([(DRIVER_KEY.to_owned(), written)])
        };
        let read = claim_of(
            "p",
            &with(json!({"interval_seconds": 5, "cancel_grace_seconds": 40})),
        )
        .expect("a lease reads")
        .expect("held");
        assert_eq!(read.lease, Some(terms(5, 40)));
        for (lease, says) in [
            (json!(5), "its `lease` is 5, not a mapping"),
            (
                json!({"interval_seconds": 5, "cancel_grace_seconds": 1, "slack": 3}),
                "its `lease` carries `slack`",
            ),
            (
                json!({"interval_seconds": 0, "cancel_grace_seconds": 1}),
                "expected a nonzero",
            ),
            (
                json!({"interval_seconds": 86_401, "cancel_grace_seconds": 1}),
                "a 86401s interval, not one of 1 to 86400 seconds",
            ),
            (
                json!({"interval_seconds": 5, "cancel_grace_seconds": 0}),
                "expected a nonzero",
            ),
            (json!({"interval_seconds": 5}), "missing field"),
        ] {
            let refused = claim_of("p", &with(lease.clone()))
                .expect_err(&format!("{lease} is not a lease"))
                .to_string();
            assert!(refused.contains(says), "{lease}: {refused}");
        }
        // A claim without one is a claim a build that kept no lease wrote.
        let bare = BTreeMap::from([(DRIVER_KEY.to_owned(), claim("a", "h"))]);
        assert_eq!(
            claim_of("p", &bare).expect("reads").expect("held").lease,
            None
        );

        let fence = |value: Value| BTreeMap::from([(PUBLISHING_KEY.to_owned(), value)]);
        assert_eq!(publishing_of("p", &BTreeMap::new()).expect("absent"), None);
        assert_eq!(publishing_of("p", &fence(Value::Null)).expect("null"), None);
        let at = "2026-10-16T09:40:58.551Z";
        assert_eq!(
            publishing_of(
                "p",
                &fence(json!({"run": "a", "host": "h", "nodes": ["x"], "at": at}))
            )
            .expect("reads"),
            Some(Publishing {
                run: "a".to_owned(),
                host: "h".to_owned(),
                nodes: vec!["x".to_owned()],
                at: at.to_owned()
            })
        );
        for value in [
            json!("x"),
            json!({"run": "a", "host": "h", "nodes": [], "at": at}),
            json!({"run": "a", "host": "", "nodes": ["x"], "at": at}),
            json!({"run": "a", "host": "h", "nodes": [""], "at": at}),
            json!({"run": "a", "host": "h", "nodes": ["x"], "at": "later"}),
            json!({"run": "a", "host": "h", "nodes": ["x"], "at": at, "pid": 3}),
        ] {
            let refused = publishing_of("p", &fence(value.clone()))
                .expect_err(&format!("{value} is not a driver's publications"))
                .to_string();
            assert!(
                refused.contains("`onepipeline.publishing` is not a driver's publications"),
                "{value}: {refused}"
            );
        }
    }

    /// A run letting go acknowledges another run's claim nothing has acknowledged — and no
    /// claim of its own, none acknowledged already, and nothing that is not a claim.
    #[test]
    fn a_run_letting_go_acknowledges_only_another_runs_unacknowledged_claim() {
        let on = |claim: Value| BTreeMap::from([(DRIVER_KEY.to_owned(), claim)]);
        let written = acknowledgement_over("p", &on(claim("b", "host-b")), "a", "host-a")
            .expect("another run's claim is acknowledged");
        let (read, acknowledged) = stored_claim_of("p", &on(written))
            .expect("it reads")
            .expect("held");
        assert!(read.names("b", "host-b"));
        assert!(acknowledged.is_some_and(|ack| ack.run == "a" && ack.host == "host-a"));

        let mut already = claim("b", "host-b");
        already[ACKNOWLEDGED_KEY] =
            json!({"run": "c", "host": "host-c", "at": "2026-10-11T00:00:01.000Z"});
        for left in [
            claim("a", "host-a"),
            already,
            json!("not a claim"),
            Value::Null,
        ] {
            assert_eq!(
                acknowledgement_over("p", &on(left.clone()), "a", "host-a"),
                None,
                "{left}"
            );
        }
    }

    #[test]
    fn a_takeover_polls_a_tenth_of_its_interval_at_least_a_second_and_at_most_thirty_apart() {
        assert_eq!(
            takeover_poll(Duration::from_secs(5)),
            Duration::from_secs(1)
        );
        assert_eq!(
            takeover_poll(Duration::from_secs(60)),
            Duration::from_secs(6)
        );
        assert_eq!(takeover_poll(CLAIM_INTERVAL), Duration::from_secs(30));
        assert_eq!(takeover_poll(MAX_CLAIM_INTERVAL), Duration::from_secs(30));
    }

    /// The adopter's wait is the displaced driver's own cancel grace and the slack, whatever
    /// interval either host reads on.
    #[test]
    fn the_takeover_wait_is_the_displaced_cancel_grace_and_the_slack() {
        assert_eq!(
            takeover_wait(terms(7, 45)),
            Duration::from_secs(45) + TAKEOVER_SLACK
        );
        assert_eq!(
            takeover_wait(terms(7, 45)),
            takeover_wait(terms(86_400, 45))
        );
        // A grace no duration can be added to saturates rather than overflowing.
        assert_eq!(takeover_wait(terms(1, u64::MAX)), Duration::MAX);
    }

    #[test]
    fn a_claim_absent_or_null_is_none_and_anything_else_not_a_claim_refuses() {
        assert_eq!(claim_of("p", &BTreeMap::new()).expect("absent"), None);
        assert_eq!(
            claim_of("p", &BTreeMap::from([(DRIVER_KEY.to_owned(), Value::Null)])).expect("null"),
            None
        );
        let held = claim_of(
            "p",
            &BTreeMap::from([(DRIVER_KEY.to_owned(), claim("ship", "builder"))]),
        )
        .expect("a claim")
        .expect("held");
        assert!(held.names("ship", "builder"));
        assert!(!held.names("ship", "elsewhere"));
        let mut extra = claim("ship", "builder");
        extra["lease"] = json!(30);
        let mut untimed = claim("ship", "builder");
        untimed["claimed_at"] = json!("yesterday");
        let unnamed = claim("ship", "");
        let broken = claim("ship\nrm -rf", "builder");
        for (bad, says) in [
            (extra, "`lease`"),
            (json!("ship"), "not a mapping"),
            (json!({"run": "ship"}), "missing field"),
            (untimed, "not an RFC 3339 instant"),
            (unnamed, "`host`"),
            (broken, "`run`"),
        ] {
            let refused = claim_of("p", &BTreeMap::from([(DRIVER_KEY.to_owned(), bad)]))
                .expect_err("refused")
                .to_string();
            assert!(refused.contains(says), "{refused}");
        }
    }

    /// A claim a displaced driver acknowledged reads as the claim it was, with the
    /// acknowledgement beside it; an acknowledgement that is not one refuses the claim.
    #[test]
    fn an_acknowledged_claim_reads_as_the_claim_with_its_acknowledgement() {
        let mut acknowledged = claim("ship", "builder");
        acknowledged[ACKNOWLEDGED_KEY] =
            json!({"run": "old", "host": "elsewhere", "at": "2026-10-11T00:01:00.000Z"});
        let metadata = BTreeMap::from([(DRIVER_KEY.to_owned(), acknowledged.clone())]);
        let (held, ack) = stored_claim_of("p", &metadata)
            .expect("an acknowledged claim")
            .expect("held");
        assert!(held.names("ship", "builder"));
        assert_eq!(
            ack,
            Some(Acknowledgement {
                run: "old".to_owned(),
                host: "elsewhere".to_owned(),
                at: "2026-10-11T00:01:00.000Z".to_owned()
            })
        );
        assert_eq!(claim_of("p", &metadata).expect("a claim"), Some(held));
        for (bad, says) in [
            (json!("yes"), "invalid type"),
            (json!({"run": "old", "host": "elsewhere"}), "missing field"),
            (
                json!({"run": "old", "host": "elsewhere", "at": "later"}),
                "not a run, a host and an instant",
            ),
            (
                json!({"run": "old", "host": "elsewhere", "at": "2026-10-11T00:01:00.000Z",
                       "pid": 9}),
                "unknown field",
            ),
        ] {
            let mut refused = claim("ship", "builder");
            refused[ACKNOWLEDGED_KEY] = bad;
            let why = claim_of("p", &BTreeMap::from([(DRIVER_KEY.to_owned(), refused)]))
                .expect_err("refused")
                .to_string();
            assert!(why.contains(says), "{why}");
        }
    }

    /// A claim of record version 1 carries `released` beside it; a legacy claim carries
    /// neither and reads as held. A version this build does not know refuses with update
    /// guidance, and half of the versioned shape refuses rather than reading as legacy.
    #[test]
    fn a_versioned_claim_reads_held_or_released_and_anything_else_refuses() {
        let read =
            |stored: Value| claim_of("p", &BTreeMap::from([(DRIVER_KEY.to_owned(), stored)]));
        let legacy = read(claim("ship", "builder"))
            .expect("legacy")
            .expect("a claim");
        assert!(!legacy.is_released());
        assert_eq!(legacy.record, None);
        let mut held = claim("ship", "builder");
        held["record_version"] = json!(1);
        held["released"] = json!(false);
        let held = read(held).expect("held").expect("a claim");
        assert!(!held.is_released());
        assert_eq!(
            serde_json::to_value(held.clone().released()).expect("a value")["released"],
            json!(true)
        );
        let mut released = claim("ship", "builder");
        released["record_version"] = json!(1);
        released["released"] = json!(true);
        let released = read(released).expect("released").expect("a claim");
        assert!(released.is_released());
        assert!(released.names("ship", "builder"));
        assert!(admit(Some(&released), false).is_ok());
        assert!(admit(Some(&held), false).is_err());
        let mut newer = claim("ship", "builder");
        newer["record_version"] = json!(2);
        newer["released"] = json!(false);
        newer["owner_epoch"] = json!(3);
        let refused = read(newer).expect_err("refused").to_string();
        assert!(
            refused.contains("record of version 2") && refused.contains("update onepipeline"),
            "{refused}"
        );
        for (fields, says) in [
            (json!({"record_version": 1}), "without `released`"),
            (json!({"released": true}), "without `record_version`"),
            (
                json!({"record_version": 1, "released": "yes"}),
                "not true or false",
            ),
            (
                json!({"record_version": "1", "released": true}),
                "not a whole number",
            ),
        ] {
            let mut partial = claim("ship", "builder");
            for (key, value) in fields.as_object().expect("fields") {
                partial[key] = value.clone();
            }
            let refused = read(partial).expect_err("refused").to_string();
            assert!(refused.contains(says), "{refused}");
        }
    }

    #[test]
    fn any_claim_refuses_a_launch_that_does_not_take_the_project_over() {
        let held: DriverClaim = serde_json::from_value(claim("ship", "builder")).expect("a claim");
        assert!(matches!(
            admit(Some(&held), false),
            Err(Error::ProjectDriven { run, host, .. }) if run == "ship" && host == "builder"
        ));
        assert!(admit(Some(&held), true).is_ok());
        assert!(admit(None, false).is_ok());
    }

    /// The properties a payload type's registered document names.
    fn properties<T: schemars::JsonSchema>() -> std::collections::BTreeSet<String> {
        let schema = serde_json::to_value(schemars::schema_for!(T)).expect("a schema renders");
        schema["properties"]
            .as_object()
            .expect("a document with properties")
            .keys()
            .cloned()
            .collect()
    }

    /// The keys the store boundary admits are the registered documents' own: a field a
    /// payload type gains is a field the boundary admits, rather than one it refuses.
    #[test]
    fn the_store_boundary_admits_exactly_the_keys_the_documents_name() {
        let claim: std::collections::BTreeSet<String> =
            CLAIM_KEYS.iter().map(|key| (*key).to_owned()).collect();
        let mut documented = properties::<DriverClaim>();
        // Flattened, so serde names them at the claim's top level and the document under it.
        documented.extend(properties::<crate::payload::ClaimRecord>());
        documented.remove(ACKNOWLEDGED_KEY);
        assert_eq!(claim, documented);
        let lease: std::collections::BTreeSet<String> =
            LEASE_KEYS.iter().map(|key| (*key).to_owned()).collect();
        assert_eq!(lease, properties::<ClaimLease>());
        let mut settled = properties::<crate::payload::NodeSettled>();
        settled.remove("continued");
        settled.insert("remote".to_owned());
        let stored: std::collections::BTreeSet<String> = SETTLEMENT_KEYS
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        assert_eq!(stored, settled);
        let set = |keys: &[&str]| -> std::collections::BTreeSet<String> {
            keys.iter().map(|key| (*key).to_owned()).collect()
        };
        assert_eq!(
            set(&STACK_KEYS),
            properties::<crate::payload::SettledStack>()
        );
        assert_eq!(
            set(&STACK_PARENT_KEYS),
            properties::<crate::payload::StackParent>()
        );
    }

    /// Entry 119's block is what this build does: its keys are the ones this build reads and
    /// writes, its dispatch and claim read as the boundary reads them, and its surface is the
    /// one the engine raises. Its idle interval and seam are entry 128's to replace.
    #[test]
    fn entry_119s_block_is_this_builds_continuation() {
        let record = include_str!("../docs/contract-divergences.md");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("119."))
            .expect("the divergence record carries entry 119");
        let block: Value = serde_json::from_str(
            entry
                .split("```json")
                .nth(1)
                .and_then(|rest| rest.split("```").next())
                .expect("entry 119 carries a json block"),
        )
        .expect("the block is JSON");
        assert_eq!(
            block["store_keys"],
            json!({"task": [SETTLEMENT_KEY, DISPATCH_KEY], "project": [DRIVER_KEY]})
        );
        assert_eq!(
            block["surface_kind"],
            json!(crate::engine::DRIVER_SUPERSEDED)
        );
        let metadata: Map<String, Value> = [(DISPATCH_KEY.to_owned(), block["dispatch"].clone())]
            .into_iter()
            .collect();
        assert!(dispatch_of("c", &metadata)
            .expect("the dispatch reads")
            .is_some());
        let project = BTreeMap::from([(DRIVER_KEY.to_owned(), block["driver"].clone())]);
        assert!(claim_of("p", &project).expect("the claim reads").is_some());
        let mut settlement = block["settlement"].clone();
        settlement
            .as_object_mut()
            .expect("a settlement")
            .remove("continued");
        let task: Map<String, Value> = [(SETTLEMENT_KEY.to_owned(), settlement)]
            .into_iter()
            .collect();
        assert!(settlement_of("c", Some(&task))
            .expect("the settlement reads")
            .is_some());
    }

    /// Entry 128's block is what this build does: its setting, interval, deadline, wait and
    /// poll are the constants, its acknowledged claim reads at the boundary, and the README
    /// states the setting and its default.
    #[test]
    fn entry_128s_block_is_what_this_build_does() {
        let record = include_str!("../docs/contract-divergences.md");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("128."))
            .expect("the divergence record carries entry 128");
        let block: Value = serde_json::from_str(
            entry
                .split("```json")
                .nth(1)
                .and_then(|rest| rest.split("```").next())
                .expect("entry 128 carries a json block"),
        )
        .expect("the block is JSON");
        assert_eq!(block["setting"], json!(CLAIM_INTERVAL_ENV));
        assert_eq!(
            block["claim_interval_seconds"],
            json!(CLAIM_INTERVAL.as_secs())
        );
        assert_eq!(
            block["claim_read_deadline_seconds"],
            json!(CLAIM_READ_DEADLINE.as_secs())
        );
        assert_eq!(
            block["max_claim_interval_seconds"],
            json!(MAX_CLAIM_INTERVAL.as_secs())
        );
        assert_eq!(
            block["claim_reads"],
            json!({"timed": false, "before_dispatch": false, "adoption": "its first pass",
                   "before_publication": "once, before writing its fence"})
        );
        assert_eq!(
            block["unanswered_read_before_publication"],
            json!({
                "holds": "that publication",
                "retry_seconds": FENCE_RETRY.as_secs(),
                "rate_limited": "waits out the wait the store named"
            })
        );
        assert_eq!(
            block["takeover_wait"],
            json!({"cancel_grace": crate::engine::CANCEL_GRACE_ENV,
                   "slack_seconds": TAKEOVER_SLACK.as_secs(),
                   "terms": "the displaced claim's lease",
                   "without_terms": "acknowledgement only"})
        );
        assert_eq!(block["publishing_key"], json!(PUBLISHING_KEY));
        assert_eq!(block["fence_retry_seconds"], json!(FENCE_RETRY.as_secs()));
        assert_eq!(block["fence_linger_seconds"], json!(FENCE_LINGER.as_secs()));
        let fenced = BTreeMap::from([(PUBLISHING_KEY.to_owned(), block["publishing"].clone())]);
        assert!(publishing_of("p", &fenced)
            .expect("the fence reads")
            .is_some_and(|fence| fence.run == "drafts" && fence.nodes == ["x"]));
        assert_eq!(
            block["takeover_poll"],
            json!({"per_interval": TAKEOVER_POLLS_PER_INTERVAL,
                   "min_seconds": TAKEOVER_POLL_MIN.as_secs(),
                   "max_seconds": TAKEOVER_POLL_MAX.as_secs()})
        );
        assert_eq!(
            block["loop_stats_count"],
            json!(crate::loopstats::CLAIM_READS_KEY)
        );
        // What it retires is read nowhere in this build.
        for retired in block["retired"]
            .as_array()
            .expect("entry 128 names what it retires")
        {
            let retired = retired.as_str().expect("a setting");
            for source in [
                include_str!("continuation.rs"),
                include_str!("engine.rs"),
                include_str!("driver.rs"),
                include_str!("writeback.rs"),
            ] {
                assert!(!source.contains(retired), "{retired} is still read");
            }
        }
        assert_eq!(block["acknowledged_key"], json!(ACKNOWLEDGED_KEY));
        let project = BTreeMap::from([(DRIVER_KEY.to_owned(), block["driver"].clone())]);
        let (held, acknowledged) = stored_claim_of("p", &project)
            .expect("the acknowledged claim reads")
            .expect("held");
        assert!(held.names("drafts-2", "host-b"));
        assert_eq!(
            held.lease,
            Some(terms(
                CLAIM_INTERVAL.as_secs(),
                crate::engine::DEFAULT_CANCEL_GRACE_SECONDS
            ))
        );
        assert!(acknowledged.is_some_and(|ack| ack.run == "drafts" && ack.host == "builder"));
        let readme = include_str!("../README.md")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            readme.contains(&format!(
                "`{CLAIM_INTERVAL_ENV}`, {} by default",
                CLAIM_INTERVAL.as_secs()
            )),
            "the README does not state the claim interval's setting and default"
        );
    }

    /// A dispatch or a settlement that is not one refuses, naming the node and what is wrong.
    #[test]
    fn a_stored_dispatch_or_settlement_that_is_not_one_is_refused_naming_the_node() {
        let dispatch = |value: Value| -> Map<String, Value> {
            [(DISPATCH_KEY.to_owned(), value)].into_iter().collect()
        };
        assert_eq!(dispatch_of("b", &Map::new()).expect("none"), None);
        for (bad, says) in [
            (json!({"branch": "me/b", "base": "main"}), "missing field"),
            (
                json!({"branch": "me/b", "base": "main", "opened_at": "now"}),
                "not an RFC 3339 instant",
            ),
            (
                json!({"branch": "", "base": "main", "opened_at": "2026-10-11T00:00:00.000Z"}),
                "not one a session can name",
            ),
            (
                json!({"branch": "me/b", "base": "main", "opened_at": "2026-10-11T00:00:00.000Z",
                       "host": "builder"}),
                "unknown field",
            ),
        ] {
            let refused = dispatch_of("b", &dispatch(bad))
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("node 'b'") && refused.contains(says),
                "{refused}"
            );
        }
        let settlement = |value: Value| -> Map<String, Value> {
            [(SETTLEMENT_KEY.to_owned(), value)].into_iter().collect()
        };
        for (bad, says) in [
            (json!("done"), "not a mapping"),
            (json!({"status": "done", "brnach": "me/b"}), "`brnach`"),
            (json!({"status": "finished"}), "unknown variant"),
            (
                json!({"status": "done", "base": "me/a", "stack": {"parents": [], "stack_base": null}}),
                "no usable parent",
            ),
            (
                json!({"status": "failed", "remote": "teleported"}),
                "`remote`",
            ),
            (
                json!({"status": "failed", "branch": "me/b\nme/c"}),
                "`branch`",
            ),
            (
                json!({"status": "done", "base": "me/a", "stack": {
                    "parents": [{"node": "a", "branch": "me/a", "head": "1f2e", "tip": "x"}],
                    "stack_base": null}}),
                "`tip`",
            ),
            (
                json!({"status": "done", "base": "me/a", "stack": {
                    "parents": [{"node": "a", "branch": "me/a", "head": "1f2e"}],
                    "stack_base": null, "root": "main"}}),
                "`root`",
            ),
        ] {
            let refused = settlement_of("b", Some(&settlement(bad)))
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("node 'b'") && refused.contains(says),
                "{refused}"
            );
        }
    }

    /// A plan of lifecycle nodes `a`, `b` and `c` and a direct node `d`, read with each
    /// settlement `settled` names on its node's task.
    fn read_of(settled: &[(&str, Value)]) -> Read {
        let lifecycle = |id: &str| json!({"id": id, "repo": "service", "task": "Ship it."});
        let plan = serde_json::from_value(json!({
            "schema_version": crate::plan::PLAN_SCHEMA_VERSION,
            "goal": {"text": "Deliver"},
            "tasks": [lifecycle("a"), lifecycle("b"), lifecycle("c"),
                      {"id": "d", "task": "Do it."}],
        }))
        .expect("a plan");
        Read {
            plan,
            metadata: settled
                .iter()
                .map(|(node, settlement)| {
                    let metadata = [(SETTLEMENT_KEY.to_owned(), settlement.clone())];
                    ((*node).to_owned(), metadata.into_iter().collect())
                })
                .collect(),
            tasks: BTreeMap::new(),
            project_metadata: BTreeMap::new(),
            project_title: String::new(),
            project_content: String::new(),
            project_repositories: Vec::new(),
            project_url: None,
            stored: BTreeMap::new(),
            unanswered: BTreeMap::new(),
            withdrawn: Vec::new(),
        }
    }

    /// A launch keeping changed nodes, on a host holding every branch: what `--redo` alone does.
    fn kept() -> Redoing<'static> {
        Redoing {
            keep_changed: true,
            held: &|_, _| BranchHeld::Held,
            earlier: &|_, _| Earlier::default(),
        }
    }

    fn named(nodes: &[&str]) -> std::collections::BTreeSet<String> {
        nodes.iter().map(|node| (*node).to_owned()).collect()
    }

    /// A node `--redo` names is pinned to the branch its `done` settlement records rather
    /// than continued, and every node it does not name is continued as without it.
    #[test]
    fn a_redone_node_is_pinned_to_its_settled_branch_and_the_rest_are_continued() {
        let read = read_of(&[
            (
                "a",
                json!({"status": "done", "branch": "me/a", "remote": "pushed"}),
            ),
            (
                "b",
                json!({"status": "done", "branch": "me/b", "remote": "pushed"}),
            ),
            (
                "c",
                json!({"status": "done", "branch": "me/c", "remote": "pushed"}),
            ),
        ]);
        let continued =
            continuation_of("p", &read, None, &named(&["a", "b"]), &kept()).expect("continued");
        assert_eq!(
            continued
                .settled
                .iter()
                .map(|(node, _)| node.as_str())
                .collect::<Vec<_>>(),
            vec!["c"]
        );
        assert_eq!(
            continued
                .pinned
                .iter()
                .map(|(node, branch)| (node.as_str(), branch.as_str()))
                .collect::<Vec<_>>(),
            vec![("a", "me/a"), ("b", "me/b")]
        );
        // Naming none is the continuation it always was.
        let unnamed = continuation_of("p", &read, None, &named(&[]), &kept()).expect("continued");
        assert_eq!(unnamed.settled.len(), 3);
        assert!(unnamed.pinned.is_empty());
    }

    /// A `done` node whose record of what its last `done` consumed names a result its
    /// dependency's stored settlement no longer is — a dependency an earlier run settled again —
    /// is redone as a dependent of that dependency, read off its task's `onepipeline.inputs`
    /// before its settlement's own. One whose record matches, or that records none, is
    /// continued; and a record naming anything but node ids and run ids is refused.
    #[test]
    fn a_done_node_whose_dependency_settled_again_since_is_redone_as_its_dependent() {
        let of = |inputs: Option<Value>, settled_inputs: Option<Value>| {
            let mut d = json!({"status": "done", "run": "r1"});
            if let Some(settled) = settled_inputs {
                d["inputs"] = settled;
            }
            let mut read = read_of(&[
                (
                    "a",
                    json!({"status": "done", "branch": "me/a", "remote": "pushed", "run": "r2"}),
                ),
                (
                    "b",
                    json!({"status": "done", "branch": "me/b", "remote": "pushed", "run": "r1"}),
                ),
                ("d", d),
            ]);
            read.plan
                .tasks
                .iter_mut()
                .find(|node| node.id == "d")
                .expect("d")
                .deps = vec!["a".into(), "b".into()];
            if let Some(inputs) = inputs {
                read.metadata
                    .get_mut("d")
                    .expect("d's task")
                    .insert(crate::taskgraph::INPUTS_KEY.to_owned(), inputs);
            }
            continuation_of("p", &read, None, &named(&[]), &kept())
        };
        let redone = |continued: &Continuation| {
            continued
                .redone
                .iter()
                .map(|redone| (redone.node.clone(), redone.reason.clone()))
                .collect::<Vec<_>>()
        };

        // `a` was settled again by run `r2` after `d` last settled `done` over `r1`'s.
        let moved = of(Some(json!({"a": "r1", "b": "r1"})), None).expect("continued");
        assert_eq!(
            redone(&moved),
            [(
                "d".to_owned(),
                crate::ledger::RedoReason::Dependent { of: "a".into() }
            )]
        );
        assert_eq!(moved.inputs["d"]["a"].as_deref(), Some("r1"));
        // The task's key answers before the settlement's own record.
        let keyed = of(
            Some(json!({"a": "r2", "b": "r1"})),
            Some(json!({"a": "r1", "b": "r1"})),
        )
        .expect("continued");
        assert!(redone(&keyed).is_empty(), "{:?}", redone(&keyed));
        // The settlement's own record, where the task carries no key.
        let settled = of(None, Some(json!({"a": "r1", "b": "r1"}))).expect("continued");
        assert_eq!(redone(&settled).len(), 1);
        // A dependency the record does not name — an export edge's private end, or an edge
        // added since, which changed the task's digest — is not compared.
        let unnamed = of(Some(json!({"a": "r2"})), None).expect("continued");
        assert!(redone(&unnamed).is_empty(), "{:?}", redone(&unnamed));
        // Recording nothing is a settlement written before records were: unchanged.
        let unrecorded = of(None, None).expect("continued");
        assert!(redone(&unrecorded).is_empty());
        assert!(!unrecorded.inputs.contains_key("d"));
        for bad in [
            json!({"a": "../elsewhere"}),
            json!({"": "r1"}),
            json!(["a"]),
        ] {
            let refused = of(Some(bad.clone()), None)
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("node 'd'") && refused.contains("onepipeline.inputs"),
                "{bad}: {refused}"
            );
        }
        let refused = of(None, Some(json!({"a": "../elsewhere"})))
            .expect_err("refused")
            .to_string();
        assert!(refused.contains("its `inputs`"), "{refused}");
        // A settlement naming a run that is no run id is refused by the field it names.
        let refused = settlement_of(
            "a",
            Some(
                &[(
                    SETTLEMENT_KEY.to_owned(),
                    json!({"status": "done", "run": "../elsewhere"}),
                )]
                .into_iter()
                .collect(),
            ),
        )
        .expect_err("refused")
        .to_string();
        assert!(
            refused.contains("node 'a'") && refused.contains("its `run`"),
            "{refused}"
        );
    }

    /// Each redo this launch cannot honour is refused naming the node, or the flag it
    /// conflicts with, and the reason.
    #[test]
    fn a_redo_that_cannot_be_honoured_is_refused_naming_the_node_and_why() {
        let read = read_of(&[
            ("a", json!({"status": "failed", "branch": "me/a"})),
            ("b", json!({"status": "done"})),
            (
                "c",
                json!({"status": "done", "branch": "me/c", "landing": "landed"}),
            ),
        ]);
        for (node, says) in [
            ("nowhere", "is not a node of the plan"),
            ("d", "holds no settlement"),
            ("a", "settled `failed`, not `done`"),
            ("b", "settled `done` on no branch"),
            ("c", "settled `done` and landed"),
        ] {
            let refused = continuation_of("p", &read, None, &named(&[node]), &kept())
                .expect_err("refused")
                .to_string();
            assert!(
                refused.contains("--redo refused: node '")
                    && refused.contains(&format!("'{node}' of p"))
                    && refused.contains(says),
                "{node}: {refused}"
            );
        }
        let fresh = refuse_redo_beside_fresh(&named(&["c"]), true)
            .expect_err("refused")
            .to_string();
        assert!(fresh.contains("--redo refused: --fresh"), "{fresh}");
        // A `done`, unlanded draft redoes: its publication adopts the change request open
        // from its branch.
        let drafted = read_of(&[(
            "a",
            json!({"status": "done", "branch": "me/a", "landing": "unlanded"}),
        )]);
        continuation_of("p", &drafted, None, &named(&["a"]), &kept()).expect("redoable");
        refuse_redo_beside_fresh(&named(&[]), true).expect("no redo, nothing refused");
        refuse_redo_beside_fresh(&named(&["c"]), false).expect("continuing, nothing refused");
    }

    /// A draft settlement of node `id` on branch `me/<id>`, stacked on `parents`, recording the
    /// task digest `digest` — one no task of these fixtures has, so a changed task — or none,
    /// which reads as unchanged.
    fn draft(id: &str, parents: &[&str], digest: Option<&str>, run: &str) -> Value {
        let mut settled = json!({
            "status": "done", "outcome": "change-review-draft", "landing": "unlanded",
            "branch": format!("me/{id}"), "change_url": format!("https://host/pull/{id}"),
            "base": "main", "head": "1111111", "run": run,
        });
        if let Some(digest) = digest {
            settled["task_digest"] = json!(digest);
        }
        if !parents.is_empty() {
            settled["stack"] = json!({"parents": parents.iter().map(|parent| json!({
                "node": parent, "branch": format!("me/{parent}"), "head": "1111111",
            })).collect::<Vec<_>>()});
        }
        settled
    }

    /// A launch redoing changed work, on a host holding every branch, finding `earlier` for every
    /// settling run.
    fn changing(earlier: &'static dyn Fn(&str, &str) -> Earlier) -> Redoing<'static> {
        Redoing {
            keep_changed: false,
            held: &|_, _| BranchHeld::Held,
            earlier,
        }
    }

    /// `a` edited, `b` stacked on it and `c` on `b` unchanged, `d` a direct dependent: `a` is
    /// reworked in place carrying the task change and the earlier dispatch it continues, `b` and
    /// `c` are restacked — `c` through `b` — and continued, and `d` is redone as a dependent.
    #[test]
    fn an_edited_draft_is_reworked_in_place_and_the_unchanged_drafts_above_it_restacked() {
        let mut read = read_of(&[]);
        for (node, deps) in [("b", vec!["a"]), ("c", vec!["b"]), ("d", vec!["a"])] {
            read.plan
                .tasks
                .iter_mut()
                .find(|planned| planned.id == node)
                .expect("a node")
                .deps = deps.into_iter().map(str::to_owned).collect();
        }
        let stale = "sha256:".to_owned() + &"0".repeat(64);
        for (node, settled) in [
            ("a", draft("a", &[], Some(&stale), "r1")),
            ("b", draft("b", &["a"], None, "r1")),
            ("c", draft("c", &["b"], None, "r1")),
            ("d", json!({"status": "done", "run": "r1"})),
        ] {
            read.metadata.insert(
                node.to_owned(),
                [(SETTLEMENT_KEY.to_owned(), settled)].into_iter().collect(),
            );
        }
        let continued = continuation_of(
            "p",
            &read,
            None,
            &named(&[]),
            &changing(&|run, node| Earlier::Kept {
                task: Some(format!("the task {node} read in {run}")),
                dispatch: Some(crate::ledger::Resumes {
                    session: "s-earlier".to_owned(),
                    graph_run: "node-scope-1-2".to_owned(),
                }),
            }),
        )
        .expect("continued");
        assert_eq!(
            continued
                .redone
                .iter()
                .map(|redone| (redone.node.as_str(), redone.follow_on))
                .collect::<Vec<_>>(),
            [("a", false), ("d", false)]
        );
        assert_eq!(
            continued.restacked,
            [
                crate::ledger::Restacked {
                    node: "b".into(),
                    of: "a".into()
                },
                crate::ledger::Restacked {
                    node: "c".into(),
                    of: "a".into()
                },
            ]
        );
        let carried = &continued.carried["a"];
        assert!(carried.in_place());
        assert_eq!(carried.change_url(), Some("https://host/pull/a"));
        assert_eq!(
            carried.resumes(),
            Some(&crate::ledger::Resumes {
                session: "s-earlier".into(),
                graph_run: "node-scope-1-2".into()
            })
        );
        assert!(
            carried.task_change.contains("-the task a read in r1"),
            "{}",
            carried.task_change
        );
        assert!(!continued.carried.contains_key("d"));
        let settled: Vec<&str> = continued
            .settled
            .iter()
            .map(|(node, _)| node.as_str())
            .collect();
        assert_eq!(settled, ["b", "c"]);
        assert_eq!(continued.pinned[0].0, "a");
    }

    /// The reasons a draft reworked in place continues no conversation: no settling run named,
    /// that run not on this host, or its journal naming no dispatch to continue.
    #[test]
    fn a_draft_reworked_in_place_says_why_it_continues_no_conversation() {
        for (run, earlier, says) in [
            (None, Earlier::default(), "names no run that settled it"),
            (Some("r1"), Earlier::default(), "'r1', is not on this host"),
            (
                Some("r1"),
                Earlier::Kept {
                    task: None,
                    dispatch: None,
                },
                "names no worker dispatch, session or graph run",
            ),
        ] {
            let stale = "sha256:".to_owned() + &"0".repeat(64);
            let mut settled = draft("a", &[], Some(&stale), "r1");
            if run.is_none() {
                settled.as_object_mut().expect("a settlement").remove("run");
            }
            let read = read_of(&[("a", settled)]);
            let found = earlier.clone();
            let redoing = Redoing {
                keep_changed: false,
                held: &|_, _| BranchHeld::Held,
                earlier: &move |_, _| found.clone(),
            };
            let continued =
                continuation_of("p", &read, None, &named(&[]), &redoing).expect("continued");
            let carried = &continued.carried["a"];
            let crate::ledger::CarriedOn::InPlace {
                conversation: crate::ledger::Conversation::Fresh(fresh),
                ..
            } = &carried.on
            else {
                panic!("{says}: {carried:?}");
            };
            assert!(fresh.contains(says), "{says}: {carried:?}");
            assert!(
                carried
                    .task_change
                    .contains("The earlier task text is unavailable on this host"),
                "{carried:?}"
            );
        }
    }

    /// An edited node whose change landed is redone as a follow-on change: not pinned, carrying
    /// its landing commit; a task put back carrying a withdrawal record is new work — neither
    /// continued nor redone nor pinned, its inputs read for nothing.
    #[test]
    fn a_landed_edit_follows_on_and_a_restored_task_is_new_work() {
        let stale = "sha256:".to_owned() + &"0".repeat(64);
        let mut read = read_of(&[
            (
                "a",
                json!({"status": "done", "outcome": "merged", "landing": "landed",
                       "branch": "me/a", "task_digest": stale, "run": "r1"}),
            ),
            ("b", draft("b", &[], Some(&stale), "r1")),
        ]);
        let a = read.metadata.get_mut("a").expect("a's task");
        a.insert(
            crate::taskgraph::LANDING_COMMIT_KEY.to_owned(),
            json!("abcdef0"),
        );
        read.metadata.get_mut("b").expect("b's task").insert(
            crate::taskgraph::WITHDRAWAL_KEY.to_owned(),
            json!({"run": "r2", "change_url": "https://host/pull/b", "closed": "closed",
                   "branch": "deleted"}),
        );
        let continued = continuation_of(
            "p",
            &read,
            None,
            &named(&[]),
            &changing(&|_, _| Earlier::default()),
        )
        .expect("continued");
        assert_eq!(continued.redone.len(), 1, "{:?}", continued.redone);
        assert!(continued.redone[0].follow_on);
        assert!(continued.pinned.is_empty(), "{:?}", continued.pinned);
        let carried = &continued.carried["a"];
        assert!(!carried.in_place());
        assert!(
            carried.task_change.contains("at commit abcdef0"),
            "{carried:?}"
        );
        assert_eq!(
            continued.restored,
            [crate::ledger::Restored {
                node: "b".into(),
                withdrawn_change_url: "https://host/pull/b".into()
            }]
        );
        assert!(continued.settled.is_empty());
        assert!(!continued.inputs.contains_key("b"));
    }

    /// What a run directory keeps of a node: its launched plan's task, and the session and graph
    /// run of its last worker dispatch — a drafting graph's and an earlier dispatch's passed over
    /// — found by the run's own directory or by its public id; an unknown run keeps nothing.
    #[test]
    fn a_settling_runs_record_names_its_task_and_its_last_worker_dispatch() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-earlier-{}-{}",
            std::process::id(),
            crate::sys::now_millis()
        ));
        let dir = root.join("run-a");
        std::fs::create_dir_all(&dir).expect("a run directory");
        let plan = json!({"schema_version": crate::plan::PLAN_SCHEMA_VERSION,
                          "goal": {"text": "g"}, "tasks": [{"id": "a", "task": "Ship a."}]});
        std::fs::write(dir.join("plan.json"), plan.to_string()).expect("the plan");
        std::fs::write(
            dir.join("launch.json"),
            json!({"public_id": "pub-a"}).to_string(),
        )
        .expect("the record");
        let line = |source: &str, kind: &str, labels: Value, payload: Value| {
            json!({"source": source, "kind": kind, "labels": labels, "payload": payload})
                .to_string()
        };
        let journal = [
            line(
                "pipeline",
                "node-dispatched",
                json!({"node": "a"}),
                json!({}),
            ),
            line(
                "vcs",
                "session-opened",
                json!({"node": "a"}),
                json!({"token": "s-old"}),
            ),
            line(
                "agentgraph",
                "turn-started",
                json!({"node": "a", "run_id": "g-old"}),
                json!({}),
            ),
            line(
                "pipeline",
                "node-dispatched",
                json!({"node": "a"}),
                json!({}),
            ),
            line(
                "vcs",
                "session-opened",
                json!({"node": "a"}),
                json!({"token": "s-new"}),
            ),
            line(
                "vcs",
                "session-opened",
                json!({"node": "a"}),
                json!({"token": "s-later"}),
            ),
            line(
                "agentgraph",
                "turn-started",
                json!({"node": "a", "run_id": "g-drafter", "persona": "pr-author"}),
                json!({}),
            ),
            line(
                "agentgraph",
                "turn-started",
                json!({"node": "a", "run_id": "g-new"}),
                json!({}),
            ),
            line(
                "agentgraph",
                "turn-started",
                json!({"node": "b", "run_id": "g-b"}),
                json!({}),
            ),
            "not json".to_owned(),
        ]
        .join("\n");
        std::fs::write(dir.join("events.jsonl"), journal).expect("the journal");
        let direct = earlier_under(&root, "run-a", "a");
        assert_eq!(
            direct,
            Earlier::Kept {
                task: Some("Ship a.".into()),
                dispatch: Some(crate::ledger::Resumes {
                    session: "s-new".into(),
                    graph_run: "g-new".into(),
                }),
            }
        );
        assert_eq!(earlier_under(&root, "pub-a", "a"), direct);
        assert_eq!(earlier_under(&root, "run-a", "z").task(), None);
        assert_eq!(earlier_under(&root, "nowhere", "a"), Earlier::default());
        assert_eq!(earlier_under(&root, "../escape", "a"), Earlier::default());
        std::fs::remove_dir_all(&root).expect("the scratch root is removed");
    }
}
