//! The command-line argument surface.
//!
//! Exactly the commands, positionals, and flags `docs/contract.md` lists —
//! parsing only. Nothing here starts, adopts, replies to, attests, stops, or
//! reports on a run; the binary parses one of these and refuses.

// llmlint: ignore-file[invalid_states_unrepresentable] every identifier here is the
// argument `docs/contract.md` spells, and this is the parsing layer only. A `RunId` or
// `NodeRef` newtype would be a public item the contract does not name, and parsing a run
// id or a `run:<id>#<node>` reference into one is the implementation the interface-only
// stage forbids (see AGENTS.md).

use std::path::PathBuf;

use std::num::NonZeroU64;

use clap::{Args, Parser, Subcommand};

use crate::channel::SurfaceKind;

/// What `--dag-graph` means when it names no graph: no agent graph is launched
/// at all, and deterministic code alone drives the run.
pub const DAG_GRAPH_OFF: &str = "off";

/// How long a dispatch has to end itself after a `shutdown` asks it to, when
/// the command names no `--grace`.
///
/// Ten minutes: long enough for a worker mid-file to finish it and commit, and
/// deliberately longer than the cooperative cancel's own grace, which bounds a
/// supervisor watching one runaway node rather than a person waiting for a
/// machine to be safe to stop. There is no environment rung under
/// it: a host shutdown is typed by the person doing it.
pub const DEFAULT_SHUTDOWN_GRACE_SECONDS: u64 = 600;

/// The write-back's per-item budget, in seconds, when a launch names none.
///
/// The bottom rung of four: `--writeback-item-budget` beats
/// [`WRITEBACK_ITEM_BUDGET_ENV`], which beats the launch config's own
/// `writeback_item_budget`. Added to [`WRITEBACK_COMMAND_FLOOR_SECONDS`] to bound
/// one targeted update, and multiplied by the items a creating `project copy`
/// writes to bound that copy. Twelve, because a copy onto the `plans` board measured about
/// 10.2 seconds per item (#521): the floor plus twelve per item lands that copy
/// with at least a sixth to spare at any size. A [`NonZeroU64`] because zero is
/// no budget at all, and every rung that names one refuses it.
pub const DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS: NonZeroU64 = NonZeroU64::new(12).unwrap();

/// [`DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`] as this process applies it where no rung names
/// a budget: at the debug build's time scale, in whole seconds and never below one. A launch
/// records what it applied, so an adopting driver keeps it rather than scaling it again.
pub(crate) fn default_writeback_item_budget() -> NonZeroU64 {
    NonZeroU64::new(crate::timescale::scaled_secs(
        DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS.get(),
    ))
    .unwrap_or(DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS)
}

/// The least any store call the write-back makes is allowed, in seconds.
///
/// The whole deadline for the reads that are not linear in plan size — the
/// project and each item it reads — and the floor the copy's per-item budget is
/// added to, so a copy of a few items keeps the round trips every copy makes. A
/// liveness backstop for an unreachable store rather than a latency target:
/// the projection stays off the reconcile loop while the call runs, and a call
/// that outlasts its deadline is cancelled.
pub const WRITEBACK_COMMAND_FLOOR_SECONDS: u64 = 60;

/// The store calls a write-back attempt makes around a copy, by the name each one's refusals
/// carry: the project, each item it reads by its own id, and the copy — which only an attempt
/// creating an item makes, and whose project read only that attempt makes.
///
/// Each one's failure is classified by its own type — the store's `EngineError` and
/// `SourceError`, through the store's own classifier — and any one of them classed
/// [`WRITEBACK_REFUSED_CLASS`] makes the whole attempt refused, as does one of
/// [`WRITEBACK_TARGETED_WRITES`]. No attempt reads a page of the project's tasks: the landed
/// baseline answers where every item it holds is.
// llmlint: ignore[names_match_behavior] this name is published on `main` and read by `tests/contract.rs` and gates outside the crate (entry 72 of the divergence record), so renaming it is a contract change rather than this node's; the targeted writes it does not list are published beside it as `WRITEBACK_TARGETED_WRITES`, whose doc says they are classified by the same rule.
pub const WRITEBACK_CLASSIFIED_COMMANDS: [&str; 3] = ["project-show", "task-show", "project-copy"];

/// The store writes a write-back attempt makes to what already exists, by the name each one's
/// refusals carry: one targeted update per item whose projection changed, naming only the
/// fields that did, and one write per engine-owned project key whose value changed. Classified
/// by the same rule as [`WRITEBACK_CLASSIFIED_COMMANDS`]'.
pub const WRITEBACK_TARGETED_WRITES: [&str; 2] = ["task-update", "project-metadata-set"];

/// The class that stops the write-back's retry timer: a failure asking again cannot change.
///
/// A projection refused under it is reported once and attempted again only when a snapshot
/// different from the refused one is published. Every other failure — `transient`, or no
/// class at all — keeps the growing retry schedule.
pub const WRITEBACK_REFUSED_CLASS: &str = "refused";

/// The file, in a run's directory, each write-back projection attempt is appended to as one
/// JSON object per line and never rewritten. Its shape is
/// [`ProjectionRecord`](crate::views::ProjectionRecord).
pub const WRITEBACK_PROJECTIONS_FILE: &str = "writeback-projections.jsonl";

/// The schema version every line of [`WRITEBACK_PROJECTIONS_FILE`] is written at.
///
/// Version 2 added `delivered`; version 3 added `actions.reopened`, which every landed attempt
/// at that version names; version 4 added `calls`, which every line names, and defined
/// `updated_fields`. A line naming no version is version 1, the shape before any of them, and
/// still reads, as do versions 2 and 3; a line naming a key a later version added, and any
/// version this build has never written, are refused.
pub const WRITEBACK_PROJECTIONS_SCHEMA_VERSION: u32 = 4;

/// The file, in a run's directory, the write-back's landed baseline is kept in: what the run
/// last put on the board, per lineage, which every projection carries the difference from.
/// Entry 93 of `docs/contract-divergences.md` states its shape.
pub const WRITEBACK_LANDED_FILE: &str = "writeback-landed.json";

/// The schema version [`WRITEBACK_LANDED_FILE`] is written at.
pub const WRITEBACK_LANDED_SCHEMA_VERSION: u32 = 1;

/// The file, in a run's directory, a wait the store asked for is kept in — the instant before
/// which the write-back asks the store nothing — so a stop's release and an adopting driver
/// honour a wait another process met. Entry 72 of `docs/contract-divergences.md` states it.
pub const WRITEBACK_WAIT_FILE: &str = "writeback-wait.json";

/// The schema version [`WRITEBACK_WAIT_FILE`] is written at.
pub const WRITEBACK_WAIT_SCHEMA_VERSION: u32 = 1;

/// The store call a projection reads one destination item with, by its own id and by the
/// name its refusals carry: each lineage the landed baseline does not hold. No projection reads a page of tasks, and its failures are classified by the same
/// rule as [`WRITEBACK_CLASSIFIED_COMMANDS`]'.
pub const WRITEBACK_MEMBER_READ: &str = "task-show";

/// The environment variable naming the write-back's per-item budget, in seconds.
///
/// The middle rung of the three spellings, exactly as `ONEPIPELINE_NODE_VALIDATOR`
/// is for the per-node hook: `--writeback-item-budget` beats it, it beats the
/// launch config's own `writeback_item_budget`, and beneath all three is
/// [`DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`]. Read at launch and retained in
/// the launch record. An `adopt` ignores this variable and keeps the recorded
/// budget unless its own flag replaces it.
pub const WRITEBACK_ITEM_BUDGET_ENV: &str = "ONEPIPELINE_WRITEBACK_ITEM_BUDGET";

/// How long a run-end hook is awaited, in seconds, when a launch names no
/// timeout.
///
/// The bottom rung of two: `--hook-timeout` beats the launch config's own
/// `hook_timeout`. A hook still running when it elapses has its process tree
/// ended. A [`NonZeroU64`] because a timeout of zero ends every hook before it
/// has begun, and both rungs refuse it.
pub const DEFAULT_HOOK_TIMEOUT_SECONDS: NonZeroU64 = NonZeroU64::new(600).unwrap();

/// How long the dispatch-env hook is awaited before each node launch, in
/// seconds, when a launch names no timeout.
///
/// The bottom rung of two: `--dispatch-env-hook-timeout` beats the launch
/// config's own `dispatch_env_hook_timeout`. Shorter than a run-end hook's,
/// because this one runs on the critical path of every dispatch and a launch
/// waits on it. A [`NonZeroU64`] for the run-end timeout's reason: zero ends the
/// hook before it has begun, and both rungs refuse it.
pub const DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS: NonZeroU64 = NonZeroU64::new(60).unwrap();

/// Execute a task DAG over oneagentgraph and onevcs, merging their event
/// streams into one.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(name = "onepipeline", version, about, long_about = None)]
pub struct Cli {
    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The top-level commands.
#[allow(
    clippy::large_enum_variant,
    reason = "parsed once per process, so the size of `start`'s arguments costs nothing a \
              box would save; boxing that variant would change the shape of a public enum a \
              consumer matches on"
)]
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum Command {
    /// Query or act on human attention items (sample adapters only).
    HumanItems(crate::human_items::HumanItemsArgs),
    /// Manage dispatch scratch of ended runs.
    #[command(subcommand)]
    Scratch(ScratchCommand),
    /// Execute a plan: drive its DAG continuously to settlement.
    Start(StartArgs),
    /// Read a plan without launching it.
    #[command(subcommand)]
    Plan(PlanCommand),
    // llmlint: ignore[new_command_or_client_gets_its_own_project] a verb group of this one
    // binary rather than a new command or client: it resolves the templates `start` and
    // `plan check` hold a plan to, through the same private module, and ships in the same
    // artifact on the same three registries.
    /// Registered task templates: list them, state one resolved, check one.
    #[command(subcommand)]
    Template(TemplateCommand),
    // llmlint: ignore[new_command_or_client_gets_its_own_project] a verb group of this one
    // binary rather than a new command or client: it reads the boundary rules the loader
    // and the reconciler already hold a plan to, through the same private module, and
    // ships in the same artifact on the same three registries.
    /// The repository publication boundary: the guidance for crossing it, and the
    /// validator a message bus runs.
    #[command(subcommand)]
    Boundary(BoundaryCommand),
    /// Attach a fresh driver to a run whose ledger is intact.
    Adopt(AdoptArgs),
    /// Inspect the channel command group.
    #[command(subcommand)]
    Channel(ChannelCommand),
    /// Read the next planner surface.
    Next(TargetArgs),
    /// Discover review comments on the run’s unlanded drafts.
    Review(ReviewArgs),
    /// Readjust the run’s drafts onto what has landed on the host.
    Readjust(ReadjustArgs),
    /// Reply to a surface, with a verdict, graph edits, or both.
    Reply(ReplyArgs),
    /// Raise a surface to the planner.
    Surface(SurfaceArgs),
    /// Decline a manager's ruling with a reason, which reaches the manager as a
    /// `declined-ruling` surface.
    DeclineRuling(DeclineRulingArgs),
    /// Complete a ready, waiting human action.
    Attest(AttestArgs),
    /// Run a command beside a relay serving its sealed sends from a spool.
    Relay(RelayArgs),
    /// End a run and its whole dispatch tree.
    Stop(StopArgs),
    /// Replace a run's label overlay.
    Label(LabelArgs),
    // llmlint: ignore[new_command_or_client_gets_its_own_project] a verb group of this one
    // binary rather than a new command or client: it journals onto the run store the engine
    // owns, through the driver's own command queue, and ships in the same artifact on the
    // same three registries — the shape `label` beside it already has.
    /// Recover a run whose launch-recorded hook was retired.
    #[command(subcommand)]
    Hook(HookCommand),
    /// End the running work on this host: ask every live dispatch to wrap up
    /// and commit, wait, stop what is left, and put every branch on its origin.
    Shutdown(ShutdownArgs),
    /// List recorded runs.
    Runs(RunsArgs),
    /// A run's live state: what is driving it, and what is running.
    Status(StatusArgs),
    /// Every live dispatch on this host, with its owner and load contribution.
    Host(HostArgs),
    /// Stream a run's merged events.
    Monitor(MonitorArgs),
    /// Block until a run needs a supervisor, saying so as it waits.
    Watch(WatchArgs),
    /// Which of a session's runs has nothing watching it.
    ///
    /// A run is owed a watch until it is closed, and a live flow while it
    /// lives. A run waiting only on a person is owed none: every node it has not
    /// finished is a `kind: human` node whose item is open, or is blocked behind
    /// one, with nothing dispatched and no planner surface unread or blocking
    /// unanswered. Nor is a live flow whose open runs all wait that way, with no
    /// live landing and nothing on its own channel. Each is named on standard
    /// error with the item it waits on, and is owed again once the item is
    /// resolved or anything else in it moves.
    Unwatched(UnwatchedArgs),
    // llmlint: ignore-block[new_command_or_client_gets_its_own_project] verbs of this one
    // binary rather than a new command or client: each reads the run store and channel the
    // engine owns, or runs its drafter in front of the `onevcs` library it already links,
    // through the crate's private modules, and ships in the same artifact on the same three
    // registries — the same shape as `unwatched` above.
    /// Whether a session's turn may end: one verdict over `unwatched` and every
    /// declared `--source`, for a harness's stop hook.
    ///
    /// It blocks on what `unwatched` reports, so a run waiting only on a person
    /// — every node it has not finished a `kind: human` node with an open item,
    /// or blocked behind one, with nothing dispatched and no planner surface
    /// unread or blocking unanswered — is owed no watch and does not block, nor
    /// does a live flow whose open runs all wait that way.
    StopGuard(StopGuardArgs),
    /// Which preserved branches a manager session still owes: listed, decided,
    /// and acknowledged.
    Unpublished(UnpublishedArgs),
    /// Ask the manager a blocking question over the run's planner channel, and
    /// answer with theirs.
    Ask(AskArgs),
    /// Supervised processes that are not themselves runs.
    #[command(subcommand)]
    Flow(FlowCommand),
    /// Land a completed branch through the linked onevcs `publish-branch`,
    /// drafting its change request's body first.
    #[command(override_usage = LAND_USAGE_PUBLISH_BRANCH)]
    PublishBranch(LandArgs),
    /// Land a preserved branch through the linked onevcs `recover`, drafting its
    /// change request's body first.
    #[command(override_usage = LAND_USAGE_REPO_RECOVER)]
    RepoRecover(LandArgs),
    /// Merge finished branches onto the base, in order, through the linked
    /// onevcs `integrate`, supervised in the launching session's flow.
    #[command(override_usage = LAND_USAGE_INTEGRATE)]
    Integrate(IntegrateArgs),
    // llmlint: ignore-end[new_command_or_client_gets_its_own_project]
    /// Per-node outcomes, with each node's own evidence.
    Results(ResultsArgs),
    // llmlint: ignore[new_command_or_client_gets_its_own_project] a verb of this one binary
    // rather than a new command or client: it reads the run store the engine owns and records
    // through the `onevcs` library it already links, as the verbs in the block above do.
    /// Which earlier attempts of a run's landed retries are superseded, read off
    /// its journal alone, and — with `--record` — record them with onevcs.
    Supersessions(SupersessionsArgs),
    /// What each run is for, and how far it has got.
    Goals(OptionalRunArgs),
    /// A dispatched turn's tools and reasoning, from the evidence it retained.
    Transcript(TranscriptArgs),
    /// Every oneharness session a run, a node or a project launched, and where
    /// each one's transcript is.
    Agents(AgentsArgs),
    /// Session timing and usage.
    Telemetry(TelemetryArgs),
    /// Drive one run's engine loop in this process.
    ///
    /// Not part of the documented surface and hidden from `--help`: it is the
    /// process `start --detach` retains, because the loop that drives a run
    /// cannot outlive a launcher that is about to exit. Nothing but this
    /// crate's own launcher spells it.
    #[command(hide = true, name = crate::engine::DRIVE_VERB)]
    DriveRun(DriveRunArgs),
    /// Hear GitHub out about one run's review comments, in this process.
    ///
    /// Not part of the documented surface and hidden from `--help`: it is the process a
    /// view leaves asking, because GitHub answers slower than a view waits. Nothing but
    /// this crate's own views spells it.
    #[command(hide = true, name = crate::review_fetch::FETCH_VERB)]
    FetchReviewComments(FetchReviewCommentsArgs),
    /// Drive one agent graph in this process, relaying its envelopes as NDJSON.
    ///
    /// Not part of the documented surface and hidden from `--help`: it is how
    /// `start --detach` retains a driver that composes the **same**
    /// `oneagentgraph` an attached launch validates and runs with. Nothing but
    /// this crate's own launcher spells it, and it names no run — it is a graph
    /// and a task, exactly as the sibling's own `run` takes them.
    #[command(hide = true, name = crate::agentgraph::DRIVE_VERB)]
    Drive(DriveArgs),
    /// Finish what a command of this crate left for after it: the board's copies of the
    /// human items it wrote, a recovery pass, and expiry checks.
    ///
    /// Not part of the documented surface and hidden from `--help`: nothing but this crate
    /// starts it.
    #[command(hide = true, name = crate::human_items::finishing::VERB)]
    FinishHumanItems(FinishHumanItemsArgs),
    /// Print one repository's session holders, for a launch that reads several at once.
    ///
    /// Not part of the documented surface and hidden from `--help`: nothing but this crate
    /// starts it, and `onevcs session holders` is the command a person asks.
    #[command(hide = true, name = crate::concurrency::HOLDERS_VERB)]
    HoldersOf(HoldersOfArgs),
}

/// What a plan may be asked, short of running it.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum PlanCommand {
    /// Run the engine's own plan loader, and every registered check, over one
    /// project.
    Check(PlanCheckArgs),
    /// Print the task a fresh dispatch of one node, or of one of its steps, would be
    /// composed with from the plan at rest.
    ///
    /// What the dispatch receives — the engine's instructions to the judge included — with
    /// no reference block, notes or stack, which exist only inside a run. Reads the plan and
    /// writes nothing.
    Task(PlanTaskArgs),
    /// Print every plan-store metadata key the engine's write-back writes and no
    /// plan authors, so a host digesting or copying plan records can leave them out.
    ///
    /// One `<scope> <key>` line per key, `task` keys first, each scope sorted. With
    /// `--json`, one object, `{"task": [<key>...], "project": [<key>...]}`, each
    /// array sorted and duplicate-free: `task` is every key the write-back owns on a
    /// task — its projection-only records and each node field only a live edit sets,
    /// as `onepipeline.<field>` — and `project` every key it owns on the project.
    /// Reads nothing and writes nothing.
    WritebackKeys(PlanWritebackKeysArgs),
    /// Offer every open record of a plan lacking a valid attestation of a kind under a bar
    /// to the plan-edit hook, one at a time, and attest each it passes.
    ///
    /// Each open task — its status category neither done nor cancelled — whose `<KIND>`
    /// attestation does not check valid under `--bar` is offered with `op: "review"`, its
    /// stored content and the plan as loaded, under the same timeout, streams and exit
    /// reading as a live edit; then the project, when no task was refused and its own
    /// attestation is not valid. Exit 0 from the hook records the attestation, leaving out
    /// every key `plan writeback-keys` names; exit 1 is a refusal and the next task is
    /// offered; anything else leaves the record unjudged and offers nothing more. Exits 0
    /// when every open record holds a valid attestation, 1 when a record was refused and
    /// none unjudged, and 2 when the plan could not be read, no hook is declared, a record
    /// was unjudged, or an attestation could not be recorded.
    ///
    /// After the project, each output of the plan — a document filed under its project and
    /// rendered from a name the host root (ONEPIPELINE_TEMPLATE_ROOT, else the launch config's
    /// `template_root`) registers with `plan_output: true` — whose attestation does not check
    /// valid under `--bar` bound to the plan's current digest is offered the same way, in id
    /// order, as `record.kind: "document"`, and only when no task and not the project was
    /// refused or left unjudged. A pass is recorded under that bound bar, so it holds until a
    /// task's or the project's content changes.
    Review(PlanReviewArgs),
    /// List a plan's outputs beyond its tasks, with every attestation each records and whether
    /// it holds.
    ///
    /// An output is a document the store files under the project whose provenance names a
    /// template the host root registers with `plan_output: true`; they are listed by ascending
    /// qualified id, one line each, `<id>  [<template>]  <title>`, with one indented line per
    /// attestation, `  <kind>: <state>`, and ` (<reason>)` when void. A review `plan review`
    /// recorded against the plan as it no longer stands is `void (plan-changed)`, and one that
    /// predates image binding, of a document showing a local image, `void (images-unbound)`.
    /// Exits 0 when the listing was read, an empty one included, and 2 when the project cannot
    /// be read or the registration is refused.
    Outputs(PlanOutputsArgs),
}

/// `onepipeline plan outputs`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanOutputsArgs {
    /// The qualified onetaskgraph project id the plan is read from,
    /// `<source>:<native>`, exactly as `start` takes it.
    pub project: String,
    /// The host root whose `templates.yaml` registers the plan-output names. Given here it
    /// beats ONEPIPELINE_TEMPLATE_ROOT; relative to the working directory.
    #[arg(long, value_name = "DIR")]
    pub template_root: Option<PathBuf>,
    /// Check each output's attestation of this kind — one its source holds only as an approval
    /// comment included — and hold it to `--bar` as `plan review` binds it to the plan: `void
    /// (bar-moved)` under another bar, `void (plan-changed)` when only the plan changed.
    /// Repeatable, so one listing checks several kinds.
    #[arg(long, value_name = "KIND", requires = "bar")]
    pub kind: Vec<String>,
    /// The review bar every `--kind` is held to.
    #[arg(long, value_name = "LABEL", requires = "kind")]
    pub bar: Option<String>,
    /// Print one JSON object, `{"project", "outputs": [{"id", "title", "template",
    /// "description", "template_digest", "url", "path", "attestations": [{"kind", "by", "at",
    /// "state", "reason"}]}]}`, rather than a line per output.
    #[arg(long)]
    pub json: bool,
}

/// `onepipeline plan review`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanReviewArgs {
    /// The qualified onetaskgraph project id the plan is read from,
    /// `<source>:<native>`, exactly as `start` takes it.
    pub project: String,
    /// The attestation kind each pass is recorded as and each record is checked for.
    #[arg(long, value_name = "KIND")]
    pub kind: String,
    /// The fingerprint of the bar a record is reviewed against: an attestation recorded
    /// under another bar is not valid under this one.
    #[arg(long, value_name = "LABEL")]
    pub bar: String,
    /// Who attests each pass, as the caller labels them.
    #[arg(long, value_name = "LABEL")]
    pub by: String,
    /// The launch config whose `plan_edit_hook` reviews the records, read as `start`
    /// reads it.
    #[arg(long, value_name = "FILE")]
    pub launch_config: Option<PathBuf>,
    /// One executable that reviews the records at the default 600-second timeout,
    /// resolved against the working directory; it replaces the launch config's
    /// `plan_edit_hook` entirely, as `start --plan-edit-hook` does.
    #[arg(long, value_name = "PATH")]
    pub plan_edit_hook: Option<PathBuf>,
    /// Print one JSON object, `{"project", "kind", "bar", "records": [...],
    /// "already_valid", "accepted"}`, rather than a line per record.
    #[arg(long)]
    pub json: bool,
    /// Offer none of the plan's outputs: only its tasks and its project are reviewed.
    #[arg(long)]
    pub without_outputs: bool,
}

/// `onepipeline plan task`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanTaskArgs {
    /// The qualified onetaskgraph project id the plan is read from,
    /// `<source>:<native>`, exactly as `start` takes it.
    pub project: String,
    /// The node whose task is printed.
    #[arg(long, value_name = "ID")]
    pub node: String,
    /// The step of a lifecycle node whose task is printed; absent, its first agent step.
    #[arg(long, value_name = "ID")]
    pub step: Option<String>,
    /// Print one JSON object, `{"node": <id>, "step": <id>|null, "task": <text>}`.
    #[arg(long)]
    pub json: bool,
}

/// `onepipeline plan writeback-keys`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanWritebackKeysArgs {
    /// Print one JSON object, `{"task": [...], "project": [...]}`, rather than a
    /// line per key.
    #[arg(long)]
    pub json: bool,
}

/// What the repository publication boundary may be asked.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum BoundaryCommand {
    /// Print the engine-owned guidance for carrying private work into a public node:
    /// generalize, preserve, export, consume. It is the advice every boundary refusal
    /// carries, written once.
    Guidance(BoundaryGuidanceArgs),
    /// Judge one message bus envelope, read from stdin, against a run's boundary: exit 0
    /// printing it back unchanged to pass it, 1 to refuse it with a neutral reason on
    /// stderr, and 2 where the check cannot decide, which a bus never sends. The
    /// command hook a bus configuration's `hooks` names.
    ValidateEnvelope(ValidateEnvelopeArgs),
}

/// `onepipeline boundary validate-envelope`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ValidateEnvelopeArgs {
    /// The run whose plan the envelope is judged against.
    #[arg(long)]
    pub run: String,
    /// Print the digest a bus pass cache keys a pass by — the run's term scope, its
    /// nodes' clearances and the terms each scoped repository contributes — instead of
    /// judging anything.
    #[arg(long)]
    pub fingerprint: bool,
}

/// `onepipeline boundary guidance`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct BoundaryGuidanceArgs {
    /// Print the typed guidance as one JSON object rather than as prose.
    #[arg(long)]
    pub json: bool,
}

/// What the registered task templates may be asked. None of these writes to a store.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum TemplateCommand {
    /// Every registered name, with its role, its description, and the layer and file it
    /// resolves to now.
    List(TemplateListArgs),
    /// One name resolved through its layers, stated as the loader document
    /// `onetaskgraph ... --template-loader -` reads.
    ///
    /// The first layer holding `<NAME>.md.j2` wins. Its file may extend the file a lower
    /// layer holds for the same name by the reserved name `onepipeline/<layer>/<NAME>.md.j2`
    /// — `onepipeline/host/<NAME>.md.j2` from the repository layer — replacing only the
    /// blocks it overrides.
    Resolve(TemplateResolveArgs),
    /// Validate one resolved template, and optionally a rendering of it or a stored item.
    Check(TemplateCheckArgs),
}

/// Where the `template` verbs resolve a name: the repository layer's checkout and the
/// host root.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TemplateSearchArgs {
    /// The checkout whose `.onepipeline/templates/<name>.md.j2` is the repository layer.
    /// Relative to the working directory.
    #[arg(long, value_name = "DIR")]
    pub repo: Option<PathBuf>,
    /// A repository origin, repeatable. When `--repo` names none and exactly one is given,
    /// the checkout `onevcs` resolves it to is the repository layer's; otherwise the working
    /// directory is.
    #[arg(long = "repository", value_name = "ORIGIN")]
    pub repositories: Vec<String>,
    /// The host root: `templates.yaml` registers its names and `<name>.md.j2` supplies the
    /// host layer. Given here it beats ONEPIPELINE_TEMPLATE_ROOT; relative to the working
    /// directory.
    #[arg(long, value_name = "DIR")]
    pub template_root: Option<PathBuf>,
}

/// `onepipeline template list`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TemplateListArgs {
    /// Where names resolve.
    #[command(flatten)]
    pub search: TemplateSearchArgs,
    /// Print one JSON object rather than a line per name.
    #[arg(long)]
    pub json: bool,
}

/// `onepipeline template resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TemplateResolveArgs {
    /// The registered name.
    pub name: String,
    /// Where the name resolves.
    #[command(flatten)]
    pub search: TemplateSearchArgs,
    /// The explicit layer: this file, over every other layer.
    #[arg(long, value_name = "FILE")]
    pub template: Option<PathBuf>,
    /// Print the loader document — `reference`, `entry`, `search_path`, `templates` and
    /// `digest`, with `name`, `role`, `layer`, `path` and `chain` beside, `chain` naming
    /// every file the digest covers with its layer and path — for
    /// `onetaskgraph ... --template-loader -`.
    #[arg(long)]
    pub json: bool,
}

/// `onepipeline template check`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TemplateCheckArgs {
    /// The registered name.
    pub name: String,
    /// Where the name resolves.
    #[command(flatten)]
    pub search: TemplateSearchArgs,
    /// The explicit layer: this file, over every other layer.
    #[arg(long, value_name = "FILE")]
    pub template: Option<PathBuf>,
    /// Also hold this rendering to the criteria rule, for a role-`task` template; `-`
    /// reads standard input.
    #[arg(long, value_name = "FILE|-", conflicts_with = "item")]
    pub rendering: Option<String>,
    /// Also hold this stored item, by its qualified id, to the criteria rule and to being
    /// the rendering its provenance records.
    #[arg(long, value_name = "ID")]
    pub item: Option<String>,
}

/// The channel has no engine-owned serving verbs; what it has is a read.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum ChannelCommand {
    /// Parser sentinel: the channel exposes no executable engine verb.
    #[command(hide = true, name = "__no-engine-verb")]
    NoEngineVerb,
    /// Read a run's channel: every surface and where it is, the replies, and the
    /// command queue with the reconciler's answers. Consumes nothing.
    Queue(ChannelQueueArgs),
}

/// `onepipeline plan check`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct PlanCheckArgs {
    /// The qualified onetaskgraph project id the plan is read from,
    /// `<source>:<native>`, exactly as `start` takes it.
    pub project: String,
    /// One executable to offer the loaded plan to, repeatable and run in the
    /// order the flags are given.
    ///
    /// Resolved against the working directory this command was run from. The
    /// plan crosses its stdin as one JSON document, with
    /// `ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment; it answers on
    /// stdout with `{"refusals": [...]}` and exit 0. Naming none runs the
    /// loader alone.
    #[arg(long = "check", value_name = "PATH")]
    pub checks: Vec<PathBuf>,
    /// Print one JSON object rather than a line per refusal.
    #[arg(long)]
    pub json: bool,
    /// The host's template root: `templates.yaml` registers its names and
    /// `<name>.md.j2` supplies each one's host layer.
    ///
    /// Given here it beats ONEPIPELINE_TEMPLATE_ROOT, which beats the launch
    /// config's `template_root`; relative to the working directory. A root that
    /// cannot be read is refused by name.
    #[arg(long, value_name = "DIR")]
    pub template_root: Option<PathBuf>,
    /// Refuse every agent node that is not the rendering its provenance records:
    /// rendered by `onepipeline template resolve` for a registered role-`task`
    /// name, from the template that name resolves to now, with its content as
    /// rendered.
    ///
    /// Given here it beats ONEPIPELINE_REQUIRE_RENDERED, which beats the launch
    /// config's `require_rendered`; `false` where none says.
    #[arg(long, value_name = "true|false", action = clap::ArgAction::Set)]
    pub require_rendered: Option<bool>,
    /// Also hold every quote of the plan's `onepipeline.user_words` claims to the
    /// recorded user turns of the session each claim names, on this host.
    ///
    /// The planning check a host runs before the plan is reviewed, where the session
    /// that heard the user is recorded; the review then seals the quotes. Without it —
    /// and on every `start` — only each claim's shape is checked and no history is read,
    /// so a reviewed plan launches on a host that never saw that session.
    #[arg(long)]
    pub verify_user_words: bool,
}

/// `onepipeline start`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StartArgs {
    /// Opaque launch label, repeatable.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub labels: Vec<String>,
    /// Qualified project group (syntax only; never looked up).
    #[arg(long)]
    pub group: Option<String>,

    /// The qualified onetaskgraph project id the plan is read from,
    /// `<source>:<native>`.
    ///
    /// Qualified by **source**, so a `local-md` project is launchable directly
    /// with no copy into a remote system first, and nothing special-cases a
    /// remote source.
    pub project: String,
    /// Stay attached, streaming the run's events and returning when it settles.
    /// The default.
    #[arg(long, conflicts_with = "detach")]
    pub attach: bool,
    /// Print the launch record and return, leaving the run unattended.
    #[arg(long)]
    pub detach: bool,
    /// The dag-scope agent graph to attach as an observer, or `off` for none.
    ///
    /// `off` is the shipped default: no agent is required to run a plan. A
    /// graph named here observes the run and authors channel surfaces; it never
    /// drives the engine.
    #[arg(long, value_name = "REF", default_value = DAG_GRAPH_OFF)]
    pub dag_graph: String,
    /// The agent graph a lifecycle node's change request body is drafted by.
    ///
    /// Naming none is the shipped default, exactly as `--dag-graph` defaults to
    /// `off`: this crate ships the flag and not the document, and a launch that
    /// names no graph opens its change requests with the body its plan states,
    /// or with none. Given here it overrides the launch config's own field.
    #[arg(long, value_name = "REF")]
    pub pr_author_graph: Option<String>,
    /// The agent graph a review comment's reply is drafted by.
    ///
    /// Named, `onepipeline review` drafts and posts the reply every rework owes
    /// the comments it answers, and a `decline` posts its own; its drafter runs
    /// as the reserved persona `review-reply`. Naming none is the shipped
    /// default: every rework's reply stays owed and surfaced, and a `decline` is
    /// refused. Given here it overrides the launch config's `review_reply_graph`.
    #[arg(long, value_name = "REF")]
    pub review_reply_graph: Option<String>,
    /// The command every op that introduces or changes a node's task is offered
    /// to before it is applied.
    ///
    /// The node crosses as JSON on its stdin; exit 0 accepts the edit, exit 1
    /// refuses it with the command's own stderr as the reason, and any other
    /// ending gives no verdict and refuses it naming the validator.
    /// Naming none is the shipped default and is exactly what a launch did
    /// before this flag existed. Given here it beats `ONEPIPELINE_NODE_VALIDATOR`
    /// and the launch config's own field — including when what it names is
    /// blank, which is this launch saying it has none rather than a fall-through
    /// to the rung below.
    #[arg(long, value_name = "COMMAND")]
    pub node_validator: Option<String>,
    /// The command every reply envelope carrying edits is offered to whole,
    /// after every one of its commands has passed this crate's own validation
    /// and the node validator above.
    ///
    /// One document crosses its stdin: every node the envelope introduces or
    /// changes with the op that produced each, the plan they are being edited
    /// into, and the run's goal. Exit 0 accepts the envelope and exit 1
    /// refuses it whole, with the command's own stderr as the reason and the
    /// node it declared on an `objection: ID` line of that stderr named as the
    /// one it objected to. Naming
    /// none is the shipped default and is exactly what a launch did before this
    /// flag existed. Given here it beats `ONEPIPELINE_ENVELOPE_REVIEWER` and the
    /// launch config's own field — including when what it names is blank, which
    /// is this launch saying it has none rather than a fall-through to the rung
    /// below.
    #[arg(long, value_name = "COMMAND")]
    pub envelope_reviewer: Option<String>,
    /// The command whose output fingerprints the bar the envelope reviewer
    /// judges against.
    ///
    /// Named, each pass the reviewer gives is recorded under the run's own
    /// `validator-passes/`, keyed on the document it judged and on what this
    /// command prints when the pass is looked for: an identical envelope under an
    /// unchanged bar is passed without running the reviewer again, and a bar that
    /// moved runs it again. A command that fails or prints nothing keys nothing,
    /// and the envelope is reviewed uncached. Given here it beats
    /// `ONEPIPELINE_ENVELOPE_REVIEWER_BAR` and the launch config's own field.
    #[arg(long, value_name = "COMMAND")]
    pub envelope_reviewer_bar: Option<String>,
    /// The `onemessagebus` configuration this run's channel is kept under.
    ///
    /// Read at the launch and retained in the launch record: its `authors` block
    /// declares who may issue which operations, and its `hooks` decide what
    /// is offered to the channel's queues. Codec and schema-link settings belong
    /// to the host's bus server and are retained without being acted on. Its transport is the run
    /// root's own, so a `transport` other than `local`, a `transport.dir`, a
    /// `profile` other than `planner-channel`, and a `queues` block are refused,
    /// naming the key and the value read, before any run exists. Given here it
    /// beats the launch config's own field.
    #[arg(long, value_name = "PATH")]
    pub bus_config: Option<PathBuf>,
    /// The pool-maintenance schedule this run's idle driver sweeps `onevcs`'s
    /// worktree pool on: a YAML or JSON file naming, per identity, how old a
    /// slot's `last_maintained` may be before it is due.
    ///
    /// `version: 1`, a `default: {every: SPAN}`, and `rules`, first match wins,
    /// each `{match: {host, owner, name, path}, every: SPAN}` — `every` the only
    /// key either carries, a SPAN spelled the way `onevcs` spells one (digits
    /// then s, m, h or d), and `match` the onevcs rules vocabulary. Read at the
    /// launch and retained in the launch record; an unknown key, another
    /// `version`, a rule naming no match field or a malformed span is refused,
    /// naming the key, before any run exists. On a pass that dispatched nothing
    /// and has capacity to spare, the driver runs `onevcs pool maintain` over
    /// every registered identity with that identity's `every`; the sibling's
    /// recorded stamp decides what is due, so nothing is kept here, nothing runs
    /// twice, and two drivers on one host are safe. Naming none is the shipped
    /// default and runs no maintenance at all. Given here it beats the launch
    /// config's own field — including when what it names is blank, which is
    /// this launch saying it has none.
    #[arg(long, value_name = "FILE")]
    pub maintenance_config: Option<String>,
    /// The minijinja template the branch a lifecycle node's session cuts is
    /// named from.
    ///
    /// Rendered over `task.key` (absent where the task's source has none),
    /// `task.id`, `task.title` and `task.delivers` — the node's own task — and
    /// `plan.name`, `plan.id`, `node.id` and `run`. What it renders is handed to
    /// `onevcs` as a name to cut, which sanitizes it, puts the host's branch
    /// prefix in front and takes the first free numeric suffix; a node continuing
    /// a branch it was pinned to renders nothing. Given here it beats
    /// ONEPIPELINE_BRANCH_TEMPLATE, which beats the launch config's
    /// `branch_template`, which beats the shipped default,
    /// `{% if task.key %}{{ task.key }}{% else %}{{ plan.name }}{% endif %}/{{ node.id }}`.
    /// Blank is this launch naming none, and its branches are the ones `onevcs`
    /// derives. One that does not parse is refused before any run exists; one
    /// that does not render at a node fails that node, and cuts no branch.
    #[arg(long, value_name = "TEMPLATE")]
    pub branch_template: Option<String>,
    /// The host's template root: `templates.yaml` registers its names and
    /// `<name>.md.j2` supplies each one's host layer.
    ///
    /// Given here it beats ONEPIPELINE_TEMPLATE_ROOT, which beats the launch
    /// config's `template_root`; relative to the working directory. A root that
    /// cannot be read is refused by name.
    #[arg(long, value_name = "DIR")]
    pub template_root: Option<PathBuf>,
    /// Refuse every agent node that is not the rendering its provenance records:
    /// rendered by `onepipeline template resolve` for a registered role-`task`
    /// name, from the template that name resolves to now, with its content as
    /// rendered.
    ///
    /// Given here it beats ONEPIPELINE_REQUIRE_RENDERED, which beats the launch
    /// config's `require_rendered`; `false` where none says.
    #[arg(long, value_name = "true|false", action = clap::ArgAction::Set)]
    pub require_rendered: Option<bool>,
    /// How long the settlement write-back allows its store per item it writes,
    /// in seconds.
    ///
    /// A targeted update's deadline is the sixty-second floor every other store
    /// command is bounded by plus this; the copy creating added items is allowed
    /// the floor plus this multiplied by the number of items it creates, so the
    /// backstop that cancels an unreachable store's write scales with what it
    /// writes instead of being outgrown by it. A positive whole number:
    /// zero is no budget at all and is refused. Given here it beats
    /// `ONEPIPELINE_WRITEBACK_ITEM_BUDGET` and the launch config's own field;
    /// naming none takes the shipped twelve seconds per item.
    #[arg(long, value_name = "SECONDS")]
    pub writeback_item_budget: Option<u64>,
    /// The command run once when this run ends with every node `done`.
    ///
    /// Spawned the way `--node-validator` is, in the launch directory, with the
    /// run named in its environment and one JSON document on its stdin; awaited
    /// for up to `--hook-timeout`, and never able to change how the run settled.
    /// Naming none is the shipped default and is exactly what a launch did before
    /// this flag existed. Given here it beats the launch config's own field —
    /// including when what it names is blank, which is this launch saying it has
    /// none.
    #[arg(long, value_name = "COMMAND")]
    pub success_hook: Option<String>,
    /// The command run once when this run ends any other way: a failed or
    /// skipped node, an unfinished graph with no decision outstanding, or a clean
    /// `stop`.
    ///
    /// Spawned, awaited and overridden exactly as `--success-hook` is. A run
    /// paused on a decision has not ended and fires neither.
    #[arg(long, value_name = "COMMAND")]
    pub failure_hook: Option<String>,
    /// How long a run-end hook is awaited, in seconds, before its process tree is
    /// ended.
    ///
    /// A positive whole number: zero is refused where the flag is parsed, before a
    /// run exists. Given here it beats the launch config's own field; naming none
    /// takes the shipped six hundred seconds.
    #[arg(long, value_name = "SECONDS")]
    pub hook_timeout: Option<NonZeroU64>,
    /// The command run immediately before **every** node-scope dispatch — a
    /// first dispatch, a re-asked one, a retry, a requeue and a lifecycle node's
    /// worker launch alike, and never the dag-scope observer — whose stdout adds
    /// environment to that one child launch.
    ///
    /// Spawned the way a run-end hook is: the command itself, no shell and no
    /// arguments, in the launch directory, with `ONEPIPELINE_HOOK=dispatch-env`,
    /// `ONEPIPELINE_RUN_ID`, `ONEPIPELINE_RUN_ROOT` and `ONEPIPELINE_NODE_ID` in
    /// its environment. It prints exactly one JSON document,
    /// `{"version": 1, "env": {"NAME": "value", ...}}`, whose `env` is overlaid on
    /// the driver's environment for that child launch only; the driver's own
    /// environment is unchanged. After the overlay every `env_from` source the
    /// launch's oneharness configs name is checked for, and a hook that exits
    /// non-zero, cannot start, times out or prints anything else — or a source
    /// still missing — refuses the launch: nothing is dispatched and the node
    /// settles `infrastructure-failure` with a detail naming why. Its stderr is
    /// kept in `hooks/dispatch-env.log` under the run, and no value it prints is
    /// ever written anywhere the run keeps. Naming none is the shipped default
    /// and is exactly what a launch did before this flag existed. Given here it
    /// beats the launch config's own field — including when what it names is
    /// blank, which is this launch saying it has none.
    #[arg(long, value_name = "COMMAND")]
    pub dispatch_env_hook: Option<String>,
    /// How long the dispatch-env hook is awaited, in seconds, before its process
    /// tree is ended and the launch is refused.
    ///
    /// A positive whole number: zero is refused where the flag is parsed, before a
    /// run exists. Given here it beats the launch config's own field; naming none
    /// takes the shipped sixty seconds.
    #[arg(long, value_name = "SECONDS")]
    pub dispatch_env_hook_timeout: Option<NonZeroU64>,
    /// One executable the loaded plan is offered to before any run exists,
    /// repeatable, run after the launch config's `checks` in the order given.
    ///
    /// Each is run exactly as `plan check --check <PATH>` runs a registered
    /// check — resolved against the working directory, handed the same JSON
    /// document on stdin with `ONEPIPELINE_PLAN_CHECK_SCHEMA=1`, answering
    /// `{"refusals": [...]}` with exit 0 — and any refusal, or a check that could
    /// not be run, refuses the launch with the report `plan check` prints,
    /// creating no run directory. `adopt` runs none of them.
    #[arg(long = "check", value_name = "PATH")]
    pub checks: Vec<PathBuf>,
    /// One executable every node a live edit introduces or changes is offered to,
    /// with the task its next dispatch would be given, before the edit applies.
    ///
    /// Run once per such node, from the launch directory, with one JSON document
    /// on stdin; exit 0 passes the node, 1 refuses the whole reply with the
    /// hook's stderr as the reason, and any other exit — or outliving 600
    /// seconds — refuses it as not judged. Given here it replaces the launch
    /// config's `plan_edit_hook` entirely, at the default 600-second timeout.
    /// Retained in the launch record and replayed by `adopt`. Naming none runs
    /// nothing.
    #[arg(long, value_name = "PATH")]
    pub plan_edit_hook: Option<PathBuf>,
    /// Override one dag-scope graph config field. Passed opaquely to
    /// `oneagentgraph run`, in command-line order.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    pub dag_sets: Vec<String>,
    /// Override one node-scope graph config field. Passed opaquely to every
    /// node's `oneagentgraph run`, in command-line order.
    #[arg(long = "node-set", value_name = "PATH=VALUE")]
    pub node_sets: Vec<String>,
    /// Proceed even when another live session holds a repository this plan lands
    /// work on. Work that lands nothing needs no acknowledgement either way: a
    /// node stating `publish: "preserve"`, and a live session such a node opened.
    /// Depend on the holding node (a cross-DAG `run:<run>#<node>` dep) when this
    /// work needs that work first; acknowledge when this work outranks the
    /// concurrent run or no conflict between the two runs' changes is expected.
    #[arg(long)]
    pub acknowledge_concurrent: bool,
    /// Run the project afresh, ignoring the settlements its last driver left on it.
    ///
    /// Without it a launch **continues** the project from the store: a node settled
    /// `done` is not dispatched again, and one that left a branch is pinned to it.
    /// Refused while a lifecycle node's settlement holds a change request nothing has
    /// landed, naming each, because running it again would open a second one.
    #[arg(long)]
    pub fresh: bool,
    /// Dispatch this node again although its lineage settled `done`, repeatable,
    /// naming a node id of the loaded plan.
    ///
    /// The launch does not continue the named node's stored settlement: it pins
    /// the node to the branch that settlement records, as continuation pins a node
    /// that settled `failed`, `cancelled` or `parked`, so its next dispatch
    /// continues that branch and the branch template renders nothing for it. Its
    /// new settlement replaces the stored one. Each transitive dependent of a
    /// named node whose settlement is `done` is redone with it — on its own
    /// branch, or afresh where it recorded none — unless its work landed or its
    /// branch is gone, which leaves it settled and is said on stderr. Refused
    /// before any run exists, naming the node, when it is not a node of the plan,
    /// when its lineage holds no settlement or one that is not `done`, when that
    /// settlement records no branch, when it records the work landed, and beside
    /// --fresh. The launch record keeps the named nodes, and every node redone
    /// with why.
    #[arg(long = "redo", value_name = "NODE")]
    pub redo: Vec<String>,
    /// Continue every `done` node whose task changed since it settled, rather
    /// than redoing it.
    ///
    /// Without it, a node whose stored settlement is `done` and records a
    /// `task_digest` its task's content digest no longer matches is redone as
    /// `--redo` redoes one, and its done dependents with it; one whose work
    /// landed, or whose branch is gone, stays settled and is said on stderr. A
    /// settlement recording no digest counts as unchanged. It does not affect
    /// `--redo`, and is refused beside --fresh. The launch config's
    /// `keep_changed` says the same.
    #[arg(long = "keep-changed")]
    pub keep_changed: bool,
    /// Launch even though the project's driver claim names another run, and claim it
    /// for this one.
    ///
    /// The claim is best effort: the run it names stops at its next claim check, and
    /// two launches on two hosts at the same moment are not prevented.
    #[arg(long)]
    pub take_over: bool,
    /// The launch config: what this launch declares about its run, as one
    /// document. Each flag below overrides the part of it that it names.
    #[arg(long, value_name = "FILE")]
    pub launch_config: Option<PathBuf>,
    /// Keep only the events a filter admits out of every `oneagentgraph` launch
    /// this run starts, as a file path or inline JSON.
    #[arg(long, value_name = "SPEC")]
    pub filter_agentgraph: Option<String>,
    /// Keep only the events a filter admits out of every `onevcs` session this
    /// run follows, as a file path or inline JSON.
    #[arg(long, value_name = "SPEC")]
    pub filter_vcs: Option<String>,
    /// Define or override one named read-time profile, as `NAME=SPEC`.
    /// Repeatable. `planner` and `detailed` ship and are overridden by name.
    #[arg(long = "filter-profile", value_name = "NAME=SPEC")]
    pub filter_profiles: Vec<String>,
}

/// `onepipeline adopt`.
///
/// The same attach/detach pair [`StartArgs`] has, with the same default and the
/// same meaning: attached, this process drives the run it took over; detached,
/// the driver it retains does, and the launcher returns once that driver has
/// claimed the run.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AdoptArgs {
    /// The run id.
    pub run: String,
    /// Stay attached, driving the adopted run and returning when it settles.
    /// The default.
    #[arg(long, conflicts_with = "detach")]
    pub attach: bool,
    /// Print the launch record and return, leaving the fresh driver unattended.
    #[arg(long)]
    pub detach: bool,
    /// How long the settlement write-back allows its store per item it writes,
    /// in seconds.
    ///
    /// A targeted update's deadline is the sixty-second floor every other store
    /// command is bounded by plus this; the copy creating added items is allowed
    /// the floor plus this multiplied by the number of items it creates, so the
    /// backstop that cancels an unreachable store's write scales with what it
    /// writes instead of being outgrown by it. A positive whole number:
    /// zero is no budget at all and is refused. Given here it replaces the
    /// recorded budget for this driver and every later one; naming none keeps it.
    #[arg(long, value_name = "SECONDS")]
    pub writeback_item_budget: Option<u64>,
}

/// The flag that tells a retained driver it is taking a run over rather than
/// driving one nothing has driven yet.
///
/// Named here, beside the argument it parses, because the launcher spells it on
/// a command line: a spelling only one side of that knew could drift.
pub(crate) const ADOPT_FLAG: &str = "adopt";

/// `onepipeline drive-run` — the retained driver of a detached launch.
///
/// The run it drives, and whether it is **adopting** it: the bookkeeping an
/// adoption does belongs under the ownership lock, and this is the process that
/// takes that lock, so a detaching adoption hands the work here rather than
/// doing it on behalf of a driver that does not exist yet.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DriveRunArgs {
    /// The run id.
    pub run: String,
    /// Take the run over from the driver that had it, recording the adoption
    /// under the lock this process is the one to hold.
    #[arg(long = ADOPT_FLAG)]
    pub adopt: bool,
}

/// `onepipeline holders-of` — one repository's session holders.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HoldersOfArgs {
    /// The repository, as the plan spells it.
    pub repo: String,
}

/// `onepipeline finish-human-items` — what a command left for after it.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct FinishHumanItemsArgs {
    /// A task the command wrote, whose board copy is owed.
    #[arg(long)]
    pub written: Vec<String>,
    /// Run this host's recovery pass, if it is still due.
    #[arg(long)]
    pub recover: bool,
    /// Run the expiry checks that are due.
    #[arg(long)]
    pub checks: bool,
}

/// `onepipeline fetch-review-comments` — see `src/review_fetch.rs`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct FetchReviewCommentsArgs {
    /// The run id.
    pub run: String,
}

/// A read verb that shapes its event view through a filter profile.
///
/// Naming neither reads through the shipped [`DEFAULT_PROFILE`] — the planner's
/// view, which is what these verbs are for.
///
/// [`DEFAULT_PROFILE`]: crate::filter::DEFAULT_PROFILE
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ReadArgs {
    /// The run id.
    pub run: String,
    /// The profile to read through: a name this run has, or a filter spec as a
    /// file path or inline JSON.
    #[arg(long, value_name = "NAME|SPEC", conflicts_with = "all")]
    pub filter: Option<String>,
    /// Read every event in the store, through no profile at all.
    #[arg(long)]
    pub all: bool,
}

/// What `next`, `monitor` and `watch` read: one run, shaped through a profile
/// as [`ReadArgs`] takes it, or one flow with `--flow` in its place.
///
/// The two are mutually exclusive. A flow's event view is its landings'
/// journals, shaped through the shipped profiles — `planner` unless `--filter`
/// names `detailed` or a spec — so `--all` is a run's alone.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("target").required(true).args(["run", "flow"]))]
pub struct TargetArgs {
    /// The run id.
    pub run: Option<String>,
    /// The flow to read instead of a run, by the id `flow run` or a landing
    /// verb printed.
    #[arg(long, value_name = "ID", conflicts_with = "all")]
    pub flow: Option<String>,
    /// The profile to read through: a name this run has, or a filter spec as a
    /// file path or inline JSON.
    #[arg(long, value_name = "NAME|SPEC", conflicts_with = "all")]
    pub filter: Option<String>,
    /// Read every event in the store, through no profile at all.
    #[arg(long)]
    pub all: bool,
}

/// `onepipeline monitor`: the run and profile selection every read verb takes,
/// and the cursor `watch` prints and reads back.
///
/// A struct of its own rather than a flag on [`ReadArgs`], because `next` takes
/// those too and a cursor is not something `next` can resume from.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct MonitorArgs {
    /// The run, and the profile its event view is shaped through — or, with
    /// `--flow`, one flow's landings.
    #[command(flatten)]
    pub read: TargetArgs,
    /// Render only what was recorded after this cursor — one an earlier
    /// `monitor` or `watch` printed.
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,
}

/// How long a `watch` waits before giving up, when it is given none.
///
/// One supervisory turn: long enough that a watch is worth making rather than a
/// poll, short enough that a caller which meant to look and move on is not held
/// for the length of the run.
pub const DEFAULT_WATCH_TIMEOUT_SECONDS: u64 = 300;

/// The environment variable a host names its **wake budget** in: the longest a
/// supervising session may go without being woken, in whole seconds.
///
/// Read by three verbs, each for its own default: `watch`'s `--timeout`, and the
/// `--wake-budget` of `unwatched` and `stop-guard`. Entry 98 of
/// `docs/contract-divergences.md` states what each does with it.
pub const WAKE_BUDGET_ENV: &str = "ONEPIPELINE_WAKE_BUDGET";

/// The wake budget the environment names: nothing where the variable is unset,
/// and a refusal naming the variable where it is set to anything but a positive
/// whole number of seconds — blank, zero, negative, a fraction, or not a number.
///
/// # Errors
///
/// The refusal, worded for the person who set the variable.
pub fn wake_budget_from_environment() -> std::result::Result<Option<std::num::NonZeroU64>, String> {
    let Some(named) = std::env::var_os(WAKE_BUDGET_ENV) else {
        return Ok(None);
    };
    let named = named.to_string_lossy();
    named
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| named.parse::<std::num::NonZeroU64>().ok())
        .flatten()
        .map(Some)
        .ok_or_else(|| {
            format!(
                "{WAKE_BUDGET_ENV} is '{named}', which is not a wake budget: it is a positive \
                 whole number of seconds; set it to one, or unset it"
            )
        })
}

/// `watch`'s `--timeout` when none is given: the wake budget the environment
/// names less [`WAKE_RESERVE_SECONDS`], and [`DEFAULT_WATCH_TIMEOUT_SECONDS`]
/// where it names none.
///
/// Less the reserve because a watch under a wake budget has to *return* within
/// it, not only be configured to: the reserve is what its ending line, its
/// lease's removal and the process's own exit are given. A budget no longer than
/// the reserve leaves `0`, which reads once and returns.
///
/// A variable that names no budget is refused by the verb before anything is
/// waited, so the value this falls back to for it is never waited on.
pub fn default_watch_timeout() -> WatchTimeout {
    WatchTimeout::Bounded(
        wake_budget_from_environment()
            .ok()
            .flatten()
            .map_or(DEFAULT_WATCH_TIMEOUT_SECONDS, |budget| {
                budget.get().saturating_sub(WAKE_RESERVE_SECONDS)
            }),
    )
}

/// The **wake reserve**: how much of a wake budget a watch leaves for returning,
/// in seconds.
///
/// A `watch` given no `--timeout` under a wake budget gives up this long before
/// the budget, and a `watch --flow` counts as waking its session in time only
/// where its recorded terms give up at least this long before the budget. Stated
/// in `docs/stop-guard.md`, which `flowwatch`'s own tests hold to this value.
pub const WAKE_RESERVE_SECONDS: u64 = 2;

/// How often a `watch` with a deadline checks it while it waits, in
/// milliseconds, whatever `--tick-interval` says.
///
/// So a watch's exit after its deadline is late by at most this, rather than by
/// however long the wait it was in happened to be. Stated in
/// `docs/stop-guard.md` beside [`WAKE_RESERVE_SECONDS`].
pub const DEADLINE_CHECK_MILLIS: u64 = 500;

/// The environment variable naming the flow a process runs in.
///
/// Set by `onepipeline flow run` on the program it starts, and read by `start`
/// (which records it on the run's launch record), by `ask` (which asks on the
/// flow's own channel where it names no run) and by a nested `flow run` (which
/// joins the flow rather than registering another). Divergence entry 114 states
/// it; a node dispatch never carries it.
pub const FLOW_ENV: &str = "ONEPIPELINE_FLOW";

/// How often a `watch` says it is still there while nothing is happening, when
/// it is given none.
pub const DEFAULT_WATCH_TICK_SECONDS: u64 = 30;

/// The cursor-token prefix a `watch` prints and reads back.
///
/// Versioned because the token is a promise to a *later* invocation, which may
/// be a different build: a token this build cannot place is refused by name
/// rather than resumed from as though it meant a byte count.
pub const WATCH_CURSOR_VERSION: &str = "1";

/// The word a caller spells [`WatchTimeout::Unbounded`] with.
///
/// A word rather than a number, and deliberately not `0`: that value's published
/// meaning is to read the run once and return, so spelling "no bound" with it
/// would have made one value mean both the shortest wait there is and the
/// longest.
pub const WATCH_TIMEOUT_UNBOUNDED: &str = "none";

/// How long a `watch` waits before giving up.
///
/// The two spellings answer two different questions, which is why they are not
/// one number. A caller that wants a look at the run and not a wait asks for `0`;
/// a supervisor that wants to be woken when something worth knowing happens asks
/// for [`WATCH_TIMEOUT_UNBOUNDED`] and is not woken by a clock at all. Every
/// number in between bounds the wait as it always did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchTimeout {
    /// Give up after this many seconds. `0` reads once and returns.
    Bounded(u64),
    /// Never give up on the clock: the wait ends on a condition or not at all.
    Unbounded,
}

impl std::fmt::Display for WatchTimeout {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bounded(seconds) => write!(out, "{seconds}"),
            Self::Unbounded => out.write_str(WATCH_TIMEOUT_UNBOUNDED),
        }
    }
}

impl std::str::FromStr for WatchTimeout {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        if text == WATCH_TIMEOUT_UNBOUNDED {
            return Ok(Self::Unbounded);
        }
        text.parse().map(Self::Bounded).map_err(|_| {
            format!(
                "'{text}' is not a wait this verb can take: a wait is a number of seconds, \
                 where `0` reads the run once and returns, or `{WATCH_TIMEOUT_UNBOUNDED}`, \
                 which does not bound the wait at all"
            )
        })
    }
}

/// Every condition `--until` accepts: how a caller spells it, and what this
/// build reads it as.
///
/// **One table, read by the parser and by the refusal both**, so the message a
/// mistyped condition gets cannot omit a condition this build accepts — the
/// accepted set *is* this list, rather than a second copy of it standing beside
/// a match. The README and the divergence record are reconciled against the
/// spellings here too, so what a supervisor is told to type is what the parser
/// reads.
const CONDITIONS: [(&str, WatchUntil); 7] = [
    ("settled", WatchUntil::Settled),
    ("surface", WatchUntil::Surface),
    ("nothing-driving", WatchUntil::NothingDriving),
    ("node-settled", WatchUntil::NodeSettled),
    ("run-joined", WatchUntil::RunJoined),
    ("landing-progress", WatchUntil::LandingProgress),
    // The one entry that is a **shape** rather than a word: what follows the
    // prefix is a node id the caller supplies, so the parser reads this row by
    // its prefix and builds the condition from the text after it. The value
    // beside it is never returned.
    (WATCH_NODE_CONDITION_SHAPE, WatchUntil::Node(String::new())),
];

/// How a caller names one node to return on, with the id it stands in for.
pub const WATCH_NODE_CONDITION_SHAPE: &str = "node=<ID>";

/// What that shape stands in for: the id follows this.
const NODE_ID_PLACEHOLDER: &str = "<ID>";

/// Every condition `--until` accepts, spelled as a caller types it.
///
/// Derived from the one table above rather than restated, so a spelling this
/// build reads is a spelling it names.
pub fn watch_conditions() -> [&'static str; 7] {
    CONDITIONS.map(|(spelling, _)| spelling)
}

/// What a `watch` given no `--until` returns on, beside the run settling and
/// nothing driving it: every planner surface nobody has read, and any node
/// settling after the watch armed.
///
/// A wait with neither is the one that woke a supervisor on nothing but a
/// blocking question while non-blocking updates piled up unread; divergence entry
/// 99 records the ruling that made this the default. An empty `until` on a
/// [`crate::verbs::WatchRequest`] means this set, so the library and the binary
/// answer a caller who named nothing the same way.
pub const DEFAULT_WATCH_UNTIL: [WatchUntil; 2] = [WatchUntil::Surface, WatchUntil::NodeSettled];

/// What ends a `watch`, as a caller names it.
///
/// **Repeatable, and additive to what the verb always returns on.** A run that
/// settles `complete`, and a run that stops being driven while the watch waits,
/// end every wait whether or not they were asked for, because a wait that could
/// outlive the run it watches is the unbounded silence this verb exists to end —
/// so [`Settled`](Self::Settled) and [`NothingDriving`](Self::NothingDriving)
/// name conditions rather than switch them on, and what `--until settled` *adds*
/// is nothing, which is why it still means "do not return on a surface".
///
/// [`Surface`](Self::Surface) is spelled for the surface rather than for a
/// "decision", which in this crate is the wider fact `status` reports: a ready
/// human action is a decision point too, and a value that claimed to cover both
/// while returning on one of them would be the prose-shaped promise this verb
/// exists to replace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WatchUntil {
    /// Return on any planner surface `next` has not consumed — blocking or
    /// not, abandoned or not, and whether it was already unread when the watch
    /// armed — and on a blocking surface still unanswered. One of the two
    /// [`DEFAULT_WATCH_UNTIL`] names.
    #[default]
    Surface,
    /// Return when the run finishes. Named on its own it adds nothing, so it is
    /// still how a caller says a surface should be reported and waited through
    /// rather than returned on.
    Settled,
    /// Return when the run stops being driven during the wait. Always returned
    /// on, named here so a caller can spell the whole vocabulary.
    NothingDriving,
    /// Return when any node of the run settles — past the cursor the watch was
    /// given, or, given none, after the watch armed. The other condition
    /// [`DEFAULT_WATCH_UNTIL`] names.
    NodeSettled,
    /// Return when this node of the run settles, on the same terms as
    /// [`NodeSettled`](Self::NodeSettled). Validated against the run's own graph
    /// when the command is invoked.
    Node(String),
    /// Return when a run joins the watched flow: one launched after the watch
    /// armed, or past its cursor. A flow watch's alone — `watch --flow` — and
    /// refused on a run's.
    RunJoined,
    /// Return when one of the watched flow's manager landings records a
    /// transition, or relays an `onevcs` operation event, that the watch's
    /// profile admits — under the shipped `planner` profile a milestone or a
    /// blocker, never progress. A flow watch's alone, and refused on a run's.
    LandingProgress,
}

impl std::fmt::Display for WatchUntil {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Surface => out.write_str("surface"),
            Self::Settled => out.write_str("settled"),
            Self::NothingDriving => out.write_str("nothing-driving"),
            Self::NodeSettled => out.write_str("node-settled"),
            Self::RunJoined => out.write_str("run-joined"),
            Self::LandingProgress => out.write_str("landing-progress"),
            Self::Node(node) => write!(
                out,
                "{}{node}",
                WATCH_NODE_CONDITION_SHAPE
                    .strip_suffix(NODE_ID_PLACEHOLDER)
                    .unwrap_or(WATCH_NODE_CONDITION_SHAPE)
            ),
        }
    }
}

impl std::str::FromStr for WatchUntil {
    type Err = String;

    /// Read one condition, or refuse it naming the vocabulary.
    ///
    /// The refusal is made by the parser, so it happens as the command line is
    /// read: nothing is streamed and nothing waits behind a condition this verb
    /// does not have. What it cannot judge here is a condition that is *spelled*
    /// right and names a node this run does not hold — that one needs the run's
    /// graph, and `src/watch.rs` refuses it before it blocks.
    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        for (spelling, condition) in CONDITIONS {
            match spelling.strip_suffix(NODE_ID_PLACEHOLDER) {
                // A row that stands for a shape matches on its prefix, and the
                // id is what the caller wrote after it. An empty one names no
                // node, so it falls through to the refusal rather than becoming
                // a condition about a node with no name.
                Some(prefix) => {
                    if let Some(node) = text.strip_prefix(prefix).filter(|node| !node.is_empty()) {
                        return Ok(Self::Node(node.to_string()));
                    }
                }
                None if text == spelling => return Ok(condition),
                None => {}
            }
        }
        Err(format!(
            "'{text}' is not a condition this verb returns on; it returns on {}",
            watch_conditions().join(", ")
        ))
    }
}

/// The streaming verb's own run and profile selection, plus the four things a
/// supervisor needs to write no wake loop at all: a bound on the wait — or none
/// — a heartbeat so silence and death are tellable apart, a cursor to resume
/// from, and the conditions it returns on.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct WatchArgs {
    /// The run, and the profile its event view is shaped through — exactly as
    /// `monitor` takes them — or, with `--flow`, one flow and every run it
    /// launched.
    #[command(flatten)]
    pub read: TargetArgs,
    /// How long to wait before giving up, in seconds. `0` reads once and
    /// returns; `none` does not bound the wait at all. Omitted, the wake budget
    /// `ONEPIPELINE_WAKE_BUDGET` names less the wake reserve `docs/stop-guard.md`
    /// states, else 300.
    #[arg(long, value_name = "SECONDS|none", default_value_t = default_watch_timeout())]
    pub timeout: WatchTimeout,
    /// How long a silence may last before this stream says it is still there,
    /// in seconds. `0` turns the heartbeat off.
    ///
    /// **The stream's** interval, and the only one any verb takes: what surfaces
    /// a scheduled planner update is the observer graph's own schedule.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_WATCH_TICK_SECONDS)]
    pub tick_interval: u64,
    /// Resume from the cursor an earlier watch printed, emitting nothing it
    /// already did.
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,
    /// What ends the wait, beside the run finishing and nothing driving it.
    /// Repeatable: the wait returns on the first of them that fires, and says
    /// which one did. Given none, the wait returns on `surface` and
    /// `node-settled`; given any, those it names replace that default set.
    ///
    /// No clap default, so a caller's own set and the default one stay
    /// tellable apart: the default's `node-settled` is never refused as one that
    /// could not fire, because nobody asked for it — see
    /// [`DEFAULT_WATCH_UNTIL`].
    #[arg(long, value_name = "CONDITION")]
    pub until: Vec<WatchUntil>,
    /// Append the human lines to this file, each flushed as it is written,
    /// instead of writing them to standard error. Created when absent and never
    /// truncated, so a re-armed watch appends to the same log; a path that cannot
    /// be opened for appending is refused before the wait starts.
    #[arg(long, value_name = "PATH")]
    pub log: Option<PathBuf>,
}

/// `onepipeline unwatched`.
///
/// The session is taken as an option **as well as** from the environment, and
/// that is the whole of the argument surface. Its consumer is a hook that is
/// handed the session it must ask about on standard input, while the environment
/// it runs in carries somebody else's — so a verb that could only read the
/// environment would answer confidently about the wrong session.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("closing").args(["acknowledge", "acknowledge_flow"]))]
pub struct UnwatchedArgs {
    /// The launching session whose runs to ask about. Omitted, the session
    /// `ONEPIPELINE_LAUNCHER_SESSION` names.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,
    /// The longest the session may go unwoken, in seconds: a run counts as
    /// watched only by a live watch of this session's that returns on a surface
    /// and gives up within it. Omitted, `ONEPIPELINE_WAKE_BUDGET`; with neither,
    /// any live watch counts.
    #[arg(
        long,
        value_name = "SECONDS",
        value_parser = clap::value_parser!(u64).range(1..),
        conflicts_with = "closing"
    )]
    pub wake_budget: Option<u64>,
    /// Close this run for the session instead of asking about its runs: it is
    /// owed nothing further until a later adoption or edit re-opens it.
    #[arg(long, value_name = "RUN", requires = "reason")]
    pub acknowledge: Option<String>,
    /// Close this flow for the session instead of asking about its runs: one
    /// that ended with a non-zero status, or whose holder died, is owed nothing
    /// further. Recorded beside the flow, never in a run's journal.
    #[arg(long, value_name = "ID", requires = "reason")]
    pub acknowledge_flow: Option<String>,
    /// Why the run or flow needs nothing further, recorded with the
    /// acknowledgement.
    #[arg(long, value_name = "TEXT", requires = "closing")]
    pub reason: Option<String>,
}

/// `onepipeline stop-guard`.
///
/// The general stop guard: the session whose stop this is and whether the stop
/// continues a block the guard made, as flags or as fields of one object on
/// standard input, and the shape the verdict is rendered in. What it decides
/// and how, and why the session is never read from the environment, is entry 85
/// of `docs/contract-divergences.md`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StopGuardArgs {
    /// The session whose stop this is. Omitted, it is read from the object on
    /// standard input the format names — never from the environment.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,
    /// This stop follows a block this guard made: answer `none` where the
    /// report it would block on is the one it last blocked this session on.
    #[arg(long)]
    pub continuation: bool,
    /// How the input is read and the verdict rendered.
    #[arg(long, value_enum, default_value_t = StopGuardFormat::Neutral)]
    pub format: StopGuardFormat,
    /// A further verdict source to consult on every stop, as a command line
    /// the platform shell runs (`sh -c`, or `cmd /C` on Windows); repeat it
    /// for more. It is handed `{"session":…,"continuation":…}` for this stop's
    /// session on standard input and answers one neutral verdict object on
    /// standard output. Every answer combines with this verb's own, the
    /// strongest winning, and a source that is missing, is not delivered its
    /// whole input, exits non-zero, times out, writes nothing or answers
    /// outside the vocabulary **blocks**, naming
    /// itself and what went wrong — never passes.
    #[arg(long = "source", value_name = "COMMAND")]
    pub sources: Vec<String>,
    /// Seconds each `--source` has to answer before it is ended and reported
    /// as unanswered, from 1 to 3600.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = DEFAULT_SOURCE_TIMEOUT_SECONDS,
        value_parser = clap::value_parser!(u64).range(1..=MAX_SOURCE_TIMEOUT_SECONDS)
    )]
    pub source_timeout: u64,
    /// The longest the session may go unwoken, in seconds, as `unwatched`
    /// takes it. Omitted, `ONEPIPELINE_WAKE_BUDGET`; with neither, any live
    /// watch counts.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub wake_budget: Option<u64>,
    /// Also ask whether the session owes a preserved branch, in this process and
    /// alongside `unwatched`: `owed` blocks with the listing, and an answer that
    /// could not be read blocks naming why — never a warning, never silence.
    #[arg(long)]
    pub unpublished: bool,
    /// The acknowledgements directory the unpublished decision reads. Omitted,
    /// `$XDG_STATE_HOME/onepipeline/unpublished/acknowledged`.
    #[arg(long, value_name = "DIR", requires = "unpublished")]
    pub unpublished_acknowledgements: Option<PathBuf>,
    /// The pr-author graph each printed landing command drafts with. Omitted,
    /// each declines a draft out loud.
    #[arg(long, value_name = "PATH", requires = "unpublished")]
    pub unpublished_pr_author_graph: Option<PathBuf>,
}

/// `onepipeline unpublished`.
///
/// The listing — one target of three — or, with `--acknowledge`, the record that
/// the session has seen and deliberately left one branch. What it promises is
/// entry 120 of `docs/contract-divergences.md`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct UnpublishedArgs {
    /// The manager session: list the branches of every session its runs opened,
    /// by their `launcher` label, and apply its acknowledgements. Omitted,
    /// `ONEPIPELINE_LAUNCHER_SESSION`; blank is refused.
    #[arg(long, value_name = "ID", conflicts_with_all = ["host", "token"])]
    pub session: Option<String>,
    /// List every registered identity's preserved branches.
    #[arg(long, conflicts_with_all = ["token", "acknowledge"])]
    pub host: bool,
    /// List the branches the named onevcs session holds or held; repeatable. A
    /// token no record names is refused.
    #[arg(long, value_name = "S-TOKEN", conflicts_with = "acknowledge")]
    pub token: Vec<String>,
    /// How the listing is written.
    #[arg(long, value_enum, default_value_t = UnpublishedFormat::Text, conflicts_with = "acknowledge")]
    pub format: UnpublishedFormat,
    /// Add each row's disk reading: its run root's allocated bytes and each build
    /// output under its worktree. Never followed through a symbolic link.
    #[arg(long, conflicts_with = "acknowledge")]
    pub disk: bool,
    /// The acknowledgements directory. Omitted,
    /// `$XDG_STATE_HOME/onepipeline/unpublished/acknowledged`.
    #[arg(long, value_name = "DIR")]
    pub acknowledgements: Option<PathBuf>,
    /// The pr-author graph each printed landing command drafts with; refused
    /// unless it is a readable file. Omitted, each declines a draft out loud.
    #[arg(long, value_name = "PATH")]
    pub pr_author_graph: Option<PathBuf>,
    /// Record that the session has seen and deliberately left BRANCH at the tip
    /// it stands at now, then answer as the session listing does.
    #[arg(long, value_name = "BRANCH", requires = "reason")]
    pub acknowledge: Option<String>,
    /// Why BRANCH is deliberately left: one line with something visible in it.
    #[arg(long, value_name = "TEXT", requires = "acknowledge")]
    pub reason: Option<String>,
    /// The identity BRANCH belongs to, where several name it.
    #[arg(long, value_name = "IDENTITY", requires = "acknowledge")]
    pub repo: Option<String>,
    /// The project whose runs' preserved branches `--discard` discards: every branch
    /// `--host` lists for a run whose recorded group is this qualified id.
    #[arg(
        long,
        value_name = "QUALIFIED-ID",
        requires = "discard",
        conflicts_with_all = ["session", "host", "token", "acknowledge", "disk", "format"]
    )]
    pub project: Option<String>,
    /// Discard each of `--project`'s branches through `onevcs reclaim --discard`, printing one
    /// line per branch: discarded, or kept with onevcs's refusal and the command that discards
    /// it. Exits 0 when every listed branch is discarded or none is listed, and 7 when any is
    /// kept.
    #[arg(long, requires = "project")]
    pub discard: bool,
    /// With `--discard`, take only the branches of runs that carry this label now, as `label`
    /// left them; repeatable, and a run must carry every pair named.
    #[arg(long = "label", value_name = "KEY=VALUE", requires = "discard")]
    pub labels: Vec<String>,
    /// With `--discard`, discard nothing: say what would become of each branch, as onevcs's own
    /// dry check answers, and exit as the real run would.
    #[arg(long, requires = "discard")]
    pub dry_run: bool,
}

/// How `unpublished` writes its listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum UnpublishedFormat {
    /// Each row, each counted row's landing and acknowledging commands, and a
    /// summary line; unresolved lines on standard error.
    #[default]
    Text,
    /// One JSON object: `target`, `verdict`, `rows` and `unresolved`.
    Json,
}

/// How long a `stop-guard --source` has to answer: a third of the 30-second
/// hook timeout `docs/stop-guard.md` wires, so a slow source is reported by
/// this verb rather than the whole hook being killed by the harness.
pub const DEFAULT_SOURCE_TIMEOUT_SECONDS: u64 = 10;

/// The longest `stop-guard --source-timeout` accepted. Bounded, so every
/// deadline is one the clock can hold and no source can hold a stop open
/// without end; an hour is past any harness's own hook timeout.
pub const MAX_SOURCE_TIMEOUT_SECONDS: u64 = 3600;

/// How the verdict is rendered: the neutral object, or a harness's own shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum StopGuardFormat {
    /// `{"verdict":"block","reason":…}`, `{"verdict":"warn","message":…}` or
    /// `{"verdict":"none"}`; the input is `--session`/`--continuation`, or one
    /// object `{"session":…,"continuation":…}` on standard input.
    #[default]
    Neutral,
    /// Claude Code's `Stop` hook: the payload's `session_id` and
    /// `stop_hook_active` are read off standard input, and the verdict is
    /// `{"decision":"block","reason":…}`, `{"systemMessage":…}` or nothing.
    ClaudeCode,
    /// Codex's `Stop` hook, which reads and answers the same shape Claude
    /// Code's does.
    Codex,
}

/// `onepipeline ask`.
///
/// The question in one of three forms — the argument words, a file, or standard
/// input when neither is given — and what rides beside it. The run is
/// `ONEPIPELINE_RUN_ID`'s and the asker `ONEPIPELINE_CHANNEL_ASKER`'s, read in
/// the binary's arm; entry 87 of `docs/contract-divergences.md` states the
/// verb.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AskArgs {
    /// The question, as words joined by one space. Omitted, it is read from
    /// `--file`, or from standard input when neither is given.
    #[arg(value_name = "TEXT", conflicts_with = "file")]
    pub text: Vec<String>,
    /// The file the question is read from.
    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,
    /// The node the question is about: at most 512 bytes, not blank, with no
    /// control character.
    #[arg(long, value_name = "NODE")]
    pub about: Option<String>,
    /// The reply window, in whole seconds, at least one. Omitted, the
    /// `reply_window_seconds` the run's launch record's bus configuration names
    /// for the `surfaces` queue, or the bus's own default when it names none.
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<std::num::NonZeroU64>,
}

/// How `onepipeline publish-branch` is spelled.
const LAND_USAGE_PUBLISH_BRANCH: &str = "onepipeline publish-branch <BRANCH> --repo \
     <CHECKOUT|ALIAS> [--pr-author-graph <PATH>] [--no-draft] [ONEVCS-ARGS]...";

/// How `onepipeline repo-recover` is spelled.
const LAND_USAGE_REPO_RECOVER: &str = "onepipeline repo-recover <BRANCH> --repo \
     <CHECKOUT|ALIAS> [--pr-author-graph <PATH>] [--no-draft] [ONEVCS-ARGS]...";

/// How `onepipeline integrate` is spelled.
const LAND_USAGE_INTEGRATE: &str = "onepipeline integrate <BRANCHES>... [--push] [ONEVCS-ARGS]...";

/// `onepipeline integrate`.
///
/// Every argument is the linked `onevcs integrate`'s, forwarded unchanged in
/// order and judged by its own parser — the ordered branches, `--push`, and the
/// term-scope flags — and the identity is the registered repository the current
/// directory is in, exactly as that verb answers.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct IntegrateArgs {
    /// The branches in the order they should land, `--push`, and every other
    /// argument `onevcs integrate` takes.
    #[arg(
        value_name = "ARGS",
        trailing_var_arg = true,
        allow_hyphen_values = true,
        num_args = 0..,
        value_parser = clap::value_parser!(std::ffi::OsString)
    )]
    pub args: Vec<std::ffi::OsString>,
}

/// `onepipeline publish-branch` and `onepipeline repo-recover`.
///
/// One list, read in order, because every argument but two is the linked
/// `onevcs` verb's, forwarded unchanged and judged by its own parser — the
/// branch, `--repo`, `--title`, `--body`, `--body-file`, and whatever else that
/// verb takes. The two are this crate's, and may sit anywhere before a `--`:
/// `--pr-author-graph <PATH>`, the graph the change request's body is drafted by —
/// required wherever a body would be drafted — and `--no-draft`, which lands with
/// no drafting turn spent. Nothing is drafted where the caller brought a body or
/// the identity's rules publish `local-direct`, which opens no change request.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct LandArgs {
    /// The branch, `--repo <CHECKOUT|ALIAS>`, and every other argument, in order.
    /// All but two go to the onevcs verb unchanged; `--pr-author-graph <PATH>`
    /// names the graph the body is drafted by, and `--no-draft` lands with no
    /// drafting turn spent.
    #[arg(
        value_name = "ARGS",
        trailing_var_arg = true,
        allow_hyphen_values = true,
        num_args = 0..,
        value_parser = clap::value_parser!(std::ffi::OsString)
    )]
    pub args: Vec<std::ffi::OsString>,
}

/// `onepipeline drive` — the retained driver a detached launch starts.
///
/// The arguments a graph run needs and no more, spelled as `oneagentgraph run`
/// spells them: this is the same launch, made by this build's own copy of that
/// library rather than by whichever one the host has installed.
///
/// The task comes inline or from a file, and exactly one of the two: both, or
/// neither, is refused by the parser. Either form hands the graph's members the
/// same text; the file form is the one every retained launch uses, because a
/// task larger than the host's single-argument limit cannot ride an argv.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("task_source").required(true).args(["task", "task_file"]))]
pub struct DriveArgs {
    /// The agent-graph config to run.
    pub graph: String,
    /// The task prose every member without its own is given.
    #[arg(long, value_name = "TEXT")]
    pub task: Option<String>,
    /// A UTF-8 file holding the task prose, read whole, in place of `--task`.
    #[arg(long, value_name = "PATH")]
    pub task_file: Option<PathBuf>,
    /// The directory the graph's members work in.
    #[arg(long, value_name = "DIR")]
    pub dir: PathBuf,
    /// One `k=v` label stamped on every envelope, repeatable.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub labels: Vec<String>,
    /// One opaque graph-config override, repeatable, applied in order.
    #[arg(long = "set", value_name = "PATH=VALUE")]
    pub sets: Vec<String>,
    /// The source filter this launch relays through, inline as JSON. Spelled as
    /// `oneagentgraph run` spells it, because an overridden binary is what
    /// receives it.
    #[arg(long, value_name = "SPEC")]
    pub event_filter: Option<String>,
    /// The NDJSON stream this graph follows for its `reset_on` clocks, spelled as
    /// `oneagentgraph run` spells it.
    #[arg(long, value_name = "PATH")]
    pub follow_events: Option<PathBuf>,
    /// Hold this process open until the graph's own run record carries the
    /// ending it stamps *after* announcing its settlement.
    ///
    /// What the launcher of an observer passes, because it reads that record
    /// rather than the envelopes this process relays — the engine's `Ending`
    /// is where that is written down. Named in plain code rather than linked,
    /// because the engine is private and this struct is public, and rustdoc
    /// refuses that link under this repository's denied warnings. Spelled by
    /// `retained_command` and by nobody else, so it is not an operator-facing
    /// flag; it is on this hidden verb's argv because that argv is how a
    /// retained launch is told anything.
    #[arg(long)]
    pub await_ending: bool,
    /// An earlier graph run whose two-party members' conversations this graph continues,
    /// spelled as `oneagentgraph run` spells it: what a redone draft's dispatch passes.
    #[arg(long, value_name = "RUN")]
    pub continues: Option<String>,
    /// With `--continues`: the context size above which an earlier conversation is compacted
    /// before the member's first turn, spelled as `oneagentgraph run` spells it.
    #[arg(long, value_name = "N", requires = "continues")]
    pub compact_above_tokens: Option<u64>,
}

/// `onepipeline channel queue`: one run's channel, or one flow's.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("target").required(true).args(["run", "flow"]))]
pub struct ChannelQueueArgs {
    /// The run id.
    pub run: Option<String>,
    /// Read this flow's own channel instead of a run's.
    #[arg(long, value_name = "ID")]
    pub flow: Option<String>,
}

/// What a flow may be asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum FlowCommand {
    /// Run a program as a flow the launching session owns: a process a manager
    /// must supervise that is not itself a run.
    ///
    /// Prints `flow <ID>: watch it with: onepipeline watch --flow <ID>` on
    /// standard error before the program starts, runs it with `ONEPIPELINE_FLOW=<ID>`
    /// added to this environment, forwards SIGINT, SIGTERM and SIGHUP to it, and
    /// exits with its status (128 + the signal for one a signal ended). Under a
    /// live flow of the same session already, the program runs in that flow and
    /// nothing is registered.
    Run(FlowRunArgs),
}

/// `onepipeline flow run`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct FlowRunArgs {
    /// What the flow's id is minted from: the first free of `<NAME>`,
    /// `<NAME>-2`, ... Letters, digits, `.`, `_` and `-`. Omitted, the program's
    /// file name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// The session that owns the flow. Omitted, `ONEPIPELINE_LAUNCHER_SESSION`;
    /// with neither, the program runs registered as no flow.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,
    /// The onemessagebus configuration the flow's own channel is kept under,
    /// checked as `start` checks its own.
    #[arg(long, value_name = "PATH")]
    pub bus_config: Option<PathBuf>,
    /// The program and its arguments, after `--`.
    #[arg(
        value_name = "PROGRAM",
        last = true,
        required = true,
        num_args = 1..,
        value_parser = clap::value_parser!(std::ffi::OsString)
    )]
    pub program: Vec<std::ffi::OsString>,
}

/// A command that names one run and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RunArgs {
    /// The run id.
    pub run: String,
}

/// `onepipeline supersessions`.
///
/// Exits 0 when it answered or recorded — nothing to record included — 2 for a
/// refused invocation such as an unknown run, and 1 when onevcs refused a record,
/// naming the branches it refused.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct SupersessionsArgs {
    /// The run id. Its journal is all that is read: no driver need be alive.
    pub run: String,
    /// Record each pair with onevcs and journal `branches-superseded`, rather
    /// than only printing what would be recorded.
    #[arg(long)]
    pub record: bool,
    /// Print one JSON object rather than lines.
    #[arg(long)]
    pub json: bool,
}

/// A view that defaults to every run when given none.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct OptionalRunArgs {
    /// The run id. Omitted, the view covers every run.
    pub run: Option<String>,
}

/// `onepipeline status`: the run, or every run, and whether the view ends with
/// the host's provider report.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StatusArgs {
    /// The run id. Omitted, the view covers every run.
    pub run: Option<String>,
    /// Ask the host's providers and end the view with their report. Without this
    /// flag they are not asked, because the sweep costs a run's reader over twenty
    /// seconds to learn something about the host rather than about the run.
    #[arg(long, conflicts_with = "no_providers")]
    pub providers: bool,
    /// Leave out the host's provider report, and do not ask for it, which is what
    /// the view does by default: this flag stays accepted so a caller that already
    /// names it keeps working, and changes nothing.
    #[arg(long)]
    pub no_providers: bool,
    /// Print the run's reading — its word, whether it is driven, and how it ended
    /// or what it is paused on — as one JSON object on one line, rather than lines.
    /// Requires a run.
    #[arg(long, requires = "run")]
    pub json: bool,
}

/// `onepipeline host`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct HostArgs {
    /// Print the reading — every live dispatch, every one proved gone, the free
    /// space and the refused run roots — as one JSON object on one line, rather
    /// than lines. `schemas/host-reading.schema.json` states it.
    #[arg(long)]
    pub json: bool,
}

/// `onepipeline reply`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("target").required(true).multiple(true).args(["run", "flow"]))]
pub struct ReplyArgs {
    /// The run id. With `--flow`, the one positional is the envelope file.
    pub run: Option<String>,
    /// The reply envelope. Omitted, it is read from stdin.
    pub file: Option<PathBuf>,
    /// Reply on this flow's own channel instead of a run's: a verdict alone,
    /// since a flow has no graph to edit.
    #[arg(long, value_name = "ID")]
    pub flow: Option<String>,
    /// The question a verdict answers, by the correlation its asker was told.
    /// Omitted, the verdict is bound to the question it can be bound to — see
    /// `docs/contract.md`'s channel paragraph.
    #[arg(long, value_name = "C")]
    pub correlation: Option<onemessagebus::Correlation>,
    /// Whose words the envelope carries: `manager`, the manager's own ruling, or
    /// `user`, the user's words relayed. Omitted, the envelope's own
    /// `provenance`, or `manager`; an envelope stating the other is refused.
    #[arg(long = "as", value_name = "PARTY", value_enum)]
    pub provenance: Option<crate::provenance::Provenance>,
}

/// `onepipeline surface`.
///
/// The message body arrives the way [`ReplyArgs`]'s envelope does — from a file,
/// or from stdin when none is named — so agent-authored prose never has to pass
/// through a shell. Divergence 38 records why. `--message` still works, and is
/// refused beside a file.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("target").required(true).multiple(true).args(["run", "flow"]))]
pub struct SurfaceArgs {
    /// The run id. With `--flow`, the one positional is the file the text is
    /// read from.
    pub run: Option<String>,
    /// The file the surface's text is read from. Omitted, it is read from
    /// stdin — unless `--message` carried it.
    #[arg(conflicts_with = "message")]
    pub file: Option<PathBuf>,
    /// Raise the surface on this flow's own channel instead of a run's.
    #[arg(long, value_name = "ID")]
    pub flow: Option<String>,
    /// What the surface is asking about.
    #[arg(long, value_name = "KIND")]
    pub kind: SurfaceKind,
    /// The surface's text, inline. Prefer the file or the stdin form: whatever
    /// is written here is read by a shell first.
    #[arg(long, value_name = "TEXT")]
    pub message: Option<String>,
}

/// `onepipeline decline-ruling`.
///
/// The reason is `--reason TEXT` when given — the one form a caller that can
/// pass only arguments, such as a read-only judge, can use — and otherwise
/// arrives as [`SurfaceArgs`]'s message does: from a file, or from stdin when
/// none is named. `--reason` with a file is refused naming both.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct DeclineRulingArgs {
    /// The run id.
    pub run: String,
    /// The ruling reference the declined ruling was rendered beside.
    #[arg(long, value_name = "REF")]
    pub ruling: String,
    /// The reason, as one argument. Given, neither the file nor stdin is read.
    #[arg(long, value_name = "TEXT")]
    pub reason: Option<String>,
    /// The file the reason is read from. Omitted, it is read from stdin.
    pub file: Option<PathBuf>,
}

/// `onepipeline attest`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct AttestArgs {
    /// The run id.
    pub run: String,
    /// The human action's reference.
    pub reference: String,
}

/// `onepipeline stop`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct StopArgs {
    /// The run id.
    pub run: String,
    /// Stop a run this session does not own. The owner is named either way.
    #[arg(long)]
    pub force: bool,
}

/// `onepipeline shutdown`.
///
/// Exactly one scope, and it is required: the positional run, `--mine`, or
/// `--host`. Naming none, or naming two, is a usage error — refused before
/// anything is signalled.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("scope").required(true).args(["run", "mine", "host"]))]
pub struct ShutdownArgs {
    /// The run id. One run, which this session must own.
    pub run: Option<String>,
    /// Every run this session owns, as `runs --mine` selects them.
    #[arg(long)]
    pub mine: bool,
    /// Every run under this runs root, whoever owns it. Shutting a host down is
    /// a decision about the host, so this one does not refuse another session's
    /// run — the report names every run's owner instead.
    #[arg(long)]
    pub host: bool,
    /// How long a dispatch has to end itself after it is asked, in seconds.
    /// `0` is the same path as `--force`.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_SHUTDOWN_GRACE_SECONDS)]
    pub grace: u64,
    /// Skip the interrupt and the wait and go straight to the teardown.
    #[arg(long)]
    pub force: bool,
}

/// `onepipeline runs`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RunsArgs {
    /// List only the runs this session launched.
    #[arg(long)]
    pub mine: bool,
    /// One row per run, by run id, rather than grouped by project.
    #[arg(long)]
    pub flat: bool,
}

/// `onepipeline transcript`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TranscriptArgs {
    /// The run id.
    pub run: String,
    /// The node whose transcript to read. Omitted, every node that dispatched.
    pub node: Option<String>,
    /// Read the session the run was launched from instead: its turns and tool
    /// events, from the history oneharness's hooks recorded for it.
    #[arg(long, conflicts_with = "node")]
    pub launching_session: bool,
}

/// `onepipeline agents`.
///
/// One of a run and a project, never both: a run's sessions are read off that
/// run's own pointer file, and a project's off every run its summary names.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
#[command(group = clap::ArgGroup::new("whose").required(true).args(["run", "project"]))]
pub struct AgentsArgs {
    /// The run id.
    pub run: Option<String>,
    /// The node whose sessions to list. Omitted, every session of the run.
    #[arg(requires = "run")]
    pub node: Option<String>,
    /// Every session across the runs launched from this qualified project id.
    #[arg(long, value_name = "PROJECT", conflicts_with_all = ["run", "node"])]
    pub project: Option<String>,
}

/// `onepipeline telemetry`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct TelemetryArgs {
    /// The run id. Omitted, the view covers every run.
    pub run: Option<String>,
    /// Break the wall clock down into buckets that sum exactly.
    #[arg(long, conflicts_with = "changes")]
    pub breakdown: bool,
    /// One line per change the run made: its cycle time, and where it went.
    #[arg(long, requires = "run")]
    pub changes: bool,
    /// Print `--changes` as its JSON document.
    #[arg(long, requires = "changes")]
    pub json: bool,
}

/// Manager actions on dispatch scratch.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ScratchCommand {
    /// Remove the scratch of one ended, undriven run.
    Discard {
        /// The run id under the runs root.
        run: String,
    },
}

/// Arguments for an explicit, non-interactive review discovery pass.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct ReviewArgs {
    /// The recorded run.
    pub run: String,
    /// Print the receipt as JSON.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for an explicit, non-interactive readjustment of a run's drafts.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct ReadjustArgs {
    /// The recorded run.
    pub run: String,
    /// Print the receipt as JSON.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for a run's node outcomes and current review state.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct ResultsArgs {
    /// The recorded run.
    pub run: String,
    /// Print node outcomes and review state as JSON.
    #[arg(long)]
    pub json: bool,
}

/// Replace a run's labels overlay.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct LabelArgs {
    /// The recorded run.
    pub run: String,
    /// Set an opaque label, repeatable.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub labels: Vec<String>,
    /// Remove a launch label, repeatable.
    #[arg(long)]
    pub unlabel: Vec<String>,
    /// Override the run's project group.
    #[arg(long, conflicts_with = "no_group")]
    pub group: Option<String>,
    /// Suppress all inferred grouping.
    #[arg(long)]
    pub no_group: bool,
    /// Override another session's ownership.
    #[arg(long)]
    pub force: bool,
}

/// `onepipeline hook`: recovery for a run whose launch-recorded hook was retired.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum HookCommand {
    /// Move one of a run's launch-recorded hooks onto a replacement command,
    /// recorded in the run's journal.
    ///
    /// **Recovery, not a way to swap hooks in normal execution.** A run replays
    /// the hooks its launch recorded for good, so once a host retires one of
    /// those executables every later reply review, adoption, dispatch and run-end
    /// hook of the run fails. This names the replacement for one hook of one run.
    ///
    /// Validated before anything is written: the run exists, `--hook` names a
    /// hook its launch recorded, `--to` resolves to an executable — a path
    /// against the launch directory the hook is spawned in, a bare name on
    /// `PATH` — and `--reason` is not blank. A refusal names the problem and
    /// appends nothing.
    ///
    /// Recorded as one `hook-migrated` journal record carrying `hook`, `from`
    /// (the command in force before), `to`, `reason`, `at` and the provenance
    /// every edit records. A run something drives is reached through its
    /// driver's own command queue, so its single writer appends the record;
    /// a run nothing drives is written under its ownership lock.
    ///
    /// Replayed from the journal: every later reply, adoption, dispatch and
    /// run-end hook of the run runs the latest migration's command, and
    /// `status` names it. `launch.json` stays exactly as it was launched.
    Migrate(HookMigrateArgs),
}

/// `onepipeline hook migrate`.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct HookMigrateArgs {
    /// The recorded run.
    pub run: String,
    /// The hook to move, spelled as the launch record spells it.
    #[arg(long, value_enum, value_name = "NAME")]
    pub hook: LaunchHook,
    /// The replacement command: the command itself, with no shell and no
    /// arguments, as every hook is spawned.
    #[arg(long, value_name = "COMMAND")]
    pub to: String,
    /// Why the hook moved, kept in the run's journal beside the migration.
    #[arg(long, value_name = "TEXT")]
    pub reason: String,
}

/// One of the hooks a run's launch record names, spelled as that record spells
/// its field.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum LaunchHook {
    /// `node_validator`: offered every op that introduces or changes a node's task.
    NodeValidator,
    /// `envelope_reviewer`: reviews a whole reply envelope before it is committed.
    EnvelopeReviewer,
    /// `success_hook`: fired once when the run ends with every node `done`.
    SuccessHook,
    /// `failure_hook`: fired once when the run ends any other way.
    FailureHook,
    /// `dispatch_env_hook`: run before every node-scope dispatch.
    DispatchEnvHook,
    /// `plan_edit_hook`: offered every node a live edit introduces or changes.
    PlanEditHook,
}

impl LaunchHook {
    /// Every hook, in the order the launch record declares them.
    pub const ALL: [LaunchHook; 6] = [
        LaunchHook::NodeValidator,
        LaunchHook::EnvelopeReviewer,
        LaunchHook::SuccessHook,
        LaunchHook::FailureHook,
        LaunchHook::DispatchEnvHook,
        LaunchHook::PlanEditHook,
    ];

    /// The launch record's own spelling of the field.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NodeValidator => "node_validator",
            Self::EnvelopeReviewer => "envelope_reviewer",
            Self::SuccessHook => "success_hook",
            Self::FailureHook => "failure_hook",
            Self::DispatchEnvHook => "dispatch_env_hook",
            Self::PlanEditHook => "plan_edit_hook",
        }
    }
}

impl std::fmt::Display for LaunchHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `onepipeline relay --spool <DIR> -- <COMMAND>...`: run a command beside a relay
/// serving its sealed sends from a spool.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct RelayArgs {
    /// The spool directory the command's sealed sends are written to.
    #[arg(long, value_name = "DIR")]
    pub spool: PathBuf,
    /// The command to run, and its arguments.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}
