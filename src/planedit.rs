//! The plan-edit hook: every node a reply introduces or changes, offered — with the task
//! its next dispatch would be given — to the command the run's launch named, before anything
//! of the reply is applied or journalled as an edit.
//!
//! The hook is the engine's rather than a bus validator's because only the engine can
//! compose the task a node will be dispatched with: a validator on the channel sees an
//! envelope's bytes, and an `amend` there is a clause with no task around it. So it runs
//! where the edit is applied — in the live driver's validation of the envelope, or in the
//! replying process when nothing drives the run — and the caller hands it each node's task as
//! [`crate::composition`] composes it for dispatch, from that process's own dispatch inputs:
//! the reference block, the stack, a resumed attempt's notes and the boundary section.
//!
//! Exit `0` passes the node, `1` refuses the whole reply with the hook's stderr as the
//! reason and the first non-empty line of its stdout as the refusal's one-line summary, and
//! anything else — another status, a signal, a command that will not start, or
//! the hook outliving its timeout, whose process tree is then ended — is *could not be
//! judged*, which refuses it too. The caller journals either refusal as `edit-rejected`
//! naming the hook and the node, and answers the sender as it answers any refused reply.

use std::io::{Read, Write};
use std::num::NonZeroU64;
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use std::collections::BTreeMap;

use onetaskgraph_core::Qualified;
use onetaskgraph_plugin_api::{MetadataKey, StatusCategory};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::channel::Command;
use crate::engine::RefusalAccount;
use crate::error::{Error, Result};
use crate::filter::PlanEditHook;
use crate::graph::Graph;
use crate::ledger::{LaunchRecord, RunPaths};
use crate::plan::{Node, NodeKind};
use crate::taskgraph::{QualifiedId, Store};

/// A task as the store answered it.
type StoredTask = onetaskgraph_plugin_api::Task;

/// The schema of the document a plan-edit hook reads on its stdin.
pub(crate) const SCHEMA_VERSION: u32 = 1;

/// How often a running hook is asked whether it has exited.
const POLL: Duration = Duration::from_millis(20);

/// The most of a hook's stderr this build reads; what a refusal carries is bounded again
/// where it becomes one.
const MAX_STDERR_BYTES: u64 = 64 * 1024;

/// The most of a hook's stdout this build reads: the summary a refusal is shown by is its first
/// non-empty line, so nothing past this is ever read for it.
const MAX_STDOUT_BYTES: u64 = 4 * 1024;

/// How long a hook's stdout and stderr are waited for once the hook itself has ended.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// The keys of a `requeue`'s amendment that change what a node is judged against, and so
/// offer it to the hook; a requeue stating none of them changes nothing it reads.
const REQUEUE_KEYS: [&str; 3] = ["task", "steps", "kind"];

/// The node one command introduces or changes in what it is judged against, read from the
/// graph the whole reply leaves behind, or `None` for a command that changes no such node.
///
/// `add` and `retry` introduce one, `amend` moves the bar of one, and a `requeue` is one
/// only where its amendment states `task`, `steps` or `kind`. A `note` — and every op that
/// moves edges, parks, attests or reports — offers nothing.
fn offered<'a>(command: &Command, graph: &'a Graph) -> Option<&'a Node> {
    let id = match command {
        Command::Add { node } | Command::Retry { node, .. } => node.id.as_str(),
        Command::Amend { id, .. } => id.as_str(),
        Command::Requeue { id, amend } => {
            amend
                .as_ref()
                .filter(|amend| REQUEUE_KEYS.iter().any(|key| amend.contains_key(*key)))?;
            id.as_str()
        }
        _ => return None,
    };
    graph.get(id)
}

/// One node, as the hook reads it.
#[derive(Debug, Serialize)]
struct Offered<'a> {
    id: &'a str,
    kind: NodeKind,
    persona: Option<&'a str>,
    agent_graph: Option<&'a str>,
    repo: Option<&'a str>,
    deps: &'a [String],
}

impl<'a> Offered<'a> {
    fn of(node: &'a Node) -> Self {
        Self {
            id: &node.id,
            kind: node.kind,
            persona: node.persona.as_deref(),
            agent_graph: node.agent_graph.as_ref().map(|graph| graph.0.as_str()),
            repo: node.repo.as_deref(),
            deps: &node.deps,
        }
    }
}

/// The task a node will be given, as the hook reads it.
#[derive(Debug, Serialize)]
struct Task {
    title: String,
    body: String,
}

/// Which kind of stored record is under judgment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecordKind {
    /// A task of the plan.
    Task,
    /// The plan's project.
    Project,
    /// One of the plan's outputs: a document filed under its project, rendered from a name the
    /// host registers as a plan output.
    Document,
}

/// The stored record under judgment, by its qualified id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Record {
    pub(crate) kind: RecordKind,
    pub(crate) id: QualifiedId,
}

/// Where a task of the plan stands, by its status category: a cancelled one is withdrawn and is
/// no task of the context at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Standing {
    /// Any category but done and cancelled.
    Open,
    /// The done category.
    Done,
}

/// The plan's project, as the hook reads it beside the record under judgment.
#[derive(Debug, Clone, Serialize)]
struct ContextProject {
    id: QualifiedId,
    title: String,
    body: String,
    metadata: Map<String, Value>,
}

/// One task of the plan, as the hook reads it beside the record under judgment.
#[derive(Debug, Clone, Serialize)]
struct ContextTask {
    id: QualifiedId,
    node: String,
    /// The node's `repo` as the plan composes it at rest — what a document's `node.repo` holds
    /// when this task is the record under judgment — or `None` for a task naming no repository.
    repo: Option<String>,
    title: String,
    body: String,
    status: Standing,
    depends_on: Vec<QualifiedId>,
    metadata: Map<String, Value>,
    amendment: Option<String>,
}

/// One dependency edge between two tasks of the context, from the dependency to its dependent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Edge {
    from: QualifiedId,
    to: QualifiedId,
}

/// The plan as loaded, which every document carries so a hook needs no store read of its own:
/// the project, every task the load keeps that is not withdrawn, and the dependency edges
/// between them — each record's metadata the authored part of it, less every key the
/// write-back owns and the store's attestations.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Context {
    project: ContextProject,
    tasks: Vec<ContextTask>,
    edges: Vec<Edge>,
}

impl Context {
    /// This context without the task of node `replaced`: the plan a `retry` replacing that node
    /// is judged beside, which no longer carries the node it supersedes. Every edge touching that
    /// task goes with it, as a withdrawn task's do; every other task is listed as before.
    fn without(&self, replaced: &str) -> Self {
        let Some(gone) = self
            .tasks
            .iter()
            .find(|task| task.node == replaced)
            .map(|task| task.id.clone())
        else {
            return self.clone();
        };
        Self {
            project: self.project.clone(),
            tasks: self
                .tasks
                .iter()
                .filter(|task| task.id != gone)
                .map(|task| ContextTask {
                    depends_on: task
                        .depends_on
                        .iter()
                        .filter(|dep| **dep != gone)
                        .cloned()
                        .collect(),
                    ..task.clone()
                })
                .collect(),
            edges: self
                .edges
                .iter()
                .filter(|edge| edge.from != gone && edge.to != gone)
                .cloned()
                .collect(),
        }
    }

    /// The context of `read`, the plan `project` loaded as.
    pub(crate) fn of(read: &crate::taskgraph::Read, project: &QualifiedId) -> Self {
        let owned = crate::writeback::writeback_keys();
        let authored = |metadata: &mut dyn Iterator<Item = (&String, &Value)>| {
            metadata
                .filter(|(key, _)| {
                    !owned.task.contains(key.as_str())
                        && !owned.project.contains(key.as_str())
                        && key.as_str() != MetadataKey::ATTESTATIONS_KEY
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<Map<String, Value>>()
        };
        // Withdrawn by its category: a cancelled task — one a person withdrew, which the load
        // leaves out, or one the engine closed itself — is no work of the plan a reviewer reads.
        let kept: BTreeMap<&str, (&Node, &Qualified<StoredTask>)> = read
            .plan
            .tasks
            .iter()
            .filter_map(|node| {
                let task = read.tasks.get(&node.id)?;
                (task.item.status.category != StatusCategory::Cancelled)
                    .then_some((node.id.as_str(), (node, task)))
            })
            .collect();
        let mut tasks = Vec::with_capacity(kept.len());
        let mut edges = Vec::new();
        for node in &read.plan.tasks {
            let Some((node, task)) = kept.get(node.id.as_str()) else {
                continue;
            };
            let id = QualifiedId::from(&task.id);
            let depends_on: Vec<QualifiedId> = node
                .deps
                .iter()
                .filter_map(|dep| kept.get(dep.as_str()))
                .map(|(_, far)| QualifiedId::from(&far.id))
                .collect();
            edges.extend(depends_on.iter().map(|from| Edge {
                from: from.clone(),
                to: id.clone(),
            }));
            tasks.push(ContextTask {
                node: node.id.clone(),
                repo: node.repo.clone(),
                title: task.item.title.clone(),
                body: task.item.content.clone().unwrap_or_default(),
                status: if task.item.status.category == StatusCategory::Done {
                    Standing::Done
                } else {
                    Standing::Open
                },
                depends_on,
                metadata: authored(&mut task.item.metadata.iter()),
                amendment: task
                    .item
                    .metadata
                    .get(&crate::writeback::node_field_key("amendment"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                id,
            });
        }
        Self {
            project: ContextProject {
                id: project.clone(),
                title: read.project_title.clone(),
                body: read.project_content.clone(),
                metadata: authored(&mut read.project_metadata.iter()),
            },
            tasks,
            edges,
        }
    }
}

/// The one document a hook reads on its stdin for one record.
// llmlint: ignore-block[invalid_states_unrepresentable] `op` is `channel::op_of`'s own word
// for the command — or `REVIEW` — produced rather than accepted, exactly as the envelope
// reviewer's `ChangedNode::op` is; an enum here would be a second vocabulary for the same
// words. `run`, `node` and `record` are optional because the contract's one document writes
// every key, `null` where a review has no run, a project no node, or an `add` no stored task:
// an enum per op would serialise another shape than the one hooks read.
#[derive(Debug, Serialize)]
struct Document<'a> {
    schema_version: u32,
    run: Option<&'a str>,
    plan: &'a str,
    op: &'static str,
    node: Option<Offered<'a>>,
    task: Task,
    record: Option<Record>,
    /// The id of the node a `retry` replaces, written on a `retry`'s document alone and omitted
    /// from every other, so theirs are byte for byte what they were before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    replaces: Option<&'a str>,
    context: &'a Context,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl<'a> Document<'a> {
    fn of(
        run: &'a str,
        plan: &'a str,
        op: &'static str,
        node: &'a Node,
        body: String,
        record: Option<Record>,
        context: &'a Context,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            run: Some(run),
            plan,
            op,
            node: Some(Offered::of(node)),
            task: Task {
                title: node
                    .title
                    .clone()
                    .or_else(|| node.task_record.as_ref().map(|record| record.title.clone()))
                    .unwrap_or_default(),
                body,
            },
            record,
            replaces: None,
            context,
        }
    }
}

/// The plan a live edit is judged beside, read from the store as it holds it at the moment of
/// the edit, and the stored task each node of it is carried by.
struct AtTheEdit {
    context: Context,
    records: BTreeMap<String, QualifiedId>,
}

/// Read the plan `launch` names from the store its launch directory configures, or why it could
/// not be read — which leaves the edit unjudged.
fn at_the_edit(launch: &LaunchRecord) -> std::result::Result<AtTheEdit, String> {
    let store = if launch.dir.as_os_str().is_empty() {
        Store::discovered().map_err(|error| error.to_string())?
    } else {
        Store::at(&launch.dir)
    };
    let project: QualifiedId = launch
        .project
        .parse()
        .map_err(|error: Error| error.to_string())?;
    let read = store
        .read_plan(&project)
        .map_err(|load| Error::from(load).to_string())?;
    Ok(AtTheEdit {
        context: Context::of(&read, &project),
        records: read
            .stored
            .iter()
            .map(|(node, stored)| (node.clone(), stored.qualified.clone()))
            .collect(),
    })
}

/// What a hook said about one node.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Exit 0.
    Pass,
    /// Exit 1, with what it wrote.
    Refuse(Said),
    /// Anything else, and why.
    Unjudged(String),
}

/// What a refusing hook wrote, as far as this build reads either stream.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Said {
    /// Its stdout, up to [`MAX_STDOUT_BYTES`].
    stdout: String,
    /// Its stderr, up to [`MAX_STDERR_BYTES`].
    stderr: String,
    /// Whether it wrote more to stderr than [`MAX_STDERR_BYTES`].
    stderr_truncated: bool,
}

/// The first line of `text` that is not blank, trimmed.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// Offer every node a reply's commands introduce or change to the plan-edit hook the run's
/// launch named, once per node, in the order the commands name them — and refuse the whole
/// reply at the first node the hook refuses or could not judge.
///
/// `edited` is the graph the whole reply leaves behind, and `compose` answers the task a
/// node of it would be given by its next dispatch — the caller's, because only the process
/// applying the edit holds what that dispatch is composed from. A launch naming no hook runs
/// nothing and composes nothing.
///
/// # Errors
///
/// The refusal, as [`Error::Refused`] naming the hook and the node, beside the position of the
/// command that named that node and the account its `edit-rejected` records; the caller
/// journals it there.
pub(crate) fn judge(
    paths: &RunPaths,
    launch: &LaunchRecord,
    commands: &[Command],
    edited: &Graph,
    compose: &mut dyn FnMut(&Node) -> Result<String>,
) -> std::result::Result<(), (usize, Error, Box<RefusalAccount>)> {
    let decided = |index: usize, error: Error| {
        let account = Box::new(RefusalAccount::of(&error));
        (index, error, account)
    };
    let Some(hook) = launch.plan_edit_hook.as_ref() else {
        return Ok(());
    };
    let mut seen = std::collections::BTreeSet::new();
    // Read once, at the first node offered: one edit is judged beside one plan.
    let mut plan: Option<std::result::Result<AtTheEdit, String>> = None;
    for (index, command) in commands.iter().enumerate() {
        let Some(node) = offered(command, edited) else {
            continue;
        };
        if !seen.insert(node.id.clone()) {
            continue;
        }
        let op = crate::channel::op_of(command);
        let body = compose(node).map_err(|error| decided(index, error))?;
        let verdict = match plan.get_or_insert_with(|| at_the_edit(launch)) {
            Err(why) => Verdict::Unjudged(format!(
                "the plan it is judged beside could not be read from the store: {why}"
            )),
            Ok(plan) => {
                let record = plan.records.get(&node.id).map(|id| Record {
                    kind: RecordKind::Task,
                    id: id.clone(),
                });
                // A retry is judged beside the plan it leaves: the node it replaces is named,
                // and is no open task beside its own replacement.
                let replaces = match command {
                    Command::Retry { id, .. } => Some(id.as_str()),
                    _ => None,
                };
                let context = replaces.map(|replaced| plan.context.without(replaced));
                let document = serde_json::to_vec(&Document {
                    replaces,
                    ..Document::of(
                        &paths.run,
                        &launch.project,
                        op,
                        node,
                        body,
                        record,
                        context.as_ref().unwrap_or(&plan.context),
                    )
                })
                .map_err(|error| {
                    decided(
                        index,
                        Error::Invalid(format!("node '{}' does not serialize: {error}", node.id)),
                    )
                })?;
                run(hook, &launch.dir, &document)
            }
        };
        let named = hook.command().spelled();
        let of_node = format!("{op} of node '{}'", node.id);
        let (error, account) = match verdict {
            Verdict::Pass => continue,
            Verdict::Refuse(said) => {
                let error = Error::Refused(format!(
                    "{op}: the plan-edit hook `{named}` refused node '{}', so none of this \
                     reply's edits were applied: {}",
                    node.id,
                    words(&said.stderr, SAID_NOTHING)
                ));
                let line = first_line(&said.stdout)
                    .or_else(|| first_line(&said.stderr))
                    .unwrap_or(SAID_NOTHING);
                let account = RefusalAccount {
                    summary: crate::payload::Summary::of(&format!("{of_node}: {line}")),
                    full: said.stderr,
                    truncated: said.stderr_truncated,
                };
                (error, account)
            }
            Verdict::Unjudged(why) => {
                let error = Error::Refused(format!(
                    "{op}: the plan-edit hook `{named}` could not judge node '{}' — {why} — so \
                     it was not judged and none of this reply's edits were applied",
                    node.id
                ));
                let account = RefusalAccount {
                    summary: crate::payload::Summary::of(&format!(
                        "{of_node}: the plan-edit hook could not judge it"
                    )),
                    ..RefusalAccount::of(&error)
                };
                (error, account)
            }
        };
        return Err((index, error, Box::new(account)));
    }
    Ok(())
}

/// The op a review of a stored record is offered under.
pub(crate) const REVIEW: &str = crate::filter::PLAN_EDIT_HOOK_REVIEW_OPS[0];

/// The stored record a review judges.
pub(crate) enum Reviewed<'a> {
    /// A task of the plan, and its node as the plan holds it at rest.
    Task { id: QualifiedId, node: &'a Node },
    /// The plan's project.
    Project { id: QualifiedId },
    /// One of the plan's outputs.
    Document { id: QualifiedId },
}

impl Reviewed<'_> {
    /// The record as a document names it.
    pub(crate) fn record(&self) -> Record {
        match self {
            Self::Task { id, .. } => Record {
                kind: RecordKind::Task,
                id: id.clone(),
            },
            Self::Project { id } => Record {
                kind: RecordKind::Project,
                id: id.clone(),
            },
            Self::Document { id } => Record {
                kind: RecordKind::Document,
                id: id.clone(),
            },
        }
    }
}

/// One stored record offered for review: what `plan review` hands the hook beside the plan.
pub(crate) struct Review<'a> {
    /// The plan's project.
    pub(crate) plan: &'a QualifiedId,
    /// The record under judgment.
    pub(crate) record: Reviewed<'a>,
    /// Its stored title.
    pub(crate) title: String,
    /// Its stored content: what is attested, not a dispatch's composition.
    pub(crate) body: String,
}

/// What a hook said of one record offered for review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Judged {
    /// Exit 0.
    Passed,
    /// Exit 1: the summary a refusal is shown by — its stdout's first non-empty line, else its
    /// stderr's — and the full reason, its stderr.
    Refused { summary: String, full: String },
    /// Anything else, and why.
    Unjudged(String),
}

/// Offer one stored record to the hook for review, under the same timeout, streams and reading
/// of its exit as a live edit, from `dir`.
pub(crate) fn review(
    hook: &PlanEditHook,
    dir: &Path,
    review: Review<'_>,
    context: &Context,
) -> Judged {
    let node = match &review.record {
        Reviewed::Task { node, .. } => Some(Offered::of(node)),
        Reviewed::Project { .. } | Reviewed::Document { .. } => None,
    };
    let document = Document {
        schema_version: SCHEMA_VERSION,
        run: None,
        plan: review.plan.as_str(),
        op: REVIEW,
        node,
        task: Task {
            title: review.title,
            body: review.body,
        },
        record: Some(review.record.record()),
        replaces: None,
        context,
    };
    let document = match serde_json::to_vec(&document) {
        Ok(document) => document,
        Err(error) => return Judged::Unjudged(format!("its document does not serialize: {error}")),
    };
    match run(hook, dir, &document) {
        Verdict::Pass => Judged::Passed,
        Verdict::Refuse(said) => Judged::Refused {
            summary: first_line(&said.stdout)
                .or_else(|| first_line(&said.stderr))
                .unwrap_or(SAID_NOTHING)
                .to_owned(),
            full: said.stderr,
        },
        Verdict::Unjudged(why) => Judged::Unjudged(why),
    }
}

/// Every field a hook's document can carry, at every level, as one document: each optional
/// member present and each list holding one entry. What `onepipeline::filter`'s
/// [`plan_edit_hook_document_fields`](crate::filter::plan_edit_hook_document_fields) declares,
/// serialized from the very types a hook is handed.
pub(crate) fn every_field() -> Value {
    let node = Node {
        id: "node".into(),
        persona: Some("engineer".into()),
        repo: Some("repo".into()),
        deps: vec!["dep".into()],
        ..Node::default()
    };
    let qualified = |id: &str| -> QualifiedId { id.parse().expect("a qualified id") };
    let task = ContextTask {
        id: qualified("source:project/task"),
        node: "node".into(),
        repo: Some("repo".into()),
        title: "title".into(),
        body: "body".into(),
        status: Standing::Open,
        depends_on: vec![qualified("source:project/dep")],
        metadata: Map::new(),
        amendment: Some("amendment".into()),
    };
    let context = Context {
        project: ContextProject {
            id: qualified("source:project"),
            title: "title".into(),
            body: "body".into(),
            metadata: Map::new(),
        },
        tasks: vec![task],
        edges: vec![Edge {
            from: qualified("source:project/dep"),
            to: qualified("source:project/task"),
        }],
    };
    let document = Document {
        replaces: Some("replaced"),
        ..Document::of(
            "run",
            "source:project",
            "amend",
            &node,
            "body".into(),
            Some(Record {
                kind: RecordKind::Task,
                id: qualified("source:project/task"),
            }),
            &context,
        )
    };
    serde_json::to_value(&document).unwrap_or(Value::Null)
}

/// What a refusal says of a hook that refused on neither stream.
const SAID_NOTHING: &str = "it refused and said nothing on stderr";

/// What a hook said, as a refusal carries it: bounded, on one line, and never blank.
fn words(said: &str, otherwise: &str) -> String {
    let mut end = said.len().min(crate::event::MAX_PAYLOAD_TEXT_BYTES);
    while !said.is_char_boundary(end) {
        end -= 1;
    }
    let said = crate::views::one_line(&said[..end]).trim().to_owned();
    if said.is_empty() {
        otherwise.to_owned()
    } else {
        said
    }
}

/// Run the hook over one document: from the launch directory, the document on its stdin,
/// its stdout and stderr kept, and its process tree ended when it outlives its timeout.
fn run(hook: &PlanEditHook, dir: &Path, document: &[u8]) -> Verdict {
    let mut spawning = Process::new(hook.command().program_from(dir));
    spawning
        .args(hook.arguments())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A record from before the launch directory was recorded names none, and the hook
    // starts where this process is.
    if !dir.as_os_str().is_empty() {
        spawning.current_dir(dir);
    }
    // A process the hook leaves behind must not hold this one's own streams open behind it:
    // the sender of a reply reads them to their end. See [`crate::sys::disown_standard_handles`].
    crate::sys::disown_standard_handles();
    let mut child = match spawning.spawn() {
        Ok(child) => child,
        Err(error) => return Verdict::Unjudged(format!("it could not be started: {error}")),
    };
    // On a thread, so a hook that reads nothing cannot block this process on a full pipe.
    let mut stdin = child.stdin.take();
    let owned = document.to_vec();
    let _ = std::thread::Builder::new()
        .name("plan-edit-hook-stdin".to_owned())
        .spawn(move || {
            if let Some(stdin) = stdin.as_mut() {
                // A hook that judged without reading all of it is answering, not failing.
                let _ = stdin.write_all(&owned);
            }
        });
    let stdout = drain(
        child.stdout.take(),
        "plan-edit-hook-stdout",
        MAX_STDOUT_BYTES,
    );
    let stderr = drain(
        child.stderr.take(),
        "plan-edit-hook-stderr",
        MAX_STDERR_BYTES,
    );
    let timeout: NonZeroU64 = hook.timeout_seconds();
    let deadline = crate::hooks::deadline_after(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if deadline.is_none_or(|deadline| Instant::now() < deadline) => {
                std::thread::sleep(POLL);
            }
            waited => {
                let _ = crate::sys::stop(child.id(), crate::sys::Stop::Now);
                let _ = child.kill();
                let _ = child.wait();
                return Verdict::Unjudged(match waited {
                    Ok(_) => format!(
                        "it was still running after its {timeout}-second timeout, so its \
                         process tree was ended"
                    ),
                    Err(error) => format!("it could not be waited for: {error}"),
                });
            }
        }
    };
    // One grace for both streams, so a hook leaving a process behind holding them open costs
    // this side the grace once.
    let grace = Instant::now() + OUTPUT_GRACE;
    let (stdout, _) = stdout.read(grace);
    let (stderr, stderr_truncated) = stderr.read(grace);
    match status.code() {
        Some(0) => Verdict::Pass,
        Some(1) => Verdict::Refuse(Said {
            stdout,
            stderr,
            stderr_truncated,
        }),
        Some(code) => Verdict::Unjudged(format!(
            "it exited {code}{}",
            match words(&stderr, "") {
                said if said.is_empty() => String::new(),
                said => format!(" saying: {said}"),
            }
        )),
        None => Verdict::Unjudged("it was ended by a signal before it answered".to_owned()),
    }
}

/// One of a hook's output streams, read on a thread into a buffer this side shares — so a
/// hook that writes more than a pipe holds is never blocked on it, and what it wrote is still
/// read when a process it left behind holds the pipe open past the grace this side waits.
struct Drained {
    kept: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    overflowed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: std::sync::mpsc::Receiver<()>,
}

/// Start reading `stream` to its end, keeping its first `bound` bytes.
fn drain(stream: Option<impl Read + Send + 'static>, name: &str, bound: u64) -> Drained {
    let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let overflowed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (done_tx, done) = std::sync::mpsc::channel::<()>();
    let (into, over) = (
        std::sync::Arc::clone(&kept),
        std::sync::Arc::clone(&overflowed),
    );
    let bound = usize::try_from(bound).unwrap_or(usize::MAX);
    let _ = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let mut buffer = [0_u8; 8192];
            if let Some(mut stream) = stream {
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let mut kept = into
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let room = bound.saturating_sub(kept.len());
                    if read > room {
                        over.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    kept.extend_from_slice(&buffer[..read.min(room)]);
                }
            }
            let _ = done_tx.send(());
        });
    Drained {
        kept,
        overflowed,
        done,
    }
}

impl Drained {
    /// What was read by `grace`, or by the stream's end if that is sooner, and whether the
    /// stream carried more than its bound.
    fn read(self, grace: Instant) -> (String, bool) {
        let _ = self
            .done
            .recv_timeout(grace.saturating_duration_since(Instant::now()));
        let kept = String::from_utf8_lossy(
            &self
                .kept
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
        .into_owned();
        (
            kept,
            self.overflowed.load(std::sync::atomic::Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind of record a document names is spelled as `onepipeline::filter` declares it, in
    /// its order: the declaration is what the contract test holds the contract to.
    #[test]
    fn every_record_kind_is_one_the_library_declares() {
        let spelled: Vec<Value> = [RecordKind::Task, RecordKind::Project, RecordKind::Document]
            .iter()
            .map(|kind| serde_json::to_value(kind).expect("a kind serializes"))
            .collect();
        assert_eq!(
            Value::Array(spelled),
            serde_json::json!(crate::filter::PLAN_EDIT_HOOK_RECORD_KINDS)
        );
    }

    fn node(id: &str, task: &str) -> Node {
        Node {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some(task.into()),
            ..Node::default()
        }
    }

    fn graph_of(nodes: Vec<Node>) -> Graph {
        let mut graph = Graph::default();
        for node in nodes {
            graph.insert(node);
        }
        graph
    }

    #[test]
    fn a_retrys_context_leaves_out_the_replaced_task_and_every_edge_naming_it() {
        let qualified = |id: &str| -> QualifiedId { id.parse().expect("a qualified id") };
        let task = |node: &str, deps: &[&str]| ContextTask {
            id: qualified(&format!("s:p/{node}")),
            node: node.into(),
            repo: None,
            title: node.into(),
            body: String::new(),
            status: Standing::Open,
            depends_on: deps
                .iter()
                .map(|dep| qualified(&format!("s:p/{dep}")))
                .collect(),
            metadata: Map::new(),
            amendment: None,
        };
        let edge = |from: &str, to: &str| Edge {
            from: qualified(&format!("s:p/{from}")),
            to: qualified(&format!("s:p/{to}")),
        };
        let context = Context {
            project: ContextProject {
                id: qualified("s:p"),
                title: "p".into(),
                body: String::new(),
                metadata: Map::new(),
            },
            tasks: vec![
                task("base", &[]),
                task("broken", &["base"]),
                task("after", &["base", "broken"]),
            ],
            edges: vec![
                edge("base", "broken"),
                edge("base", "after"),
                edge("broken", "after"),
            ],
        };
        let left = context.without("broken");
        let nodes: Vec<&str> = left.tasks.iter().map(|task| task.node.as_str()).collect();
        assert_eq!(nodes, ["base", "after"]);
        assert_eq!(left.tasks[1].depends_on, [qualified("s:p/base")]);
        assert_eq!(left.edges, [edge("base", "after")]);
        // A node the store holds no task for leaves the context as it was.
        let same = context.without("absent");
        assert_eq!(same.tasks.len(), 3);
        assert_eq!(same.edges, context.edges);
    }

    #[test]
    fn only_the_ops_that_change_what_a_node_is_judged_against_offer_it() {
        let graph = graph_of(vec![node("build", "## Acceptance criteria\n- It builds.")]);
        let requeue = |keys: &[&str]| Command::Requeue {
            id: "build".into(),
            amend: Some(
                keys.iter()
                    .map(|key| ((*key).to_owned(), serde_json::json!("x")))
                    .collect(),
            ),
        };
        for key in REQUEUE_KEYS {
            assert!(offered(&requeue(&[key]), &graph).is_some(), "{key}");
        }
        assert!(offered(&requeue(&["max_turns"]), &graph).is_none());
        assert!(offered(
            &Command::Requeue {
                id: "build".into(),
                amend: None
            },
            &graph
        )
        .is_none());
    }
}
