//! Sealed nodes: a node whose resolved dispatch graph is sealed in one oneharness
//! confidentiality domain.
//!
//! A domain is a name and oneharness's policy for it, and this crate decides
//! nothing about what one protects. What lives here is the engine's one reading
//! of **which domain a node is in**: what `oneagentgraph::config::member_domain`
//! answers for every member of the graph the node is dispatched under, composed
//! exactly as a dispatch composes it (`graph::dispatch_sets`). A plan
//! puts a node in a domain with one `onepipeline.sets` entry,
//! `members.<member>.domain=<name>`; the plan itself carries no domain field.
//!
//! Two rules hang off that one answer: a node whose members resolve to
//! different domains is refused where the plan is loaded, and an edit that would
//! move a node between domains — or into or out of one — is refused as
//! `domain-change` (`domain_change`).

use oneharness_core::io::confidentiality::{Domain, LiveArea};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::controls::NodeControls;
use crate::error::{Error, Result};
use crate::plan::{Node, NodeKind, Step};

#[path = "sealed_send.rs"]
pub mod send;

#[path = "sealed_relay.rs"]
pub mod relay;

#[path = "sealed_hold.rs"]
pub(crate) mod hold_reason;

#[path = "sealed_command.rs"]
pub(crate) mod command;

/// The word an edit moving a node between domains is refused with.
pub const DOMAIN_CHANGE: &str = "domain-change";

/// The engine's export kinds, each a sealed node's only way out: `branch`, when its
/// work settles; `question`, an `onepipeline ask`; `proposal`, every other surface or
/// channel write; and `reply`, a reply envelope or human-item answer.
pub const EXPORT_KINDS: [&str; 4] = [
    export::BRANCH,
    export::QUESTION,
    export::PROPOSAL,
    export::REPLY,
];

/// What a `branch` export carries: the screened candidate's diff against its base,
/// the paths that diff touches, and where its base can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BranchExport {
    /// The node's title.
    pub title: String,
    /// The diff of the base commit to the candidate tree.
    pub diff: String,
    /// Every path that diff touches.
    pub paths: Vec<String>,
    /// Where the base the diff is against can be read.
    pub base: BranchBase,
}

/// Where a `branch` export's base can be read: `git -C <checkout> show <commit>:<path>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BranchBase {
    /// The absolute path of the shared execution checkout.
    pub checkout: String,
    /// The base commit id.
    pub commit: String,
}

/// What a `question` export carries: the asked text, and what it is about — the
/// asker's `--about`, omitted when none was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionExport {
    /// The question.
    pub text: String,
    /// What it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}

/// What a `proposal` export carries: its title where the write has one, and its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalExport {
    /// Its title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its text.
    pub text: String,
}

/// What a `reply` export carries: the complete value the engine will append, as it
/// parsed it — a reply envelope, one human-item action, or an `answer-batch`'s
/// actions, one per entry — and serializes again for what it appends, so a field
/// of either type is exported because it is part of the value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum ReplyExport {
    /// `onepipeline reply`: the envelope.
    Envelope {
        /// The envelope, every command with every key and value.
        envelope: crate::channel::Reply,
    },
    /// A human-item write: the action.
    Action {
        /// The action, every caller-supplied field.
        action: Box<crate::human_items::HumanItemAction>,
    },
    /// An `answer-batch`: each entry as the answer it is, all exported at once.
    Actions {
        /// One `answer` per entry, in the batch's order.
        actions: Vec<crate::human_items::HumanItemAction>,
    },
}

/// One request a sealed process spooled for the relay: `<spool>/in/<id>.json`,
/// written by rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayRequest {
    /// The verb, one the relay admits.
    pub verb: RelayVerb,
    /// Its arguments, after the verb.
    pub args: Vec<String>,
    /// What it read on stdin.
    pub stdin: String,
}

/// The relay's answer to one spooled request: `<spool>/out/<id>.json`, written by
/// rename, which the waiting process exits with as a direct call would.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayResponse {
    /// The exit code.
    pub exit: i32,
    /// What it printed on stdout.
    pub stdout: String,
    /// What it printed on stderr.
    pub stderr: String,
}

/// The verbs the relay admits.
pub const RELAY_VERBS: [&str; 4] = ["ask", "surface", "decline-ruling", "reply"];

/// The variable naming, in the relay's own environment, the absolute path of the
/// command a `follow-up-draft` request runs. Unset, the request is refused.
pub const RELAY_FOLLOW_UP_DRAFT_ENV: &str = "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT";

/// The variable a relayed `follow-up-draft` command is started with, set to `1`.
pub const RELAYED_ENV: &str = "ONEPIPELINE_RELAYED";

/// The refusal word of a `follow-up-draft` request to a relay whose environment
/// names no command for it.
pub const FOLLOW_UP_DRAFT_UNCONFIGURED: &str = "follow-up-draft-unconfigured";

/// A verb the relay admits: one of [`RELAY_VERBS`], the human-item verbs, or a
/// sealed process's `follow-up-draft`, which no command line of this binary spells.
/// A request naming any other does not parse, and is answered refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RelayVerb {
    /// `ask`.
    Ask,
    /// `surface`.
    Surface,
    /// `decline-ruling`.
    DeclineRuling,
    /// `reply`.
    Reply,
    /// `human-items`, with its own subcommand among the arguments.
    HumanItems,
    /// `follow-up-draft`: run the command [`RELAY_FOLLOW_UP_DRAFT_ENV`] names with
    /// the request's arguments and input, never parsed here.
    FollowUpDraft,
}

impl RelayVerb {
    /// The verb as a command line spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => RELAY_VERBS[0],
            Self::Surface => RELAY_VERBS[1],
            Self::DeclineRuling => RELAY_VERBS[2],
            Self::Reply => RELAY_VERBS[3],
            Self::HumanItems => "human-items",
            Self::FollowUpDraft => "follow-up-draft",
        }
    }

    /// The verb `word` names, where the relay admits it.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(word.to_owned())).ok()
    }
}

/// The domain one dispatch graph's members resolve to: `Some` naming the one
/// domain every member is sealed in, `None` when none is. Each member's domain is
/// oneagentgraph's own answer (`member_domain`), read against the directory of the
/// graph document `graph_ref` names, as its run reads it.
///
/// # Errors
///
/// oneagentgraph's own refusal of a member that cannot be held to one domain,
/// and [`Error::Invalid`] naming every member when they resolve to different
/// domains.
pub(crate) fn graph_domain(
    graph: &oneagentgraph::config::GraphConfig,
    graph_ref: &str,
    context: &str,
) -> Result<Option<String>> {
    let each = oneagentgraph::sealed::validate(graph, graph_dir(graph_ref).as_deref())
        .map_err(|why| Error::Invalid(format!("{context}: {why}")))?
        .into_iter()
        .map(|(member, domain)| (member, domain.map(|name| name.to_string())))
        .collect();
    one_of(each, context)
}

/// The directory a local graph document `graph_ref` sits in, against which its
/// members' relative configurations resolve; `None` for a remote one.
fn graph_dir(graph_ref: &str) -> Option<std::path::PathBuf> {
    let reference = oneagentgraph::config::ConfigRef(graph_ref.to_owned());
    if oneagentgraph::resolve::is_remote(&reference) {
        return None;
    }
    oneagentgraph::resolve::local_path(&reference, None)
        .parent()
        .map(std::path::Path::to_path_buf)
}

/// The one domain `each` names, or the refusal naming each member's.
fn one_of(each: Vec<(String, Option<String>)>, context: &str) -> Result<Option<String>> {
    let mut domains = each.iter().map(|(_, domain)| domain);
    let first = domains.next().cloned().flatten();
    if domains.all(|domain| domain.as_ref() == first.as_ref()) {
        return Ok(first);
    }
    let named: Vec<String> = each
        .iter()
        .map(|(member, domain)| format!("{member}={}", domain.as_deref().unwrap_or("none")))
        .collect();
    Err(Error::Invalid(format!(
        "{context}: members resolve to different domains ({}) — a node is sealed in one \
         domain, or none of its members is",
        named.join(" ")
    )))
}

/// The domain `node` is dispatched in, under `default_graph` and the run's
/// node-scope overrides `run_sets`.
///
/// Each agent step of a stepped node is a dispatch of its own, and every one of
/// them is held to the same domain. A node that dispatches no agent — `kind:
/// human`, `kind: command`, `expects_no_diff` — is in none. A graph that cannot
/// be resolved with no override touching it answers `None`: it is the graph as
/// shipped, and oneagentgraph refuses it in its own words at launch, as it did
/// before domains existed.
///
/// # Errors
///
/// A dispatch whose members resolve to different domains, a stepped node whose
/// steps do, and a member oneagentgraph cannot hold to one domain.
pub(crate) fn node_domain(
    node: &Node,
    default_graph: &str,
    run_sets: &[String],
) -> Result<Option<String>> {
    if matches!(node.kind, NodeKind::Human | NodeKind::Command) || node.expects_no_diff {
        return Ok(None);
    }
    let of = |step: Option<&Step>| -> Result<Option<String>> {
        let (graph, persona, controls, context) = match step {
            Some(step) => (
                step.agent_graph
                    .as_ref()
                    .or(node.agent_graph.as_ref())
                    .map_or(default_graph, |r| r.0.as_str()),
                step.persona.as_deref(),
                NodeControls::of_step_in(node, step).map_err(Error::Invalid)?,
                format!("node '{}' step '{}'", node.id, step.id),
            ),
            None => (
                node.agent_graph
                    .as_ref()
                    .map_or(default_graph, |r| r.0.as_str()),
                node.persona.as_deref(),
                NodeControls::of_node(node).map_err(Error::Invalid)?,
                format!("node '{}'", node.id),
            ),
        };
        let sets = crate::graph::dispatch_sets(run_sets, persona, &controls, &node.sets)?;
        let resolved = match crate::graph::validate_graph_sets(graph, &sets, &context) {
            Ok(resolved) => resolved,
            // The graph as shipped: oneagentgraph's to refuse at launch.
            Err(_) if run_sets.is_empty() && node.sets.is_empty() => return Ok(None),
            Err(why) => return Err(why),
        };
        graph_domain(&resolved, graph, &context)
    };
    match &node.steps {
        Some(steps) => {
            let each = steps
                .iter()
                .filter(|step| step.kind == NodeKind::Agent && !step.expects_no_diff)
                .map(|step| of(Some(step)).map(|domain| (step.id.clone(), domain)))
                .collect::<Result<Vec<_>>>()?;
            if each.is_empty() {
                return Ok(None);
            }
            one_of(each, &format!("node '{}' steps", node.id))
        }
        None => of(None),
    }
}

/// The refusal an edit moving `node` from `old` to `new` earns, or `None` when
/// its domain is unchanged.
pub(crate) fn domain_change(node: &str, old: Option<&str>, new: Option<&str>) -> Option<Error> {
    (old != new).then(|| {
        Error::Refused(format!(
            "{DOMAIN_CHANGE}: {node} {} -> {}",
            old.unwrap_or("none"),
            new.unwrap_or("none")
        ))
    })
}

/// The variable a sealed dispatch's child is told its relay spool by.
pub const RELAY_SPOOL_ENV: &str = "ONEPIPELINE_RELAY_SPOOL";

/// The directory, inside a dispatch's live area, its relay spool is.
pub(crate) const RELAY_DIR: &str = "relay";

/// The live area id a dispatch keyed `key` (`<run>/<node>/<attempt>`) opens:
/// the first 16 lowercase hex characters of the key's sha256, one sealed path
/// component short enough for the area's `tmp` to stay inside the unix-socket
/// address budget a sealed harness's sandbox binds under.
pub fn live_id(key: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(key.as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The key a dispatch's live area is recorded under: `<run>/<node>/<attempt>`.
pub fn live_key(run: &str, node: &str, attempt: u64) -> String {
    format!("{run}/{node}/{attempt}")
}

/// Domain `name` as the sealed members of `graph` — read from `graph_ref` — declare
/// it: the worker side's own oneharness configuration of the first member sealed in
/// it, layered as oneharness layers a run's, which is where oneagentgraph opens the
/// same domain from.
///
/// # Errors
///
/// [`Error::Invalid`] naming the domain and oneharness's own classification —
/// never a path or a key — when no member's configuration declares it, it cannot
/// be read, or the domain's key is unavailable.
pub(crate) fn domain_for(
    graph_ref: &str,
    graph: &oneagentgraph::config::GraphConfig,
    name: &str,
) -> Result<(Domain, std::path::PathBuf)> {
    use oneagentgraph::config::Member;
    let refused = |kind: &str| Error::Invalid(format!("domain '{name}' cannot be used: {kind}"));
    let graph_dir = graph_dir(graph_ref);
    let domains = oneagentgraph::sealed::validate(graph, graph_dir.as_deref())
        .map_err(|why| refused(&why.to_string()))?;
    let worker = graph
        .members
        .iter()
        .filter(|(member, _)| {
            domains
                .get(*member)
                .and_then(Option::as_ref)
                .is_some_and(|domain| &**domain == name)
        })
        .map(|(_, member)| match member {
            Member::Oneharness(member) => member.oneharness_config.clone(),
            Member::Onejudge(member) => member.agent.oneharness_config.clone(),
        })
        .next()
        .ok_or_else(|| refused("no sealed member names a configuration"))?;
    let path = oneagentgraph::resolve::local_path(&worker, graph_dir.as_deref());
    let start = path.parent().map_or_else(
        || std::path::PathBuf::from("."),
        std::path::Path::to_path_buf,
    );
    let mut config = oneharness_core::io::config::load(std::slice::from_ref(&path), false, &start)
        .map_err(|why| refused(&format!("its oneharness configuration: {why}")))?
        .config;
    config.domain = Some(name.to_owned());
    let domain = Domain::from_config(&config)
        .map_err(|why| refused(&why.to_string()))?
        .ok_or_else(|| refused("undeclared"))?;
    domain.store().map_err(|why| refused(&why.to_string()))?;
    Ok((domain, path))
}

/// One sealed dispatch's place in its domain: the live area it opened and
/// what it was opened for.
pub(crate) struct Live {
    /// The domain's name.
    pub(crate) name: String,
    /// The domain, as [`domain_for`] read it.
    pub(crate) domain: Domain,
    /// The open live area.
    pub(crate) area: LiveArea,
    /// `<run>/<node>/<attempt>`.
    pub(crate) key: String,
    /// The sealed member's own configuration the domain was opened from.
    pub(crate) config: std::path::PathBuf,
    /// The area's id, [`live_id`] of `key`.
    pub(crate) id: String,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live")
            .field("name", &self.name)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Live {
    /// Where a sealed session's plaintext is placed.
    pub(crate) fn work_dir(&self) -> std::path::PathBuf {
        self.area.work_dir()
    }

    /// Where this dispatch's relay spool is.
    pub(crate) fn spool(&self) -> std::path::PathBuf {
        self.area.path().join(RELAY_DIR)
    }

    /// What every process this dispatch starts is started with: the area's own
    /// `child_env()` and the relay spool.
    pub(crate) fn child_env(&self) -> Vec<(String, String)> {
        let mut env = self.area.child_env();
        env.push((
            RELAY_SPOOL_ENV.to_owned(),
            self.spool().display().to_string(),
        ));
        env.push((
            send::CONFIG_ENV.to_owned(),
            self.config.display().to_string(),
        ));
        env
    }

    /// What a process the engine starts for node `node` of run `run`, outside the harness's
    /// sandbox, is started with: the area's own `child_env()`, which names the domain, the
    /// configuration the domain is opened from, and the run and node where there are any.
    pub(crate) fn unsandboxed_env(
        &self,
        run: Option<&str>,
        node: Option<&str>,
    ) -> Vec<(String, String)> {
        let mut env = self.area.child_env();
        env.push((
            send::CONFIG_ENV.to_owned(),
            self.config.display().to_string(),
        ));
        env.push((send::DOMAIN_ENV.to_owned(), self.name.clone()));
        if let Some(run) = run {
            env.push((crate::agentgraph::RUN_ID_ENV.to_owned(), run.to_owned()));
        }
        if let Some(node) = node {
            env.push((crate::dispatchenv::NODE_ID_ENV.to_owned(), node.to_owned()));
        }
        env
    }

    /// The sealed history ids this area's runs wrote.
    pub(crate) fn history_ids(&self) -> Vec<String> {
        self.area.history_ids().unwrap_or_default()
    }
}

type Registry = std::collections::BTreeMap<(String, String), std::sync::Arc<Live>>;

/// The live areas this process holds open, by run and node.
fn registry() -> std::sync::MutexGuard<'static, Registry> {
    static OPEN: std::sync::OnceLock<std::sync::Mutex<Registry>> = std::sync::OnceLock::new();
    OPEN.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The live area node `node` of run `run` dispatches attempt `attempt` in,
/// sealed in domain `name`: the one an earlier dispatch of the same attempt —
/// an earlier step — opened, else one opened now.
///
/// # Errors
///
/// `domain`'s refusals, and the area that could not be opened.
pub(crate) fn enter(
    run: &str,
    node: &str,
    attempt: u64,
    name: &str,
    domain: impl FnOnce() -> Result<(Domain, std::path::PathBuf)>,
) -> Result<std::sync::Arc<Live>> {
    let key = live_key(run, node, attempt);
    if let Some(open) = registry().get(&(run.to_owned(), node.to_owned())) {
        if open.key == key && open.name == name {
            return Ok(open.clone());
        }
    }
    // An earlier attempt's area, still held: closed before the next opens.
    leave(run, node);
    let (domain, config) = domain()?;
    let id = live_id(&key);
    let area = domain
        .open_live(&id)
        .map_err(|why| Error::Invalid(format!("domain '{name}' cannot open a live area: {why}")))?;
    let live = std::sync::Arc::new(Live {
        name: name.to_owned(),
        domain,
        area,
        key,
        config,
        id,
    });
    if std::fs::create_dir_all(live.spool().join("in")).is_err()
        || std::fs::create_dir_all(live.spool().join("out")).is_err()
    {
        return Err(Error::Invalid(format!(
            "domain '{name}' cannot hold a relay spool in its live area"
        )));
    }
    registry().insert((run.to_owned(), node.to_owned()), live.clone());
    Ok(live)
}

/// Place a sealed dispatch's session request in its live area: plaintext under the
/// area's `work` directory, continued from the sealed branch bundle an earlier attempt
/// of the node left in the domain store when there is one.
///
/// # Errors
///
/// The held bundle that could not be read back out of the domain store.
pub(crate) fn place(
    request: &mut onevcs::SessionRequest,
    live: &Live,
    labels: &crate::event::Labels,
) -> Result<()> {
    request.placement = onevcs::Placement::Sealed {
        root: live.work_dir(),
    };
    // A sealed session is never cut into a shared pooled worktree.
    request.worktree_of = None;
    if let (Some(run), Some(node)) = (labels.run_id.as_deref(), labels.node.as_deref()) {
        if let Some(bundle) = held::restore(live, run, node)? {
            request.resume_bundle = Some(bundle);
            request.branch_name = None;
        }
    }
    Ok(())
}

/// The settlement word of a sealed node whose `branch` export failed: its branch is
/// held in the domain store until a cleared person acts.
pub const EXPORT_HELD: &str = "export-held";

/// Hold a sealed node's branch after its export failed with `verdict`: close its
/// session unreleased, keep the bundle in the domain store and remove the plaintext,
/// raise the text-free item, and answer the `export-held` settlement.
pub(crate) fn hold(
    paths: &crate::ledger::RunPaths,
    node: &crate::plan::Node,
    live: &Live,
    token: &onevcs::SessionToken,
    verdict: &export::Verdict,
    held_by: Vec<hold_reason::HeldBy>,
    history_ids: Vec<String>,
) -> crate::lifecycle::SealedCloseout {
    use crate::graph::NodeStatus;
    use crate::lifecycle::SealedCloseout;
    let settle = |outcome: &str| {
        SealedCloseout::Settled(Box::new(crate::engine::Settlement::plain(
            &node.id,
            NodeStatus::Failed,
            Some(outcome),
        )))
    };
    // Held, the node waits on its item: blocked, its run open, until a cleared
    // person completes it and the branch is exported again.
    let held = |held_by| {
        SealedCloseout::Settled(Box::new(crate::engine::Settlement {
            held_by,
            ..crate::engine::Settlement::plain(&node.id, NodeStatus::Waiting, Some(EXPORT_HELD))
        }))
    };
    let bundle = match crate::vcs::session_close(token) {
        Ok(closed) => closed.sealed_bundle,
        Err(_) => None,
    };
    let Some(bundle) = bundle else {
        return settle(crate::engine::INFRASTRUCTURE_FAILURE);
    };
    let kept = match held::keep(live, &paths.run, &node.id, &bundle, history_ids, held_by) {
        Ok(kept) => kept,
        Err(_) => return settle(crate::engine::INFRASTRUCTURE_FAILURE),
    };
    if let Err(why) = item::raise(
        paths,
        &node.id,
        &live.name,
        export::Kind::Branch,
        verdict,
        &kept.held_by,
        &kept.history_ids,
    ) {
        eprintln!(
            "onepipeline: node '{}' is held in domain '{}' and its item could not be raised: \
             {why}",
            node.id, live.name
        );
    }
    held(kept.held_by)
}

/// Whether node `node`, at `status`, is held `export-held` and its latest
/// text-free item has been completed or answered. A branch held because the host's
/// configuration did not read may have raised none, that configuration being what turns
/// human items on, so it is owed its re-export once the configuration reads.
fn owed(
    paths: &crate::ledger::RunPaths,
    state: &crate::projection::RunState,
    node: &str,
    status: crate::graph::NodeStatus,
) -> bool {
    use crate::human_items::HumanItemState;
    if status != crate::graph::NodeStatus::Waiting
        || state.outcomes.get(node).map(String::as_str) != Some(EXPORT_HELD)
    {
        return false;
    }
    let Some(held) = held::read(&paths.run, node) else {
        return false;
    };
    match crate::human_items::runtime::sealed_item_state(paths, node) {
        Some(state) => matches!(state, HumanItemState::Completed | HumanItemState::Answered),
        None => {
            held.held_by
                .contains(&hold_reason::HeldBy::SealedExportCommand {
                    ending: hold_reason::ExportCommandEnding::Misconfigured,
                })
                && command::configured(paths).is_ok()
        }
    }
}

/// Whether any held sealed branch of the run is owed its re-export.
pub(crate) fn release_owed(
    paths: &crate::ledger::RunPaths,
    state: &crate::checkpoint::Projected,
) -> bool {
    state
        .statuses()
        .iter()
        .any(|(node, status)| owed(paths, state, node, *status))
}

/// Hand back to the queue every node held `export-held` whose latest text-free
/// item a cleared person has completed or answered: journalled `node-requeued` with
/// the reason `export-released`, so its next attempt restores the held bundle and
/// exports it again. Answers whether any was.
///
/// # Errors
///
/// The journal that could not be written.
pub(crate) fn release_held(
    paths: &crate::ledger::RunPaths,
    journal: &mut crate::journal::Journal,
    state: &mut crate::checkpoint::Projected,
    statuses: &std::collections::BTreeMap<String, crate::graph::NodeStatus>,
) -> Result<bool> {
    let mut released = false;
    for (node, status) in statuses {
        if !owed(paths, state, node, *status) {
            continue;
        }
        journal.emit(
            crate::journal::PipelineKind::NodeRequeued,
            crate::journal::labels(&paths.run, Some(node)),
            crate::journal::payload(&[
                ("reason", serde_json::json!("export-released")),
                (
                    "detail",
                    serde_json::json!("its held branch is exported again"),
                ),
            ]),
        )?;
        state.recorded.remove(node);
        released = true;
    }
    Ok(released)
}

/// The sealed nodes whose released branch this process is publishing, by run and
/// node, with the released commit: their drafter reads the exported branch alone.
fn released_set(
) -> std::sync::MutexGuard<'static, std::collections::BTreeMap<(String, String), String>> {
    static RELEASED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<(String, String), String>>,
    > = std::sync::OnceLock::new();
    RELEASED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Record that node `node` of run `run` released `commit` and publishes it now.
pub(crate) fn released(run: &str, node: &str, commit: &str) {
    released_set().insert((run.to_owned(), node.to_owned()), commit.to_owned());
}

/// The commit node `node` of run `run` released, when it is a sealed node publishing.
pub(crate) fn released_commit(run: &str, node: &str) -> Option<String> {
    released_set()
        .get(&(run.to_owned(), node.to_owned()))
        .cloned()
}

/// The task a sealed node's drafter is given: the out-of-band drafting task over the
/// one released commit, its branch and its base, read in `worktree`.
pub(crate) fn drafting_task(
    worktree: &std::path::Path,
    commit: &str,
    node: &crate::plan::Node,
) -> String {
    let read = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let branch = read(&["symbolic-ref", "--short", "HEAD"]).unwrap_or_else(|| node.id.clone());
    let base = read(&["rev-parse", &format!("{commit}^")]).unwrap_or_default();
    let message = read(&["log", "-1", "--format=%B", commit])
        .unwrap_or_else(|| node.title.clone().unwrap_or_default());
    crate::lifecycle::out_of_band_drafting_task(&branch, &base, &message)
}

/// Forget that node `node` of run `run` is publishing a released branch.
pub(crate) fn published(run: &str, node: &str) {
    released_set().remove(&(run.to_owned(), node.to_owned()));
}

/// Stamp a `node-dispatched` payload with the node's domain and its live area — the
/// key `<run>/<node>/<attempt>` and the area's id — when the node is sealed.
pub(crate) fn stamp_dispatch(
    payload: &mut serde_json::Map<String, serde_json::Value>,
    paths: &crate::ledger::RunPaths,
    launch: &crate::ledger::LaunchRecord,
    state: &crate::checkpoint::Projected,
    node: &Node,
) {
    let run_sets = state
        .run_node_sets
        .clone()
        .unwrap_or_else(|| launch.node_sets.clone());
    let Ok(Some(domain)) = node_domain(node, &launch.node_graph, &run_sets) else {
        return;
    };
    let attempt = payload
        .get("attempt")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    let key = live_key(&paths.run, &node.id, attempt);
    payload.insert("domain".into(), serde_json::json!(domain));
    payload.insert(
        "live_area".into(),
        serde_json::json!({"key": key, "id": live_id(&key)}),
    );
}

/// What a run records of one sealed node's sessions: its domain, the sealed
/// configuration the domain is opened from, and every sealed history id its
/// attempts wrote — references and ids, never content.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sessions {
    pub(crate) domain: String,
    pub(crate) config: std::path::PathBuf,
    pub(crate) history_ids: Vec<String>,
}

/// Whether `node` names one file directly under the run's `sealed/` directory:
/// a node id a caller hands in never reaches a path outside it.
fn one_component(node: &str) -> bool {
    !node.is_empty() && node != "." && node != ".." && !node.contains(['/', '\\', ':', '\0'])
}

fn sessions_file(paths: &crate::ledger::RunPaths, node: &str) -> std::path::PathBuf {
    paths
        .dir
        .join("sealed")
        .join(format!("{node}.sessions.json"))
}

/// The sealed sessions node `node` of the run at `paths` recorded, if it is sealed.
pub(crate) fn sessions_of(paths: &crate::ledger::RunPaths, node: &str) -> Option<Sessions> {
    if !one_component(node) {
        return None;
    }
    let text = std::fs::read_to_string(sessions_file(paths, node)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Every sealed node of the run at `paths` and its sessions, by node.
pub(crate) fn all_sessions(
    paths: &crate::ledger::RunPaths,
) -> std::collections::BTreeMap<String, Sessions> {
    std::fs::read_dir(paths.dir.join("sealed"))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let node = name.strip_suffix(".sessions.json")?.to_owned();
                    let sessions = sessions_of(paths, &node)?;
                    Some((node, sessions))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Add the sessions node `node`'s open live area wrote to its run's record.
pub(crate) fn record_sessions(paths: &crate::ledger::RunPaths, node: &str) {
    let Some(live) = current(&paths.run, node) else {
        return;
    };
    let mut sessions = sessions_of(paths, node).unwrap_or_else(|| Sessions {
        domain: live.name.clone(),
        config: live.config.clone(),
        history_ids: Vec::new(),
    });
    for id in live.history_ids() {
        if !sessions.history_ids.contains(&id) {
            sessions.history_ids.push(id);
        }
    }
    let path = sessions_file(paths, node);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&sessions) {
        let _ = std::fs::write(path, text);
    }
}

/// The live area node `node` of run `run` holds open, if it holds one.
pub(crate) fn current(run: &str, node: &str) -> Option<std::sync::Arc<Live>> {
    registry().get(&(run.to_owned(), node.to_owned())).cloned()
}

/// Close the live area node `node` of run `run` holds, removing its plaintext.
/// Answers whether one was held.
pub(crate) fn leave(run: &str, node: &str) -> bool {
    let Some(live) = registry().remove(&(run.to_owned(), node.to_owned())) else {
        return false;
    };
    match std::sync::Arc::try_unwrap(live) {
        Ok(live) => {
            if live.area.close().is_err() {
                eprintln!(
                    "onepipeline: the live area of a node sealed in domain '{}' did not close \
                     cleanly",
                    live.name
                );
            }
        }
        // Still borrowed by a dispatch thread: removed by path, which is what
        // closing it does after sealing its shared files back.
        Err(live) => {
            let _ = std::fs::remove_dir_all(live.area.path());
        }
    }
    true
}

/// A sealed node's branch held after its `branch` export failed: its bundle is kept
/// in the domain store and the plaintext removed, and the run keeps only the
/// reference naming it and the sealed history ids its content came from.
pub(crate) mod held {
    use super::{Live, Result};
    use crate::error::Error;
    use serde::{Deserialize, Serialize};

    /// The store kind a held branch's bundle is kept under.
    const KIND: &str = "onepipeline-held";

    /// The reader every engine read of the domain store is audited under.
    pub(crate) const READER: &str = "onepipeline";

    /// What the run records of one held branch: references and ids, never content.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Held {
        /// The domain the node is sealed in.
        pub(crate) domain: String,
        /// The domain store reference holding the bundle.
        pub(crate) bundle: oneharness_core::io::confidentiality::SealedRef,
        /// The sealed sessions the held branch's content came from.
        pub(crate) history_ids: Vec<String>,
        /// The checks that held it, in closed words and counts. Omitted when empty: the
        /// engine refused the export itself, or an earlier build wrote the record.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub(crate) held_by: Vec<super::hold_reason::HeldBy>,
    }

    fn file(run: &str, node: &str) -> std::path::PathBuf {
        crate::ledger::RunPaths::under(&crate::ledger::runs_root(), run)
            .dir
            .join("sealed")
            .join(format!("{node}.held.json"))
    }

    /// The branch node `node` of run `run` holds, if it holds one.
    pub(crate) fn read(run: &str, node: &str) -> Option<Held> {
        if !super::one_component(node) {
            return None;
        }
        let text = std::fs::read_to_string(file(run, node)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Keep `bundle` in `live`'s domain store as node `node`'s held branch, remove the
    /// plaintext bundle, and record the reference with `history_ids` and `held_by`.
    ///
    /// # Errors
    ///
    /// The bundle that could not be read or kept, or the record that could not be
    /// written. The plaintext bundle is removed either way.
    pub(crate) fn keep(
        live: &Live,
        run: &str,
        node: &str,
        bundle: &std::path::Path,
        history_ids: Vec<String>,
        held_by: Vec<super::hold_reason::HeldBy>,
    ) -> Result<Held> {
        let bytes = std::fs::read(bundle);
        let _ = std::fs::remove_file(bundle);
        let bytes = bytes.map_err(|_| {
            Error::Invalid(format!(
                "node '{node}': its sealed bundle could not be read"
            ))
        })?;
        let store = live
            .domain
            .store()
            .map_err(|why| Error::Invalid(format!("node '{node}': {why}")))?;
        let reference = store
            .put(
                KIND,
                &format!("{}-{}", live.id, crate::sys::now_millis()),
                &bytes,
            )
            .map_err(|why| Error::Invalid(format!("node '{node}': {why}")))?;
        let held = Held {
            domain: live.name.clone(),
            bundle: reference,
            history_ids,
            held_by,
        };
        let path = file(run, node);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|why| {
                Error::Invalid(format!("node '{node}': its held branch record: {why}"))
            })?;
        }
        let text = serde_json::to_string(&held).map_err(|why| Error::Invalid(why.to_string()))?;
        std::fs::write(&path, text).map_err(|why| {
            Error::Invalid(format!("node '{node}': its held branch record: {why}"))
        })?;
        Ok(held)
    }

    /// The held branch of node `node`, decrypted into `live` as a bundle a sealed
    /// session can be resumed from — or `None` when it holds none.
    ///
    /// # Errors
    ///
    /// The store that refused the read, or the bundle that could not be written.
    pub(crate) fn restore(
        live: &Live,
        run: &str,
        node: &str,
    ) -> Result<Option<std::path::PathBuf>> {
        let Some(held) = read(run, node) else {
            return Ok(None);
        };
        let refused =
            |why: String| Error::Invalid(format!("node '{node}': its held branch: {why}"));
        let reference = held.bundle;
        let bytes = live
            .domain
            .store()
            .and_then(|store| store.get(&reference, READER))
            .map_err(|why| refused(why.to_string()))?;
        let path = live.area.path().join("held.bundle");
        std::fs::write(&path, bytes).map_err(|why| refused(why.to_string()))?;
        Ok(Some(path))
    }

    /// Forget node `node`'s held branch: it was published, retried or dropped.
    pub(crate) fn forget(run: &str, node: &str) {
        let _ = std::fs::remove_file(file(run, node));
    }
}

/// The export path: every outbound item from a sealed node goes through its
/// domain's `Domain::export`, and only a `pass` leaves.
pub mod export {
    use super::command::Stopped;
    use super::hold_reason::{self, HeldBy};
    use super::Result;
    use crate::error::Error;
    use oneharness_core::io::confidentiality::{
        CheckVerdict, Domain, ExportOutcome, ExportRequest,
    };
    use serde_json::Value;
    use std::path::{Path, PathBuf};

    /// A sealed node's work, when it settles.
    pub const BRANCH: &str = "branch";
    /// An `onepipeline ask` from a sealed process.
    pub const QUESTION: &str = "question";
    /// Every other surface or channel write a sealed process raises.
    pub const PROPOSAL: &str = "proposal";
    /// A reply envelope or human-item answer from a sealed process.
    pub const REPLY: &str = "reply";

    /// The reason a branch whose candidate changes a binary path fails, before any
    /// check runs: a diff carries no binary bytes, so no check could screen it.
    pub const BINARY_UNSCREENED: &str = "binary-unscreened";

    /// One of the engine's export kinds, [`super::EXPORT_KINDS`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind {
        /// [`BRANCH`].
        Branch,
        /// [`QUESTION`].
        Question,
        /// [`PROPOSAL`].
        Proposal,
        /// [`REPLY`].
        Reply,
    }

    impl Kind {
        /// The kind's word, as its domain's checks are declared under.
        #[must_use]
        pub fn word(self) -> &'static str {
            match self {
                Self::Branch => BRANCH,
                Self::Question => QUESTION,
                Self::Proposal => PROPOSAL,
                Self::Reply => REPLY,
            }
        }
    }

    /// Why an export failed where the engine, not a check, decided it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Refusal {
        /// The domain declares no check for the kind, so it fails closed.
        NoCheck,
        /// The domain could not answer, so it fails closed.
        DomainError,
        /// The candidate changes a binary path no check could screen.
        BinaryUnscreened,
        /// The worktree kept changing after each screened candidate.
        CandidateChanged,
    }

    impl Refusal {
        /// The word a text-free item names.
        #[must_use]
        pub fn word(self) -> &'static str {
            match self {
                Self::NoCheck => "no-check",
                Self::DomainError => "domain-error",
                Self::BinaryUnscreened => BINARY_UNSCREENED,
                Self::CandidateChanged => "candidate-changed",
            }
        }
    }

    /// How one export came out: `pass`, or `fail` with the engine's own refusal
    /// where a check did not decide it. A pass cannot carry a reason.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Verdict {
        /// It may leave.
        Pass,
        /// It may not: a check failed it (`None`), or the engine refused it.
        Fail(Option<Refusal>),
    }

    impl Verdict {
        /// The verdict word a text-free item names.
        #[must_use]
        pub fn word(&self) -> String {
            match self {
                Self::Pass => "pass".to_owned(),
                Self::Fail(Some(refusal)) => format!("fail ({})", refusal.word()),
                Self::Fail(None) => "fail".to_owned(),
            }
        }
    }

    /// Ask `domain` whether `content` of `kind` may leave, reading `history_ids`, and
    /// name the checks that held it. Fails closed: a domain that cannot answer fails it,
    /// naming none.
    pub(crate) fn check(
        domain: &Domain,
        kind: Kind,
        content: Value,
        history_ids: Vec<String>,
    ) -> (Verdict, Vec<HeldBy>) {
        let request = ExportRequest {
            kind: kind.word().to_owned(),
            content,
            history_ids,
        };
        let before = hold_reason::records(domain);
        let (verdict, checks) = ask(domain, request.clone());
        let held_by = match verdict {
            Verdict::Pass => Vec::new(),
            Verdict::Fail(_) => hold_reason::held_by(domain, &before, &request, &checks),
        };
        (verdict, held_by)
    }

    /// `domain`'s verdict on `request`, and what each of its checks answered.
    fn ask(domain: &Domain, request: ExportRequest) -> (Verdict, Vec<CheckVerdict>) {
        match domain.export(request) {
            Ok(answer) => {
                let verdict = match answer.verdict {
                    ExportOutcome::Pass => Verdict::Pass,
                    ExportOutcome::Fail if answer.checks.is_empty() => {
                        Verdict::Fail(Some(Refusal::NoCheck))
                    }
                    ExportOutcome::Fail => Verdict::Fail(None),
                };
                (verdict, answer.checks)
            }
            Err(_) => (Verdict::Fail(Some(Refusal::DomainError)), Vec::new()),
        }
    }

    /// What `git args…` printed, as it printed it.
    fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "core.quotepath=off"])
            .args(args)
            .output()
            .map_err(|why| Error::Invalid(format!("git could not run: {why}")))?;
        if !output.status.success() {
            return Err(Error::Invalid(format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or_default(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    /// What `git args…` printed, which must be UTF-8 text.
    fn git(dir: &Path, args: &[&str]) -> Result<String> {
        String::from_utf8(git_bytes(dir, args)?).map_err(|_| {
            Error::Invalid(format!(
                "git {} printed no UTF-8 text",
                args.first().copied().unwrap_or_default()
            ))
        })
    }

    /// The shared execution checkout a sealed session's clone borrows its objects
    /// from: the repository its `objects/info/alternates` names.
    fn execution_checkout(worktree: &Path) -> Result<PathBuf> {
        let common = git(
            worktree,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let alternates =
            std::fs::read_to_string(Path::new(common.trim()).join("objects/info/alternates"))
                .map_err(|why| {
                    Error::Invalid(format!("the sealed clone names no lender: {why}"))
                })?;
        let objects = alternates
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|line| PathBuf::from(line.trim()))
            .ok_or_else(|| Error::Invalid("the sealed clone names no lender".to_owned()))?;
        let git_dir = objects
            .parent()
            .ok_or_else(|| Error::Invalid("the sealed clone's lender has no directory".into()))?;
        Ok(match git_dir.file_name() {
            Some(name) if name == ".git" => git_dir.parent().unwrap_or(git_dir).to_path_buf(),
            _ => git_dir.to_path_buf(),
        })
    }

    /// What a `branch` export carries, or `Err(Refusal::BinaryUnscreened)` for a candidate
    /// changing any path git classifies as binary, or whose diff or paths are not
    /// UTF-8 text: what a check reads is exactly what crosses, never a lossy copy.
    ///
    /// # Errors
    ///
    /// The diff that could not be read.
    pub(crate) fn branch_content(
        title: &str,
        worktree: &Path,
        candidate: &onevcs::Candidate,
    ) -> Result<std::result::Result<Value, Refusal>> {
        let range = [candidate.base.as_str(), candidate.tree.as_str()];
        let numstat = git(
            worktree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--numstat",
                range[0],
                range[1],
            ],
        )?;
        if numstat.lines().any(|line| line.starts_with("-\t-\t")) {
            return Ok(Err(Refusal::BinaryUnscreened));
        }
        let Ok(diff) = String::from_utf8(git_bytes(
            worktree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                range[0],
                range[1],
            ],
        )?) else {
            return Ok(Err(Refusal::BinaryUnscreened));
        };
        // NUL-separated, so a path is read as git holds it rather than as its quoted
        // spelling, and with renames split, so both of a rename's paths are named.
        let names = git_bytes(
            worktree,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                range[0],
                range[1],
            ],
        )?;
        let mut paths = Vec::new();
        for name in names
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
        {
            let Ok(name) = std::str::from_utf8(name) else {
                return Ok(Err(Refusal::BinaryUnscreened));
            };
            paths.push(name.to_owned());
        }
        let checkout = execution_checkout(worktree)?;
        let content = super::BranchExport {
            title: title.to_owned(),
            diff,
            paths,
            base: super::BranchBase {
                checkout: checkout.display().to_string(),
                commit: candidate.base.clone(),
            },
        };
        Ok(Ok(
            serde_json::to_value(content).map_err(|why| Error::Invalid(why.to_string()))?
        ))
    }

    /// How a sealed node's `branch` export came out.
    #[derive(Debug)]
    pub(crate) enum Branch {
        /// The screened tree crossed as one commit on the base.
        Released(onevcs::Released),
        /// Nothing crossed: the verdict, and the checks that held it where the engine
        /// did not refuse it itself.
        Held(Verdict, Vec<HeldBy>),
        /// Nothing crossed: the node was cancelled before the branch was prepared.
        Cancelled,
    }

    /// How many times a candidate that changed under a passed export is prepared
    /// and screened again before the branch is held.
    const RESCREENS: usize = 5;

    /// Export a sealed session's work as its `branch`: prepare the complete
    /// candidate, screen it, and release exactly the tree that passed — preparing
    /// and screening the replacement whenever onevcs answers `candidate-changed`.
    /// Each preparation follows a run of the host's `sealed_export_command`, which
    /// `before` runs.
    ///
    /// # Errors
    ///
    /// onevcs's refusal of the prepare or the release, and a diff that could not be
    /// read.
    pub(crate) fn branch(
        before: &super::command::BeforeExport<'_>,
        token: &onevcs::SessionToken,
        title: &str,
        history_ids: &mut Vec<String>,
    ) -> Result<Branch> {
        let (domain, worktree) = (&before.live.domain, before.worktree);
        for _ in 0..RESCREENS {
            match before.run(history_ids) {
                Ok(()) => {}
                Err(Stopped::Held(held_by)) => {
                    return Ok(Branch::Held(Verdict::Fail(None), vec![held_by]))
                }
                Err(Stopped::Cancelled) => return Ok(Branch::Cancelled),
            }
            let candidate = crate::vcs::prepare_release(token)?;
            let content = match branch_content(title, worktree, &candidate)? {
                Ok(content) => content,
                Err(refusal) => return Ok(Branch::Held(Verdict::Fail(Some(refusal)), Vec::new())),
            };
            let (verdict, held_by) = check(domain, Kind::Branch, content, history_ids.clone());
            if verdict != Verdict::Pass {
                return Ok(Branch::Held(verdict, held_by));
            }
            let message = onevcs::ReleaseMessage {
                subject: title.to_owned(),
                body: Some(String::new()),
            };
            if let Some(released) = crate::vcs::release_session(token, &candidate.tree, &message)? {
                return Ok(Branch::Released(released));
            }
        }
        Ok(Branch::Held(
            Verdict::Fail(Some(Refusal::CandidateChanged)),
            Vec::new(),
        ))
    }
}

/// The text-free item a failed export raises for a cleared person: it names only the
/// node, its domain, the outbound kind, the verdict, the node's sealed history ids and the
/// checks that held it.
pub mod item {
    use super::hold_reason::HeldBy;
    use crate::human_items::HumanItemKind;
    use crate::ledger::RunPaths;

    /// Every such item's title.
    pub const TITLE: &str = "A sealed node is waiting on a cleared person";

    /// The item's body.
    #[must_use]
    pub fn body(
        node: &str,
        domain: &str,
        kind: super::export::Kind,
        verdict: &super::export::Verdict,
        history_ids: &[String],
    ) -> String {
        body_naming(node, domain, kind, verdict, history_ids, &[])
    }

    /// [`body`], with a line for each check that held the export.
    fn body_naming(
        node: &str,
        domain: &str,
        kind: super::export::Kind,
        verdict: &super::export::Verdict,
        history_ids: &[String],
        held_by: &[HeldBy],
    ) -> String {
        let (kind, verdict) = (kind.word(), verdict.word());
        let ids = if history_ids.is_empty() {
            "(none)".to_owned()
        } else {
            history_ids.join(" ")
        };
        let checks = super::hold_reason::lines(held_by);
        format!(
            "node: {node}\ndomain: {domain}\nkind: {kind}\nverdict: {verdict}\n\
             sealed history ids: {ids}{checks}\n\nRead each in a cleared session with \
             `oneharness history show --domain {domain} <id>`."
        )
    }

    /// Raise it, blocking `node`'s work: kind `question` for a question and `task`
    /// for every other outbound kind.
    ///
    /// # Errors
    ///
    /// Why the run's human-item store could not raise it.
    pub(crate) fn raise(
        paths: &RunPaths,
        node: &str,
        domain: &str,
        kind: super::export::Kind,
        verdict: &super::export::Verdict,
        held_by: &[HeldBy],
        history_ids: &[String],
    ) -> Result<String, String> {
        let item_kind = match kind {
            super::export::Kind::Question => HumanItemKind::Question,
            super::export::Kind::Branch
            | super::export::Kind::Proposal
            | super::export::Kind::Reply => HumanItemKind::Task,
        };
        crate::human_items::runtime::raise_sealed(
            paths,
            node,
            item_kind,
            TITLE,
            body_naming(node, domain, kind, verdict, history_ids, held_by),
            crate::sys::now_millis(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_domain_across_members_is_that_domain_and_none_is_none() {
        let each = vec![
            ("a".into(), Some("d".into())),
            ("b".into(), Some("d".into())),
        ];
        assert_eq!(one_of(each, "node 'n'").unwrap(), Some("d".into()));
        assert_eq!(one_of(vec![], "node 'n'").unwrap(), None);
        assert_eq!(one_of(vec![("a".into(), None)], "node 'n'").unwrap(), None);
    }

    #[test]
    fn members_in_different_domains_are_refused_naming_each() {
        let each = vec![("worker".into(), Some("d".into())), ("judge".into(), None)];
        let refused = one_of(each, "node 'n'").unwrap_err().to_string();
        assert!(refused.contains("worker=d judge=none"), "{refused}");
        assert!(refused.contains("node 'n'"), "{refused}");
    }

    #[test]
    fn a_live_area_id_is_sixteen_hex_characters_of_its_keys_sha256() {
        let id = live_id("run/node/1");
        assert_eq!(id.len(), 16);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(id, live_id("run/node/1"));
        assert_ne!(id, live_id("run/node/2"));
        // sha256("run/node/1"), its first eight bytes.
        assert_eq!(id, "d866ef4f97e6ecca");
    }

    #[test]
    fn a_domain_change_names_the_node_and_both_domains() {
        assert!(domain_change("n", Some("d"), Some("d")).is_none());
        assert_eq!(
            domain_change("n", None, Some("d")).unwrap().to_string(),
            "refused: domain-change: n none -> d"
        );
        assert_eq!(
            domain_change("n", Some("d"), None).unwrap().to_string(),
            "refused: domain-change: n d -> none"
        );
    }
}
