//! Human items inside a run: the item every `kind: human` node gets when it
//! becomes eligible, the dispatch an open block holds, and what a resolution
//! does to the node it stands for.
//!
//! **Only open blocks hold dispatch, and only dispatch.** A work block holds the
//! node it names and everything downstream of it; a plan block every node of
//! that plan; a host block every node on the host. Work already running is never
//! stopped. Overlapping holds compose: a node is held while any one holds it.
//!
//! **A resolution acts on its node through the run's own commands**, exactly as
//! a person would: an answer or a completion is one `attest`, and a dismissal is
//! one `drop` whose dependents are detached, carrying the reason when one was
//! given — never a skip and never an attestation.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use super::live::{item_id_for, HumanItems};
use super::{
    derive_legacy, HumanItem, HumanItemBlock, HumanItemInput, HumanItemOwner, HumanItemState,
};
use crate::graph::NodeStatus;
use crate::ledger::{LaunchRecord, RunPaths};
use crate::plan::NodeKind;
use crate::projection::RunState;

/// The surface kind a human node's item that could not be raised is reported under.
pub(crate) const UNRAISED_KIND: &str = "human-item-unraised";

/// Why a human node's item was not raised.
enum Unraised {
    /// It quotes an output its step did not publish, or names an approval the host
    /// cannot run: the planner's to act on.
    Unpublished(String),
    /// The item store refused it: tried again on a later pass.
    Store(String),
}

/// `metadata` with every `${steps.<node>.<output>}` it quotes replaced by what that
/// step's latest `command-exited` published.
///
/// # Errors
///
/// The first placeholder quoting an output its step did not publish.
fn quote_published(
    paths: &RunPaths,
    metadata: &mut super::HumanItemMetadata,
) -> Result<(), String> {
    let quoted: BTreeSet<String> = metadata
        .quoting()
        .filter_map(|text| super::quote::quoted(text).ok())
        .flatten()
        .map(|quoted| quoted.step.to_owned())
        .collect();
    if quoted.is_empty() {
        return Ok(());
    }
    let mut published: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for event in crate::journal::read(&paths.journal()) {
        let Some(step) = event
            .labels
            .node
            .as_ref()
            .filter(|step| quoted.contains(*step))
        else {
            continue;
        };
        if event.kind.as_str() != "command-exited" {
            continue;
        }
        // The latest run of the step is what its dependents ran after. Only a step run
        // again under its own id has two records — one whose driver died after recording its
        // exit and before settling it, which `adopt` runs again — and staging a death
        // between those two writes takes a failpoint the engine does not carry, which costs
        // more than this one overwrite it would hold; the outputs journey proves the read of
        // the one record.
        let outputs = event
            .payload
            .get("outputs")
            .cloned()
            .and_then(|outputs| serde_json::from_value(outputs).ok())
            .unwrap_or_default();
        published.insert(step.clone(), outputs);
    }
    let substitute = |text: &str| super::quote::substitute(text, &published);
    metadata.title = substitute(&metadata.title)?;
    metadata.body = substitute(&metadata.body)?;
    for choice in &mut metadata.choices {
        choice.description = substitute(&choice.description)?;
    }
    if let Some(approval) = &mut metadata.approval {
        for (field, value) in [
            ("board_copy", &mut approval.board_copy),
            ("key", &mut approval.key),
        ] {
            let substituted = substitute(value)?;
            // An adapter handed a blank reference has nothing to revalidate, so the
            // output that left it blank is named rather than passed on.
            if substituted.trim().is_empty() {
                return Err(format!(
                    "its approval's `{field}` is blank once `{value}` is substituted"
                ));
            }
            *value = substituted;
        }
    }
    Ok(())
}

/// Raise the text-free item a sealed node's failed export waits on: `kind`, priority
/// `high`, the fixed title and `body`, blocking that node's work. Its key is the
/// node's `sealed:` key with `stamp`, so each failed export raises an item of its own.
///
/// # Errors
///
/// Why it could not be raised: the run's launch record or its human-item store.
pub(crate) fn raise_sealed(
    paths: &RunPaths,
    node: &str,
    kind: super::HumanItemKind,
    title: &str,
    body: String,
    stamp: u64,
) -> Result<String, String> {
    let launch =
        crate::ledger::read_json::<LaunchRecord>(&paths.launch()).map_err(|why| why.to_string())?;
    let store =
        store_for(paths, &launch).ok_or_else(|| "this run reads no human items".to_owned())?;
    store
        .raise_engine(HumanItemInput {
            schema_version: 1,
            dedup_key: format!("sealed:{}#{node}#{stamp}", paths.run),
            kind,
            title: title.to_owned(),
            body,
            choices: Vec::new(),
            priority: super::Priority::High,
            owner: HumanItemOwner {
                session: launch.session.clone(),
                run: Some(paths.run.clone()),
                plan: Some(launch.project.clone()),
            },
            block: HumanItemBlock::Work {
                run: paths.run.clone(),
                node: node.to_owned(),
            },
            approval: None,
            approval_action: None,
            expiry: Vec::new(),
        })
        .map(|receipt| receipt.item.item.id)
        .map_err(|why| why.to_string())
}

/// Whether the latest text-free item a sealed node `node` of `paths`' run raised
/// has been completed or answered.
pub(crate) fn sealed_item_resolved(paths: &RunPaths, node: &str) -> bool {
    let Ok(launch) = crate::ledger::read_json::<LaunchRecord>(&paths.launch()) else {
        return false;
    };
    let Some(store) = store_for(paths, &launch) else {
        return false;
    };
    let Ok(items) = store.items() else {
        return false;
    };
    let prefix = format!("sealed:{}#{node}#", paths.run);
    items
        .values()
        .filter_map(|item| {
            let stamp = item.dedup_key.strip_prefix(&prefix)?.parse::<u64>().ok()?;
            Some((stamp, item))
        })
        .max_by_key(|(stamp, _)| *stamp)
        .is_some_and(|(_, item)| {
            matches!(
                item.state,
                HumanItemState::Completed | HumanItemState::Answered
            )
        })
}

/// Wait for item `id` of `paths`' run to be answered or completed, and answer the
/// words its resolution carries: what a held sealed question delivers to its asker.
///
/// # Errors
///
/// The store that cannot be read, an item dismissed or expired, and no answer
/// within `patience`.
pub(crate) fn await_answer(
    paths: &RunPaths,
    id: &str,
    patience: Duration,
) -> crate::error::Result<String> {
    let launch = crate::ledger::read_json::<LaunchRecord>(&paths.launch())?;
    let store = store_for(paths, &launch)
        .ok_or_else(|| crate::error::Error::Refused("this run reads no human items".to_owned()))?;
    let started = Instant::now();
    loop {
        let items = store
            .items()
            .map_err(|why| crate::error::Error::Refused(why.to_string()))?;
        if let Some(item) = items.get(id) {
            match item.state {
                HumanItemState::Answered | HumanItemState::Completed => {
                    return Ok(item
                        .resolution
                        .as_ref()
                        .and_then(|resolution| resolution.text.clone())
                        .unwrap_or_default());
                }
                HumanItemState::Dismissed | HumanItemState::Expired => {
                    return Err(crate::error::Error::Refused(format!(
                        "human item {id} was closed without an answer"
                    )));
                }
                HumanItemState::Open => {}
            }
        }
        if started.elapsed() >= patience {
            return Err(crate::error::Error::Refused(format!(
                "human item {id} was not answered in time"
            )));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The dedup key of the item a run's human node gets: its run/node identity.
pub(crate) fn node_key(run: &str, node: &str) -> String {
    format!("run:{run}#{node}")
}

/// The run and node a human node's item stands for: an item under the engine's
/// `run:` key whose work block names that same run and node, the run a valid id.
/// An approval-bearing item's replacement stands for the step its obsolete one did,
/// under that key followed by `:` and the version it replaced it at. Anything else —
/// a key no engine minted — stands for no step.
pub(crate) fn node_of(item: &HumanItem) -> Option<(&str, &str)> {
    let HumanItemBlock::Work { run, node } = &item.block else {
        return None;
    };
    let rest = item
        .dedup_key
        .strip_prefix("run:")?
        .strip_prefix(run.as_str())?
        .strip_prefix('#')?
        .strip_prefix(node.as_str())?;
    let keyed = rest.is_empty() || (rest.starts_with(':') && item.approval_action.is_some());
    (keyed && crate::ledger::is_valid_run_id(run) && item.owner.run.as_deref() == Some(run))
        .then_some((run.as_str(), node.as_str()))
}

/// The item standing for a run's `node` now: its one item, or — once a changed
/// reference replaced an approval-bearing one — the replacement no later one
/// supersedes. An obsolete item's dismissal is its replacement's doing, never a
/// person's decision about the step, so it is not what the step is judged by.
pub(crate) fn standing<'a>(
    items: &'a BTreeMap<String, HumanItem>,
    run: &str,
    node: &str,
) -> Option<&'a HumanItem> {
    let first = items.get(&item_id_for(&node_key(run, node)))?;
    if first.approval_action.is_none() {
        return Some(first);
    }
    let of_step: Vec<&HumanItem> = items
        .values()
        .filter(|item| node_of(item) == Some((run, node)))
        .collect();
    let superseded = |item: &HumanItem| {
        of_step.iter().any(|other| {
            other
                .dedup_key
                .strip_prefix(item.dedup_key.as_str())
                .is_some_and(|rest| rest.starts_with(':'))
        })
    };
    of_step
        .iter()
        .copied()
        .filter(|item| !superseded(item))
        .max_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)))
}

/// The run's human nodes whose plan names an approval adapter and whose standing
/// item records that approval: the only ones of them an `attest` may settle. A run
/// whose configuration enables no human items, or whose store cannot be read, has
/// none — an approval nothing recorded is never assumed.
pub(crate) fn approved_steps(
    paths: &RunPaths,
    launch: &LaunchRecord,
    graph: &crate::graph::Graph,
) -> BTreeSet<String> {
    let mut bound = graph
        .iter()
        .filter(|node| {
            node.human_item
                .as_ref()
                .is_some_and(|item| item.approval.is_some())
        })
        .peekable();
    if bound.peek().is_none() {
        return BTreeSet::new();
    }
    let Some(items) = store_for(paths, launch).and_then(|store| store.items().ok()) else {
        return BTreeSet::new();
    };
    bound
        .filter(|node| {
            standing(&items, &paths.run, &node.id)
                .is_some_and(|item| item.approval_action.is_some() && item.approved())
        })
        .map(|node| node.id.clone())
        .collect()
}

/// The item store held still while an attestation of an approval-bearing step is
/// committed: the journal's append lock, the one a `reopen` judges the step, undoes
/// its approval and records itself under. Nothing opens a writer on the store while
/// this stands, so it is dropped the moment the attestation is journalled.
pub(crate) struct ApprovalHold(
    #[allow(dead_code, reason = "held for its lock")] Option<std::fs::File>,
);

/// Take the item store's lock and name each of `attested` whose plan names an
/// approval adapter and whose standing item no longer records that approval, with
/// the adapter: the attestations that may not be committed.
///
/// What an `attest` was first judged against is the store as it stood then, and a
/// reopen may have undone the approval since. Asked again under the lock that
/// reopen holds, and held until the attestation is journalled, the two are in one
/// order: a reopen that won leaves the attest refused here, and one that lost finds
/// the step attested and is refused itself. An attestation naming no approval-bearing
/// step takes no lock, and a store that cannot be read or locked approves nothing.
pub(crate) fn hold_approvals<'a>(
    paths: &RunPaths,
    graph: &crate::graph::Graph,
    attested: impl Iterator<Item = &'a str>,
) -> crate::error::Result<(ApprovalHold, Vec<(String, String)>)> {
    let bound: Vec<(String, String)> = attested
        .filter_map(|node| {
            let approval = graph.get(node)?.human_item.as_ref()?.approval.as_ref()?;
            Some((node.to_string(), approval.adapter.clone()))
        })
        .collect();
    if bound.is_empty() {
        return Ok((ApprovalHold(None), bound));
    }
    // Where a journey reopens the item between the first judgement and this one.
    crate::review::failpoint("attest-approval-rechecked")?;
    let held = crate::ledger::read_json::<LaunchRecord>(&paths.launch())
        .ok()
        .and_then(|launch| store_for(paths, &launch))
        .and_then(|store| {
            let lock = crate::ledger::open_healed_for_append(&store.journal()).ok()?;
            Some((lock, store.items().ok()?))
        });
    let unapproved = bound
        .into_iter()
        .filter(|(node, _)| {
            !held.as_ref().is_some_and(|(_, items)| {
                standing(items, &paths.run, node)
                    .is_some_and(|item| item.approval_action.is_some() && item.approved())
            })
        })
        .collect();
    Ok((ApprovalHold(held.map(|(lock, _)| lock)), unapproved))
}

/// The store and session of the run this process drives, for the dispatch
/// threads that report a host condition and know no launch.
static DRIVING: std::sync::Mutex<Option<(HumanItems, String)>> = std::sync::Mutex::new(None);

/// A dispatch the host refused before any work began: one refused for want of
/// space raises the host's one dispatch-space item, owned by the driving
/// session, probed afterwards by the directory that could not be written.
/// Anything else — and any refusal not definitively a full filesystem — raises
/// nothing.
pub(crate) fn dispatch_refused(error: &crate::error::Error) {
    let crate::error::Error::Ledger { path, source } = error else {
        return;
    };
    if !super::durable::is_no_space(source) {
        return;
    }
    let driving = DRIVING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let Some((store, session)) = driving else {
        return;
    };
    let probe = super::live::Probe::Space {
        dir: path.parent().unwrap_or(path).to_path_buf(),
    };
    if let Err(why) = store.raise_condition(
        super::live::DISPATCH_NO_SPACE,
        &session,
        "Free space where dispatches start",
        &format!(
            "A dispatch could not start: {} has no space left ({source}). No work starts on \
             this host until it does; this resolves itself once that directory accepts \
             writes again.",
            path.display()
        ),
        probe,
    ) {
        eprintln!(
            "onepipeline: a dispatch found no space, and its host item was not raised: {why}"
        );
    }
}

/// The failure kinds that say an identity cannot serve any turn until a person
/// acts: out of quota, refused its credentials, or the provider unavailable.
const DEFINITIVE: [oneharness_core::domain::signals::FailureKind; 3] = [
    oneharness_core::domain::signals::FailureKind::Quota,
    oneharness_core::domain::signals::FailureKind::Auth,
    oneharness_core::domain::signals::FailureKind::ServerOverloaded,
];

/// Whether a candidate's failure kind, in the producer's wire word, is one of
/// [`DEFINITIVE`]: read through the harness's own vocabulary, so a word it does
/// not define is never definitive.
fn definitive(kind: &str) -> bool {
    serde_json::from_value::<oneharness_core::domain::signals::FailureKind>(
        serde_json::Value::String(kind.to_owned()),
    )
    .is_ok_and(|kind| DEFINITIVE.contains(&kind))
}

/// An exhausted chain whose every candidate was refused for a definitive reason
/// raises the host's one identity item; one candidate refused, a mix that
/// includes a transient or unclassified failure, or a chain that stopped at one
/// candidate raises nothing.
pub(crate) fn chain_exhausted(
    store: &HumanItems,
    session: &str,
    cwd: &std::path::Path,
    stopped: &crate::engine::ChainStopped,
) {
    let attempted = &stopped.attempted;
    if attempted.len() < 2
        || !attempted
            .iter()
            .all(|c| c.failure_kind.as_deref().is_some_and(definitive))
    {
        return;
    }
    let identities: Vec<&str> = attempted.iter().map(|c| c.identity.as_str()).collect();
    let refusals = attempted
        .iter()
        .map(|c| {
            format!(
                "- {} [{}]: {}",
                c.identity,
                c.failure_kind.as_deref().unwrap_or_default(),
                c.detail
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if let Err(why) = store.raise_condition(
        super::live::IDENTITIES_REFUSED,
        session,
        "Restore an identity dispatches can run as",
        &format!(
            "Every identity of member '{}' was refused, so no dispatch on this host can run:\n\
             {refusals}\nRestore one of them; this resolves itself once they report headroom.",
            stopped.member
        ),
        super::live::Probe::Identities {
            cwd: Some(cwd.to_path_buf()),
            identities: identities.iter().map(|i| (*i).to_owned()).collect(),
            probed_at: None,
        },
    ) {
        eprintln!(
            "onepipeline: every identity was refused, and its host item was not raised: {why}"
        );
    }
}

/// Whether every one of `identities` reports headroom, read by the harness's own
/// zero-turn usage probe — what `oneharness usage` answers, in process.
pub(crate) fn identities_have_headroom(
    identities: &[String],
    cwd: Option<std::path::PathBuf>,
) -> bool {
    if identities.is_empty() {
        return false;
    }
    let request = oneharness_core::io::usage::UsageRequest {
        harness: identities.to_vec(),
        cwd,
        timeout: Some(Duration::from_secs(20)),
        ..Default::default()
    };
    let Ok(report) = oneharness_core::io::usage::report(&request) else {
        return false;
    };
    identities.iter().all(|wanted| {
        let (harness, variant) = match wanted.split_once(':') {
            Some((h, v)) => (h, Some(v)),
            None => (wanted.as_str(), None),
        };
        report.identities.iter().any(|seen| {
            seen.harness == harness
                && seen.variant.as_ref().map(ToString::to_string).as_deref() == variant
                && matches!(
                    seen.availability,
                    oneharness_core::domain::usage::UsageAvailability::Available { .. }
                )
        })
    })
}

/// How often a driver looks at the human-item store.
const EVERY: Duration = Duration::from_millis(250);
/// How long a resolution is left to the process that recorded it before the
/// driver acts on its node itself.
const GRACE: Duration = Duration::from_secs(10);

/// A run driver's view of the human items that concern its run.
// llmlint: ignore-block[invalid_states_unrepresentable] private copies of the run's validated `RunPaths` id, its launch record's session and project, and the graph's own node ids, written once in `for_launch` or read off the graph and only compared; every item they build is validated as every raise is. `raises` is a mode, set true by `for_launch` and false by `watching`, and either value is a valid gate.
pub(crate) struct Gate {
    store: HumanItems,
    run: String,
    session: String,
    plan: String,
    raised: BTreeSet<String>,
    released: BTreeSet<String>,
    held: BTreeSet<String>,
    /// The human nodes whose item quotes an output its step did not publish, and the
    /// reason this driver surfaced: told once per reason rather than every pass.
    unraised: BTreeMap<String, String>,
    /// Whether the store has been read at all. Until it has, nothing is known
    /// about the holds standing, so every step is held rather than none.
    read: bool,
    looked: Option<Instant>,
    /// The host journal's length when the last pass read it.
    seen: u64,
    /// When the earliest release this driver is giving its resolver the chance
    /// to make falls due, in epoch milliseconds.
    due: Option<u64>,
    /// The run's statuses when the last pass read the store: a settlement since is
    /// what a node or run expiry condition naming this run waits on.
    statuses: BTreeMap<String, NodeStatus>,
    /// Whether a pass raises a waiting step's item. A gate watching a decision wait
    /// raises nothing: the driving pass before the wait already raised every waiting
    /// step, and raising again is a journal write that re-projects every task beside the
    /// writes the run's people are making.
    raises: bool,
} // llmlint: ignore-end[invalid_states_unrepresentable]

impl Gate {
    /// The gate for a launch whose effective configuration enables human items.
    pub(crate) fn for_launch(paths: &RunPaths, launch: &LaunchRecord) -> Option<Self> {
        let store = store_for(paths, launch)?;
        *DRIVING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((store.clone(), launch.session.clone()));
        Some(Self {
            store,
            run: paths.run.clone(),
            session: launch.session.clone(),
            plan: launch.project.clone(),
            raised: BTreeSet::new(),
            unraised: BTreeMap::new(),
            released: BTreeSet::new(),
            held: BTreeSet::new(),
            read: false,
            looked: None,
            seen: 0,
            due: None,
            statuses: BTreeMap::new(),
            raises: true,
        })
    }

    /// The gate a driver waiting on a decision watches the store through: it sweeps,
    /// holds and releases as every gate does, and raises nothing.
    // A raise here changes no item; its only trace is a projection racing a person's write,
    // which lost that write's projection record. Seeing it directly means counting a board
    // fake's requests across live drivers, a timing-bound test; what proves it is
    // `a_plan_owned_human_item_is_filed_on_the_board_its_plan_repositories_route_it_to`, the
    // journey that race failed, and the decision-wait journeys this gate still sweeps for.
    pub(crate) fn watching(paths: &RunPaths, launch: &LaunchRecord) -> Option<Self> {
        Self::for_launch(paths, launch).map(|gate| Self {
            raises: false,
            ..gate
        })
    }

    /// Raise the item of every eligible human node that has none, and answer
    /// every node an open block holds.
    pub(crate) fn pass(
        &mut self,
        paths: &RunPaths,
        journal: &mut crate::journal::Journal,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
    ) -> BTreeSet<String> {
        if self.looked.is_some_and(|at| at.elapsed() < EVERY)
            && !self.moved()
            && self.statuses == *statuses
        {
            return self.held.clone();
        }
        self.looked = Some(std::time::Instant::now());
        self.statuses.clone_from(statuses);
        let length = self.length();
        if length != self.seen {
            self.store.carry();
        }
        self.seen = length;
        for node in state.graph.iter().filter(|n| n.kind == NodeKind::Human) {
            if !self.raises
                || statuses.get(&node.id) != Some(&NodeStatus::Waiting)
                || self.raised.contains(&node.id)
            {
                continue;
            }
            match self.raise(paths, node) {
                Ok(()) => {
                    self.raised.insert(node.id.clone());
                    self.unraised.remove(&node.id);
                }
                Err(Unraised::Unpublished(why)) => self.unpublished(paths, journal, node, why),
                Err(Unraised::Store(why)) => eprintln!(
                    "onepipeline: run '{}' could not raise the human item for '{}': {why}",
                    self.run, node.id
                ),
            }
        }
        let swept = match self.store.driver_sweep() {
            Ok(swept) => swept,
            Err(why) if self.read => {
                eprintln!(
                    "onepipeline: run '{}' could not read its human items, so the holds it last \
                     read stand: {why}",
                    self.run
                );
                return self.held.clone();
            }
            // A host or plan hold this driver has never read may stand, so it
            // dispatches nothing until it has read one.
            Err(why) => {
                eprintln!(
                    "onepipeline: run '{}' could not read its human items, so it holds every \
                     step until it can: {why}",
                    self.run
                );
                self.held = state.graph.ids().cloned().collect();
                return self.held.clone();
            }
        };
        self.read = true;
        let super::expiry::DriverSweep {
            items,
            expired,
            wake,
        } = swept;
        // A step of this run its own sweep expired is released by this driver at once;
        // another run's is released through that run's commands, as a resolver would.
        let mut fresh = BTreeSet::new();
        for item in &expired {
            match node_of(item) {
                Some((run, _)) if run == self.run => {
                    fresh.insert(item.id.clone());
                }
                Some(_) => {
                    // llmlint: ignore[changed_behavior_has_e2e] the same `release` a person's resolution makes, whose refusal is said and left to the owning run's driver — the fallback `a_resolution_its_resolver_could_not_release_is_released_by_the_driver` drives; this branch's success through another run's commands is `a_drivers_sweep_releases_its_own_human_step_and_another_runs`.
                    if let Err(why) = release(&self.store, item) {
                        eprintln!("onepipeline: {why}");
                    }
                }
                None => {}
            }
        }
        if items.values().any(|i| {
            i.state == HumanItemState::Open
                && i.dedup_key.starts_with(super::live::HOST_CONDITION_PREFIX)
        }) {
            self.store.probe();
        }
        self.due = None;
        self.reconcile(paths, state, statuses, &items, &fresh);
        // The next moment an expiry condition can come to hold wakes the loop as a
        // resolver's grace does, never sooner than a pass is looked at again.
        if let Some(wake) = wake {
            let wake = wake.max(crate::sys::now_millis() + EVERY.as_millis() as u64);
            self.due = Some(self.due.map_or(wake, |due| due.min(wake)));
        }
        self.held = held(&self.run, &self.plan, state, statuses, &items);
        self.held.clone()
    }

    fn raise(&self, paths: &RunPaths, node: &crate::plan::Node) -> Result<(), Unraised> {
        let mut metadata = node.human_item.clone().unwrap_or_else(|| {
            let record = node.task_record.as_ref();
            derive_legacy(
                &node.id,
                record.map_or("", |r| r.title.as_str()),
                node.task.as_deref().unwrap_or(""),
                record.and_then(|r| r.priority),
            )
        });
        quote_published(paths, &mut metadata).map_err(Unraised::Unpublished)?;
        let (approval, approval_action) = match metadata.approval {
            Some(approval) => {
                let adapters = &self.store.config().human_items.approval_adapters;
                if !adapters.contains_key(&approval.adapter) {
                    return Err(Unraised::Unpublished(format!(
                        "its approval names adapter '{}', which this host does not configure \
                         under human_items.approval_adapters",
                        approval.adapter
                    )));
                }
                (
                    Some(super::HumanItemApproval {
                        board_copy: approval.board_copy,
                        key: approval.key,
                    }),
                    Some(super::HumanItemApprovalAction {
                        adapter: approval.adapter,
                        choice: approval.choice,
                    }),
                )
            }
            None => (None, None),
        };
        let expiry = self.expiry_of(&node.id, metadata.expiry)?;
        // Explicit metadata states a nonblank body; a legacy node's is its action
        // prose, which plan loading refuses to be absent.
        let body = metadata.body;
        self.store
            .raise_engine(HumanItemInput {
                schema_version: 1,
                dedup_key: node_key(&self.run, &node.id),
                kind: metadata.kind,
                title: metadata.title,
                body,
                choices: metadata.choices,
                priority: metadata.priority,
                owner: HumanItemOwner {
                    session: self.session.clone(),
                    run: Some(self.run.clone()),
                    plan: Some(self.plan.clone()),
                },
                block: HumanItemBlock::Work {
                    run: self.run.clone(),
                    node: node.id.clone(),
                },
                approval,
                approval_action,
                expiry,
            })
            .map(|_| ())
            .map_err(|e| Unraised::Store(e.to_string()))
    }

    /// A node's conditions as its item is raised with them. An `after_seconds` is
    /// resolved when the node's item is raised: against when that was, for an item a
    /// driver before this one raised, so adopting the run again moves no deadline.
    fn expiry_of(
        &self,
        node: &str,
        expiry: Vec<super::HumanItemExpiryCondition>,
    ) -> Result<Vec<super::HumanItemExpiryCondition>, Unraised> {
        let relative = expiry.iter().any(|c| {
            matches!(
                c,
                super::HumanItemExpiryCondition::Time {
                    after_seconds: Some(_),
                    ..
                }
            )
        });
        if !relative {
            return Ok(expiry);
        }
        let raised = self
            .store
            .items()
            .map_err(|e| Unraised::Store(e.to_string()))?
            .remove(&item_id_for(&node_key(&self.run, node)))
            .and_then(|item| super::rfc3339_millis(&item.created_at));
        match raised {
            Some(raised) => super::resolve_expiry(expiry, raised, super::expiry::raising_dir)
                .map_err(Unraised::Store),
            None => Ok(expiry),
        }
    }

    /// Tell the planner, once per reason, that `node`'s item was not raised because
    /// it quotes an output its step never published: the node waits, and the planner
    /// attests it or drops it. A reason a driver before this one already surfaced is not
    /// surfaced again.
    fn unpublished(
        &mut self,
        paths: &RunPaths,
        journal: &mut crate::journal::Journal,
        node: &crate::plan::Node,
        why: String,
    ) {
        if self.unraised.get(&node.id) == Some(&why) {
            return;
        }
        // An approval-bearing step is settled by its item alone, so attesting it is
        // not offered as the way past an item that could not be raised.
        let approves = node
            .human_item
            .as_ref()
            .is_some_and(|item| item.approval.is_some());
        let message = format!(
            "the human item for '{}' was not raised: {why}. Its step waits until {}.",
            node.id,
            if approves {
                "a driver adopts the run with that corrected, or it is dropped"
            } else {
                "it is attested or dropped"
            }
        );
        let told = crate::journal::read(&paths.journal()).iter().any(|event| {
            event.kind.as_str() == "planner-surface-queued"
                && event.labels.node.as_deref() == Some(node.id.as_str())
                && event
                    .payload
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    == Some(UNRAISED_KIND)
                && event
                    .payload
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    == Some(message.as_str())
        });
        if !told {
            let surface = crate::channel::Surface {
                domain: None,
                id: 0,
                kind: UNRAISED_KIND.to_owned(),
                message,
                source: crate::channel::source::PROPOSAL.to_owned(),
                // The step waits on its person either way: this holds nothing more.
                blocking: false,
                queued_at: crate::sys::now_millis(),
                abandoned: false,
                asker: None,
                workstream: Some(node.id.clone()),
                correlation: None,
                declined_ruling: None,
            };
            // A run whose channel or journal refuses a write is a host fault — a full disk,
            // a permission changed under a live run — that no plan or verb stages; it is
            // said, and with nothing recorded as told this driver tells it on its next pass.
            if let Err(error) = crate::engine::raise(paths, journal, surface) {
                eprintln!(
                    "onepipeline: run '{}' did not raise the human item for '{}' ({why}), and \
                     could not surface that: {error}",
                    self.run, node.id
                );
                return;
            }
        }
        self.unraised.insert(node.id.clone(), why);
    }

    /// Act on this run's human nodes as their items stand: a resolution whose
    /// node is still waiting is applied once its recorder has had its chance,
    /// and an open item whose node moved on without it is resolved as such.
    fn reconcile(
        &mut self,
        paths: &RunPaths,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
        items: &BTreeMap<String, HumanItem>,
        expired_here: &BTreeSet<String>,
    ) {
        for node in state.graph.iter().filter(|n| n.kind == NodeKind::Human) {
            let Some(item) = standing(items, &self.run, &node.id) else {
                continue;
            };
            let waiting = statuses.get(&node.id) == Some(&NodeStatus::Waiting);
            match item.state {
                // The step is done without its item — attested another way — so the
                // item stands for nothing: whichever driver sees that resolves it.
                // A reopened approval whose step its earlier approval attested stands for
                // that step still: it waits to be approved again or dismissed by a person.
                HumanItemState::Open
                    if item.approval_action.is_some() && state.attestations.contains(&node.id) => {}
                HumanItemState::Open if statuses.get(&node.id) == Some(&NodeStatus::Done) => {
                    let _ = self
                        .store
                        .auto_resolve_item(&item.id, "the step was settled outside its human item");
                }
                HumanItemState::Open => {}
                _ if waiting && !self.released.contains(&node.id) => {
                    let recorded = crate::sys::now_millis();
                    let at = crate::projection::millis_of(&item.updated_at).unwrap_or(recorded);
                    let due = at.saturating_add(GRACE.as_millis() as u64);
                    // An expiry this driver wrote has no resolver to wait for.
                    if recorded >= due || expired_here.contains(&item.id) {
                        self.queue(&crate::channel::ChannelState::new(paths), item);
                    } else {
                        self.due = Some(self.due.map_or(due, |earlier| earlier.min(due)));
                    }
                }
                _ => {}
            }
        }
    }

    /// Queue the release of every human step whose item was resolved and whose
    /// step still waits, onto the run's own command queue, which this driver's
    /// first pass applies: a resolver that could not release it — or died first —
    /// leaves it here. Called with the run held, before the loop starts.
    pub(crate) fn queue_owed(
        &mut self,
        channel: &crate::channel::ChannelState,
        state: &RunState,
        statuses: &BTreeMap<String, NodeStatus>,
    ) {
        let Ok(items) = self.store.items() else {
            return;
        };
        for node in state.graph.iter().filter(|n| n.kind == NodeKind::Human) {
            if statuses.get(&node.id) != Some(&NodeStatus::Waiting) {
                continue;
            }
            let Some(item) = standing(&items, &self.run, &node.id) else {
                continue;
            };
            self.queue(channel, item);
        }
    }

    fn queue(&mut self, channel: &crate::channel::ChannelState, item: &HumanItem) {
        let Some(command) = release_command(item) else {
            return;
        };
        let Some((_, node)) = node_of(item) else {
            return;
        };
        if !self.released.insert(node.to_owned()) {
            return;
        }
        if let Err(why) = channel.submit(crate::channel::Author::planner(), &[command]) {
            // llmlint: ignore[changed_behavior_has_e2e] the run's own queue refusing an append is the store refusing a write under a driver that holds the run, which no portable journey arranges; it is said, and the next driver queues it again because its `released` set starts empty.
            self.released.remove(node);
            eprintln!(
                "onepipeline: run '{}' could not queue the release of '{node}' its item {} \
                 records: {why}; its next driver queues it again",
                self.run, item.id
            );
        }
    }

    /// Take the item store as it stands now as read, so [`moved`](Self::moved) answers only
    /// for what is recorded after this.
    pub(crate) fn mark_read(&mut self) {
        self.seen = self.length();
    }

    fn length(&self) -> u64 {
        std::fs::metadata(self.store.journal()).map_or(0, |m| m.len())
    }

    /// Whether the host journal moved since the last pass read it: one `stat`,
    /// which is what the loop's idle wait can afford to ask.
    pub(crate) fn moved(&self) -> bool {
        self.length() != self.seen || self.due.is_some_and(|due| crate::sys::now_millis() >= due)
    }

    /// An exhausted identity chain one of this run's dispatches met.
    pub(crate) fn chain_exhausted(
        &self,
        cwd: &std::path::Path,
        stopped: &crate::engine::ChainStopped,
    ) {
        chain_exhausted(&self.store, &self.session, cwd, stopped);
    }

    /// Retire every open item holding this run's work, because the run ended.
    pub(crate) fn run_ended(&self) {
        ended(&self.store, &self.run);
    }
}

/// The store a run acts on, where its launch directory's effective
/// configuration enables human items.
fn store_for(paths: &RunPaths, launch: &LaunchRecord) -> Option<HumanItems> {
    let root = paths.dir.parent()?.to_path_buf();
    let dir = if launch.dir.as_os_str().is_empty() {
        std::env::current_dir().ok()?
    } else {
        launch.dir.clone()
    };
    match super::config::effective(&dir) {
        Ok(config) if config.human_items.enabled => Some(HumanItems::at(root, config).in_dir(dir)),
        Ok(_) => None,
        Err(why) => {
            eprintln!(
                "onepipeline: run '{}' reads no human items, because its configuration is \
                 malformed: {why}",
                paths.run
            );
            None
        }
    }
}

fn ended(store: &HumanItems, run: &str) {
    if let Err(why) = store.run_ended(run) {
        eprintln!(
            "onepipeline: run '{run}' ended, and the human items holding its work could not be \
             dismissed: {why}"
        );
    }
}

/// The resolution of the human item standing for a run's `node`, where one answered
/// or completed it: what `human-attested` records of the person's act. `None` where
/// the run enables no human items, the node has no item, or its item is not resolved
/// that way — a node attested by `onepipeline attest` while its item was open.
pub(crate) fn attested_item(paths: &RunPaths, node: &str) -> Option<crate::payload::AttestedItem> {
    let launch = crate::ledger::read_json::<LaunchRecord>(&paths.launch()).ok()?;
    let store = store_for(paths, &launch)?;
    let items = store.items().ok()?;
    let item = standing(&items, &paths.run, node)?.clone();
    let id = item.id.clone();
    let action = match item.state {
        HumanItemState::Answered => crate::payload::AttestedAction::Answered,
        HumanItemState::Completed => crate::payload::AttestedAction::Completed,
        HumanItemState::Open | HumanItemState::Dismissed | HumanItemState::Expired => return None,
    };
    Some(crate::payload::AttestedItem {
        id,
        action,
        resolution: item.resolution?,
    })
}

/// The open item standing for each of the run's `nodes`, as `(node, item id)` in
/// the order given — or `None` where any one of them has no item that is open:
/// the run enables no human items, the store cannot be read, a node has no item,
/// or its item was answered, completed, dismissed or expired.
///
/// What `unwatched` asks of a run whose every remaining node waits on a person,
/// and only of such a run: the item store is read once, beside the run, never
/// the run's own merged store.
pub(crate) fn open_items(paths: &RunPaths, nodes: &[String]) -> Option<Vec<(String, String)>> {
    let launch = crate::ledger::read_json::<LaunchRecord>(&paths.launch()).ok()?;
    let store = store_for(paths, &launch)?;
    let items = store.items().ok()?;
    nodes
        .iter()
        .map(|node| {
            standing(&items, &paths.run, node)
                .filter(|item| item.state == HumanItemState::Open)
                .map(|item| (node.clone(), item.id.clone()))
        })
        .collect()
}

/// Retire the open items holding a run's work because the run ended, where its
/// configuration enables human items. For the paths that end a run without a
/// driver's gate: a stop.
pub(crate) fn run_ended(paths: &RunPaths) {
    let Ok(launch) = crate::ledger::read_json::<LaunchRecord>(&paths.launch()) else {
        return;
    };
    if let Some(store) = store_for(paths, &launch) {
        ended(&store, &paths.run);
    }
}

/// Every node of this run an open block holds.
fn held(
    run: &str,
    plan: &str,
    state: &RunState,
    statuses: &BTreeMap<String, NodeStatus>,
    items: &BTreeMap<String, HumanItem>,
) -> BTreeSet<String> {
    let mut held = BTreeSet::new();
    for item in items.values().filter(|i| i.is_blocking()) {
        match &item.block {
            HumanItemBlock::Host => held.extend(state.graph.ids().cloned()),
            HumanItemBlock::Plan { plan: p } if p == plan => {
                held.extend(state.graph.ids().cloned());
            }
            // A work hold binds a step that has not settled; once its step is
            // done it holds nothing, whatever the item says.
            HumanItemBlock::Work { run: r, node }
                if r == run && statuses.get(node) != Some(&NodeStatus::Done) =>
            {
                if state
                    .graph
                    .get(node)
                    .is_some_and(|n| n.kind != NodeKind::Human)
                {
                    held.insert(node.clone());
                }
                let mut frontier = vec![node.clone()];
                while let Some(at) = frontier.pop() {
                    for dependent in state.graph.dependents_of(&at) {
                        if held.insert(dependent.clone()) {
                            frontier.push(dependent);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    held
}

/// Apply a resolved human node item to its node through the run's own
/// commands, as the person who resolved it would.
pub(crate) fn release(store: &HumanItems, item: &HumanItem) -> Result<(), String> {
    let Some((run, node)) = node_of(item) else {
        return Ok(());
    };
    if item.state == HumanItemState::Open {
        return Ok(());
    }
    // An approval-bearing item a replacement superseded no longer stands for the
    // step, so resolving it — a leftover a person dismisses — releases nothing.
    if item.approval_action.is_some() {
        // llmlint: ignore-block[changed_behavior_has_e2e] both branches need a state no journey can stage from outside: the read failing means the item store turning unreadable between the resolution it just recorded and this read inside one process, and a superseded item still open means a process stopped between a replacement's record and its obsolete item's dismissal, which takes a failpoint the engine does not carry. The read's refusal is the message `a_resolution_its_resolver_could_not_release_is_released_by_the_driver` drives for the run store, and which item stands for a step — a leftover included — is `a_step_is_judged_by_the_item_no_replacement_supersedes`.
        let items = store.items().map_err(|why| {
            format!(
                "the human item {} was resolved, and whether it still stands for run \
                 '{run}''s step '{node}' could not be read: {why}; the run's driver \
                 releases it when it next runs",
                item.id
            )
        })?;
        if standing(&items, run, node).is_none_or(|current| current.id != item.id) {
            return Ok(());
        } // llmlint: ignore-end[changed_behavior_has_e2e]
    }
    let paths = RunPaths::under(store.root(), run);
    // A reopened approval resolved again on a step its first approval attested: the
    // attestation stands, so approving it again attests nothing more and dismissing it
    // drops nothing.
    if item.approval_action.is_some()
        && crate::checkpoint::current(&paths)
            .attestations
            .contains(node)
    {
        return Ok(());
    }
    release_at(&paths, item)
}

/// The run command that releases a resolved item's step, if it releases one: an
/// `attest` for an answer or completion, a `drop` detaching its dependents for a
/// person's dismissal. A dismissal the engine made — the run ended, or the step
/// settled without its item — releases nothing.
fn release_command(item: &HumanItem) -> Option<crate::channel::Command> {
    let (_, node) = node_of(item)?;
    let resolution = item.resolution.as_ref();
    match item.state {
        // An answer that is not the approval its item is bound to — another choice,
        // or a person's own words — asks for a revision and releases nothing.
        HumanItemState::Answered | HumanItemState::Completed if item.approved() => {
            Some(crate::channel::Command::Attest {
                reference: node.to_owned(),
            })
        }
        // An expiry releases the step as a person's dismissal does: dropped, its
        // dependents detached, carrying the expiry's reason — never attested.
        HumanItemState::Dismissed if resolution.is_some_and(|r| r.actor != "engine") => {
            Some(crate::channel::Command::Drop {
                id: node.to_owned(),
                dependents: crate::channel::Dependents::Detach,
                reason: resolution.and_then(|r| r.reason.clone()),
                close_change_request: false,
            })
        }
        HumanItemState::Expired => Some(crate::channel::Command::Drop {
            id: node.to_owned(),
            dependents: crate::channel::Dependents::Detach,
            reason: resolution.and_then(|r| r.reason.clone()),
            close_change_request: false,
        }),
        _ => None,
    }
}

fn release_at(paths: &RunPaths, item: &HumanItem) -> Result<(), String> {
    let (Some((run, node)), Some(command)) = (node_of(item), release_command(item)) else {
        return Ok(());
    };
    let envelope = crate::channel::Reply {
        version: Some(crate::channel::REPLY_ENVELOPE_VERSION),
        commands: vec![command],
        ..crate::channel::Reply::default()
    };
    let text = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
    crate::verbs::reply(paths, None, &text)
        .map(|_| ())
        .map_err(|why| {
            format!(
            "the human item {} is {}, and run '{run}''s step '{node}' was not released: {why}; \
             the run's driver releases it when it next runs",
            item.id,
            super::live::state_word(item.state)
        )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An item of run `nightly`'s step `approve` under `key`, raised at `created`.
    fn item(key: &str, state: &str, created: &str, bound: bool) -> HumanItem {
        let mut value = serde_json::json!({
            "schema_version": 1, "id": item_id_for(key), "dedup_key": key, "kind": "task",
            "title": "Sign it", "body": "Read it and sign it.", "priority": "high",
            "owner": {"session": "s", "run": "nightly", "plan": "plans:p"},
            "block": {"scope": "work", "run": "nightly", "node": "approve"},
            "approval": null, "state": state, "resolution": null, "tracker": null,
            "created_at": created, "updated_at": created
        });
        if bound {
            value["approval"] = serde_json::json!({"board_copy": "board:doc", "key": "v"});
            value["approval_action"] = serde_json::json!({"adapter": "authority"});
        }
        if state == "dismissed" {
            value["resolution"] = serde_json::json!({"actor": "user:ada",
                "on_behalf_of": null, "text": null, "reason": "Re-read the current document"});
        }
        serde_json::from_value(value).expect("an item")
    }

    fn store(items: Vec<HumanItem>) -> BTreeMap<String, HumanItem> {
        items.into_iter().map(|i| (i.id.clone(), i)).collect()
    }

    #[test]
    fn a_key_extending_a_steps_own_stands_for_it_only_on_an_approval_bearing_item() {
        let own = item(
            "run:nightly#approve",
            "open",
            "2026-01-01T00:00:00.000Z",
            false,
        );
        assert_eq!(node_of(&own), Some(("nightly", "approve")));
        let replacement = item(
            "run:nightly#approve:v2",
            "open",
            "2026-01-01T00:00:01.000Z",
            true,
        );
        assert_eq!(node_of(&replacement), Some(("nightly", "approve")));
        // The same key on an item bound to no adapter is no replacement of anything.
        let unbound = item(
            "run:nightly#approve:v2",
            "open",
            "2026-01-01T00:00:01.000Z",
            false,
        );
        assert_eq!(node_of(&unbound), None);
        // A key that merely begins like the step's names another step.
        let other = item(
            "run:nightly#approve-twice",
            "open",
            "2026-01-01T00:00:01.000Z",
            true,
        );
        assert_eq!(node_of(&other), None);
        let mut foreign = own.clone();
        foreign.owner.run = Some("another".into());
        assert_eq!(node_of(&foreign), None);
    }

    #[test]
    fn a_step_is_judged_by_the_item_no_replacement_supersedes() {
        let first = "run:nightly#approve";
        let standing_key = |items: Vec<HumanItem>| {
            standing(&store(items), "nightly", "approve").map(|item| item.dedup_key.clone())
        };
        assert_eq!(standing_key(Vec::new()), None);
        // A step bound to no adapter has its one item, whatever else names its block.
        assert_eq!(
            standing_key(vec![item(
                first,
                "dismissed",
                "2026-01-01T00:00:00.000Z",
                false
            )])
            .as_deref(),
            Some(first)
        );
        // The replacement, whether its obsolete item was dismissed or — a process that
        // stopped between the two records — is still open beside it.
        for obsolete in ["dismissed", "open"] {
            assert_eq!(
                standing_key(vec![
                    item(first, obsolete, "2026-01-01T00:00:00.000Z", true),
                    item(
                        "run:nightly#approve:v2",
                        "dismissed",
                        "2026-01-01T00:00:01.000Z",
                        true
                    ),
                    item(
                        "run:nightly#approve:v2:v3",
                        "open",
                        "2026-01-01T00:00:02.000Z",
                        true
                    ),
                ])
                .as_deref(),
                Some("run:nightly#approve:v2:v3"),
                "{obsolete}"
            );
        }
        // Two replacements of one item — the reference moved twice across that stop — and
        // the later raised is the one the step waits on.
        assert_eq!(
            standing_key(vec![
                item(first, "open", "2026-01-01T00:00:00.000Z", true),
                item(
                    "run:nightly#approve:v3",
                    "open",
                    "2026-01-01T00:00:02.000Z",
                    true
                ),
                item(
                    "run:nightly#approve:v2",
                    "open",
                    "2026-01-01T00:00:01.000Z",
                    true
                ),
            ])
            .as_deref(),
            Some("run:nightly#approve:v3")
        );
    }
}
