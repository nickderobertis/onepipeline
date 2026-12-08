//! The plan schema.
//!
//! A plan is one **onetaskgraph project**: a task DAG whose node shapes are
//! `ai-orchestrator`'s tracked-graph schema v7, unchanged, plus the three things
//! `docs/contract.md` adds — `repo` resolved through `onevcs`, an optional
//! per-node `executor`, and an optional per-node `agent_graph` overriding the
//! default node-scope graph config.
//!
//! This module is the **schema** and nothing else. Where a plan comes from is
//! `taskgraph`'s, which reads one project of that store and maps it onto these
//! types; whether the graph it describes is legal — its shape rules, its
//! references, and its acyclicity — belongs to the graph module, which validates
//! every plan that reader returns. This crate stopped being a file reader when
//! the store became the plan's home: a plan's *definition* lives where the user
//! already tracks their work, and only the run's own record is written here.

// llmlint: ignore-file[invalid_states_unrepresentable] a [`Node`] is one flat mapping
// with optional fields rather than an enum over direct/lifecycle/human, because
// `docs/contract.md` fixes the node shapes as schema v7's and that is the shape a v7
// plan file is written in. Splitting them into variants here would reject plans the
// contract says this schema accepts, and choosing the discriminants would invent an
// interface the contract does not name. The `kind`/`repo`/`steps` combination rules are
// enforced instead by `graph::validate_node`, at the trust boundary every plan crosses.

use std::collections::BTreeMap;

use oneagentgraph::config::ConfigRef;
use onevcs::releases::TargetName;
use onevcs::{Adoption, InstructionTemplate, MergePolicy};
use serde::{Deserialize, Serialize};

/// The plan schema version this crate writes.
///
/// **3** since a lifecycle node states the change request it publishes: a
/// [`title`](Node::title) is required on one, and a [`body`](Node::body) may be
/// carried beside it.
pub const PLAN_SCHEMA_VERSION: u32 = 3;

/// Every version this build **reads**, newest first.
///
/// A plan is a document written at a version and read by a build, so an earlier
/// one is a legal document rather than one being tolerated: what version 3 adds
/// is keyed to the version the document itself declares, and a plan written
/// before it means exactly what it meant. Its untitled lifecycle nodes publish
/// with no subject of their own, which is `onevcs` deriving one from the
/// branch's own conventional commits, and a field a version never had is refused
/// by that field's name whatever number the document carries.
///
/// A number that is not here is one this crate has never written, and there is
/// no document to read it as.
pub const PLAN_SCHEMA_VERSIONS_READ: [u32; 3] = [PLAN_SCHEMA_VERSION, 2, 1];

/// What a lifecycle node at [`PLAN_SCHEMA_VERSION`] stating no `title` is told.
///
/// The node and the field, because both are what its author has to act on: a
/// plan may carry many lifecycle nodes and only one of them be missing its
/// subject.
pub(crate) const TITLE_IS_REQUIRED: &str = "a lifecycle node states the title its change request \
     opens under, and this one names no `title`";

/// What a plan below [`PLAN_SCHEMA_VERSION`] naming `body` is told.
///
/// The same rule this schema already applies to a field it never had — refused
/// by the field's own name — rather than a value silently dropped: a planner who
/// wrote a change request body and had it ignored would find that out from the
/// published change request.
pub(crate) fn body_is_newer(declared: u32) -> String {
    format!(
        "`body` is a schema {PLAN_SCHEMA_VERSION} field and this plan declares schema_version \
         {declared} — set `schema_version: {PLAN_SCHEMA_VERSION}`"
    )
}

/// What a plan below [`PLAN_SCHEMA_VERSION`] naming `draft` is told, for
/// [`body_is_newer`]'s reason: a planner who asked for a draft and had the ask
/// ignored would find that out from a change request that landed.
pub(crate) fn draft_is_newer(declared: u32) -> String {
    format!(
        "`draft` is a schema {PLAN_SCHEMA_VERSION} field and this plan declares schema_version \
         {declared} — set `schema_version: {PLAN_SCHEMA_VERSION}`"
    )
}

/// What a lifecycle node stating `publish: "preserve"` beside `draft: true` is
/// told: a draft is a state of a change request, and a kept branch opens none.
pub(crate) const PRESERVE_BESIDE_DRAFT: &str = "`publish: \"preserve\"` keeps the branch and \
     opens no change request, so there is nothing for `draft: true` to leave as a draft — drop \
     one of the two";

/// What a node that keeps nothing is told when it states `publish: "preserve"`.
pub(crate) fn preserve_needs_a_branch(what: &str) -> String {
    format!(
        "`publish: \"preserve\"` keeps a lifecycle node's branch, and {what} leaves no branch to \
         keep"
    )
}

/// What a node depending on a `publish: "preserve"` node is told.
pub(crate) fn depends_on_preserved(node: &str, dep: &str) -> String {
    format!(
        "node '{node}' depends on '{dep}', which states `publish: \"preserve\"`: its work is kept \
         on a branch and never reaches a base, so nothing built on it could land"
    )
}

/// Why independent kept branches cannot supply one session base.
pub(crate) fn preserved_fan_in(node: &str, candidates: &[&str]) -> String {
    format!("node '{node}' has preserve dependencies [{}] on separate stacking chains: a session starts from one kept branch and merging kept branches is not supported", candidates.join(", "))
}

/// Why explicit placement and inherited kept work cannot both select a base.
pub(crate) fn preserved_base_conflict(node: &str) -> String {
    format!("node '{node}' states base_branch and has a same-repository preserve dependency: those are two answers to where its session starts")
}

/// Name a node field that this plan schema introduced, so an older document's
/// request cannot be accepted and silently ignored.
pub(crate) fn node_field_is_newer(field: &str, declared: u32) -> String {
    format!(
        "`{field}` is a schema {PLAN_SCHEMA_VERSION} field and this plan declares \
         schema_version {declared} — set `schema_version: {PLAN_SCHEMA_VERSION}`"
    )
}

pub use crate::criteria_groups::{
    check_amendment_groups, check_line, check_task_groups, read_criteria, task_criteria, CheckName,
    CriteriaGroupRule, CriterionOrigin, GroupedCriterion, Verifier, JUDGE_VERIFIED_HEADING,
    JUDGE_VERIFIED_INSTRUCTION, JUDGE_VERIFIED_LABEL, MERGE_PATH_VERIFIED_HEADING,
    MERGE_PATH_VERIFIED_INSTRUCTION, MERGE_PATH_VERIFIED_LABEL, PRE_PUSH, RULE_GROUPS_IN_NOTE,
};

/// The heading a carried planner note is rendered under.
pub const PLANNER_CONTEXT_HEADING: &str = "## Planner context";

/// The heading of the section a launch appends to the task of a node it redoes because the
/// task changed, where the node carries on work it already published: declared once, beside the
/// rework's own heading, and published here so a reader finds the section by this name.
pub use crate::edits::TASK_CHANGE_HEADING;

/// The heading a node's binding amendment is rendered under.
///
/// A **sub-heading of the task's own `## Acceptance criteria`**, never a section
/// beside it. An amendment is part of the bar the judge reads, and a bar in two
/// sections is two bars: rendered as its own `## Amendment` beside the criteria
/// it overrode, an amendment admitting a file the original criteria excluded was
/// read by a judge as one instruction among two of equal standing, and a
/// gate-green node was failed against the criterion the manager had superseded.
/// So the amendment's clauses are rendered *inside* the criteria section, under
/// this heading, opening with [`AMENDMENT_PRECEDENCE`] — one acceptance section,
/// resolved in its own text.
///
/// Published beside [`PLANNER_CONTEXT_HEADING`] for the same reason, and to be
/// read *against* it: an amendment changes what the node is judged against and a
/// carried note does not. A reader of the task — or of the stream — finds each
/// block by a name this crate publishes rather than by matching prose.
pub const AMENDMENT_HEADING: &str = "### Amendment";

/// What an amendment tells its reader about its own authority.
///
/// The opposite of `CROSS_REPO_REFERENCES_PREAMBLE` and of the sentence a
/// carried note is rendered under, and deliberately so. A note reports observed
/// state and adds no acceptance criteria; an amendment **is** part of the bar,
/// read by the worker and by the judge that reviews it. Its precedence is over
/// the **whole task** — the criteria it sits among, the prose above them and the
/// operational notes below — and not over the notes alone, which is the reading
/// that let an original criterion go on binding beside the ruling that relaxed
/// it. The authority is the block's first sentence because an instruction whose
/// authority is unstated is one a reader has to guess at.
pub const AMENDMENT_PRECEDENCE: &str = "This node's manager amended its bar. Every clause \
     below is an acceptance criterion of this node and takes precedence over the whole \
     task: where a clause here contradicts a criterion above it, anything the task says \
     elsewhere, or an operational note below, the clause here wins and the contradicted \
     one no longer binds.";

/// [`AMENDMENT_PRECEDENCE`] for an amendment that is the user's words, relayed
/// by the manager: the same authority over the task, naming the party it is
/// from. Which of the two a dispatch reads is the amendment's recorded
/// provenance, stated on the attribution line above it.
pub const USER_AMENDMENT_PRECEDENCE: &str = "The user amended this node's bar. Every clause \
     below is an acceptance criterion of this node and takes precedence over the whole \
     task: where a clause here contradicts a criterion above it, anything the task says \
     elsewhere, or an operational note below, the clause here wins and the contradicted \
     one no longer binds.";

/// The heading the engine's own merge-resolution criterion is rendered under.
///
/// A **sub-heading of the task's own `## Acceptance criteria`**, for
/// [`AMENDMENT_HEADING`]'s reason: it is part of the bar the judge reads, and a
/// bar in two sections is two bars. Rendered after the task's own criteria and
/// after any amendment, and only into a dispatch whose session opened with a
/// merge of its base left unfinished — see [`MERGE_RESOLUTION_CRITERION`].
pub const MERGE_RESOLUTION_HEADING: &str = "### Merge resolution";

/// What the merge-resolution block tells its reader about where it came from.
///
/// Deliberately **not** [`AMENDMENT_PRECEDENCE`]: nobody amended this node's bar.
/// The engine wrote the criterion because of what the session it opened is in,
/// and the sentence says exactly that and claims no manager's authority.
pub const MERGE_RESOLUTION_PREAMBLE: &str = "The engine added this criterion because this \
     dispatch's session opened with an unfinished merge of its base into its branch.";

/// The criterion a dispatch handed a conflicted session is judged against.
///
/// A template the engine fills when it composes the task: `{base_commit}` is the full
/// commit of the base that was merged, `{branch}` the session's branch, and
/// `{paths}` the unmerged paths, each in backticks and comma-separated.
pub const MERGE_RESOLUTION_CRITERION: &str = "The merge of `{base_commit}` into `{branch}` is \
     concluded by a commit on `{branch}` whose parents include `{base_commit}`; no merge is in \
     progress; no path is unmerged; no conflict marker remains in {paths}; and the checks that \
     exercise the files the resolution touched are green over the finished tree.";

/// What the manager-notes section tells its reader about its own authority.
///
/// The sentence the amendment block used to open with, kept for the notes
/// because that is the authority a delivered note had in the conversation it
/// reached — a ruling issued *because* of how the operational notes were being
/// read.
const NOTES_PRECEDENCE: &str =
    "Where this section and the operational notes below disagree, this section wins.";

/// The heading a task states its bar under, matched as a whole line.
///
/// Where an amendment is rendered into, and the one section `criteria` reads a
/// bar off — so the two readers of a node's bar, its judge and the engine's own
/// check, are reading the same section.
pub(crate) const CRITERIA_HEADING: &str = "## Acceptance criteria";

/// The heading the notes an earlier dispatch of the node read are rendered under.
///
/// Beside [`AMENDMENT_HEADING`] because it is read with the amendment's authority
/// rather than a carried note's: a manager's note reaches both parties of the
/// conversation it is delivered into and may bind that conversation's judge, so
/// when the engine opens a fresh conversation for the same node — a publication
/// failed and the node is continued on its branch — what that conversation read
/// is composed back in as the ruling it was, and not as observed state.
pub(crate) const MANAGER_NOTES_HEADING: &str = "## Manager notes";

/// What the manager-notes section tells its reader about itself.
///
/// The first sentence is [`NOTES_PRECEDENCE`], because that is the authority a
/// delivered note had in the conversation it reached — a ruling issued *because*
/// of how the operational notes were being read — and a continuation that
/// demoted it to observed state would be the incident this section exists to
/// end: a worker obeying a manager ruling and its judge failing it for exactly
/// that, having never been shown the ruling.
const MANAGER_NOTES_PREAMBLE: &str = "These notes were delivered to this node during an \
                                       earlier dispatch of it, and this dispatch continues that \
                                       node's work: each stands here exactly as it stood there, \
                                       for the worker and for the supervisor alike, under the \
                                       line that says whose ruling it is. A note that states a \
                                       criterion is part of the bar this node is judged against.";

/// The task section an amendment is rendered above, and the notes an earlier
/// dispatch read are rendered immediately above, when the task has one.
///
/// A node's operational notes live here — how this host runs its gate, what it
/// must not do — and an amendment placed under them would read as one more note
/// among them rather than as the ruling that overrides them. An amendment goes
/// into the task's [`CRITERIA_HEADING`] section, which a task states above its
/// notes; a task stating no such section is given one here, immediately above
/// this heading, so the placement is the same either way.
const ADDITIONAL_INFO_HEADING: &str = "## Additional info";

/// The heading the out-of-repository dependencies of a fast-adoption node are
/// rendered under.
///
/// Beside [`PLANNER_CONTEXT_HEADING`] because it is the same mechanism: one
/// trailing section the dispatch's own rendering appends, declared here so a
/// reader of the stream — or of the task — can find the block by a name this
/// crate publishes rather than by matching prose.
pub const CROSS_REPO_REFERENCES_HEADING: &str = "## Cross-repository references";

/// What the reference block tells the worker it is looking at.
///
/// Framed as observed state, exactly as a carried planner note is: it reports
/// where the work this node depends on currently is and adds no acceptance
/// criteria, so no worker can read it as a new bar to clear.
const CROSS_REPO_REFERENCES_PREAMBLE: &str =
    "This node launched under fast adoption: the work it depends on is finished but has no\n\
     release yet. Pin against the git references below rather than against a version. Do\n\
     not change a shared interface unilaterally — propose it and keep building against the\n\
     agreed surface. When these releases arrive you will be sent a note naming the\n\
     versions; move the pin then.";

/// The same, where every dependency below has already released.
///
/// A `published` node meets this one, and it is the **only** place that node ever
/// sees the version it is building against: nothing sends it an arrival note,
/// because it never held a git pin to move off. A fast-adoption node whose
/// releases all arrived before its dispatch was composed meets it too, and for
/// the same reason it is true of that node — the sentence is decided by what the
/// rows say rather than by the mode the plan declared.
const CROSS_REPO_RELEASED_PREAMBLE: &str =
    "The work this node depends on is released, at the versions named below. Pin against\n\
     those versions rather than against a git reference. Do not change a shared interface\n\
     unilaterally — propose it and keep building against the agreed surface.";

/// What a section reporting observed state says about its own authority.
///
/// One spelling, shared by the frame a carried planner note is rendered under and
/// by the frame a producer's own adoption instruction is enclosed in. Both report
/// where the work is and neither adds a bar, so a worker meeting the two in one
/// task meets the same sentence rather than two that have to be read against each
/// other.
pub const OBSERVED_STATE: &str = "This reports observed state and adds no acceptance criteria.";

/// What a producer's adoption instruction is introduced by, after
/// [`OBSERVED_STATE`] and before the instruction itself.
const ADOPTION_INSTRUCTIONS_OPEN: &str =
    "What the producer of each dependency above states about adopting it:";

/// What closes that frame, so an instruction cannot run on into the rest of the
/// document as though it were part of the node's own bar.
const ADOPTION_INSTRUCTIONS_CLOSE: &str =
    "That is the end of what the producers state; none of it is a criterion of this node.";

/// The instruction a consumer follows where the producer of a dependency declares
/// none.
///
/// The engine's own default, stated **here and nowhere else**: every site that
/// renders an adoption instruction renders it through [`adoption_instructions`],
/// so a repository that has not adopted the templated form gives its consumers
/// exactly the sentence they were given before a producer could declare one.
pub const DEFAULT_ADOPTION_INSTRUCTION: &str = "Move from the git pin to that released version.";

/// Every variable a producer's adoption-instruction template may name.
///
/// The same six at **both** render sites — the reference block a node's task
/// carries, and the arrival note a fast-adoption node is sent when its releases
/// arrive — because a producer writes one template and cannot know which of the
/// two a given consumer meets it in.
///
/// Each is a string, and one this run has not observed is the **empty** string
/// rather than absent: `{% if version %}` is how a template asks whether the
/// release has happened, and at a fast-adoption node's first render the answer is
/// that it has not.
pub const ADOPTION_INSTRUCTION_VARIABLES: [&str; 6] = [
    "dependency",
    "repository",
    "branch",
    "commit",
    "target",
    "version",
];

/// A field the plan schema used to carry, and where its content goes now.
///
/// `deny_unknown_fields` refuses a plan still carrying it either way, with
/// `unknown field `done_when``. That tells a planner a field does not exist; it
/// does not tell them where the review bar they wrote belongs, and every plan
/// written before this schema change carries one. So the refusal names the field
/// and says where the bar goes instead — wherever the field reaches this crate,
/// including as `onepipeline.done_when` on a task of the store.
pub(crate) const DONE_WHEN_RETIRED: &str =
    "`done_when` is no longer a plan field. A node's review bar is the \
     `## Acceptance criteria` section of its own task, which the judge is handed \
     verbatim; a bar broader than one node belongs in the onejudge base config the \
     node-scope graph's worker already points at, under `user.done_when`";

/// The second retired field, and where what it asked for is said now.
///
/// `verify_via_ci` was accepted by this schema and read by nothing: no dispatch,
/// no publication, and no view ever consulted it, so a plan that set it got
/// exactly the run a plan that omitted it got. It is retired rather than given a
/// meaning because the thing it asked for is now **observed** rather than
/// declared — a `change-auto` publication watches the host's own required checks
/// to their conclusion, and which of them failed is what settles the node
/// `checks-failed` or `checks-unsettled` — or, where the bound elapsed with nothing
/// red and `onevcs` armed the host's merge, re-reads it until the host lands it.
/// A flag saying "use CI as the
/// verification" beside a policy that already does would be a second way to ask
/// for one behaviour, and the one nothing honoured.
pub(crate) const VERIFY_VIA_CI_RETIRED: &str =
    "`verify_via_ci` is no longer a plan field, and nothing ever read it. The \
     host's own required checks are the merge-path verification of a node whose \
     `merge_policy` is `change-auto`, which watches them to their conclusion; a \
     check that concludes red settles the node `checks-failed`, a bound that \
     elapses with one still pending settles it `checks-unsettled`, and one that \
     elapses with nothing red and the host's merge armed is read again until the \
     host lands the change";

/// The retired fields, each with the refusal a document still carrying it earns.
///
/// A table rather than a branch per field: every one of them reaches this crate
/// by the same three routes — a task's reserved metadata, a reply envelope's `add`, and a
/// `requeue`'s amendment — and one walk that knows them all is what keeps the
/// three answering alike.
const RETIRED_FIELDS: &[(&str, &str)] = &[
    (DONE_WHEN, DONE_WHEN_RETIRED),
    (VERIFY_VIA_CI, VERIFY_VIA_CI_RETIRED),
];

const DONE_WHEN: &str = "done_when";

const VERIFY_VIA_CI: &str = "verify_via_ci";

/// What stands in for a [`Goal`] a plan states none of.
///
/// One spelling for both readers of it — the `goals` view a planner reads, and
/// the task the dag-scope graph is launched with — because a run with no goal
/// reads the same either way, and two spellings of it would drift apart.
/// Crate-private: it is a rendering, not part of the published surface.
pub(crate) const NO_GOAL: &str = "(no goal stated)";

/// One plan: the task DAG a run executes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Schema version; [`PLAN_SCHEMA_VERSION`] for anything this crate writes.
    pub schema_version: u32,
    /// What the run is for, in the planner's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
    /// The plan's name, used to label the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How many nodes may be dispatched at once.
    #[serde(default = "default_concurrency")]
    pub concurrency: u32,
    /// The nodes, in no particular order; `deps` is what orders them.
    pub tasks: Vec<Node>,
    /// The plan's **export edges**: the only way work of a private node reaches a
    /// public one. Each names a dependency edge the graph already draws, from a
    /// private `publish: "preserve"` producer to the public node that consumes its
    /// neutral export. Empty — every plan written before this field existed — is a
    /// plan where no private node feeds a public one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub export_edges: Vec<ExportEdge>,
}

/// One export edge: a private producer's one generic directory, carried into a public
/// consumer's repository as a single neutral commit its session starts from.
///
/// The ids are node ids of this plan's own graph — never a task record's — and the
/// edge must be a dependency the consumer already states. Both directories are
/// normalized relative paths: no root, no `.` or `..`, no empty segment, no `.git`, and
/// no backslash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportEdge {
    /// The private producer's node id.
    pub from: String,
    /// The public consumer's node id.
    pub to: String,
    /// The one directory of the producer's preserved branch the export carries, which
    /// is the only path that branch may change.
    pub source_directory: String,
    /// Where that directory's contents land in the consumer's repository.
    pub target_directory: String,
    /// Glob patterns, relative to `source_directory`, naming files a person has accepted
    /// as opaque content (onevcs's `ExportRequest::accepted_opaque`). Read from the launch
    /// plan only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_opaque: Vec<String>,
}

/// The default when a plan states no `concurrency`.
fn default_concurrency() -> u32 {
    4
}

/// The refusal a submitted document still carrying the retired field earns,
/// named with where in the document it was found, or `None` if it carries none.
///
/// A whole-document walk rather than a walk of the plan's own shape: the same
/// field reaches this crate inside a project's own metadata, inside a reply
/// envelope's `add`, and inside a `requeue`'s amendment, and one refusal for all
/// three is one answer a planner can act on. Only mapping *keys* are read, so
/// prose that discusses the field is not mistaken for a document that declares
/// it.
pub(crate) fn retired_field_refusal(document: &serde_json::Value) -> Option<String> {
    match document {
        serde_json::Value::Object(map) => {
            if let Some((_, retired)) = RETIRED_FIELDS
                .iter()
                .find(|(field, _)| map.contains_key(*field))
            {
                let whose = map
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .map(|id| format!("'{id}': "))
                    .unwrap_or_default();
                return Some(format!("{whose}{retired}"));
            }
            map.values().find_map(retired_field_refusal)
        }
        serde_json::Value::Array(items) => items.iter().find_map(retired_field_refusal),
        _ => None,
    }
}

/// Why a node an edit envelope carries — an `add`'s or a `retry`'s `node` — does not read
/// as a [`Node`], naming that node and the path to the field that refused, as the store
/// loader names a task's: `node '<id>': steps[0].guard: unknown field ...`. `None` where
/// every node the envelope carries reads, so whatever else is malformed is answered as it
/// was.
///
/// The second, lenient read of an envelope its schema refused, beside
/// [`retired_field_refusal`]: a serde refusal of the whole envelope says only where in the
/// text it stopped, and a planner fixing one node of a long reply needs its name.
pub(crate) fn unreadable_node_refusal(document: &serde_json::Value) -> Option<String> {
    document
        .get("commands")?
        .as_array()?
        .iter()
        .filter_map(|command| command.get("node"))
        .filter(|node| node.is_object())
        .find_map(|node| {
            let refused = crate::taskgraph::read::<Node>(node.clone()).err()?;
            Some(match node.get("id").and_then(serde_json::Value::as_str) {
                Some(id) => format!("node '{id}': {refused}"),
                None => refused,
            })
        })
}

impl Node {
    /// The task prose this node's dispatch receives.
    ///
    /// A carried planner note is rendered as a trailing `## Planner context`
    /// section stating that it reports observed state and adds no acceptance
    /// criteria — so a worker cannot read one as a new bar to clear. A carried
    /// **amendment** is rendered into the task's `## Acceptance criteria` under
    /// [`AMENDMENT_HEADING`] and says the opposite about itself, because it is
    /// part of the bar the judge reads.
    pub fn rendered_task(&self) -> String {
        self.rendered_task_with(&[])
    }

    /// The same, for a node launched under fast adoption against dependencies
    /// outside its own repository.
    ///
    /// The references are appended by this rendering rather than beside it, so
    /// the block a worker meets sits under the planner note in one document. An
    /// empty slice renders exactly what [`rendered_task`](Self::rendered_task)
    /// renders — which is every node that has no such dependency, and therefore
    /// every plan written before this field existed.
    pub fn rendered_task_with(&self, references: &[CrossRepoReference]) -> String {
        render_task(
            self.task.as_deref().unwrap_or_default(),
            self.amendment.as_deref(),
            self.context.as_deref(),
            references,
            &[],
        )
    }
}

impl Step {
    /// The task prose this step's dispatch receives.
    ///
    /// The note is about the node the steps share, so a workstream renders it
    /// into every agent step and leaves human steps as written.
    ///
    /// It carries no amendment: an amendment belongs to a node, and a caller
    /// that has that node renders through [`rendered_task_for`](Self::rendered_task_for),
    /// which is what a dispatch uses. This pair is what a caller written before
    /// amendments existed asked for, and answers exactly as it did then.
    pub fn rendered_task(&self, node_context: Option<&str>) -> String {
        self.rendered_task_with(node_context, &[])
    }

    /// The same, carrying the node's out-of-repository dependencies.
    ///
    /// They are the *node's*, like the note beside them: every step of one
    /// workstream is building against the same dependencies on the same branch.
    pub fn rendered_task_with(
        &self,
        node_context: Option<&str>,
        references: &[CrossRepoReference],
    ) -> String {
        render_task(
            self.task.as_deref().unwrap_or_default(),
            None,
            node_context,
            references,
            &[],
        )
    }

    /// The task prose this step's dispatch receives, as the node it belongs to
    /// composes it.
    ///
    /// Every part of that composition beyond the step's own prose is the
    /// **node's** — its amendment, its carried note, and the out-of-repository
    /// dependencies its branch is building against — because every step of one
    /// workstream shares one branch and one bar. So the node is what this takes,
    /// rather than three values a caller has to remember to pass.
    pub fn rendered_task_for(&self, node: &Node, references: &[CrossRepoReference]) -> String {
        self.rendered_task_carrying(node, references, &[])
    }

    /// The same, carrying the notes an earlier dispatch of the node read.
    ///
    /// What the engine composes when it opens a fresh conversation for a node
    /// on its own — a continuation after a preserving publication failure —
    /// rather than the plan's first dispatch of it: every note the manager
    /// delivered into the conversation that ended is rendered under
    /// [`MANAGER_NOTES_HEADING`], so the ruling the worker obeyed is read by the
    /// judge that rules on the worker. An empty slice renders exactly what
    /// [`rendered_task_for`](Self::rendered_task_for) renders.
    pub(crate) fn rendered_task_carrying(
        &self,
        node: &Node,
        references: &[CrossRepoReference],
        notes: &[crate::note::RecordedNote],
    ) -> String {
        render_task(
            self.task.as_deref().unwrap_or_default(),
            node.amendment.as_deref(),
            node.context.as_deref(),
            references,
            notes,
        )
    }
}

/// A stored task with the node's stored amendment rendered into it, and nothing else: the
/// body [`task_criteria`] reads a node's whole bar off.
pub(crate) fn with_amendment(task: &str, amendment: Option<&str>) -> String {
    render_task(task, amendment, None, &[], &[])
}

fn render_task(
    task: &str,
    amendment: Option<&str>,
    context: Option<&str>,
    references: &[CrossRepoReference],
    notes: &[crate::note::RecordedNote],
) -> String {
    let task = match amendment.map(str::trim).filter(|text| !text.is_empty()) {
        None => task.to_string(),
        Some(text) => amended(task, text),
    };
    let task = if notes.is_empty() {
        task
    } else {
        with_notes(&task, notes)
    };
    let task = task.as_str();
    let mut rendered = match context.map(str::trim).filter(|note| !note.is_empty()) {
        None => task.to_string(),
        Some(note) => format!(
            "{}\n\n{PLANNER_CONTEXT_HEADING}\n{OBSERVED_STATE}\n\n{note}\n",
            task.trim_end()
        ),
    };
    if references.is_empty() {
        return rendered;
    }
    // Which sentence is true of this block is decided by the rows rather than by
    // the node's declared mode: a row carrying a version is a dependency that has
    // released, and a block whose every row carries one is a node with nothing
    // left to pin against git.
    //
    // llmlint: ignore-block[changed_behavior_has_e2e] the two sentences are each
    // driven end to end by `tests/e2e/adoption.rs` — the git-pin one by
    // `a_fast_node_pins_against_git_and_is_told_when_the_release_arrives` and the
    // released one by `a_published_node_is_held_until_the_release_answers_and_by_
    // nothing_else` — but a **mixed** set is not reachable from a first dispatch,
    // which is where a journey composes a block: a fast node's rows are frozen
    // before any probe has answered, so none of them carries a version, and a
    // published node is not started until every one of them does. It arises only
    // where a node is dispatched again between two arrivals, and what this arm
    // does there is keep the git-pin sentence — the safe direction, and the one
    // that journey already reads.
    let preamble = match references
        .iter()
        .all(|reference| !reference.version.is_empty())
    {
        true => CROSS_REPO_RELEASED_PREAMBLE,
        false => CROSS_REPO_REFERENCES_PREAMBLE,
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    rendered = format!(
        "{}\n\n{CROSS_REPO_REFERENCES_HEADING}\n\n{preamble}\n\n\
         | dependency | repository | branch | commit | release target | version |\n\
         | --- | --- | --- | --- | --- | --- |\n",
        rendered.trim_end()
    );
    for reference in references {
        rendered.push_str(&reference.row());
        rendered.push('\n');
    }
    rendered.push('\n');
    rendered.push_str(&adoption_instructions(references));
    rendered.push('\n');
    rendered
}

/// What the producers of a node's out-of-repository dependencies state about
/// adopting them, enclosed in the frame that says it adds no bar.
///
/// **One rendering, used at both sites** — the reference block a node's task
/// carries and the arrival note a fast-adoption node is sent — so a producer's
/// instruction cannot come to read one way in a task and another in a note.
/// Empty for no dependencies at all, which is every node that has none.
///
/// Distinct instructions are rendered once each, in the order the rows name them,
/// with every producer that resolved to that text named beside it. A node whose
/// dependencies' producers all declare none gets exactly one
/// [`DEFAULT_ADOPTION_INSTRUCTION`], which is the sentence its worker was given
/// before there were templates. Attribution is kept even when rows state the same
/// thing, because coalescing text must not discard which dependencies it governs.
pub fn adoption_instructions(references: &[CrossRepoReference]) -> String {
    let mut instructions: Vec<(String, Vec<&CrossRepoReference>)> = Vec::new();
    for reference in references {
        let instruction = reference.instruction();
        match instructions
            .iter_mut()
            .find(|(said, _)| *said == instruction)
        {
            Some((_, producers)) => producers.push(reference),
            None => instructions.push((instruction, vec![reference])),
        }
    }
    if instructions.is_empty() {
        return String::new();
    }
    let attribute = references.len() > 1;
    let stated: Vec<String> = instructions
        .iter()
        .map(|(instruction, producers)| match attribute {
            false => instruction.clone(),
            true => format!(
                "{} — {instruction}",
                producers
                    .iter()
                    .map(|reference| reference.adopting())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
        .collect();
    format!(
        "{OBSERVED_STATE} {ADOPTION_INSTRUCTIONS_OPEN}\n\n{}\n\n{ADOPTION_INSTRUCTIONS_CLOSE}",
        stated.join("\n\n"),
    )
}

/// The note a node is sent when the releases it was waiting on arrive.
///
/// It reports what arrived and hands on what each producer states about adopting
/// it, inside the same frame [`adoption_instructions`] encloses that instruction
/// in everywhere else — so a note delivered into a live turn, where nothing else
/// wraps it, says of itself what a note rendered into a task says.
///
/// Every row is expected to carry the [`version`](CrossRepoReference::version) it
/// arrived at; one that does not is still named, because a note listing fewer
/// releases than arrived is worse than one naming a version it could not read.
pub fn arrival_note(arrived: &[CrossRepoReference]) -> String {
    format!(
        "The releases this node was waiting on have arrived:\n\n{lines}\n\n{instructions}",
        lines = arrived
            .iter()
            .map(CrossRepoReference::arrival_line)
            .collect::<Vec<String>>()
            .join("\n"),
        instructions = adoption_instructions(arrived),
    )
}

/// One task with its node's amendment rendered into it.
///
/// **One acceptance section, resolved in its own text.** The amendment's clauses
/// go at the end of the task's [`CRITERIA_HEADING`] section, under
/// [`AMENDMENT_HEADING`] and opening with [`AMENDMENT_PRECEDENCE`]: each clause
/// is a criterion, and where one contradicts an original criterion the section
/// itself says which binds. A judge reading the section is never handed the
/// original and the ruling as two peers of equal standing, which is what a
/// section of its own beside the criteria was read as.
///
/// **Above the operational notes, never after them.** A task states its
/// criteria above its notes, so rendering into them keeps the placement; a task
/// stating no criteria section is given one immediately before
/// [`ADDITIONAL_INFO_HEADING`], and at the end where it states no notes either
/// — the same placement read the same way, since a task with no notes has
/// nothing for the amendment to sit above.
fn amended(task: &str, amendment: &str) -> String {
    // The attribution the amendment was recorded under, where it was: whose
    // ruling it is opens the block, and the precedence sentence names that party.
    let (origin, _) = crate::ruling::split_attribution(amendment);
    let precedence = match origin.map(|origin| origin.provenance) {
        Some(crate::provenance::Provenance::User) => USER_AMENDMENT_PRECEDENCE,
        _ => AMENDMENT_PRECEDENCE,
    };
    let opening = origin.map_or_else(String::new, |origin| {
        format!(
            "{}\n",
            crate::ruling::attribution(origin.provenance, origin.reference.as_ref())
        )
    });
    let block = format!(
        "{AMENDMENT_HEADING}\n{opening}{precedence}\n\n{}",
        amendment_clauses(amendment)
    );
    if let Some(end) = criteria_section_end(task) {
        let (bar, rest) = task.split_at(end);
        return if rest.trim().is_empty() {
            format!("{}\n\n{block}", bar.trim_end())
        } else {
            format!("{}\n\n{block}\n{rest}", bar.trim_end())
        };
    }
    let block = format!("{CRITERIA_HEADING}\n\n{block}");
    match additional_info_at(task) {
        Some(at) => format!("{}\n\n{block}\n{}", task[..at].trim_end(), &task[at..]),
        None => format!("{}\n\n{block}", task.trim_end()),
    }
}

/// An amendment's text as the clauses of a criteria section, one bullet each.
///
/// **The one reading of an amendment**, shared by the rendering the judge reads
/// and by [`criteria`](crate::criteria)'s check of the same node, so what the
/// engine can answer about a node is what its judge was handed. Every word the
/// manager wrote is kept; what changes is only the shape, into the one a criteria
/// section is read in:
///
/// * a bullet — `-`, `*`, `+`, or a numbered item — is one clause;
/// * a paragraph is one clause, its lines joined, so a ruling written as a
///   sentence reads as one criterion rather than as prose beside the criteria;
/// * a heading — an amendment written as a task states one over its own bar —
///   is kept as a bold label rather than as a heading, because a heading inside
///   the criteria section would end it, and the section is the point.
pub(crate) fn amendment_clauses(amendment: &str) -> String {
    // The attribution is who the ruling is from, never one of its clauses.
    let (_, amendment) = crate::ruling::split_attribution(amendment);
    let mut lines: Vec<String> = Vec::new();
    let mut open: Option<String> = None;
    // Under a `Merge-path-verified` heading each item's `Check:` line stays its own
    // continuation line beneath it, the shape a task body states one in, rather than being
    // joined into the clause. Text with no such heading renders exactly as it always has.
    let mut merge_path_verified = false;
    fn close(open: &mut Option<String>, lines: &mut Vec<String>) {
        if let Some(clause) = open.take() {
            lines.push(format!("- {clause}"));
        }
    }
    for line in amendment.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            close(&mut open, &mut lines);
            continue;
        }
        if let Some(text) = heading_text(trimmed) {
            close(&mut open, &mut lines);
            merge_path_verified = text
                == crate::criteria_groups::MERGE_PATH_VERIFIED_HEADING.trim_start_matches("### ");
            if !text.is_empty() {
                lines.push(String::new());
                lines.push(format!("**{text}**"));
                lines.push(String::new());
            }
            continue;
        }
        if let Some(item) = list_item(trimmed) {
            close(&mut open, &mut lines);
            open = Some(item.to_owned());
            continue;
        }
        match &mut open {
            Some(clause) if merge_path_verified && trimmed.starts_with("Check:") => {
                clause.push_str("\n  ");
                clause.push_str(trimmed);
            }
            Some(clause) => {
                clause.push(' ');
                clause.push_str(trimmed);
            }
            None => open = Some(trimmed.to_owned()),
        }
    }
    close(&mut open, &mut lines);
    let mut rendered = String::new();
    let mut blank = true;
    for line in lines {
        if line.is_empty() {
            if !blank {
                rendered.push('\n');
            }
            blank = true;
            continue;
        }
        rendered.push_str(&line);
        rendered.push('\n');
        blank = false;
    }
    rendered
}

/// A heading's text, for a line that is one: `#`s and the space after them
/// stripped.
fn heading_text(line: &str) -> Option<&str> {
    let text = line.trim_start_matches('#');
    if text.len() == line.len() {
        return None;
    }
    (text.is_empty() || text.starts_with(' ')).then(|| text.trim())
}

/// A list item's text, for a line that is one: a bullet marker or a number
/// followed by `.` or `)`, and the space after it, stripped.
pub(crate) fn list_item(line: &str) -> Option<&str> {
    if let Some(item) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
    {
        return Some(item.trim());
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = &line[digits..];
    rest.strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))
        .map(str::trim)
}

/// Where the task's criteria section ends, as a byte offset: the line the next
/// level-two heading is on, or the end of the task for a section that is last.
///
/// `None` for a task stating no [`CRITERIA_HEADING`] as a whole line. A deeper
/// heading inside the section — the amendment's own is one — does not end it,
/// for the same reason `criteria` reads past one.
fn criteria_section_end(task: &str) -> Option<usize> {
    let mut at = 0;
    let mut inside = false;
    for line in task.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if inside && is_section_heading(trimmed) {
            return Some(at);
        }
        if trimmed == CRITERIA_HEADING {
            inside = true;
        }
        at += line.len();
    }
    inside.then_some(task.len())
}

/// Whether a line opens a task section: a level-two heading, and not a deeper
/// one.
pub(crate) fn is_section_heading(line: &str) -> bool {
    line.starts_with("##") && !line.starts_with("###")
}

/// The one rule of C6b a task body breaks, spelled as a refusal names it.
///
/// Three and only three, because C6b is fixed: `op-task-templates` applies the
/// same rule to every rendering it checks, and the hosts restating it name these
/// words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriteriaRule {
    /// No line of the body reads `## Acceptance criteria`.
    NoSection,
    /// More than one line of the body reads it.
    Repeated,
    /// The one section holds no list item whose text is not blank.
    NoneListed,
}

impl CriteriaRule {
    /// The rule as a refusal spells it: `no criteria section`, `criteria section
    /// repeated`, or `no criteria listed`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoSection => "no criteria section",
            Self::Repeated => "criteria section repeated",
            Self::NoneListed => "no criteria listed",
        }
    }
}

impl std::fmt::Display for CriteriaRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Check a task body against C6b: **exactly one** line reading
/// `## Acceptance criteria` and, before the next line opening a level-2 heading
/// (`## `) or the end of the body, at least one list item (`- `, `* ` or `N. `)
/// whose text is not blank.
///
/// Nothing is repaired: a body is accepted as it stands or refused with the one
/// rule it breaks, checked in the order the rules are listed on
/// [`CriteriaRule`]. A heading line may carry trailing whitespace, and a list
/// item may be indented; nothing else about either is loosened.
///
/// # Errors
///
/// The [`CriteriaRule`] the body breaks.
pub fn check_criteria(task: &str) -> std::result::Result<(), CriteriaRule> {
    let lines: Vec<&str> = task.lines().map(str::trim_end).collect();
    let mut headings = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == CRITERIA_HEADING)
        .map(|(at, _)| at);
    let Some(at) = headings.next() else {
        return Err(CriteriaRule::NoSection);
    };
    if headings.next().is_some() {
        return Err(CriteriaRule::Repeated);
    }
    let listed = lines[at + 1..]
        .iter()
        .take_while(|line| !line.starts_with("## "))
        .any(|line| criterion_listed(line.trim_start()));
    if listed {
        Ok(())
    } else {
        Err(CriteriaRule::NoneListed)
    }
}

/// Whether a line is a list item C6b counts: `- `, `* ` or `N. ` followed by
/// text that is not blank. Narrower than [`list_item`], which also reads the `+`
/// and `N)` an amendment may be written in, because C6b names exactly these.
fn criterion_listed(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let text = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| {
            (digits > 0)
                .then(|| line[digits..].strip_prefix(". "))
                .flatten()
        });
    text.is_some_and(|text| !text.trim().is_empty())
}

/// One task with the notes an earlier dispatch of its node read rendered into it.
///
/// Placed exactly as an amendment is — above the operational notes, at the end
/// of a task that states none — and after the amendment where there is one, so
/// a reader meets the standing bar and then the rulings issued against it.
fn with_notes(task: &str, notes: &[crate::note::RecordedNote]) -> String {
    let mut block =
        format!("{MANAGER_NOTES_HEADING}\n{NOTES_PRECEDENCE}\n\n{MANAGER_NOTES_PREAMBLE}\n");
    for (index, note) in notes.iter().enumerate() {
        block.push_str(&format!(
            "\n{}. Addressed to {} — {}.\n   {}\n",
            index + 1,
            addressed(note.addressee),
            delivered_as(&note.reached),
            crate::ruling::attribution(note.provenance, note.origin().reference.as_ref())
        ));
        for line in note.text.as_str().lines() {
            block.push_str(&format!("   > {line}\n"));
        }
        if let Some(criterion) = &note.criterion {
            block.push_str(&format!("   Criterion: {}\n", criterion.as_str()));
        }
    }
    match additional_info_at(task) {
        Some(at) => format!("{}\n\n{block}\n{}", task[..at].trim_end(), &task[at..]),
        None => format!("{}\n\n{block}", task.trim_end()),
    }
}

/// A merge a session opened with and left unfinished, as the dispatch working in
/// that session is told about it.
///
/// `onevcs` opens a session continuing a branch whose base has moved to conflict
/// with it **with the merge in progress** and reports it as the session's
/// [`OpenConflict`](onevcs::OpenConflict); what this adds is the two names the
/// worker reads it by and the base's commits that made the conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergeInProgress {
    /// The base's name, which the merge brought in.
    pub base_name: String,
    /// The session's branch, which the merge is into.
    pub branch_name: String,
    /// `onevcs`'s own report: the unmerged paths, the base commit and the tip.
    pub conflict: onevcs::OpenConflict,
    /// The base's commits between the branch's tip and the merged base commit
    /// that touch an unmerged path, newest first, one line each and at most
    /// [`MERGE_COMMITS_LISTED`] of them. `None` where git could not list them.
    pub commits: Option<Vec<String>>,
    /// How many such commits there were beyond the ones listed.
    pub unlisted: usize,
}

/// How many of the base's commits a conflicted dispatch is shown, so a base
/// that moved a long way cannot swallow the task it is composed into.
pub(crate) const MERGE_COMMITS_LISTED: usize = 20;

/// One task with the merge its session opened with composed into it: the
/// conflict as observed state under [`PLANNER_CONTEXT_HEADING`], and
/// [`MERGE_RESOLUTION_CRITERION`] at the end of the task's acceptance criteria.
///
/// Composed **into the rendered task** rather than by [`render_task`], because
/// the conflict exists only once the session is open, and the session is opened
/// where the dispatch runs — after the task was composed. Every other section is
/// left exactly as it was rendered, a re-dispatch's diagnosis included.
pub(crate) fn with_merge_in_progress(task: &str, merge: &MergeInProgress) -> String {
    with_merge_context(&with_merge_resolution(task, merge), merge)
}

/// The rendered task with `section` above its operational notes: above
/// `## Additional info`, or above the first section the rendering appended where
/// the task states none, and otherwise at its end.
pub(crate) fn above_notes(task: &str, section: &str) -> String {
    let above = additional_info_at(task).or_else(|| {
        [
            PLANNER_CONTEXT_HEADING,
            CROSS_REPO_REFERENCES_HEADING,
            crate::boundary::SECTION_HEADING,
        ]
        .into_iter()
        .filter_map(|heading| last_line_at(task, heading))
        .min()
    });
    match above {
        Some(at) => format!("{}\n\n{section}\n{}", task[..at].trim_end(), &task[at..]),
        None => format!("{}\n\n{section}", task.trim_end()),
    }
}

/// The criterion the judge of a conflicted dispatch reads, filled in.
pub(crate) fn merge_resolution_criterion(merge: &MergeInProgress) -> String {
    MERGE_RESOLUTION_CRITERION
        .replace("{base_commit}", &merge.conflict.base_commit)
        .replace("{branch}", &merge.branch_name)
        .replace("{paths}", &listed_paths(&merge.conflict.paths))
}

fn listed_paths(paths: &[String]) -> String {
    paths
        .iter()
        .map(|path| format!("`{path}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

// llmlint: ignore-block[changed_behavior_has_e2e] the placement a real task meets — after
// its own criteria, into the planner context a re-dispatch's diagnosis already opened — is
// driven end to end by `tests/e2e/lifecycle.rs`'s three conflict journeys, which read the
// task the worker was handed. The other arms place into a task with no criteria section,
// no planner context or an amendment, and no plan reaches a dispatch that way through a
// journey: a task without criteria is refused at plan load (C6b), and an amended
// conflicted node needs a manager's edit timed into a live conflict. Both are held by
// `a_merge_in_progress_*` in this module's tests, over the same function.
/// The task with [`MERGE_RESOLUTION_HEADING`] closing its criteria section —
/// after the task's own criteria and after any amendment — placed exactly as
/// [`amended`] places an amendment where the task states no such section.
fn with_merge_resolution(task: &str, merge: &MergeInProgress) -> String {
    let block = format!(
        "{MERGE_RESOLUTION_HEADING}\n{MERGE_RESOLUTION_PREAMBLE}\n\n- {}\n",
        merge_resolution_criterion(merge)
    );
    if let Some(end) = criteria_section_end(task) {
        let (bar, rest) = task.split_at(end);
        return if rest.trim().is_empty() {
            format!("{}\n\n{block}", bar.trim_end())
        } else {
            format!("{}\n\n{block}\n{rest}", bar.trim_end())
        };
    }
    // A task stating no criteria is given the section above its notes, as
    // [`amended`] gives it one — and, this being a rendered task, above the
    // sections the rendering appended after the task's own prose.
    let block = format!("{CRITERIA_HEADING}\n\n{block}");
    let above = additional_info_at(task).or_else(|| {
        [PLANNER_CONTEXT_HEADING, CROSS_REPO_REFERENCES_HEADING]
            .into_iter()
            .filter_map(|heading| last_line_at(task, heading))
            .min()
    });
    match above {
        Some(at) => format!("{}\n\n{block}\n{}", task[..at].trim_end(), &task[at..]),
        None => format!("{}\n\n{block}", task.trim_end()),
    }
}

/// The task with the conflict leading its planner context: first in the section
/// the task already carries — a re-dispatch's diagnosis stays below it — or in
/// one of its own, above any cross-repository references, where it carries none.
fn with_merge_context(task: &str, merge: &MergeInProgress) -> String {
    let block = merge_context(merge);
    if let Some(at) = last_line_at(task, PLANNER_CONTEXT_HEADING) {
        let mut end = at;
        let mut lines = task[at..].split_inclusive('\n');
        if let Some(heading) = lines.next() {
            end += heading.len();
        }
        if let Some(said) = lines
            .next()
            .filter(|line| line.trim_end() == OBSERVED_STATE)
        {
            end += said.len();
        }
        let (head, rest) = task.split_at(end);
        let head = if head.ends_with('\n') {
            head.to_owned()
        } else {
            format!("{head}\n")
        };
        return format!("{head}\n{block}{rest}");
    }
    let section = format!("{PLANNER_CONTEXT_HEADING}\n{OBSERVED_STATE}\n\n{block}");
    match last_line_at(task, CROSS_REPO_REFERENCES_HEADING) {
        Some(at) => format!("{}\n\n{section}\n{}", task[..at].trim_end(), &task[at..]),
        None => format!("{}\n\n{section}", task.trim_end()),
    }
}

// llmlint: ignore-end[changed_behavior_has_e2e]

/// What a conflicted dispatch is told about the merge it is standing in.
fn merge_context(merge: &MergeInProgress) -> String {
    let conflict = &merge.conflict;
    let mut said = format!(
        "This dispatch's session opened with a merge in progress. Merging the base `{base}` at \
         `{base_commit}` into this branch, `{branch}` at `{branch_tip}`, stopped on a conflict, \
         and git left the merge unfinished in the worktree: `MERGE_HEAD` names the base commit \
         and the unmerged paths below carry conflict markers.\n\nUnmerged paths:\n",
        base = merge.base_name,
        base_commit = conflict.base_commit,
        branch = merge.branch_name,
        branch_tip = conflict.branch_tip,
    );
    for path in &conflict.paths {
        said.push_str(&format!("- `{path}`\n"));
    }
    let since = format!(
        "The base's commits between `{}` and `{}` that touch those paths",
        conflict.branch_tip, conflict.base_commit
    );
    match &merge.commits {
        None => said.push_str(&format!(
            "\n{since} could not be listed; `git log {}..{} -- <path>` lists them.\n",
            conflict.branch_tip, conflict.base_commit
        )),
        Some(commits) if commits.is_empty() => {
            said.push_str(&format!("\n{since}: none touches them by name.\n"));
        }
        Some(commits) => {
            said.push_str(&format!("\n{since}, newest first:\n"));
            for commit in commits {
                said.push_str(&format!("- {commit}\n"));
            }
            if merge.unlisted > 0 {
                said.push_str(&format!(
                    "- … and {} more, not listed here: `git log {}..{} -- <path>` lists them \
                     all.\n",
                    merge.unlisted, conflict.branch_tip, conflict.base_commit
                ));
            }
        }
    }
    said.push_str(&format!(
        "\nConcluding this merge comes before anything else: resolve every unmerged path, stage \
         it, and commit the merge, so the branch gains a merge commit on top of `{branch_tip}` \
         whose parents include `{base_commit}`. Never abort the merge, and never rebase, squash \
         or force-push the branch.\n",
        branch_tip = conflict.branch_tip,
        base_commit = conflict.base_commit,
    ));
    said
}

/// Where the last line reading exactly `heading` begins, as a byte offset.
///
/// The last, because the sections this module renders are appended after the
/// task's own prose, so a task that quotes the heading itself cannot move them.
fn last_line_at(task: &str, heading: &str) -> Option<usize> {
    let mut at = 0;
    let mut found = None;
    for line in task.split_inclusive('\n') {
        if line.trim_end() == heading {
            found = Some(at);
        }
        at += line.len();
    }
    found
}

/// Whose task a note said it was updating, as the section names it.
fn addressed(addressee: crate::note::Addressee) -> &'static str {
    match addressee {
        crate::note::Addressee::Worker => "the worker",
        crate::note::Addressee::Supervisor => "the supervisor",
        crate::note::Addressee::Both => "both parties",
    }
}

/// What the conversation the note was first delivered into did with it, as the
/// section tells its reader — so a party reading a note here knows whether the
/// earlier dispatch acted on it or never saw it.
fn delivered_as(reached: &crate::note::Reached) -> &'static str {
    match reached {
        crate::note::Reached::Worker { .. } => {
            "delivered into the worker's turn, and read by the supervisor with that turn's response"
        }
        crate::note::Reached::Supervisor { .. } => {
            "delivered into the supervisor's turn, and read by the worker with that decision"
        }
        crate::note::Reached::JudgedWith { .. } => {
            "delivered into the supervisor's turn, whose decision with it in hand was completion"
        }
        crate::note::Reached::Queued => "queued to the next turn of that conversation to open",
        crate::note::Reached::Carried { .. } => {
            "delivered while no turn of that dispatch was live, and carried to this one"
        }
    }
}

/// Where the task's operational notes begin, as a byte offset of the line the
/// heading is on.
///
/// Matched as a **whole line**, so prose that mentions the heading — a task
/// telling a worker where to put something — is not mistaken for the section
/// itself. A task that spells its notes some other way has none this can find,
/// and its amendment goes at the end, which is what a task with no notes gets.
fn additional_info_at(task: &str) -> Option<usize> {
    let mut at = 0;
    for line in task.split_inclusive('\n') {
        if line.trim_end() == ADDITIONAL_INFO_HEADING {
            return Some(at);
        }
        at += line.len();
    }
    None
}

/// What the run is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    /// The goal in prose.
    pub text: String,
}

/// Whether a node is work the harness runs or an action only a person can take.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    /// Work a dispatch performs.
    #[default]
    Agent,
    /// An action only an external person or outside system can perform. The
    /// harness never infers or executes it.
    Human,
    /// A command the engine runs itself — its [`Node::command`] argv, with no shell
    /// — settling on its exit status. It dispatches no agent and opens no session.
    Command,
}

impl NodeKind {
    /// Whether this is the default kind, so serialization can omit it.
    fn is_agent(&self) -> bool {
        matches!(self, Self::Agent)
    }
}

/// What a lifecycle node's closeout does with its finished branch.
///
/// `land` is every closeout before this field existed: the branch is published
/// under its identity's policy, which lands it or opens a change request.
/// `preserve` keeps the work rather than landing it — the branch is put on the
/// identity's origin with `onevcs::preserve`, the session closes, and the node
/// settles `done` with outcome `preserved`. Written as the bare word, and
/// omitted from a node that says `land`, so a plan that never names the field
/// round-trips as it was written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Publish {
    /// Publish the branch under the identity's policy.
    #[default]
    Land,
    /// Put the branch on the identity's origin and land nothing.
    Preserve,
}

impl Publish {
    /// Whether this is the default, so serialization can omit it.
    pub fn is_land(&self) -> bool {
        matches!(self, Self::Land)
    }

    /// The word a plan spells this value with.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Land => "land",
            Self::Preserve => "preserve",
        }
    }
}

/// Read by hand rather than derived, so a value that is neither word is refused
/// in a sentence naming the field and both words it may be: serde's own
/// "unknown variant" names neither the field nor the rule, and a node carrying
/// a typo would be told nothing it could act on.
impl<'de> Deserialize<'de> for Publish {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let stated = serde_json::Value::deserialize(reader)?;
        match stated.as_str() {
            Some("land") => Ok(Self::Land),
            Some("preserve") => Ok(Self::Preserve),
            _ => Err(serde::de::Error::custom(format!(
                "`publish` is `land` or `preserve`, and this node states {stated}"
            ))),
        }
    }
}

/// One node of the DAG.
///
/// The same mapping carries a direct agent node, a lifecycle node (one that
/// names a `repo` and may run several `steps` on one branch), and a
/// `kind: human` action. Which fields a given node may set is the loader's rule,
/// not this schema's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Optional human-item description; absent nodes retain existing scheduling behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_item: Option<crate::human_items::HumanItemMetadata>,
    /// Unique within the plan.
    pub id: String,
    /// Defaults to [`NodeKind::Agent`], and is omitted when it is that, so a
    /// node round-trips as the project wrote it.
    #[serde(default, skip_serializing_if = "NodeKind::is_agent")]
    pub kind: NodeKind,
    /// A `kind: command` node's argv: the program and its arguments, run with no
    /// shell from the launch directory. Required on such a node, non-empty and its
    /// program not blank, and refused on every other kind — present at all, an empty
    /// list included. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// How long a `kind: command` node's command may run, in whole seconds, before
    /// its process tree is stopped and the node settles `command-timed-out`.
    /// Absent is no deadline at all. Refused on every other kind, and refused zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<std::num::NonZeroU64>,
    /// A guard: a program and its arguments, run with no shell from the launch directory
    /// when the node first becomes actionable, whose exit status says whether the node is
    /// needed at all. Exit 0 is needed, and the node proceeds as an unguarded one would;
    /// exit 3 settles it `done` with outcome `not-needed`, with nothing dispatched, run or
    /// raised for it; anything else settles it `failed` with outcome `guard-failed`.
    /// Allowed on an agent node, direct or lifecycle, a `kind: command` node and a
    /// `kind: human` node; refused empty, with a blank program, and beside
    /// `expects_no_diff: true`. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Vec<String>>,
    /// How long a node's [`guard`](Self::guard) may run, in whole seconds, before its
    /// process tree is stopped and the node settles `guard-failed`. Absent is 300
    /// seconds. Refused without a `guard`, and refused zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard_timeout_seconds: Option<std::num::NonZeroU64>,
    /// The task prose: `## What`, `## Why`, `## Acceptance criteria`, then
    /// `## Additional info` only when it is nonempty. A `kind: human` node
    /// carries the action prose alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The persona the dispatch runs under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// Prerequisite node ids, or cross-DAG `run:<id>#<node>` references.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<String>,
    /// The dispatch's turn budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// Ordered graph overrides applied to every agent dispatch of this node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<String>,
    /// The repository skills, by name, every worker this node dispatches must use.
    ///
    /// Allowed on an agent node — direct, lifecycle, and one with
    /// [`steps`](Self::steps), where every agent step's worker gets this list — and
    /// refused on a `kind: human` and a `kind: command` node. A name the Agent
    /// Skills rule refuses (`oneharness_core::skills::validate_name`) and a name
    /// stated twice refuse the plan, naming the node. The order is delivery order
    /// and nothing else. Each skill is located in the node's repository where the
    /// plan is read, and again in its worktree before the worker starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// The node is expected to leave the repository unchanged, so an empty diff
    /// is a completed node rather than a failed one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expects_no_diff: bool,
    /// One planner note carried to the node's next dispatch, and only that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The manager's binding ruling on this node, part of its effective task
    /// until something replaces it. Present and blank is refused where every
    /// plan and every edited graph is validated, the way `amend` refuses a blank
    /// ruling: a bar nobody can clear is not one.
    ///
    /// The other half of the pair [`context`](Self::context) is one of, and the
    /// distinction is the point of both: a note steers the worker for one
    /// dispatch and says it adds no acceptance criteria, while this is rendered
    /// into the task the worker **and its judge** are handed, on the dispatch
    /// that follows it and on every later one, until an `amend` replaces it. A
    /// turn already running is not reached: its task was composed before the
    /// ruling existed. Replace rather than
    /// append, because a bar that can only grow cannot be corrected: a ruling
    /// thought better of would otherwise go on binding the judge beside its own
    /// correction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amendment: Option<String>,
    /// Held out of every later reconcile pass until a `requeue`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parked: bool,
    /// Which executor dispatches this node. Omitted, the executor rules decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
    /// A node-scope agent-graph config overriding the default one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_graph: Option<ConfigRef>,
    /// The repository this node's work lands in, resolved through `onevcs`. Its
    /// presence is what makes the node a lifecycle node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The identity's repository type, in the vocabulary `onevcs` retired.
    ///
    /// A schema-3 field, so a plan carrying one still loads and still round-trips
    /// through a task's metadata; nothing reads it. See [`RepoType`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_type: Option<RepoType>,
    /// The identity's publication workflow, in the vocabulary `onevcs` retired.
    ///
    /// A schema-3 field for the reason [`repo_type`](Self::repo_type) is, and
    /// read by nothing for the same one. See [`Workflow`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<Workflow>,
    /// How the finished branch is published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_policy: Option<MergePolicy>,
    /// The **integration target**: the branch this node's work is cut from,
    /// kept in sync with, and — at publication — compared against. Absent, the
    /// repository identity's own default base applies.
    ///
    /// It is not a second spelling of [`branch`](Self::branch), and setting it
    /// equal to one is **not a supported way to continue an existing branch**.
    /// A node written that way would be asked at publication what its branch
    /// adds to itself, which is nothing by construction, so `onevcs` **refuses**
    /// it when the session opens rather than at the end of a dispatch nobody can
    /// use: the node settles `infrastructure-failure` carrying the sibling's own
    /// sentence, which names the spelling below.
    ///
    /// To continue work a previous attempt preserved, pin [`branch`](Self::branch)
    /// to it and leave this naming the branch the work is going to land on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Pin the work to a named branch instead of generating one.
    ///
    /// **Where the work goes**, and never what it is measured against: one
    /// branch for the node, shared by every one of its [`steps`](Self::steps).
    /// Absent, `onevcs` names the branch when it opens the node's session.
    ///
    /// A name that already exists is **continued** from its own tip, so this is
    /// the whole of what a node pinned at work a previous attempt preserved has
    /// to say — whether that work is on a session still open, a session its
    /// owner closed, or a branch somebody landed by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The change request's title. Required on a lifecycle node from
    /// [`PLAN_SCHEMA_VERSION`] on; absent, the publication takes the subject
    /// `onevcs` derives from the branch's own conventional commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The change request's body, when the planner writes it rather than
    /// leaving it to the `pr-author` graph a launch names.
    ///
    /// Publication-only, like the six fields around it: a node that carries no
    /// `repo` never publishes, so it never reads one. Accepted there rather than
    /// refused, because that is what every one of those six already does and one
    /// field answering differently is the surprise.
    // llmlint: ignore[changed_behavior_has_e2e] the journeys that matter are the ones
    // that publish, and both are driven end to end: a node stating its own body and a
    // `pr-author` dispatch drafting one. A node kind that never publishes ignoring this
    // is the plan shape's standing convention rather than behaviour this field changed,
    // so an e2e for it would pin a promise the other six do not make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Leave the change request this node publishes as a **draft** at closeout,
    /// for a person to lift: opened as one where the session holds none, and
    /// held as one where the worker opened it.
    ///
    /// The node settles `done` with outcome `change-draft` and no landing, and
    /// its dependents proceed — it is not `complete-but-draft`, because nothing
    /// in the run will ever lift it; that status is for a draft a release arrives
    /// to lift, and it holds the run. Where the node also awaits a release, the
    /// release reason wins and the node settles `complete-but-draft` as it would
    /// have. Refused at load on a node whose resolved publication opens no change
    /// request, since a draft is a state of one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    /// Whether this node's closeout lands its branch or keeps it.
    ///
    /// [`Publish::Preserve`] runs no drafter and no publication: the branch is
    /// put on the identity's origin with `onevcs::preserve`, the session closes,
    /// and the node settles `done` with outcome `preserved`, naming the branch,
    /// the commit it stands at, and what the push found to do. Refused at load on
    /// a node that publishes nothing to keep — a direct node, a `kind: human`
    /// node, an `expects_no_diff` node — and beside `draft: true`.
    ///
    /// A preserve node may depend on any number of preserve nodes; a landing node (`publish` omitted
    /// or `"land"`, including `draft: true`) depending on one is refused with `depends_on_preserved`
    /// at load and every live edit. A node that lands nothing (a direct node, a `kind: human`
    /// or `kind: command` node, or an `expects_no_diff` node) may depend on one as an ordering
    /// edge: it is dispatched after the preserve node settles, and the edge gives it no session
    /// base and the preserve node no stacking ancestry. Among its same-repository in-run
    /// preserve dependencies, none leaves placement unchanged, one is its base dependency, and
    /// several select the candidate whose stacking chain contains every other candidate. A
    /// stacking parent is the node's own base
    /// dependency: every link is a same-repository preserve dependency whose kept branch supplies the
    /// session base. Ordering-only paths through another repository, landing work or a non-lifecycle
    /// node never count as ancestry. Independent candidates are refused as a fan-in naming the node
    /// and candidates: a session starts from one kept branch and merging kept branches is not
    /// supported. A same-repository preserve dependency beside the node's own `base_branch` is
    /// refused as two answers to where its session starts. At dispatch, `SessionRequest.base` is the
    /// base dependency's settled kept `branch`, including a retry replacement's branch and when the
    /// dependent continues its own branch through retry or resume; the dependent's new branch still
    /// uses the branch template. A base dependency recorded `done` without a branch fails the
    /// dependent as `infrastructure-failure`, naming the dependency, before any dispatch, without
    /// falling back to the default base. Cross-repository preserve dependencies order only: the
    /// dependent starts from its own repository's base and refers to the other repository's work.
    /// Cross-DAG references are unchanged. Failed or skipped dependencies skip their dependents;
    /// retry re-points them to the replacement, whose kept branch supplies their base.
    /// Unequal repository spellings on a preserve edge must both resolve to readable identities or
    /// the edge is refused at load and live edit, naming both spellings; equal spellings still denote
    /// the same repository when identity lookup is unreadable. If dispatch-time identity resolution
    /// changes the accepted base decision, the dependent fails as `infrastructure-failure` before
    /// dispatch.
    /// A schema-3 field, refused by name below that version.
    #[serde(default, skip_serializing_if = "Publish::is_land")]
    pub publish: Publish,
    /// The registered checkout the per-run clone is cut from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_checkout: Option<String>,
    /// The pool size this node's session open places against, over everything
    /// the host configures for the identity.
    ///
    /// The sibling's own override and none of this crate's: `0` places the
    /// session fresh under `runs/` and still spends the overflow, `N` may cut a
    /// warm slot while fewer than `N` exist, and it removes no slot. Absent —
    /// which is every plan written before this field existed — the host's
    /// resolution decides. Copied onto the session request as it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<u32>,
    /// The overflow bound this node's session open is admitted against, over
    /// everything the host configures for the identity.
    ///
    /// The sibling's [`Bound`](onevcs::Bound): an integer, or `unlimited`, which
    /// is how one node opts out of the cap. Absent, the host's resolution
    /// decides. Copied onto the session request as it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow: Option<onevcs::Bound>,
    /// Several agent and human steps run in sequence on one branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<Step>>,
    /// Continue preserved work rather than cutting a fresh branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// Whether this node waits for the **work** of its dependencies or for the
    /// **releases** that carry it.
    ///
    /// The first rung of a four-rung chain, and the only one a plan states: the
    /// repository rung and the global rung are `onevcs`'s, and `fast` is the
    /// floor beneath both. Absent — which is every plan written before this
    /// field existed — the node resolves through the three rungs below it, and a
    /// host that has configured nothing resolves to `fast`, which is the
    /// behaviour it always had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adoption: Option<Adoption>,
    /// The release target each dependency is consumed at, by **dependency node
    /// id**.
    ///
    /// Keyed by node rather than by repository because the dependency is a node:
    /// two nodes in one repository can legitimately want different targets — a
    /// crate and a wheel cut from the same tree — and a repository key could not
    /// tell them apart. A dependency this names none for takes the target its
    /// own repository declaration marks as the default, so a plan states a
    /// target only where the default is not what it wants.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub consumes: BTreeMap<String, TargetName>,
    /// The tickets this node's work delivers, as qualified onetaskgraph task ids.
    ///
    /// Read off the task's own `delivers` field, never off metadata. What moves a ticket is
    /// the store's relation between the two tasks: the write-back projects this node's status
    /// and this list, and the store re-evaluates every ticket named here on that write. A
    /// ticket is delivered by at most one node of a plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivers: Vec<String>,
    /// The onetaskgraph task this node was read out of, as that store reports it.
    ///
    /// Filled from the task itself where a plan is read, never from metadata: a task
    /// stating `onepipeline.task_record` is refused as not a node field. What a branch
    /// this node's session cuts is named from — see [`TaskRecord`]. Absent on a node no
    /// task was read for, such as one a live edit added, and a `retry` replacement that
    /// states none inherits the one the node it supersedes carried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_record: Option<TaskRecord>,
    /// The qualified authoring task whose held images a creating write-back carries.
    /// Stated only by live `add` and `retry` edits; absent on nodes read from a plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets_from: Option<onetaskgraph_core::GlobalId>,
    /// Whether the node's work is public or private, as its own task classifies it: the
    /// store's `classification` of that task, never its project's and never metadata, so a
    /// public task of a private coordinating project is public. Omitted when public, the default,
    /// so a plan written before the field existed round-trips unchanged.
    ///
    /// A node's **clearance** is the stricter of this and the effective visibility of
    /// every repository it names, so a public classification never downgrades a node
    /// whose repository is private.
    #[serde(
        default,
        skip_serializing_if = "onetaskgraph_plugin_api::Classification::is_public"
    )]
    pub classification: onetaskgraph_plugin_api::Classification,
}

/// The human-facing fields of the onetaskgraph task a node was read out of.
///
/// Carried so the name of the branch a node's session cuts can say which ticket it
/// is for: `task.key`, `task.id` and `task.title` of the branch-name template are
/// these fields, and `task.delivers` is the node's own [`Node::delivers`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecord {
    /// The task's native id in its source: the half of its qualified id after the
    /// source's name.
    pub id: String,
    /// The short handle the task's source shows people — a Linear issue's `ENG-123`,
    /// a GitHub issue's number. Absent where the source has none, which is every
    /// `local-md` task; never a copy of [`id`](Self::id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The task's own title.
    pub title: String,
    /// The source the task's own item is in, where that is not the launched project's: a
    /// task of one of the home's member projects. Absent for a task of the home itself,
    /// which is every task of a plan read from one source — so a record written before a
    /// plan could span sources reads exactly as it did. A name no source could carry is
    /// refused where the record is read, by the store's own name type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<onetaskgraph_plugin_api::SourceName>,
    /// Every repository the task names, where it names more than the one a node's
    /// `repo` carries. A node's work lands in its `repo` alone; the rest are what the
    /// task concerns, and a private one among them makes the node private and puts it
    /// in the run's term scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<String>,
    /// A `kind: human` node's store priority, which the human item raised for it
    /// carries. Absent for every other node and for a task with none, so a record
    /// written before it existed reads exactly as it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<onetaskgraph_plugin_api::Priority>,
}

/// Whether a repository is one person's or a team's — the vocabulary a schema-3
/// plan's `repo_type` is written in.
///
/// Declared here, and not re-exported from the sibling, because `onevcs` 0.20.0
/// **retired** it: an identity records no publication classification any more,
/// every decision the two inferred fields made is the resolved publication
/// policy's, and its registry drops both keys on the next write. The plan schema
/// still names the field, so a plan that wrote one is still a legal document —
/// which means its two spellings have to be refused and accepted exactly as they
/// were, and that is the whole of what this type is for. Nothing reads a value of
/// it, and a node carrying one publishes exactly as one carrying none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoType {
    /// One owner, who may integrate their own work.
    SingleOwner,
    /// A team, whose work is reviewed before it lands.
    Team,
}

/// Whether an identity's work publishes locally or through the remote host — the
/// vocabulary a schema-3 plan's `workflow` is written in, kept for the reason
/// [`RepoType`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Workflow {
    /// Merged in a local checkout and pushed.
    Local,
    /// Published as a change request on the remote host.
    Remote,
}

/// One step of a lifecycle node, sharing that node's branch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Unique within the node.
    pub id: String,
    /// Defaults to [`NodeKind::Agent`], and is omitted when it is that, so a
    /// node round-trips as the plan file wrote it.
    #[serde(default, skip_serializing_if = "NodeKind::is_agent")]
    pub kind: NodeKind,
    /// The step's task prose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The persona this step runs under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// Prerequisite step ids within the same node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<String>,
    /// The step's turn budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// The step is expected to leave the repository unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expects_no_diff: bool,
    /// Which executor dispatches this step. Omitted, the node's choice applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
    /// A node-scope agent-graph config overriding this step's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_graph: Option<ConfigRef>,
}

/// Where a node picks preserved work back up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    /// The preserved branch to continue on.
    pub branch: String,
    /// The commit on it the continuation starts from.
    ///
    /// A commit **reachable on the remote**: the machine that continues a node
    /// is not the machine that made it, so a local-only revision names nothing
    /// the continuation can fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<String>,
    /// The steps that branch already carries, which the continuation skips.
    ///
    /// Empty — or absent — re-runs the whole workstream. That is the safe
    /// direction: work is repeated, never skipped or lost, and only a step this
    /// crate watched finish is ever named here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed_steps: Vec<String>,
}

/// One out-of-repository dependency, as the run can name it at dispatch time.
///
/// Every cell is what this run **observed**, and a cell it could not observe is
/// empty rather than absent: a worker needs to see that a dependency exists even
/// where the run cannot yet say which branch or commit it is on, and a row
/// dropped for a missing cell would hide the dependency itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrossRepoReference {
    /// The dependency, as the plan names it — a node id, or a cross-DAG
    /// `run:<id>#<node>` reference.
    pub dependency: String,
    /// The repository identity its work lands in.
    pub repository: String,
    /// The branch the work is on.
    pub branch: String,
    /// The commit that work reached its base at.
    pub commit: String,
    /// The release target this node consumes that repository at.
    pub release_target: String,
    /// The version the release carrying that work arrived at.
    ///
    /// Empty where no release has arrived — which is a fast-adoption node at its
    /// first render, whose whole condition is that the work is finished and the
    /// release is not out. A `published` node's rows all carry one, because it was
    /// not started until they did, and this is the only place that node ever meets
    /// the version it is building against.
    pub version: String,
    /// The template this dependency's producer instructs its consumers with,
    /// resolved through `onevcs`'s three layers.
    ///
    /// Producer knowledge: the pinning rule a consuming worker could not have
    /// known, stated by the repository that knows it. `None` is a producer that
    /// declares none, whose consumers get [`DEFAULT_ADOPTION_INSTRUCTION`] and are
    /// therefore unaffected by there being templates at all.
    pub adoption_instructions: Option<InstructionTemplate>,
}

impl CrossRepoReference {
    /// The row this reference renders as, cells in the header's order.
    fn row(&self) -> String {
        format!(
            "| {} | {} | {} | {} | {} | {} |",
            cell(&self.dependency),
            cell(&self.repository),
            cell(&self.branch),
            cell(&self.commit),
            cell(&self.release_target),
            cell(&self.version),
        )
    }

    fn arrival_line(&self) -> String {
        format!(
            "- {} — {} {}",
            self.repository, self.release_target, self.version
        )
    }

    fn adopting(&self) -> String {
        match self.release_target.is_empty() {
            true => self.repository.clone(),
            false => format!("{} {}", self.repository, self.release_target),
        }
    }

    /// What this dependency's producer states about adopting it, rendered.
    ///
    /// [`DEFAULT_ADOPTION_INSTRUCTION`] for a producer that declares no template,
    /// and for one whose template renders to nothing or does not render at all:
    /// the template parsed where `onevcs` read the declaration, so what is left
    /// here is a render this host cannot complete, and an instruction that came
    /// out empty says less to a worker than the default does. Never a refusal —
    /// a dispatch is not failed over the sentence at the bottom of its reference
    /// block.
    pub fn instruction(&self) -> String {
        let Some(template) = self.adoption_instructions.as_ref() else {
            return DEFAULT_ADOPTION_INSTRUCTION.to_owned();
        };
        minijinja::Environment::new()
            .render_str(template, self.variables())
            .ok()
            .map(|rendered| rendered.trim().to_owned())
            .filter(|rendered| !rendered.is_empty())
            .unwrap_or_else(|| DEFAULT_ADOPTION_INSTRUCTION.to_owned())
    }

    /// What a template is rendered against, keyed by
    /// [`ADOPTION_INSTRUCTION_VARIABLES`].
    fn variables(&self) -> BTreeMap<&'static str, &str> {
        BTreeMap::from([
            ("dependency", self.dependency.as_str()),
            ("repository", self.repository.as_str()),
            ("branch", self.branch.as_str()),
            ("commit", self.commit.as_str()),
            ("target", self.release_target.as_str()),
            ("version", self.version.as_str()),
        ])
    }
}

/// One cell of the reference table, held to what a table row may carry.
///
/// Every cell's text came from somewhere else: a repository identity and a
/// release target out of this host's own configuration, a branch and a commit out
/// of git, and either of the last two out of *another run's* ledger. A `|` in any
/// of them ends the cell early and a newline ends the row, so what a worker reads
/// would be a row about a dependency nobody has — which is exactly the misreading
/// the block exists to prevent. Escaped rather than refused, because the point of
/// a row is that the dependency is visible.
fn cell(value: &str) -> String {
    let mut rendered = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '|' => rendered.push_str("\\|"),
            _ if character.is_control() || character.is_whitespace() => rendered.push(' '),
            _ => rendered.push(character),
        }
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run's `plan.json` as a build before plans could span sources wrote it — its task
    /// record naming no source — loads through the ledger's own reader, and that task record is
    /// written back exactly as the older build wrote it; a member task's record carries its
    /// source, round-trips with it, and is refused naming a source no store could carry.
    #[test]
    fn an_older_ledgers_task_record_loads_and_writes_back_unchanged() {
        let older = serde_json::json!({
            "schema_version": PLAN_SCHEMA_VERSION,
            "name": "older",
            "tasks": [{
                "id": "build", "persona": "engineer", "title": "feat: build it",
                "task": "## What\nBuild it.\n\n## Acceptance criteria\n- It is built.",
                "task_record": {"id": "board/000-build", "key": "ENG-1", "title": "feat: build it"},
            }],
        });
        let dir =
            std::env::temp_dir().join(format!("onepipeline-older-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let path = dir.join("plan.json");
        std::fs::write(&path, older.to_string()).expect("the older ledger plan is written");
        let read: Plan = crate::ledger::read_json(&path).expect("the older ledger plan loads");
        std::fs::remove_dir_all(&dir).ok();
        let record = read.tasks[0].task_record.clone().expect("a task record");
        assert_eq!(record.source, None);
        assert!(
            serde_json::to_value(&record)
                .expect("a record serializes")
                .get("source")
                .is_none(),
            "a record naming no source wrote a `source` key"
        );
        let written = serde_json::to_value(&read).expect("a plan serializes");
        assert_eq!(
            written["tasks"][0]["task_record"], older["tasks"][0]["task_record"],
            "the record was written back otherwise than the older build wrote it"
        );

        let member = TaskRecord {
            source: Some(onetaskgraph_plugin_api::SourceName::new("linear").expect("a name")),
            ..record
        };
        let carried = serde_json::to_value(&member).expect("a record serializes");
        assert_eq!(
            carried["source"],
            serde_json::Value::String("linear".to_owned()),
            "a member's source is not written as the plain source-name string"
        );
        assert_eq!(
            serde_json::from_value::<TaskRecord>(carried.clone()).expect("a record parses"),
            member
        );
        let mut misnamed = carried;
        misnamed["source"] = serde_json::json!("Not A Source");
        assert!(
            serde_json::from_value::<TaskRecord>(misnamed).is_err(),
            "a record naming no source a store could carry was read"
        );
    }

    #[test]
    fn snapshots_without_assets_from_stay_byte_identical_and_stated_sources_round_trip() {
        let old = r#"{"schema_version":3,"concurrency":4,"tasks":[{"id":"drawn","task":"prose"}]}"#;
        let read: Plan = serde_json::from_str(old).expect("the older snapshot reads");
        assert!(read.tasks[0].assets_from.is_none());
        assert_eq!(
            serde_json::to_string(&read).expect("the snapshot writes"),
            old
        );
        let mut read = read;
        read.tasks[0].assets_from = Some("images:author/task".parse().expect("a qualified task"));
        let written = serde_json::to_string(&read).expect("the source writes");
        let again: Plan = serde_json::from_str(&written).expect("the source reads");
        assert_eq!(again, read);
        assert_eq!(again.schema_version, PLAN_SCHEMA_VERSION);
    }

    /// C6b, called directly: each rule is refused by its own name, in order, and
    /// a section that ends the body or is followed by further sections passes
    /// with an item.
    #[test]
    fn c6b_refuses_each_rule_by_name_and_passes_a_listed_section_wherever_it_sits() {
        for (task, rule) in [
            ("## What\nBuild it.", CriteriaRule::NoSection),
            ("### Acceptance criteria\n- deeper", CriteriaRule::NoSection),
            (
                "  ## Acceptance criteria\n- indented",
                CriteriaRule::NoSection,
            ),
            (
                "## Acceptance criteria\n- one\n\n## Acceptance criteria\n- two",
                CriteriaRule::Repeated,
            ),
            (
                "## Acceptance criteria\n\nProse only.",
                CriteriaRule::NoneListed,
            ),
            (
                "## Acceptance criteria\n- \n*   \n1. ",
                CriteriaRule::NoneListed,
            ),
            (
                "## Acceptance criteria\n+ plus\n1) paren",
                CriteriaRule::NoneListed,
            ),
            (
                "## Acceptance criteria\n## Next\n- after",
                CriteriaRule::NoneListed,
            ),
            ("## Acceptance criteria", CriteriaRule::NoneListed),
        ] {
            assert_eq!(check_criteria(task), Err(rule), "{task:?}");
        }
        for task in [
            "## What\nBuild it.\n\n## Acceptance criteria\n- it builds.",
            "## Acceptance criteria  \n\n* starred\n\n## Additional info\nNotes.",
            "## Acceptance criteria\n\n### Amendment\n  12. numbered and indented\n## Next",
        ] {
            assert_eq!(check_criteria(task), Ok(()), "{task:?}");
        }
        assert_eq!(CriteriaRule::NoSection.to_string(), "no criteria section");
        assert_eq!(
            CriteriaRule::Repeated.to_string(),
            "criteria section repeated"
        );
        assert_eq!(CriteriaRule::NoneListed.to_string(), "no criteria listed");
    }

    /// A task that passes C6b renders its amendment exactly as before: `amended`
    /// keeps its placement, into the one section the check found.
    #[test]
    fn a_task_passing_c6b_is_amended_into_its_one_section() {
        let task =
            "## What\nBuild.\n\n## Acceptance criteria\n- it builds.\n\n## Additional info\nNotes.";
        assert_eq!(check_criteria(task), Ok(()));
        let rendered = amended(task, "Also test it.");
        assert_eq!(
            rendered,
            format!(
                "## What\nBuild.\n\n## Acceptance criteria\n- it builds.\n\n{AMENDMENT_HEADING}\n\
                 {AMENDMENT_PRECEDENCE}\n\n- Also test it.\n\n## Additional info\nNotes."
            )
        );
        assert_eq!(check_criteria(&rendered), Ok(()));
    }

    /// This schema's own source, which is where its documentation lives.
    ///
    /// `docs/contract.md` names the node shapes and not what each field of one
    /// means, so the doc comments here are the whole of the plan schema's
    /// documentation — and a statement nothing checks is one that goes stale the
    /// first time somebody trims it.
    const SCHEMA: &str = include_str!("plan.rs");

    /// The doc comment a field carries, as this file writes it.
    ///
    /// The contiguous `///` lines immediately above the declaration, joined into
    /// one string. Empty when the field is not declared at all, which fails the
    /// assertion that reads it rather than passing an empty search.
    fn documentation_of(field: &str) -> String {
        let declaration = format!("pub {field}:");
        let mut lines: Vec<&str> = Vec::new();
        for line in SCHEMA.lines() {
            let line = line.trim();
            if line.starts_with("///") {
                lines.push(line.trim_start_matches("///").trim());
                continue;
            }
            if line.starts_with(&declaration) {
                return lines.join(" ");
            }
            // Anything else — an attribute is the ordinary case — leaves the
            // comment standing, and a blank line or another item ends it.
            if !line.starts_with('#') {
                lines.clear();
            }
        }
        String::new()
    }

    /// The two fields that decide where a lifecycle node's work goes and what it
    /// is measured against say which is which.
    ///
    /// A drift test rather than a restatement: it holds the *claims* and not the
    /// wording, so the sentences can be rewritten and only removing what they
    /// say fails. The other half — that the consequence it names is still what
    /// happens — is
    /// `a_node_whose_base_branch_is_its_branch_is_refused_and_told_what_continues_a_branch`
    /// in `tests/e2e/lifecycle.rs`, which drives a plan written that way through
    /// the real repository side, beside `session_reuse.rs` for the spelling it
    /// points a planner at. Between them the statement cannot go stale in either
    /// direction: one fails if the documentation stops saying it, the others if
    /// the behaviour stops doing it.
    #[test]
    fn the_schema_says_what_branch_and_base_branch_mean_for_a_lifecycle_node() {
        let branch = documentation_of("branch");
        for claim in ["Where the work goes", "continued"] {
            assert!(
                branch.contains(claim),
                "`branch` no longer documents '{claim}', which is what tells a planner \
                 that pinning it is the whole of how work already on a branch is \
                 continued: {branch}"
            );
        }
        let base = documentation_of("base_branch");
        for claim in [
            "integration target",
            "compared against",
            "not a supported way to continue an existing branch",
            "refuses",
        ] {
            assert!(
                base.contains(claim),
                "`base_branch`'s documentation no longer states '{claim}', which is what \
                 stops a planner writing `base_branch` equal to `branch` and reading the \
                 refusal it earns as a verdict about the work: {base}"
            );
        }
    }

    #[test]
    fn a_planner_note_renders_as_its_own_section_and_disclaims_itself() {
        let node = Node {
            id: "build".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nship it".into()),
            context: Some("the fixture moved to tests/data".into()),
            ..Node::default()
        };
        let rendered = node.rendered_task();
        assert!(rendered.starts_with("## What\nship it"), "{rendered}");
        assert!(rendered.contains(PLANNER_CONTEXT_HEADING), "{rendered}");
        assert!(
            rendered.contains("adds no acceptance criteria"),
            "{rendered}"
        );
        assert!(
            rendered.contains("the fixture moved to tests/data"),
            "{rendered}"
        );
    }

    /// An amendment is the opposite of the note beside it, and every half is
    /// asserted: it is rendered **inside** the task's acceptance criteria as
    /// clauses of that one section, it opens by claiming precedence over the
    /// whole task, it carries no disclaimer of its own, and it sits **above**
    /// the operational notes rather than among them — and never as a section of
    /// its own beside the criteria it overrides.
    #[test]
    fn an_amendment_renders_into_the_acceptance_criteria_and_states_its_precedence() {
        let node = Node {
            id: "build".into(),
            persona: Some("engineer".into()),
            task: Some(
                "## What\nship it\n\n## Acceptance criteria\n\n- it ships\n\n\
                 ## Additional info\n\nRun the gate once, over the finished tree.\n"
                    .into(),
            ),
            amendment: Some("The four comment lines are out of scope: leave them.".into()),
            ..Node::default()
        };
        let rendered = node.rendered_task();
        assert_eq!(
            rendered,
            format!(
                "## What\nship it\n\n## Acceptance criteria\n\n- it ships\n\n\
                 ### Amendment\n{AMENDMENT_PRECEDENCE}\n\n\
                 - The four comment lines are out of scope: leave them.\n\n\
                 ## Additional info\n\nRun the gate once, over the finished tree.\n"
            )
        );
        assert!(
            !rendered.contains("\n## Amendment\n")
                && rendered.matches("## Acceptance criteria").count() == 1,
            "the amendment is a section beside the criteria rather than part of them:\n{rendered}"
        );
        assert!(
            AMENDMENT_PRECEDENCE.contains("takes precedence over the whole task")
                && AMENDMENT_PRECEDENCE.contains("the clause here wins"),
            "the amendment does not state its precedence over the whole task: {AMENDMENT_PRECEDENCE}"
        );
        // The note's disclaimer is the note's. An amendment that carried one
        // would be the very thing this lever exists because `context` is.
        assert!(
            !rendered.contains("adds no acceptance criteria"),
            "the amendment disclaimed itself:\n{rendered}"
        );
        // And the notes it sits above are still there, whole.
        assert!(
            rendered.contains("Run the gate once, over the finished tree."),
            "{rendered}"
        );
    }

    fn a_merge(commits: Option<Vec<String>>, unlisted: usize) -> MergeInProgress {
        MergeInProgress {
            base_name: "main".into(),
            branch_name: "feature/x".into(),
            conflict: onevcs::OpenConflict {
                paths: vec!["Cargo.lock".into(), "src/a.rs".into()],
                base_commit: "b".repeat(40),
                branch_tip: "t".repeat(40),
            },
            commits,
            unlisted,
        }
    }

    /// A conflicted dispatch's task carries the conflict first in its planner
    /// context — above a re-dispatch's diagnosis, below nothing — and the
    /// engine's criterion last in its acceptance criteria, after the task's own
    /// and after the amendment, above every section that follows.
    #[test]
    fn a_merge_in_progress_leads_the_context_and_closes_the_criteria() {
        let node = Node {
            id: "build".into(),
            task: Some(
                "## What\nship it\n\n## Acceptance criteria\n\n- it ships\n\n\
                 ## Additional info\n\nRun the gate.\n"
                    .into(),
            ),
            amendment: Some("Also test it.".into()),
            context: Some("The previous attempt's publication failed.".into()),
            ..Node::default()
        };
        let merge = a_merge(Some(vec!["abc1234 feat: move a".into()]), 0);
        let rendered = with_merge_in_progress(&node.rendered_task(), &merge);
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is not rendered:\n{rendered}"))
        };
        assert!(at("- it ships") < at(AMENDMENT_HEADING), "{rendered}");
        assert!(
            at(AMENDMENT_HEADING) < at(MERGE_RESOLUTION_HEADING)
                && at(MERGE_RESOLUTION_HEADING) < at(ADDITIONAL_INFO_HEADING),
            "{rendered}"
        );
        assert!(
            rendered.contains(&format!(
                "{MERGE_RESOLUTION_HEADING}\n{MERGE_RESOLUTION_PREAMBLE}\n\n- {}\n",
                merge_resolution_criterion(&merge)
            )),
            "{rendered}"
        );
        assert!(
            merge_resolution_criterion(&merge).contains(&format!(
                "The merge of `{}` into `feature/x`",
                "b".repeat(40)
            )) && merge_resolution_criterion(&merge).contains("`Cargo.lock`, `src/a.rs`"),
            "{}",
            merge_resolution_criterion(&merge)
        );
        assert_eq!(
            rendered.matches(PLANNER_CONTEXT_HEADING).count(),
            1,
            "{rendered}"
        );
        assert_eq!(rendered.matches(CRITERIA_HEADING).count(), 1, "{rendered}");
        assert!(
            at(PLANNER_CONTEXT_HEADING) < at(OBSERVED_STATE)
                && at(OBSERVED_STATE) < at("opened with a merge in progress")
                && at("opened with a merge in progress") < at("The previous attempt's"),
            "{rendered}"
        );
        for names in [
            "- `Cargo.lock`",
            "- `src/a.rs`",
            "- abc1234 feat: move a",
            "Never abort the merge, and never rebase, squash or force-push the branch.",
        ] {
            assert!(
                rendered.contains(names),
                "{names:?} is not rendered:\n{rendered}"
            );
        }
        assert!(check_criteria(&rendered).is_ok(), "{rendered}");
    }

    /// A task with no planner context and no criteria is given both, the
    /// context above the reference block a fast-adoption node carries; a long
    /// list says how many it left out, and one git could not make says so.
    #[test]
    fn a_merge_in_progress_opens_the_sections_a_task_lacks_and_bounds_its_list() {
        let task = "## What\nship it\n\n## Cross-repository references\n\n| row |\n";
        let rendered = with_merge_in_progress(task, &a_merge(Some(vec!["c1 one".into()]), 7));
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is not rendered:\n{rendered}"))
        };
        assert!(
            at(CRITERIA_HEADING) < at(MERGE_RESOLUTION_HEADING)
                && at(MERGE_RESOLUTION_HEADING) < at(PLANNER_CONTEXT_HEADING)
                && at(PLANNER_CONTEXT_HEADING) < at(CROSS_REPO_REFERENCES_HEADING),
            "{rendered}"
        );
        assert!(
            rendered.contains("- … and 7 more, not listed here"),
            "{rendered}"
        );
        assert!(check_criteria(&rendered).is_ok(), "{rendered}");

        let unread = with_merge_in_progress("## What\nship it\n", &a_merge(None, 0));
        assert!(unread.contains("could not be listed"), "{unread}");
        let none = with_merge_in_progress("## What\nship it\n", &a_merge(Some(vec![]), 0));
        assert!(none.contains("none touches them by name"), "{none}");
    }

    /// The notes an earlier dispatch of the node read render with the amendment's
    /// authority, after the amendment and above the operational notes, saying
    /// which party each was for, what the conversation it reached did with it,
    /// and — for one that bound a criterion — that the criterion is part of the
    /// bar. A step composed with none renders exactly what it always rendered.
    #[test]
    fn the_notes_an_earlier_dispatch_read_render_as_rulings_above_the_operational_notes() {
        let node = Node {
            id: "build".into(),
            task: Some(
                "## What\nship it\n\n## Acceptance criteria\n\n- it ships\n\n\
                 ## Additional info\n\nRun the judged lint tier before you report.\n"
                    .into(),
            ),
            amendment: Some("The four comment lines are out of scope: leave them.".into()),
            context: Some("the fixture moved".into()),
            ..Node::default()
        };
        let step = Step {
            id: "build".into(),
            task: node.task.clone(),
            ..Step::default()
        };
        let notes = [
            crate::note::RecordedNote {
                addressee: crate::note::Addressee::Both,
                text: "the judged lint tier is a toolchain failure today: do not re-run it, \
                       and do not fail the node for not having re-run it"
                    .parse()
                    .expect("a usable note"),
                criterion: None,
                reached: crate::note::Reached::Worker { turn: None },
                provenance: crate::provenance::Provenance::Manager,
                ruling: None,
            },
            crate::note::RecordedNote {
                addressee: crate::note::Addressee::Worker,
                text: "bump the fixture\nand say so"
                    .parse()
                    .expect("a usable note"),
                criterion: Some(
                    "`version.txt` holds `v: 2`"
                        .parse()
                        .expect("a usable criterion"),
                ),
                reached: crate::note::Reached::Carried { reason: None },
                provenance: crate::provenance::Provenance::User,
                ruling: Some(crate::ruling::Reference::Command {
                    envelope: 4,
                    index: 1,
                }),
            },
        ];
        let rendered = step.rendered_task_carrying(&node, &[], &notes);
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is not in:\n{rendered}"))
        };
        assert!(
            at(AMENDMENT_HEADING) < at(MANAGER_NOTES_HEADING)
                && at(MANAGER_NOTES_HEADING) < at("## Additional info")
                && at("## Additional info") < at(PLANNER_CONTEXT_HEADING),
            "the notes are not between the amendment and the operational notes:\n{rendered}"
        );
        // The authority is the amendment's, stated once per section — and the
        // section's head is asserted whole, so a run of spaces a wrapped literal
        // leaves behind cannot pass as prose.
        assert!(
            rendered.contains(
                "## Manager notes\nWhere this section and the operational notes below disagree, \
                 this section wins.\n\nThese notes were delivered to this node during an \
                 earlier dispatch of it, and this dispatch continues that node's work: each \
                 stands here exactly as it stood there, for the worker and for the supervisor \
                 alike, under the line that says whose ruling it is. A note that states a \
                 criterion is part of the bar this node is judged against.\n\n1. Addressed to \
                 both parties"
            ),
            "the section's head is not rendered as one paragraph of prose:\n{rendered}"
        );
        assert_eq!(
            rendered.matches(AMENDMENT_PRECEDENCE).count(),
            1,
            "{rendered}"
        );
        assert_eq!(rendered.matches(NOTES_PRECEDENCE).count(), 1, "{rendered}");
        for said in [
            "1. Addressed to both parties — delivered into the worker's turn, and read by the \
             supervisor with that turn's response.",
            "   > the judged lint tier is a toolchain failure today",
            "2. Addressed to the worker — delivered while no turn of that dispatch was live, \
             and carried to this one.",
            "   > bump the fixture\n   > and say so\n   Criterion: `version.txt` holds `v: 2`",
            // Each note under whose ruling it is: the manager's, declinable, and
            // the user's, binding and naming no reference.
            "response.\n   Ruling from the manager: a strong default you may decline",
            "carried to this one.\n   Ruling from the user, relayed by the manager: it binds.",
            "part of the bar this node is judged against",
            // And everything around it is still there, whole.
            "The four comment lines are out of scope: leave them.",
            "Run the judged lint tier before you report.",
            "the fixture moved",
        ] {
            assert!(
                rendered.contains(said),
                "the rendering lacks {said:?}:\n{rendered}"
            );
        }
        assert_eq!(
            step.rendered_task_carrying(&node, &[], &[]),
            step.rendered_task_for(&node, &[]),
            "a step composed with no notes renders differently from one never offered any"
        );
        assert!(!step
            .rendered_task_for(&node, &[])
            .contains(MANAGER_NOTES_HEADING));
    }

    /// A task with no operational notes and no criteria section takes its
    /// amendment at the end, under a criteria section opened for it, and a node
    /// with no amendment renders exactly what it always rendered.
    #[test]
    fn an_amendment_lands_at_the_end_of_a_task_that_states_no_operational_notes() {
        let mut node = Node {
            id: "build".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nship it".into()),
            ..Node::default()
        };
        assert_eq!(node.rendered_task(), "## What\nship it");

        node.amendment = Some("Leave the comments.".into());
        assert_eq!(
            node.rendered_task(),
            format!(
                "## What\nship it\n\n\
                 ## Acceptance criteria\n\n\
                 ### Amendment\n\
                 {AMENDMENT_PRECEDENCE}\n\n\
                 - Leave the comments.\n"
            )
        );

        // Blank is nothing, exactly as a blank note is: whitespace does not
        // become a section of its own.
        node.amendment = Some("   \n".into());
        assert_eq!(node.rendered_task(), "## What\nship it");

        // Prose that *mentions* the heading is not the section, so an amendment
        // is not hidden inside a paragraph telling a worker where notes go.
        node.amendment = Some("Leave the comments.".into());
        node.task = Some("## What\nput it under ## Additional info when you write one".into());
        let rendered = node.rendered_task();
        assert!(
            rendered.trim_end().ends_with("Leave the comments."),
            "prose naming the heading was read as the section:\n{rendered}"
        );
    }

    /// Both levers on one node, and each says what it is.
    ///
    /// The amendment is part of the task the judge reads; the note follows it,
    /// under its own heading, still disclaiming itself. A run that carried one
    /// and lost the other would be the failure this pair exists to end.
    #[test]
    fn a_node_carrying_both_levers_renders_each_under_its_own_heading() {
        let node = Node {
            id: "build".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nship it\n\n## Additional info\n\nrun the gate.\n".into()),
            amendment: Some("Leave the comments.".into()),
            context: Some("the fixture moved to tests/data".into()),
            ..Node::default()
        };
        let rendered = node.rendered_task();
        let at = |needle: &str| rendered.find(needle).expect("it is rendered");
        assert!(
            at(AMENDMENT_HEADING) < at("## Additional info")
                && at("## Additional info") < at(PLANNER_CONTEXT_HEADING),
            "{rendered}"
        );
        assert!(
            rendered.contains("adds no acceptance criteria"),
            "{rendered}"
        );
        assert!(rendered.contains(AMENDMENT_PRECEDENCE), "{rendered}");
    }

    /// Every word of an amendment is kept and only its shape changes: a sentence
    /// is one clause, a bullet or a numbered item is one clause each, a wrapped
    /// line rejoins the clause above it, and a heading — an amendment written as
    /// a task states one over its own bar — is a label rather than a heading, so
    /// it cannot end the section it is rendered into.
    #[test]
    fn an_amendments_clauses_are_its_bullets_and_paragraphs_and_a_heading_is_a_label() {
        let amendment = "## What\nWork.\n\n## Acceptance criteria\n\n\
                         - the row in `notes.md`\n  is `state: done`\n* second\n+ third\n\
                         1. fourth\n2) fifth\n\nTwo lines\nof one ruling.\n\n\n#not a heading\n";
        assert_eq!(
            amendment_clauses(amendment),
            "**What**\n\n- Work.\n\n**Acceptance criteria**\n\n\
             - the row in `notes.md` is `state: done`\n- second\n- third\n- fourth\n- fifth\n\
             - Two lines of one ruling.\n- #not a heading\n"
        );
        // And the criteria section that is rendered into stays one section: a
        // task whose criteria are followed by more sections keeps them after the
        // amendment, and one whose criteria section is last takes it at the end.
        let node = Node {
            id: "build".into(),
            task: Some(
                "## What\nship it\n\n## Acceptance criteria\n- it ships\n\n## Notes\nnone\n".into(),
            ),
            amendment: Some(amendment.into()),
            ..Node::default()
        };
        let rendered = node.rendered_task();
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is not in:\n{rendered}"))
        };
        assert!(
            at("- it ships") < at(AMENDMENT_HEADING)
                && at(AMENDMENT_HEADING) < at("**Acceptance criteria**")
                && at("- fifth") < at("## Notes\nnone"),
            "{rendered}"
        );
        assert_eq!(
            rendered.matches("## Acceptance criteria").count(),
            1,
            "{rendered}"
        );
        let last = Node {
            task: Some("## What\nship it\n\n## Acceptance criteria\n- it ships\n".into()),
            ..node
        };
        let rendered = last.rendered_task();
        assert!(
            rendered.contains("- it ships\n\n### Amendment\n")
                && rendered.ends_with("- #not a heading\n"),
            "{rendered}"
        );
    }

    /// Every step of a workstream is judged against the node's amendment,
    /// because every step of one workstream shares one branch and one bar.
    #[test]
    fn a_step_renders_the_amendment_of_the_node_it_belongs_to() {
        let step = Step {
            id: "implement".into(),
            task: Some("## What\nimplement\n\n## Additional info\n\nnotes.\n".into()),
            ..Step::default()
        };
        let node = Node {
            id: "service".into(),
            amendment: Some("Leave the comments.".into()),
            context: Some("the API moved".into()),
            ..Node::default()
        };
        let rendered = step.rendered_task_for(&node, &[]);
        assert!(rendered.contains("- Leave the comments."), "{rendered}");
        assert!(rendered.contains(AMENDMENT_PRECEDENCE), "{rendered}");
        assert!(rendered.contains("the API moved"), "{rendered}");
        assert!(
            rendered.find(AMENDMENT_HEADING) < rendered.find("## Additional info"),
            "{rendered}"
        );
        // The pair written before amendments existed answers exactly as it did
        // then: the node's note, and nothing about its bar.
        let older = step.rendered_task_with(node.context.as_deref(), &[]);
        assert!(!older.contains(AMENDMENT_HEADING), "{older}");
        assert_eq!(older, step.rendered_task(node.context.as_deref()));
    }

    /// The reference block is the shape the divergence record states, appended by
    /// the same rendering the planner note is — and a node with none renders
    /// exactly what it always rendered.
    #[test]
    fn out_of_repository_dependencies_render_as_a_table_under_their_own_heading() {
        let node = Node {
            id: "consumer".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nship it".into()),
            ..Node::default()
        };
        let references = vec![
            CrossRepoReference {
                dependency: "onevcs-release-targets".into(),
                repository: "github.com/nickderobertis/onevcs".into(),
                branch: "onevcs-release-targets".into(),
                commit: "9f3c1ab".into(),
                release_target: "crate".into(),
                ..CrossRepoReference::default()
            },
            // A dependency the run cannot fully name: the cells it cannot fill
            // are empty and the row is still there, because a worker needs to see
            // that the dependency exists.
            CrossRepoReference {
                dependency: "packager".into(),
                repository: "github.com/nickderobertis/other".into(),
                ..CrossRepoReference::default()
            },
        ];
        assert_eq!(
            node.rendered_task_with(&references),
            "## What\nship it\n\n\
             ## Cross-repository references\n\n\
             This node launched under fast adoption: the work it depends on is finished but has \
             no\nrelease yet. Pin against the git references below rather than against a version. \
             Do\nnot change a shared interface unilaterally — propose it and keep building \
             against the\nagreed surface. When these releases arrive you will be sent a note \
             naming the\nversions; move the pin then.\n\n\
             | dependency | repository | branch | commit | release target | version |\n\
             | --- | --- | --- | --- | --- | --- |\n\
             | onevcs-release-targets | github.com/nickderobertis/onevcs | \
             onevcs-release-targets | 9f3c1ab | crate |  |\n\
             | packager | github.com/nickderobertis/other |  |  |  |  |\n\n\
             This reports observed state and adds no acceptance criteria. What the producer of \
             each dependency above states about adopting it:\n\n\
             github.com/nickderobertis/onevcs crate, github.com/nickderobertis/other — Move from \
             the git pin to that released version.\n\n\
             That is the end of what the producers state; none of it is a criterion of this \
             node.\n"
        );
        assert_eq!(
            node.rendered_task_with(&[]),
            node.rendered_task(),
            "a node with no out-of-repository dependency did not render what it always rendered"
        );

        // A cell whose text would end the cell or the row is escaped, so the
        // table stays a table and the row stays about the dependency it names.
        let forged = CrossRepoReference {
            dependency: "dep".into(),
            repository: "github.com/owner/a|b".into(),
            branch: "topic\n| forged | row | here | now |".into(),
            ..CrossRepoReference::default()
        };
        let rendered = node.rendered_task_with(&[forged]);
        let rows: Vec<&str> = rendered
            .lines()
            .filter(|line| line.starts_with("| dep |"))
            .collect();
        assert_eq!(rows.len(), 1, "a cell forged a second row:\n{rendered}");
        assert_eq!(
            rows[0],
            "| dep | github.com/owner/a\\|b | topic \\| forged \\| row \\| here \\| now \\| |  |  |  |",
            "a cell was not escaped"
        );
        assert_eq!(
            rendered
                .lines()
                .filter(|line| line.starts_with('|'))
                .count(),
            3,
            "the table is not a header, a separator, and one row:\n{rendered}"
        );

        // It sits under the planner note rather than beside it: one document,
        // and the note is still the note.
        let noted = Node {
            context: Some("the earlier round already landed the schema".into()),
            ..node
        };
        let rendered = noted.rendered_task_with(&references);
        assert!(
            rendered.find(PLANNER_CONTEXT_HEADING) < rendered.find(CROSS_REPO_REFERENCES_HEADING),
            "{rendered}"
        );
        assert!(
            rendered.contains("adds no acceptance criteria"),
            "{rendered}"
        );
        // And every step of one workstream is handed the same block.
        let step = Step {
            id: "implement".into(),
            task: Some("## What\nimplement".into()),
            ..Step::default()
        };
        assert!(step
            .rendered_task_with(None, &references)
            .contains(CROSS_REPO_REFERENCES_HEADING));
        assert_eq!(step.rendered_task_with(None, &[]), step.rendered_task(None));
    }

    /// One out-of-repository dependency, at whatever version the run can name and
    /// with whatever its producer declares.
    fn dependency(version: &str, instructions: Option<&str>) -> CrossRepoReference {
        CrossRepoReference {
            dependency: "engine".into(),
            repository: "github.com/nickderobertis/onevcs".into(),
            branch: "onevcs/s-1".into(),
            commit: "9f3c1ab".into(),
            release_target: "crate".into(),
            version: version.into(),
            adoption_instructions: instructions.map(|declared| {
                declared
                    .parse()
                    .expect("a template a producer could declare")
            }),
        }
    }

    /// A node with one dependency, rendered.
    fn consumer(references: &[CrossRepoReference]) -> String {
        Node {
            id: "consumer".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nship it".into()),
            ..Node::default()
        }
        .rendered_task_with(references)
    }

    /// The producer's own sentence — the pinning rule only the producer knows —
    /// reaches **both** places a consumer meets one, rendered against the
    /// versions that arrived.
    #[test]
    fn a_producers_declared_instruction_reaches_both_render_sites() {
        let declared = "Raise the `onevcs` pin in `[workspace.dependencies]` to {{ version }} \
                        rather than the pin twelve lines below it.";
        let stated = "Raise the `onevcs` pin in `[workspace.dependencies]` to 0.18.0 rather than \
                      the pin twelve lines below it.";
        let arrived = vec![dependency("0.18.0", Some(declared))];

        let block = consumer(&arrived);
        assert!(
            block.contains(stated),
            "the block states nothing of the producer's:\n{block}"
        );
        assert!(
            !block.contains(DEFAULT_ADOPTION_INSTRUCTION),
            "a producer that declared one still got the engine's default:\n{block}"
        );

        let note = arrival_note(&arrived);
        assert!(
            note.contains(stated),
            "the note states nothing of the producer's:\n{note}"
        );
        assert!(
            !note.contains(DEFAULT_ADOPTION_INSTRUCTION),
            "a producer that declared one still got the engine's default:\n{note}"
        );

        // Two producers saying different things are each attributed, because an
        // unattributed pair is one a worker cannot act on. One saying the same
        // thing twice is stated once.
        let mut other = dependency("2.1.0", Some("Take the wheel from PyPI at {{ version }}."));
        other.dependency = "packager".into();
        other.repository = "github.com/nickderobertis/other".into();
        let both = consumer(&[arrived[0].clone(), other.clone()]);
        assert!(
            both.contains(&format!(
                "github.com/nickderobertis/onevcs crate — {stated}"
            )),
            "the first producer's instruction is not attributed to it:\n{both}"
        );
        assert!(
            both.contains(
                "github.com/nickderobertis/other crate — Take the wheel from PyPI at 2.1.0."
            ),
            "the second producer's instruction is not attributed to it:\n{both}"
        );
        let twice = consumer(&[arrived[0].clone(), arrived[0].clone()]);
        assert_eq!(
            twice.matches(stated).count(),
            1,
            "one instruction was stated twice:\n{twice}"
        );
    }

    /// Every variable [`ADOPTION_INSTRUCTION_VARIABLES`] names is available at
    /// **both** sites, with the same value at each.
    ///
    /// A producer writes one template and cannot know which of the two a given
    /// consumer meets it in, so a variable that resolved at one site and not the
    /// other would be a template that renders differently depending on when it is
    /// read.
    #[test]
    fn every_variable_the_contract_names_is_available_at_both_render_sites() {
        let declared: String = ADOPTION_INSTRUCTION_VARIABLES
            .iter()
            .map(|name| format!("{name}=[{{{{ {name} }}}}]"))
            .collect::<Vec<String>>()
            .join(" ");
        let expected = "dependency=[engine] repository=[github.com/nickderobertis/onevcs] \
                        branch=[onevcs/s-1] commit=[9f3c1ab] target=[crate] version=[0.18.0]";
        let arrived = vec![dependency("0.18.0", Some(&declared))];

        for (site, rendered) in [
            ("the reference block", consumer(&arrived)),
            ("the arrival note", arrival_note(&arrived)),
        ] {
            assert!(
                rendered.contains(expected),
                "{site} did not resolve every variable:\n{rendered}"
            );
        }

        // And the published list is the whole of what a template is rendered
        // against, so a variable this build offers and the list does not is one a
        // producer was never told about.
        let offered: Vec<&str> = arrived[0].variables().into_keys().collect();
        let mut named = ADOPTION_INSTRUCTION_VARIABLES.to_vec();
        named.sort_unstable();
        assert_eq!(offered, named);
    }

    /// At a fast-adoption node's first render no release has happened, so the
    /// block renders **without a version** and a template that guards on one
    /// renders the branch's side of the question.
    ///
    /// That is the definition of fast adoption rather than a gap: the work is
    /// finished and the release is not out.
    #[test]
    fn a_first_render_with_no_version_yet_asserts_none() {
        let declared = "{% if version %}Move the pin to {{ version }}.\
                        {% else %}Pin against the branch {{ branch }} until the release \
                        arrives.{% endif %}";
        let block = consumer(&[dependency("", Some(declared))]);
        assert!(
            block.contains("Pin against the branch onevcs/s-1 until the release arrives."),
            "the block did not render the no-release-yet side:\n{block}"
        );
        assert!(
            !block.contains("Move the pin to"),
            "the block asserted a version nothing has answered:\n{block}"
        );
        assert!(
            block.contains(CROSS_REPO_REFERENCES_PREAMBLE),
            "a node with no release yet was told the work it depends on is released:\n{block}"
        );
        assert!(
            block.contains(
                "| engine | github.com/nickderobertis/onevcs | onevcs/s-1 | 9f3c1ab \
                            | crate |  |"
            ),
            "the version cell is not empty:\n{block}"
        );
    }

    /// A `published` node's block carries the version it is building against —
    /// the only place that node ever meets one, because nothing sends it the
    /// arrival note it never needed.
    #[test]
    fn a_block_whose_dependencies_have_all_released_carries_their_versions() {
        let block = consumer(&[dependency("0.18.0", None)]);
        assert!(
            block.contains(
                "| engine | github.com/nickderobertis/onevcs | onevcs/s-1 | 9f3c1ab \
                            | crate | 0.18.0 |"
            ),
            "the block does not carry the version:\n{block}"
        );
        assert!(
            block.contains(CROSS_REPO_RELEASED_PREAMBLE),
            "a node whose dependencies all released was told they had not:\n{block}"
        );
        // A block with one row still awaiting a release is the other one, because
        // the sentence is decided by what every row says.
        let mixed = consumer(&[dependency("0.18.0", None), dependency("", None)]);
        assert!(mixed.contains(CROSS_REPO_REFERENCES_PREAMBLE), "{mixed}");
    }

    /// A producer that declares no template gets the engine's own default, at
    /// both sites and from one place in the code — so a repository that has not
    /// adopted this leaves its consumers exactly where they were.
    #[test]
    fn a_producer_declaring_no_template_falls_back_to_the_engines_own_default() {
        for (site, rendered) in [
            ("the reference block", consumer(&[dependency("", None)])),
            (
                "the arrival note",
                arrival_note(&[dependency("0.18.0", None)]),
            ),
        ] {
            assert!(
                rendered.contains(DEFAULT_ADOPTION_INSTRUCTION),
                "{site} carries no default instruction:\n{rendered}"
            );
        }
        // A template this host cannot finish rendering is the same case: the
        // declaration parsed where `onevcs` read it, so what is left is a render
        // that failed or came out empty, and neither says as much as the default.
        // `{% extends %}` is among them — the two-layer composition `onevcs`
        // documents on the declaration is a template name this build does not
        // register, so a host override written that way falls back rather than
        // refusing a dispatch over the sentence under its reference table.
        for unrenderable in [
            "{{ dependency",
            "{% if version %}{% endif %}",
            "{% extends \"producer\" %}",
        ] {
            let rendered = CrossRepoReference {
                adoption_instructions: unrenderable.parse().ok(),
                ..dependency("0.18.0", None)
            }
            .instruction();
            assert_eq!(rendered, DEFAULT_ADOPTION_INSTRUCTION, "{unrenderable:?}");
        }
    }

    /// Whatever a producer states, it is delivered **inside** the frame that says
    /// it reports observed state and adds no acceptance criteria — at both sites,
    /// so no rendering escapes the frame into a bar a worker has to clear.
    #[test]
    fn a_rendered_instruction_is_enclosed_by_the_frame_that_states_it_adds_no_bar() {
        let declared = "Raise the pin to {{ version }}.";
        let arrived = vec![dependency("0.18.0", Some(declared))];
        for (site, rendered) in [
            ("the reference block", consumer(&arrived)),
            ("the arrival note", arrival_note(&arrived)),
        ] {
            let opened = rendered
                .find(OBSERVED_STATE)
                .unwrap_or_else(|| panic!("{site} states no observed-state frame:\n{rendered}"));
            let instruction = rendered
                .find("Raise the pin to 0.18.0.")
                .unwrap_or_else(|| panic!("{site} carries no instruction:\n{rendered}"));
            let closed = rendered
                .find(ADOPTION_INSTRUCTIONS_CLOSE)
                .unwrap_or_else(|| panic!("{site} does not close the frame:\n{rendered}"));
            assert!(
                opened < instruction && instruction < closed,
                "{site} renders the instruction outside the frame:\n{rendered}"
            );
        }
    }

    /// Both new fields are optional, load at schema 3, and are omitted from what
    /// this crate writes when a plan named neither.
    #[test]
    fn the_adoption_fields_round_trip_and_never_appear_in_a_plan_that_omitted_them() {
        let written = serde_json::json!({
            "id": "consumer",
            "deps": ["engine"],
            "adoption": "published",
            "consumes": {"engine": "crate"}
        });
        let node: Node = serde_json::from_value(written.clone()).expect("both fields load");
        assert_eq!(node.adoption, Some(Adoption::Published));
        assert_eq!(
            node.consumes.get("engine").map(ToString::to_string),
            Some("crate".to_string())
        );
        assert_eq!(serde_json::to_value(&node).expect("serializes"), written);

        let bare = serde_json::json!({"id": "solo"});
        let node: Node = serde_json::from_value(bare.clone()).expect("a node naming neither loads");
        assert_eq!(node.adoption, None);
        assert!(node.consumes.is_empty());
        assert_eq!(serde_json::to_value(&node).expect("serializes"), bare);

        // External input, refused at the boundary: an adoption mode this build
        // does not know, and a target name that could not be one.
        serde_json::from_value::<Node>(serde_json::json!({"id": "x", "adoption": "eventually"}))
            .expect_err("an undeclared adoption mode is refused");
        serde_json::from_value::<Node>(
            serde_json::json!({"id": "x", "consumes": {"engine": "not a target name"}}),
        )
        .expect_err("a target name the sibling would refuse is refused here");
    }

    #[test]
    fn a_node_with_no_note_renders_its_task_unchanged() {
        let node = Node {
            id: "build".into(),
            task: Some("## What\nship it".into()),
            ..Node::default()
        };
        assert_eq!(node.rendered_task(), "## What\nship it");

        let blank = Node {
            context: Some("   ".into()),
            ..node
        };
        assert_eq!(blank.rendered_task(), "## What\nship it");
    }

    #[test]
    fn a_workstreams_note_reaches_every_agent_step() {
        let step = Step {
            id: "implement".into(),
            persona: Some("engineer".into()),
            task: Some("## What\nimplement".into()),
            ..Step::default()
        };
        let rendered = step.rendered_task(Some("the API moved"));
        assert!(rendered.contains(PLANNER_CONTEXT_HEADING), "{rendered}");
        assert_eq!(step.rendered_task(None), "## What\nimplement");
    }

    #[test]
    fn a_plan_round_trips_without_growing_the_fields_it_omitted() {
        let source = r#"{"schema_version":2,"tasks":[{"id":"a","persona":"e","task":"t"}]}"#;
        let plan: Plan = serde_json::from_str(source).expect("it parses");
        let written = serde_json::to_string(&plan).expect("it serialises");
        assert!(
            !written.contains("\"kind\""),
            "{written} grew a default kind"
        );
        assert!(
            !written.contains("\"deps\""),
            "{written} grew an empty deps"
        );
        assert!(
            !written.contains("\"parked\""),
            "{written} grew a false parked"
        );
    }

    /// A plan at the current version round-trips byte-for-byte through this
    /// crate, and a node that declares no turn budget writes none.
    ///
    /// The version is on the wire, so it is asserted on the wire: a plan this
    /// crate writes says `"schema_version":2`, and a reader on the previous
    /// version is meant to see that and refuse rather than to read the document
    /// as one of its own. `max_turns` is optional, so a node without one carries
    /// no key at all — a `"max_turns":null` would be this crate inventing a
    /// declaration the planner never wrote.
    #[test]
    fn a_current_version_plan_round_trips_and_omits_the_budget_it_does_not_declare() {
        let source = format!(
            r#"{{"schema_version":{PLAN_SCHEMA_VERSION},"name":"round-trip","tasks":[
                {{"id":"budgeted","persona":"e","task":"t","max_turns":45}},
                {{"id":"plain","persona":"e","task":"t"}}]}}"#
        );
        let plan: Plan = serde_json::from_str(&source).expect("it parses");
        assert_eq!(plan.schema_version, PLAN_SCHEMA_VERSION);
        assert_eq!(plan.tasks[0].max_turns, Some(45));
        assert_eq!(plan.tasks[1].max_turns, None);

        let written = serde_json::to_string(&plan).expect("it serialises");
        assert!(
            written.contains(&format!("\"schema_version\":{PLAN_SCHEMA_VERSION}")),
            "the version a reader decides by is not on the wire: {written}"
        );
        assert_eq!(
            written.matches("\"max_turns\"").count(),
            1,
            "a node that declared no turn budget was written one: {written}"
        );
        assert!(written.contains("\"max_turns\":45"), "{written}");
        assert_eq!(
            serde_json::from_str::<Plan>(&written).expect("it re-parses"),
            plan,
            "the plan did not survive a round trip through this crate"
        );
    }

    /// A document carrying a retired field is answered about the *field*.
    ///
    /// The bar its author wrote has to go somewhere, and only the field's own
    /// refusal says where. The walk is over the whole document, because the same
    /// field reaches this crate three ways — a task's reserved metadata, a reply
    /// envelope's `add`, and a `requeue`'s amendment — and one answer for all
    /// three is one thing a planner can act on. `tests/e2e/plan.rs` drives the
    /// first of those against a real store.
    #[test]
    fn a_document_carrying_a_retired_field_is_answered_about_the_field_and_names_the_node() {
        for (field, expected, extra) in [
            (DONE_WHEN, DONE_WHEN_RETIRED, "## Acceptance criteria"),
            (VERIFY_VIA_CI, VERIFY_VIA_CI_RETIRED, "change-auto"),
        ] {
            let document = serde_json::json!({
                "schema_version": PLAN_SCHEMA_VERSION,
                "tasks": [{"id": "contract", "persona": "e", "task": "t", field: true}],
            });
            let message = retired_field_refusal(&document).expect("the field is refused");
            assert!(message.contains("'contract':"), "{message}");
            assert!(message.contains(expected), "{message}");
            assert!(message.contains(extra), "{message}");
        }
        // Only mapping *keys* are read, so prose discussing the field is not a
        // document declaring it.
        let prose = serde_json::json!({
            "tasks": [{"id": "a", "task": "do not use done_when or verify_via_ci"}],
        });
        assert_eq!(retired_field_refusal(&prose), None);
    }
}
