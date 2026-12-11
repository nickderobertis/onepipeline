//! Cross-DAG edges: `run:<run_id>#<node_id>`.
//!
//! A dependency that names another run is resolved by **reading that run's
//! ledger**, not this graph. Every unknown resolves toward *blocked* rather than
//! failed — an unknown run, a node that has not settled, and a node that settled
//! badly are all upstreams that may still arrive, and failing the consumer would
//! throw away a graph that is merely early.
//!
//! Once an upstream does arrive, the consumer records **how far that run had
//! got** when it did. If the upstream moves past that point afterwards, the
//! consumer reports it and does not re-run: the work it did was correct when it
//! was done, and whether it should be done again is the planner's judgement, not
//! this crate's.
//!
//! Reading is unlocked, exactly as every other reader of a journal is. A loop
//! that observes an upstream mid-write sees a prefix of it, which resolves
//! toward blocked and is re-read on the next pass.

// llmlint: ignore-file[invalid_states_unrepresentable] a dependency string, a run id, and
// a node id are the identifiers the plan schema spells and the journal payload carries;
// they are the same plain strings everywhere else in this crate, for the reason
// `src/plan.rs` records.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde_json::{json, Value};

use crate::error::Result;
use crate::graph::{Graph, NodeStatus};
use crate::journal::{self, Journal};
use crate::ledger::{self, RunPaths};
use crate::payload::{GaveUpCause, GaveUpOn};
use crate::projection::RunState;

/// The prefix a cross-DAG reference starts with.
pub const PREFIX: &str = "run:";

/// The shape a reference must have, for the refusal to say so.
pub const SYNTAX: &str = "run:<run_id>#<node_id>";

/// One parsed `run:<run_id>#<node_id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The run whose ledger answers this edge.
    pub run: String,
    /// The node within it.
    pub node: String,
}

/// Parse a reference, or `None` if this dependency does not name another run.
///
/// Both halves must be non-empty: `run:#build` and `run:other#` name nothing
/// that could ever resolve, so they are malformed rather than merely pending.
///
/// The run half must also be a *run id* rather than a path. A plan is external
/// input and this half is joined onto the runs root to find the ledger that
/// answers the edge, so `run:../../elsewhere#node` would otherwise schedule this
/// run against a ledger outside the root it was pointed at. Refusing it here
/// makes the plan's own reading refuse it by name, through the
/// malformed-reference path that already exists.
pub fn parse(dependency: &str) -> Option<Reference> {
    let rest = dependency.strip_prefix(PREFIX)?;
    let (run, node) = rest.split_once('#')?;
    if node.is_empty() || !ledger::is_valid_run_id(run) {
        return None;
    }
    Some(Reference {
        run: run.to_string(),
        node: node.to_string(),
    })
}

/// Whether a dependency is a well-formed cross-DAG reference.
pub fn is_reference(dependency: &str) -> bool {
    parse(dependency).is_some()
}

/// Whether a dependency was *meant* to be one and is malformed.
///
/// Anything starting `run:` names no node of this graph, so reporting it as a
/// missing dependency would send a planner looking for a node they never wrote.
pub fn is_malformed(dependency: &str) -> bool {
    dependency.starts_with(PREFIX) && parse(dependency).is_none()
}

/// How far a run's ledger has got.
///
/// The count of records in its merged store. The journal is append-only, so this
/// only ever rises, and it rises whenever the upstream does anything at all —
/// which is exactly the question a watch asks. It is deliberately not a per-
/// stream `seq`: a run is written by more than one process, so no single stream's
/// sequence describes the run.
pub fn extent(root: &Path, run: &str) -> Option<u64> {
    let paths = RunPaths::under(root, run);
    if !paths.exists() {
        return None;
    }
    crate::loopstats::upstream_read();
    Some(ledger::read_lines(&paths.journal()).len() as u64)
}

/// How a node of another run last settled, as that run's ledger records it.
///
/// The *last* settlement wins: a node that failed once and succeeded in
/// a later one is done, which is the whole point of a planner retrying it.
/// A record this build cannot read is skipped, the same way every other reader
/// of a journal skips one.
/// The loop's own answer: read now, whatever was read before.
///
/// Never served from what is remembered below, because the loop is what the
/// freshness of a cross-DAG edge is promised against. Serving it a remembered
/// answer would add that answer's age to the interval the loop already waits, so
/// an upstream settling just after a read would go unseen for up to twice the
/// interval — and a consumer's own bound is one interval's worth of that. What
/// this does do is *refresh* what the quiet readers see, which is what makes
/// theirs free.
fn settled_status(root: &Path, reference: &Reference) -> Option<NodeStatus> {
    let journal = RunPaths::under(root, &reference.run).journal();
    let before = crate::appendstamp::Stamp::read(&journal);
    let status = read_settled_status(root, reference);
    let after = crate::appendstamp::Stamp::read(&journal);
    remember(root, reference, status, (before == after).then_some(after));
    status
}

/// The same answer for a reader that must not write, which may be one the loop
/// has already paid for.
///
/// Accepted up to twice [`UPSTREAM_EVERY`] old, which is deliberately looser than
/// the loop's own cadence rather than equal to it: the loop refreshes on that
/// cadence, so a window of exactly it would expire in the moment before each
/// refresh and buy one of these readers its own read for the gap. What it costs
/// is that a rendered row, or an edit's submission check, may name a cross-DAG
/// status a second behind the run's — where before it cost another run's whole
/// ledger, read again, for every record appended to this one's journal.
///
/// [`UPSTREAM_EVERY`]: crate::engine::UPSTREAM_EVERY
fn settled_status_recently(root: &Path, reference: &Reference) -> Option<NodeStatus> {
    if let Some(answered) = answered_within(root, reference, 2 * crate::engine::UPSTREAM_EVERY) {
        return answered;
    }
    settled_status(root, reference)
}

/// What this process has already read an upstream's ledger to learn, and when.
///
/// More than one part of a driver asks this same question. The reconcile loop
/// asks it on its own paced deadline, and every reader that resolves a graph's
/// edges quietly asks it beside them — a view rendering a row, and the summary
/// document's writer, which is asked once per record appended to a journal. Each
/// answer costs a read of **another run's whole ledger**, so two consumers asking
/// inside one interval is that ledger read twice over for one answer, and the
/// second read is one nobody chose to spend.
///
/// Filled by every read, and read back only by
/// [`settled_status_recently`] — the loop reads through [`settled_status`] and is
/// never served from here, so nothing this holds can make the answer the loop
/// acts on any older than its own interval already allows.
static ANSWERED: Mutex<Answers> = Mutex::new(BTreeMap::new());

/// One upstream node, under the runs root it was asked beneath.
type Asked = (PathBuf, String, String);

type JournalStamp = Option<crate::appendstamp::Stamp>;

/// What that question answered, and when it was paid for.
// The outer option withholds provenance when the journal moved during its read;
// the inner option records a source journal that did not exist.
type Answers = BTreeMap<Asked, (Instant, Option<NodeStatus>, Option<JournalStamp>)>;

fn key(root: &Path, reference: &Reference) -> Asked {
    (
        root.to_path_buf(),
        reference.run.clone(),
        reference.node.clone(),
    )
}

/// A lock another thread poisoned still holds a sound answer: every writer here
/// replaces one whole entry, so nothing can be observed half-written.
fn answers() -> std::sync::MutexGuard<'static, Answers> {
    ANSWERED.lock().unwrap_or_else(|held| held.into_inner())
}

fn answered_within(
    root: &Path,
    reference: &Reference,
    age: std::time::Duration,
) -> Option<Option<NodeStatus>> {
    answers()
        .get(&key(root, reference))
        .filter(|(read_at, _, _)| crate::timescale::since(*read_at) < age)
        .map(|(_, status, _)| *status)
}

fn remember(
    root: &Path,
    reference: &Reference,
    status: Option<NodeStatus>,
    stamp: Option<JournalStamp>,
) {
    let mut answers = answers();
    // Dropped as they go stale rather than on a size, so what is held is one
    // entry per upstream a live graph is actually asking about.
    answers.retain(|_, (read_at, _, _)| {
        crate::timescale::since(*read_at) < 2 * crate::engine::UPSTREAM_EVERY
    });
    answers.insert(
        key(root, reference),
        (crate::timescale::now(), status, stamp),
    );
}

fn read_settled_status(root: &Path, reference: &Reference) -> Option<NodeStatus> {
    let paths = RunPaths::under(root, &reference.run);
    if !paths.exists() {
        return None;
    }
    crate::loopstats::upstream_read();
    ledger::read_lines(&paths.journal())
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| {
            event.get("kind").and_then(Value::as_str)
                == Some(journal::PipelineKind::NodeSettled.as_str())
        })
        .filter(|event| {
            event
                .get("labels")
                .and_then(|l| l.get("node"))
                .and_then(Value::as_str)
                == Some(reference.node.as_str())
        })
        .filter_map(|event| {
            event
                .get("payload")
                .and_then(|p| p.get("status"))
                .and_then(Value::as_str)
                .and_then(NodeStatus::parse)
        })
        .next_back()
}

/// Every well-formed cross-DAG reference a graph names, with the nodes naming it.
pub fn edges(graph: &Graph) -> BTreeMap<String, Vec<String>> {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in graph.iter() {
        for dep in &node.deps {
            if is_reference(dep) {
                edges.entry(dep.clone()).or_default().push(node.id.clone());
            }
        }
    }
    edges
}

/// Resolves this run's cross-DAG edges and remembers what it has already said.
///
/// The memory is the run's **own journal**, not this process: a watch outlives
/// the process that captured it — an `adopt` starts a fresh one — so a baseline
/// held only in memory would be re-captured, and the report re-sent, every time
/// a driver restarted.
#[derive(Debug)]
pub struct Observer {
    root: PathBuf,
    /// Where each resolved upstream had got when it was first resolved.
    baselines: BTreeMap<String, u64>,
    /// The `(dependency, consumer)` pairs already reported as moved.
    reported: BTreeSet<(String, String)>,
    /// When the last [`resolve`](Self::resolve) began reading.
    resolved_at: Option<Instant>,
}

impl Observer {
    /// An observer seeded from what this run has already recorded.
    pub fn new(
        root: &Path,
        baselines: BTreeMap<String, u64>,
        reported: BTreeSet<(String, String)>,
    ) -> Self {
        Self {
            root: root.to_path_buf(),
            baselines,
            reported,
            resolved_at: None,
        }
    }

    /// The observer a run's own folded state describes.
    pub fn of_run(paths: &RunPaths, state: &crate::projection::RunState) -> Self {
        let root = paths
            .dir
            .parent()
            .map_or_else(ledger::runs_root, Path::to_path_buf);
        Self::new(
            &root,
            state.cross_dag_baselines.clone(),
            state.cross_dag_reported.clone(),
        )
    }

    /// A cheap look at every upstream ledger this graph's edges are answered by.
    ///
    /// Length and modification time, and no read at all. A run's ledger is
    /// append-only and its length *is* the extent this observer measures against,
    /// so a `stat` answers the only question a re-read could: has that run done
    /// anything since we last looked? The reconcile loop waits on this, so an
    /// upstream that has not moved never *wakes* it — which is what keeps a
    /// consumer watching a quiet upstream from paying a pass for it. What still
    /// re-reads that ledger is the loop's own paced deadline, `UPSTREAM_EVERY`,
    /// because the freshness the edge is promised is a bound on how stale the
    /// answer may be rather than on how quiet the upstream is.
    pub fn marks(&self, graph: &Graph) -> BTreeMap<String, Option<(u64, SystemTime)>> {
        edges(graph)
            .into_keys()
            .filter_map(|dependency| parse(&dependency))
            .map(|reference| {
                let journal = RunPaths::under(&self.root, &reference.run).journal();
                let mark = std::fs::metadata(&journal).ok().map(|metadata| {
                    (
                        metadata.len(),
                        metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
                    )
                });
                (reference.run, mark)
            })
            .collect()
    }

    /// Resolve every edge the graph names, recording what it learns.
    ///
    /// Returns the status each *dependency* resolved to, which is what the
    /// scheduler asks about a reference. Emits at most one `cross-dag-satisfied`
    /// per edge and one `upstream-modified` per edge and consumer, ever.
    pub fn resolve(
        &mut self,
        graph: &Graph,
        paths: &RunPaths,
        journal: &mut Journal,
    ) -> Result<BTreeMap<String, NodeStatus>> {
        // Timed here, where the reads happen, rather than where the loop decides
        // to make them, so a read made before its interval was due is counted
        // whatever decided to make it.
        let now = crate::timescale::now();
        if begun_early(self.resolved_at, now) {
            crate::loopstats::early_upstream_read();
        }
        self.resolved_at = Some(now);
        let mut resolved = BTreeMap::new();
        for (dependency, consumers) in edges(graph) {
            let Some(reference) = parse(&dependency) else {
                continue;
            };
            let status = settled_status(&self.root, &reference);
            // Only `done` satisfies. Everything else — an unknown run, a node
            // that has not settled, one that failed or was skipped — leaves the
            // consumer waiting on an upstream that may still arrive.
            if status != Some(NodeStatus::Done) {
                resolved.insert(dependency, NodeStatus::Blocked);
                continue;
            }
            resolved.insert(dependency.clone(), NodeStatus::Done);

            let Some(extent) = extent(&self.root, &reference.run) else {
                continue;
            };
            let baseline = match self.baselines.get(&dependency) {
                Some(baseline) => *baseline,
                None => {
                    self.baselines.insert(dependency.clone(), extent);
                    // Recorded against the first consumer, so the baseline has a
                    // node to belong to in a stream every view reads by node.
                    if let Some(first) = consumers.first() {
                        journal.emit(
                            journal::PipelineKind::CrossDagSatisfied,
                            journal::labels(&paths.run, Some(first)),
                            journal::payload(&[
                                ("dependency", json!(dependency)),
                                ("last_seq", json!(extent)),
                            ]),
                        )?;
                    }
                    extent
                }
            };
            if extent <= baseline {
                continue;
            }
            for consumer in consumers {
                let pair = (dependency.clone(), consumer.clone());
                if !self.reported.insert(pair) {
                    continue;
                }
                // Reported, never acted on: the consumer's work was correct when
                // it was done, and whether it should be done again is the
                // planner's call.
                journal.emit(
                    journal::PipelineKind::UpstreamModified,
                    journal::labels(&paths.run, Some(&consumer)),
                    journal::payload(&[
                        ("dependency", json!(dependency)),
                        ("captured_last_seq", json!(baseline)),
                        ("observed_last_seq", json!(extent)),
                    ]),
                )?;
            }
        }
        Ok(resolved)
    }

    /// When the last [`resolve`](Self::resolve) began reading, which is what the
    /// loop's next read is paced from.
    pub(crate) fn resolved_at(&self) -> Option<Instant> {
        self.resolved_at
    }
}

/// Whether a round of reads begun at `now` came less than the loop's upstream
/// interval after the round begun at `last`.
fn begun_early(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|last| now.duration_since(last) < crate::engine::UPSTREAM_EVERY)
}

/// Resolve a graph's edges without recording anything.
///
/// For the readers that must not write — a view, and the submission check an
/// edit is judged against. Both need the same answer the loop would get; neither
/// may append to the journal.
pub fn resolve_quietly(root: &Path, graph: &Graph) -> BTreeMap<String, NodeStatus> {
    resolve_with(root, graph, settled_status_recently)
}

/// A retained view must notice upstream changes before calling itself unchanged.
/// Refresh the quiet readers' cache too, so a subsequent `RunView::open` agrees.
pub(crate) fn resolve_for_refresh(root: &Path, graph: &Graph) -> BTreeMap<String, NodeStatus> {
    resolve_with(root, graph, settled_status)
}

/// [`resolve_quietly`], over only the edges a consumer in `state` still waits on.
///
/// A node that has settled, other than at one of the two gates the status derivation
/// re-derives, and a parked node, take their status from the journal and never read
/// a dependency: see `graph::derive`. So an edge all of whose consumers are such
/// nodes changes nothing a reader of this run is told, whatever its upstream later
/// does, and reading it would be another run's whole ledger for no answer.
pub(crate) fn resolve_open(root: &Path, state: &RunState) -> BTreeMap<String, NodeStatus> {
    open_edges(state)
        .into_iter()
        .filter_map(|dependency| {
            let reference = parse(&dependency)?;
            let status = satisfied_status(settled_status_recently(root, &reference));
            Some((dependency, status))
        })
        .collect()
}

/// The dependencies [`resolve_open`] reads for `state`.
pub(crate) fn open_edges(state: &RunState) -> Vec<String> {
    let settled = state.settled();
    edges(&state.graph)
        .into_iter()
        .filter(|(_, consumers)| {
            consumers.iter().any(|consumer| {
                !crate::graph::status_stands_without_its_dependencies(
                    &state.graph,
                    consumer,
                    &settled,
                )
            })
        })
        .map(|(dependency, _)| dependency)
        .collect()
}

/// The input metadata belonging to the answers a quiet view actually reused.
/// Never label a cached answer with the metadata of a newer journal. A retained
/// view can then keep an unchanged answer after the shared cache expires,
/// without re-reading either journal merely because time passed.
pub(crate) fn resolution_stamps(
    root: &Path,
    graph: &Graph,
    held: &BTreeMap<String, NodeStatus>,
) -> Option<BTreeMap<String, JournalStamp>> {
    stamps_of_answers(root, edges(graph).into_keys(), held)
}

/// [`resolution_stamps`], over `dependencies` alone.
pub(crate) fn stamps_of_answers(
    root: &Path,
    dependencies: impl IntoIterator<Item = String>,
    held: &BTreeMap<String, NodeStatus>,
) -> Option<BTreeMap<String, JournalStamp>> {
    let answered = answers();
    let mut stamps = BTreeMap::new();
    for dependency in dependencies {
        let Some(reference) = parse(&dependency) else {
            continue;
        };
        let (_, status, stamp) = answered.get(&key(root, &reference))?;
        if held.get(&dependency) != Some(&satisfied_status(*status)) {
            return None;
        }
        let stamp = stamp.as_ref()?;
        stamps.insert(dependency, stamp.clone());
    }
    Some(stamps)
}

fn satisfied_status(status: Option<NodeStatus>) -> NodeStatus {
    match status {
        Some(NodeStatus::Done) => NodeStatus::Done,
        _ => NodeStatus::Blocked,
    }
}

fn resolve_with(
    root: &Path,
    graph: &Graph,
    read: fn(&Path, &Reference) -> Option<NodeStatus>,
) -> BTreeMap<String, NodeStatus> {
    edges(graph)
        .into_keys()
        .filter_map(|dependency| {
            let reference = parse(&dependency)?;
            let status = satisfied_status(read(root, &reference));
            Some((dependency, status))
        })
        .collect()
}

/// Where the run a not-yet-satisfied cross-run dependency names stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Upstream {
    /// It has not ended, so its node may still settle `done`.
    MayArrive,
    /// Its node can no longer settle `done` under it, for this reason.
    Gone(GaveUpCause),
}

/// Where `reference`'s run stands, in the engine's own sense of a run ending —
/// the one `status` reports.
///
/// The ending is read **before** the node's settlement is read again: a node that
/// settled `done` and whose run then ended reads `done` on that second read, so a
/// consumer is never given up on over an upstream that arrived between this
/// driver's last read of it and its run's ending.
pub(crate) fn upstream(root: &Path, reference: &Reference) -> Upstream {
    let paths = RunPaths::under(root, &reference.run);
    if !paths.exists() {
        return Upstream::Gone(GaveUpCause::NoSuchRun);
    }
    if !crate::views::has_ended(&paths) {
        return Upstream::MayArrive;
    }
    // llmlint: ignore[changed_behavior_has_e2e] this arm is a node that settled `done` after this driver's last paced read and whose run ended before this one: a three-process race no journey can place on purpose. Its read is the same `settled_status` the loop's own resolution makes, which every cross-DAG journey drives.
    if settled_status(root, reference) == Some(NodeStatus::Done) {
        return Upstream::MayArrive;
    }
    Upstream::Gone(GaveUpCause::UpstreamEnded)
}

/// What a run's cross-run dependencies leave its driver to do once nothing else
/// in the run can move.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Waits {
    /// Whether some blocked node is held back only by cross-run dependencies, and
    /// every one of them names a run that has not ended: the driver keeps driving.
    pub(crate) arriving: bool,
    /// Each cross-run dependency holding such a node back whose run ended without
    /// its node `done`, or that names no run — with the nodes it holds — in the
    /// order the dependencies sort.
    pub(crate) gone: Vec<GaveUpOn>,
}

/// The cross-run waits of a graph, as `statuses` and `cross_dag` derive it.
///
/// A node counts only when it is `blocked` and every dependency still holding it
/// back — an in-plan dependency not `done`, or a cross-run one not resolved
/// `done` — is a cross-run reference: one held back by its own run's work as well
/// is waiting on that work first. `standing` answers each dependency once.
pub(crate) fn waits(
    graph: &Graph,
    statuses: &BTreeMap<String, NodeStatus>,
    cross_dag: &BTreeMap<String, NodeStatus>,
    mut standing: impl FnMut(&Reference) -> Upstream,
) -> Waits {
    let mut asked: BTreeMap<String, Upstream> = BTreeMap::new();
    let mut gone: BTreeMap<String, (GaveUpCause, Vec<String>)> = BTreeMap::new();
    let mut arriving = false;
    for node in graph.iter() {
        if statuses.get(&node.id) != Some(&NodeStatus::Blocked) {
            continue;
        }
        let mut holding = Vec::new();
        let mut held_in_run = false;
        for dep in &node.deps {
            if let Some(reference) = parse(dep) {
                if cross_dag.get(dep) != Some(&NodeStatus::Done) {
                    holding.push((dep, reference));
                }
            } else if graph.contains(dep) && statuses.get(dep) != Some(&NodeStatus::Done) {
                held_in_run = true;
            }
        }
        if held_in_run || holding.is_empty() {
            continue;
        }
        let mut all_may_arrive = true;
        for (dep, reference) in holding {
            let answered = *asked
                .entry(dep.clone())
                .or_insert_with(|| standing(&reference));
            if let Upstream::Gone(cause) = answered {
                all_may_arrive = false;
                let entry = gone
                    .entry(dep.clone())
                    .or_insert_with(|| (cause, Vec::new()));
                entry.1.push(node.id.clone());
            }
        }
        arriving |= all_may_arrive;
    }
    Waits {
        arriving,
        gone: gone
            .into_iter()
            .map(|(dependency, (cause, consumers))| GaveUpOn {
                dependency,
                cause,
                consumers,
            })
            .collect(),
    }
}

/// [`waits`] for a run's own state, each referenced run asked where `paths`' run
/// sits.
pub(crate) fn waits_of(paths: &RunPaths, state: &RunState) -> Waits {
    let root = paths
        .dir
        .parent()
        .map_or_else(ledger::runs_root, Path::to_path_buf);
    waits(
        &state.graph,
        &state.statuses(),
        &state.cross_dag,
        |reference| upstream(&root, reference),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_needs_both_halves() {
        assert_eq!(
            parse("run:other#build"),
            Some(Reference {
                run: "other".into(),
                node: "build".into()
            })
        );
        // A node id may itself address a step within its node.
        assert_eq!(
            parse("run:other#ship/verify").map(|r| r.node),
            Some("ship/verify".to_string())
        );
        for malformed in [
            "run:other",
            "run:#build",
            "run:other#",
            "run:",
            "run:#",
            // A path, not a run id. The ledger that answers an edge is found by
            // joining this onto the runs root.
            "run:../elsewhere#build",
            "run:../../elsewhere#build",
            "run:a/b#build",
            "run:/absolute#build",
            "run:.#build",
            "run:..#build",
        ] {
            assert_eq!(parse(malformed), None, "{malformed} parsed");
            assert!(is_malformed(malformed), "{malformed} is not reported wrong");
        }
        // Not a reference at all, so not this module's business either way.
        assert_eq!(parse("build"), None);
        assert!(!is_malformed("build"));
    }

    #[test]
    fn a_round_is_early_only_inside_the_interval_since_the_last() {
        let last = Instant::now();
        let every = crate::engine::UPSTREAM_EVERY;
        assert!(
            !begun_early(None, last),
            "a first round has nothing to be early against"
        );
        assert!(begun_early(Some(last), last));
        assert!(begun_early(
            Some(last),
            last + every - std::time::Duration::from_millis(1)
        ));
        assert!(!begun_early(Some(last), last + every));
        assert!(!begun_early(Some(last), last + 2 * every));
    }

    #[test]
    fn resolving_twice_inside_the_interval_counts_the_second_round_early() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-crossdag-early-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "consumer");
        paths.create().expect("the run directory");
        let mut journal = Journal::open(&paths);
        let mut observer = Observer::new(&root, BTreeMap::new(), BTreeSet::new());
        let graph = Graph::default();

        observer
            .resolve(&graph, &paths, &mut journal)
            .expect("the first round");
        let first = observer.resolved_at().expect("the first round is stamped");
        let before = crate::loopstats::early_upstream_reads();
        observer
            .resolve(&graph, &paths, &mut journal)
            .expect("the second round");
        // At least one, rather than exactly: the counter is per process, and a
        // runner that runs tests as threads of one process moves it from others.
        assert!(
            crate::loopstats::early_upstream_reads() > before,
            "a round begun at once after the last was not counted early"
        );
        assert!(observer.resolved_at().expect("the second round is stamped") >= first);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_node_held_back_by_cross_run_dependencies_alone_waits_on_them() {
        let node = |id: &str, deps: &[&str]| crate::plan::Node {
            id: id.into(),
            deps: deps.iter().map(|dep| (*dep).to_string()).collect(),
            ..crate::plan::Node::default()
        };
        let graph = Graph::from_plan(&crate::plan::Plan {
            schema_version: crate::plan::PLAN_SCHEMA_VERSION,
            goal: None,
            name: None,
            concurrency: 4,
            tasks: vec![
                node("ship", &["run:live#build", "run:gone#build"]),
                node("wait", &["run:live#build"]),
                node("own", &["first", "run:gone#build"]),
                node("first", &[]),
                node("late", &["run:nowhere#build", "run:done#build"]),
            ],
            export_edges: Vec::new(),
        });
        let statuses: BTreeMap<String, NodeStatus> = [
            ("ship", NodeStatus::Blocked),
            ("wait", NodeStatus::Blocked),
            ("own", NodeStatus::Blocked),
            ("first", NodeStatus::Running),
            ("late", NodeStatus::Blocked),
        ]
        .into_iter()
        .map(|(id, status)| (id.to_string(), status))
        .collect();
        let cross_dag: BTreeMap<String, NodeStatus> = [
            ("run:live#build", NodeStatus::Blocked),
            ("run:gone#build", NodeStatus::Blocked),
            ("run:nowhere#build", NodeStatus::Blocked),
            ("run:done#build", NodeStatus::Done),
        ]
        .into_iter()
        .map(|(dependency, status)| (dependency.to_string(), status))
        .collect();
        let standing = |reference: &Reference| match reference.run.as_str() {
            "live" => Upstream::MayArrive,
            "gone" => Upstream::Gone(GaveUpCause::UpstreamEnded),
            "nowhere" => Upstream::Gone(GaveUpCause::NoSuchRun),
            other => panic!("a satisfied or in-run dependency was asked about: {other}"),
        };
        let waits_on =
            |statuses: &BTreeMap<String, NodeStatus>| waits(&graph, statuses, &cross_dag, standing);
        let gone = vec![
            GaveUpOn {
                dependency: "run:gone#build".into(),
                cause: GaveUpCause::UpstreamEnded,
                consumers: vec!["ship".into()],
            },
            GaveUpOn {
                dependency: "run:nowhere#build".into(),
                cause: GaveUpCause::NoSuchRun,
                consumers: vec!["late".into()],
            },
        ];
        // `wait` waits on a run that has not ended; `own` is held by its own run's work
        // first, so the run it also names is not given up on through it.
        assert_eq!(
            waits_on(&statuses),
            Waits {
                arriving: true,
                gone: gone.clone()
            }
        );
        // Without `wait`, nothing can still arrive.
        let mut without = statuses.clone();
        without.insert("wait".into(), NodeStatus::Done);
        assert_eq!(
            waits_on(&without),
            Waits {
                arriving: false,
                gone
            }
        );
    }

    #[test]
    fn an_unknown_run_has_no_extent_and_no_status() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-crossdag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch root");
        assert_eq!(extent(&root, "nobody"), None);
        assert_eq!(
            settled_status(
                &root,
                &Reference {
                    run: "nobody".into(),
                    node: "build".into()
                }
            ),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
